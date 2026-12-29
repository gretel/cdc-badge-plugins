//! \file
//! \brief Schedule queries: days, stages, timeline window, My day, conflicts.

use alloc::vec::Vec;
use core::ops::Range;

use crate::consts::STAGE_MIN_EVENTS;
use crate::core::civil::{local_to_utc, to_local, Zone, SECS_PER_DAY, SECS_PER_HOUR};
use crate::mine::alarms::AlarmBook;
use crate::mine::favs::FavSet;
use crate::schedule::model::{Schedule, F_HUB_FAV, F_OFFICIAL, F_PERSONAL};

/// Minimum timeline window length in whole hours.
const WINDOW_MIN_HOURS: i64 = 8;

/// \brief Congress day (local date after the day cutoff shift).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Day {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

/// \brief Congress day of a start time: local date of `start` less the hours before a day begins.
pub fn day_of(start: i64, zone: Zone) -> Day {
    let l = to_local(
        start - i64::from(zone.cutoff_h) * SECS_PER_HOUR,
        zone.offset_s,
    );
    Day {
        year: l.year,
        month: l.month,
        day: l.day,
    }
}

/// \brief UTC times that belong to a congress day.
fn day_span(day: &Day, zone: Zone) -> Range<i64> {
    let start = local_to_utc(
        day.year,
        day.month,
        day.day,
        zone.cutoff_h,
        0,
        zone.offset_s,
    );
    start..start + SECS_PER_DAY
}

/// \brief UTC time of the full local hour `hour` of a congress day; hours before the day cutoff are after midnight.
pub fn hour_of_day(day: &Day, hour: u8, zone: Zone) -> i64 {
    let hours =
        (i64::from(hour) - i64::from(zone.cutoff_h)).rem_euclid(SECS_PER_DAY / SECS_PER_HOUR);
    day_span(day, zone).start + hours * SECS_PER_HOUR
}

/// \brief Positions of the events of a congress day; events are in start order.
fn day_range(s: &Schedule, day: &Day, zone: Zone) -> Range<usize> {
    let span = day_span(day, zone);
    let first = s.events.partition_point(|e| e.start < span.start);
    first..s.events.partition_point(|e| e.start < span.end)
}

fn is_official(s: &Schedule, i: usize) -> bool {
    s.events[i].flags & F_OFFICIAL != 0
}

/// \brief Days with official, personal or hub favorite events, or all event days when there are no official ones.
pub fn days(s: &Schedule, zone: Zone) -> Vec<Day> {
    let flags = if (0..s.events.len()).any(|i| is_official(s, i)) {
        F_OFFICIAL | F_PERSONAL | F_HUB_FAV
    } else {
        0
    };
    let mut v: Vec<Day> = Vec::new();
    let mut from = 0;
    while let Some(e) = s.events[from..]
        .iter()
        .find(|e| flags == 0 || e.flags & flags != 0)
    {
        let day = day_of(e.start, zone);
        from = day_range(s, &day, zone).end;
        v.push(day);
    }
    v
}

/// \brief Rooms with at least `STAGE_MIN_EVENTS` official events, in case-insensitive name order.
pub fn stages(s: &Schedule) -> Vec<u8> {
    let mut counts = alloc::vec![0usize; s.rooms.len()];
    for e in s.events.iter().filter(|e| e.flags & F_OFFICIAL != 0) {
        if let Some(n) = counts.get_mut(usize::from(e.room)) {
            *n += 1;
        }
    }
    let mut v: Vec<u8> = (0..s.rooms.len() as u8)
        .filter(|&r| counts[usize::from(r)] >= STAGE_MIN_EVENTS)
        .collect();
    v.sort_by_cached_key(|&r| s.rooms[usize::from(r)].to_lowercase());
    v
}

/// \brief Timeline window of a day: official stage events' extent on whole local hours, at least 8 hours.
pub fn window(s: &Schedule, day: &Day, zone: Zone) -> Option<(i64, i64)> {
    window_with(s, &stages(s), day, zone)
}

