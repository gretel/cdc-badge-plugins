//! \file
//! \brief Time zones a calendar defines (RFC 5545 VTIMEZONE): fixed onsets and yearly rules.

use alloc::string::String;
use alloc::vec::Vec;

use super::ical::{digits, parse_time};
use crate::core::civil::{days_from_civil, to_local, SECS_PER_DAY, SECS_PER_HOUR, SECS_PER_MIN};

const DAYS_PER_WEEK: i64 = 7;
const MONTHS_PER_YEAR: u8 = 12;
const WEEKDAYS: [&str; 7] = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];
/// Weekday of 1970-01-01 (Thursday) with 0 = Sunday.
const EPOCH_WEEKDAY: i64 = 4;
/// Zones kept per calendar, and onsets per zone rule.
const ZONES_MAX: usize = 8;
const ONSETS_MAX: usize = 64;

/// \brief Yearly rule: the `nth` weekday of a month, counted from its end when negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Yearly {
    month: u8,
    nth: i64,
    weekday: i64,
}

/// \brief STANDARD or DAYLIGHT part of a zone. Onsets are local times written as if they were UTC.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Observance {
    onsets: Vec<i64>,
    yearly: Option<Yearly>,
    offset_s: Option<i32>,
}

#[derive(Debug, Clone, Default)]
struct TimeZone {
    id: String,
    parts: Vec<Observance>,
}

/// \brief The zones of a calendar, collected from its component lines.
#[derive(Debug, Clone, Default)]
pub struct TimeZones {
    zones: Vec<TimeZone>,
    in_zone: bool,
    in_part: bool,
}

/// \brief Parse `+HHMM[SS]` or `-HHMM[SS]` into seconds.
fn parse_offset(v: &str) -> Option<i32> {
    let (sign, rest) = match v.trim().split_at_checked(1)? {
        ("+", rest) => (1, rest.as_bytes()),
        ("-", rest) => (-1, rest.as_bytes()),
        _ => return None,
    };
    let secs = i64::from(digits(rest.get(..2)?)?) * SECS_PER_HOUR
        + i64::from(digits(rest.get(2..4)?)?) * SECS_PER_MIN;
    i32::try_from(sign * secs).ok()
}

/// \brief Parse a rule like `FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10`; `None` for any other form.
fn parse_yearly(v: &str) -> Option<Yearly> {
    let part = |name: &str| {
        v.trim()
            .split(';')
            .find_map(|p| p.strip_prefix(name)?.strip_prefix('='))
    };
    let day = part("BYDAY").filter(|_| part("FREQ") == Some("YEARLY"))?;
    let (nth, weekday) = day.split_at_checked(day.len().checked_sub(2)?)?;
    Some(Yearly {
        month: part("BYMONTH")?
            .parse()
            .ok()
            .filter(|m| (1..=MONTHS_PER_YEAR).contains(m))?,
        nth: nth.parse().ok().filter(|n| *n != 0)?,
        weekday: WEEKDAYS.iter().position(|w| *w == weekday)? as i64,
    })
}

impl Yearly {
    /// \brief Days since 1970 of the rule's date in `year`.
    fn day(self, year: i32) -> i64 {
        let weekday = |day: i64| (day + EPOCH_WEEKDAY).rem_euclid(DAYS_PER_WEEK);
        if self.nth > 0 {
            let first = days_from_civil(year, self.month, 1);
            let ahead = (self.weekday - weekday(first)).rem_euclid(DAYS_PER_WEEK);
            return first + ahead + (self.nth - 1) * DAYS_PER_WEEK;
        }
        let (next_year, next_month) = if self.month == MONTHS_PER_YEAR {
            (year + 1, 1)
        } else {
            (year, self.month + 1)
        };
        let last = days_from_civil(next_year, next_month, 1) - 1;
        let back = (weekday(last) - self.weekday).rem_euclid(DAYS_PER_WEEK);
        last - back + (self.nth + 1) * DAYS_PER_WEEK
    }
}

impl Observance {
    /// \brief Latest onset up to the local time `t`.
    fn onset(&self, t: i64) -> Option<i64> {
        let first = *self.onsets.first()?;
        let year = to_local(t, 0).year;
        let time = first.rem_euclid(SECS_PER_DAY);
        let rule = self.yearly.into_iter().flat_map(|r| {
            [year - 1, year]
                .map(|y| r.day(y) * SECS_PER_DAY + time)
                .into_iter()
                .filter(|&at| at > first)
        });
        self.onsets
            .iter()
            .copied()
            .chain(rule)
            .filter(|&at| at <= t)
            .max()
    }
}