/// \brief `window` with the stage list of `stages(s)` supplied by the caller.
pub fn window_with(s: &Schedule, stage: &[u8], day: &Day, zone: Zone) -> Option<(i64, i64)> {
    let mut lo = i64::MAX;
    let mut hi = i64::MIN;
    for e in &s.events[day_range(s, day, zone)] {
        if e.flags & F_OFFICIAL != 0 && stage.contains(&e.room) {
            lo = lo.min(e.start);
            hi = hi.max(e.end);
        }
    }
    if lo > hi {
        return None;
    }
    let off = i64::from(zone.offset_s);
    let mut w0 = (lo + off).div_euclid(SECS_PER_HOUR) * SECS_PER_HOUR - off;
    let mut w1 = -((-(hi + off)).div_euclid(SECS_PER_HOUR)) * SECS_PER_HOUR - off;
    let missing = WINDOW_MIN_HOURS - (w1 - w0) / SECS_PER_HOUR;
    if missing > 0 {
        w0 -= missing / 2 * SECS_PER_HOUR;
        w1 += (missing - missing / 2) * SECS_PER_HOUR;
    }
    Some((w0, w1))
}

/// \brief Event indices of a congress day in schedule order.
pub fn day_events(s: &Schedule, day: &Day, official_only: bool, zone: Zone) -> Vec<usize> {
    day_range(s, day, zone)
        .filter(|&i| !official_only || is_official(s, i))
        .collect()
}

/// \brief Local favorite, hub favorite or personal event.
pub fn is_mine(s: &Schedule, favs: &FavSet, i: usize) -> bool {
    let e = &s.events[i];
    e.flags & (F_HUB_FAV | F_PERSONAL) != 0 || favs.contains(e.key)
}

/// \brief "My day" events of a congress day: favorites, personal events and events with an alarm.
pub fn my_day(s: &Schedule, mine: (&FavSet, &AlarmBook), day: &Day, zone: Zone) -> Vec<usize> {
    day_events(s, day, false, zone)
        .into_iter()
        .filter(|&i| in_my_day(s, mine, i))
        .collect()
}

/// \brief Event `i` is a "My day" event.
fn in_my_day(s: &Schedule, (favs, alarms): (&FavSet, &AlarmBook), i: usize) -> bool {
    is_mine(s, favs, i) || alarms.get(s.events[i].key).is_some()
}

/// \brief "My day" events that overlap event `i`, `i` excluded.
pub fn conflicts(s: &Schedule, mine: (&FavSet, &AlarmBook), i: usize) -> Vec<usize> {
    let a = &s.events[i];
    (0..s.events.len())
        .filter(|&j| j != i && in_my_day(s, mine, j))
        .filter(|&j| a.start < s.events[j].end && s.events[j].start < a.end)
        .collect()
}

/// \brief First official start and last official end.
pub fn span(s: &Schedule) -> Option<(i64, i64)> {
    let mut it = s.events.iter().filter(|e| e.flags & F_OFFICIAL != 0);
    let first = it.next()?;
    Some(it.fold((first.start, first.end), |(lo, hi), e| {
        (lo.min(e.start), hi.max(e.end))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::civil::local_to_utc;
    use crate::mine::alarms::AlarmEntry;
    use crate::schedule::ical::IcalEvent;
    use crate::schedule::model::ScheduleBuilder;
    use alloc::string::String;
    use alloc::vec;

    const OFF: i32 = 3600;
    const ZONE: Zone = zone(OFF);
    const STAGES: [&str; 5] = ["modify", "Fork", "access", "inspect", "distribute"];

    const fn zone(offset_s: i32) -> Zone {
        Zone {
            offset_s,
            cutoff_h: 6,
        }
    }

    fn local(y: i32, m: u8, d: u8, h: u8, mi: u8) -> i64 {
        local_to_utc(y, m, d, h, mi, OFF)
    }

    fn ev(uid: &str, title: &str, room: &str, start: i64, end: i64, official: bool) -> IcalEvent {
        IcalEvent {
            uid: String::from(uid),
            summary: String::from(title),
            start,
            end,
            location: String::from(room),
            categories: if official {
                vec![String::from("Official")]
            } else {
                vec![]
            },
            description: String::new(),
        }
    }

    fn d28() -> Day {
        Day {
            year: 2026,
            month: 12,
            day: 28,
        }
    }

    /// Ten filler events per stage on day 27, plus a day 28 programme.
    fn build(party_hour: u8) -> Schedule {
        let mut b = ScheduleBuilder::new(0);
        for (r, room) in STAGES.iter().enumerate() {
            for n in 0..STAGE_MIN_EVENTS as u8 {
                let t = local(2026, 12, 27, 10 + n, 0);
                b.add(
                    ev(
                        &alloc::format!("f{r}-{n}"),
                        "Filler",
                        room,
                        t,
                        t + 1800,
                        true,
                    ),
                    0,
                );
            }
        }
        let t = |h, m| local(2026, 12, 28, h, m);
        b.add(ev("open", "Open", "access", t(10, 0), t(10, 30), true), 0);
        b.add(ev("a", "Talk A", "Fork", t(14, 10), t(14, 50), true), 0);
        b.add(ev("c", "Talk C", "inspect", t(14, 30), t(15, 0), true), 0);
        b.add(ev("z", "Close", "distribute", t(21, 0), t(22, 0), true), 0);
        b.add(
            ev(
                "p",
                "Party",
                "Hall",
                t(party_hour, 0),
                t(party_hour, 59),
                false,
            ),
            0,
        );
        b.finish(0).0
    }

    fn fixture() -> Schedule {
        build(23)
    }

    fn idx(s: &Schedule, title: &str) -> usize {
        s.events.iter().position(|e| e.title == title).unwrap()
    }

    fn alarm_on(s: &Schedule, title: &str) -> AlarmBook {
        AlarmBook {
            entries: vec![AlarmEntry {
                key: s.events[idx(s, title)].key,
                travel_min: 10,
                id: 1,
                ring: 0,
            }],
        }
    }

    fn favs(s: &Schedule, titles: &[&str]) -> FavSet {
        let mut f = FavSet::default();
        for t in titles {
            f.toggle(s.events[idx(s, t)].key);
        }
        f
    }

    #[test]
    fn after_midnight_same_day() {
        assert_eq!(day_of(local(2026, 12, 29, 1, 30), ZONE), d28());
        assert_eq!(
            day_of(local(2026, 12, 29, 6, 0), ZONE),
            Day {
                year: 2026,
                month: 12,
                day: 29
            }
        );
    }

    #[test]
    fn hours_of_a_day_run_past_midnight() {
        assert_eq!(hour_of_day(&d28(), 6, ZONE), local(2026, 12, 28, 6, 0));
        assert_eq!(hour_of_day(&d28(), 23, ZONE), local(2026, 12, 28, 23, 0));
        assert_eq!(hour_of_day(&d28(), 0, ZONE), local(2026, 12, 29, 0, 0));
        assert_eq!(hour_of_day(&d28(), 5, ZONE), local(2026, 12, 29, 5, 0));
    }

    #[test]
    fn stages_alphabetic() {
        let s = fixture();
        let names: Vec<&str> = stages(&s)
            .iter()
            .map(|&r| s.rooms[r as usize].as_str())
            .collect();
        assert_eq!(
            names,
            vec!["access", "distribute", "Fork", "inspect", "modify"]
        );
    }

    #[test]
    fn days_lists_official_days() {
        let s = fixture();
        assert_eq!(
            days(&s, ZONE),
            vec![
                Day {
                    year: 2026,
                    month: 12,
                    day: 27
                },
                d28()
            ]
        );
    }

    #[test]
    fn days_include_days_of_personal_and_hub_favorite_events() {
        let mut b = ScheduleBuilder::new(0);
        let t = |d, h| local(2026, 12, d, h, 0);
        b.add(ev("o", "Open", "access", t(28, 10), t(28, 11), true), 0);
        b.add(
            ev("p", "Setup", "x", t(26, 9), t(26, 10), false),
            F_PERSONAL,
        );
        b.add(ev("h", "Teardown", "x", t(30, 9), t(30, 10), false), 0);
        b.add(ev("e", "Early", "x", t(29, 3), t(29, 4), false), F_PERSONAL);
        b.add(ev("u", "Unrelated", "x", t(31, 9), t(31, 10), false), 0);
        let hub = crate::schedule::model::event_key("h", "Teardown", t(30, 9));
        b.mark_hub_favorites(&[hub]);
        let s = b.finish(0).0;
        let d = |day| Day {
            year: 2026,
            month: 12,
            day,
        };
        assert_eq!(days(&s, ZONE), vec![d(26), d(28), d(30)]);
    }

    #[test]
    fn window_ignores_parties() {
        let s = fixture();
        assert_eq!(
            window(&s, &d28(), ZONE),
            Some((local(2026, 12, 28, 10, 0), local(2026, 12, 28, 22, 0)))
        );
        assert_eq!(
            window(
                &s,
                &Day {
                    year: 2026,
                    month: 12,
                    day: 30
                },
                ZONE
            ),
            None
        );
    }

    #[test]
    fn window_min_eight_hours_and_whole_hours() {
        let mut b = ScheduleBuilder::new(0);
        for n in 0..STAGE_MIN_EVENTS as u8 {
            let t = local(2026, 12, 28, 12, 20) + i64::from(n) * 60;
            b.add(ev(&alloc::format!("e{n}"), "E", "s", t, t + 60, true), 0);
        }
        let s = b.finish(0).0;
        let (w0, w1) = window(&s, &d28(), ZONE).unwrap();
        assert_eq!(w1 - w0, 8 * 3600);
        assert_eq!(w0, local(2026, 12, 28, 9, 0));
    }

    fn stage_schedule(offset: i32, evs: &[(&str, &str, i64, i64, bool)]) -> Schedule {
        let mut b = ScheduleBuilder::new(0);
        for n in 0..STAGE_MIN_EVENTS as u8 {
            let t = local_to_utc(2026, 12, 27, 10 + n, 0, offset);
            b.add(ev(&alloc::format!("f{n}"), "F", "S", t, t + 600, true), 0);
        }
        for (uid, room, start, end, official) in evs {
            b.add(ev(uid, uid, room, *start, *end, *official), 0);
        }
        b.finish(0).0
    }

    #[test]
    fn party_on_a_stage_does_not_widen_window() {
        let t = |h, m| local(2026, 12, 28, h, m);
        let s = stage_schedule(
            OFF,
            &[
                ("talk", "S", t(12, 0), t(13, 0), true),
                ("party", "S", t(23, 0), t(23, 59), false),
            ],
        );
        let (w0, w1) = window(&s, &d28(), ZONE).unwrap();
        assert_eq!((w1 - w0) / 3600, 8);
        assert_eq!(w0, t(9, 0));
    }

    #[test]
    fn window_across_midnight() {
        let t = |d, h| local(2026, 12, d, h, 0);
        let s = stage_schedule(OFF, &[("late", "S", t(28, 22), t(29, 2), true)]);
        assert_eq!(
            window(&s, &d28(), ZONE),
            Some((t(28, 22) - 2 * 3600, t(29, 2) + 2 * 3600))
        );
    }

    #[test]
    fn window_with_negative_offset() {
        let off = -5 * 3600;
        let t = |h, m| local_to_utc(2026, 12, 28, h, m, off);
        let s = stage_schedule(off, &[("x", "S", t(12, 20), t(13, 10), true)]);
        let day = day_of(t(12, 20), zone(off));
        assert_eq!(day, d28());
        let (w0, w1) = window(&s, &day, zone(off)).unwrap();
        assert_eq!((w1 - w0) / 3600, 8);
        assert_eq!(w0, t(9, 0));
        assert_eq!(w1, t(17, 0));
    }

    #[test]
    fn conflicts_found() {
        let s = fixture();
        let none = AlarmBook::default();
        let f = favs(&s, &["Talk A", "Talk C"]);
        let c = conflicts(&s, (&f, &none), idx(&s, "Talk A"));
        assert_eq!(c, vec![idx(&s, "Talk C")]);
        let only_a = favs(&s, &["Talk A"]);
        assert!(conflicts(&s, (&only_a, &none), idx(&s, "Talk A")).is_empty());
        let c_alarmed = alarm_on(&s, "Talk C");
        let c = conflicts(&s, (&only_a, &c_alarmed), idx(&s, "Talk A"));
        assert_eq!(c, vec![idx(&s, "Talk C")]);
    }

    #[test]
    fn my_day_and_day_events() {
        let s = fixture();
        let f = favs(&s, &["Close"]);
        let none = AlarmBook::default();
        assert_eq!(
            my_day(&s, (&f, &none), &d28(), ZONE),
            vec![idx(&s, "Close")]
        );
        assert_eq!(
            my_day(
                &s,
                (&FavSet::default(), &alarm_on(&s, "Open")),
                &d28(),
                ZONE
            ),
            vec![idx(&s, "Open")]
        );
        assert!(
            day_events(&s, &d28(), true, ZONE).len() < day_events(&s, &d28(), false, ZONE).len()
        );
    }

    #[test]
    fn span_official_only() {
        let s = fixture();
        assert_eq!(
            span(&s),
            Some((local(2026, 12, 27, 10, 0), local(2026, 12, 28, 22, 0)))
        );
    }
}