impl TimeZones {
    pub fn begin(&mut self, component: &str) {
        if component.eq_ignore_ascii_case("VTIMEZONE") {
            self.in_zone = self.zones.len() < ZONES_MAX;
            if self.in_zone {
                self.zones.push(TimeZone::default());
            }
        } else if let Some(zone) = self.zones.last_mut().filter(|_| self.in_zone) {
            self.in_part = true;
            zone.parts.push(Observance::default());
        }
    }

    pub fn end(&mut self, component: &str) {
        self.in_part = false;
        if component.eq_ignore_ascii_case("VTIMEZONE") {
            self.in_zone = false;
        }
    }

    /// \brief Leave a zone that was not closed.
    pub fn close(&mut self) {
        self.in_zone = false;
        self.in_part = false;
    }

    /// \brief Read a property outside of events; one outside of a zone is ignored.
    pub fn property(&mut self, name: &[u8], value: &str) {
        let Some(zone) = self.zones.last_mut().filter(|_| self.in_zone) else {
            return;
        };
        let is = |key: &[u8]| name.eq_ignore_ascii_case(key);
        if !self.in_part {
            if is(b"TZID") {
                zone.id = String::from(value.trim());
            }
            return;
        }
        let Some(part) = zone.parts.last_mut() else {
            return;
        };
        if is(b"DTSTART") || is(b"RDATE") {
            let room = ONSETS_MAX.saturating_sub(part.onsets.len());
            let times = value.split(',').filter_map(parse_time);
            part.onsets.extend(times.map(|t| t.local).take(room));
        } else if is(b"TZOFFSETTO") {
            part.offset_s = parse_offset(value);
        } else if is(b"RRULE") {
            part.yearly = parse_yearly(value);
        }
    }

    /// \brief UTC offset of zone `id` at the local time `t`; `None` for an unknown zone or a time before its first
    ///        onset.
    pub fn offset_at(&self, id: &str, t: i64) -> Option<i32> {
        let zone = self.zones.iter().find(|z| z.id == id)?;
        zone.parts
            .iter()
            .filter_map(|p| Some((p.onset(t)?, p.offset_s?)))
            .max_by_key(|(at, _)| *at)
            .map(|(_, offset)| offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::civil::local_to_utc;

    fn at(m: u8, d: u8, h: u8) -> i64 {
        local_to_utc(2026, m, d, h, 0, 0)
    }

    fn cet() -> TimeZones {
        let mut z = TimeZones::default();
        z.begin("VTIMEZONE");
        z.property(b"TZID", "CET");
        for (kind, start, rule, offset) in [
            (
                "STANDARD",
                "20001029T030000",
                "FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10",
                "+0100",
            ),
            (
                "DAYLIGHT",
                "20000326T020000",
                "FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3",
                "+0200",
            ),
        ] {
            z.begin(kind);
            z.property(b"DTSTART", start);
            z.property(b"RRULE", rule);
            z.property(b"TZOFFSETTO", offset);
            z.end(kind);
        }
        z.end("VTIMEZONE");
        z
    }

    #[test]
    fn yearly_rules() {
        let z = cet();
        for (t, want) in [
            (at(1, 15, 12), 3600),
            (at(3, 29, 1), 3600),
            (at(3, 29, 2), 7200),
            (at(7, 1, 0), 7200),
            (at(10, 25, 2), 7200),
            (at(10, 25, 3), 3600),
            (at(12, 27, 11), 3600),
        ] {
            assert_eq!(z.offset_at("CET", t), Some(want), "{t}");
        }
        assert_eq!(z.offset_at("UTC", at(1, 1, 0)), None);
        assert_eq!(z.offset_at("CET", 0), None);
    }

    #[test]
    fn rule_days() {
        let day = |rule: &str| {
            let r = parse_yearly(rule).unwrap();
            let (_, m, d) = crate::core::civil::civil_from_days(r.day(2026));
            (m, d)
        };
        assert_eq!(day("FREQ=YEARLY;BYMONTH=3;BYDAY=2SU"), (3, 8));
        assert_eq!(day("FREQ=YEARLY;BYMONTH=11;BYDAY=1SU"), (11, 1));
        assert_eq!(day("FREQ=YEARLY;BYMONTH=12;BYDAY=-1TH"), (12, 31));
        for bad in [
            "FREQ=DAILY;BYMONTH=3;BYDAY=2SU",
            "FREQ=YEARLY;BYMONTH=13;BYDAY=2SU",
            "FREQ=YEARLY;BYDAY=SU",
            "",
        ] {
            assert_eq!(parse_yearly(bad), None, "{bad}");
        }
    }

    #[test]
    fn offsets() {
        assert_eq!(parse_offset("+0530"), Some(19_800));
        assert_eq!(parse_offset("-0300"), Some(-10_800));
        assert_eq!(parse_offset("0100"), None);
        assert_eq!(parse_offset("+1"), None);
    }
}
