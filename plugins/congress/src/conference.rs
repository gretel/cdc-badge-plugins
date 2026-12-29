//! \file
//! \brief Conferences the plugin knows: the list file, its built-in copy, a calendar of the user's own and the
//!        identity favorites, alarms and the cache are bound to.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

use crate::consts::{
    CONFERENCES_MAX, CONF_CREDIT_MAX, CONF_FEEDS_MAX, CONF_ID_MAX, CONF_NAME_MAX, DAY_CUTOFF_H,
    URL_MAX,
};
use crate::core::bytes::{printable, truncate_utf8};
use crate::core::civil::{civil_from_days, days_from_civil, Zone, SECS_PER_DAY, SECS_PER_MIN};
use crate::core::hash::{fnv1a64, FNV_SEED};

/// The list file of the repository, the fallback until the served one was loaded.
const BUILT_IN: &[u8] = include_bytes!("../../../conferences.json");
/// Schema of the list file this plugin reads.
const SCHEMA: u32 = 1;
const FORMAT_ICAL: &str = "ical";
const FLAG_CONGRESS: &str = "congress";
/// Id of the calendar the user typed the address of; not allowed in the list.
const OWN_ID: &str = "own";
/// Conference whose favorites and alarms have the plain NVS keys.
const PLAIN_KEYS_ID: &str = "40c3";
/// Scheme of every address the plugin loads.
pub const HTTPS: &str = "https://";
const UTC_OFFSET_MAX_MIN: i32 = 14 * 60;
const DAY_CUT_MAX_H: u8 = 12;
/// Set in the share id of a conference that is not a congress; a congress uses its year.
const SHARE_ID_OTHER: u16 = 0x8000;

/// \brief Additional feed of a conference, loaded unless the user wants the main programme only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Feed {
    label: String,
    url: String,
    default: bool,
}

/// \brief One conference as the list file and the stored selection hold it; unknown fields are ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Entry {
    id: String,
    name: String,
    year: i32,
    /// First and last day as `YYYY-MM-DD`.
    start: String,
    end: String,
    utc_offset_min: Option<i32>,
    day_cut_hour: Option<u8>,
    format: String,
    url: String,
    extra_feeds: Vec<Feed>,
    flags: Vec<String>,
    credit: String,
}

#[derive(Deserialize)]
struct File {
    schema: u32,
    conferences: Vec<serde_json::Value>,
}

/// \brief Selected or selectable conference; its texts are printable and cut, its URLs are https.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conference(Entry);

/// \brief Whether `url` is an https address of printable ASCII without user name or template fields.
pub fn valid_url(url: &str) -> bool {
    url.len() <= URL_MAX
        && url.bytes().all(|b| b.is_ascii_graphic())
        && !url.contains(['{', '}', '\\', '"'])
        && url.strip_prefix(HTTPS).is_some_and(|rest| {
            let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
            host.starts_with(|c: char| c.is_ascii_alphanumeric())
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
        })
}

/// \brief Host of an https address.
pub fn host(url: &str) -> &str {
    let rest = url.strip_prefix(HTTPS).unwrap_or(url);
    rest.split(['/', '?', '#']).next().unwrap_or_default()
}

/// \brief Days since 1970 of a `YYYY-MM-DD` date that exists.
fn parse_date(s: &str) -> Option<i64> {
    let mut parts = s.split('-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    let date = (y.parse().ok()?, m.parse().ok()?, d.parse().ok()?);
    let days = days_from_civil(date.0, date.1, date.2);
    (parts.next().is_none() && (1..=12).contains(&date.1) && civil_from_days(days) == date)
        .then_some(days)
}

fn plain(s: &str, max: usize) -> String {
    let s = printable(s, false);
    String::from(truncate_utf8(s.trim(), max))
}

impl Entry {
    /// \brief The entry with its texts cleaned; `None` when a field the plugin needs is missing or unusable.
    fn checked(mut self) -> Option<Self> {
        let own = self.id == OWN_ID;
        self.name = plain(&self.name, CONF_NAME_MAX);
        self.credit = plain(&self.credit, CONF_CREDIT_MAX);
        self.extra_feeds.truncate(CONF_FEEDS_MAX);
        let id_ok = !self.id.is_empty()
            && self.id.len() <= CONF_ID_MAX
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        let days = (parse_date(&self.start), parse_date(&self.end));
        let dated = matches!(days, (Some(start), Some(end)) if start <= end);
        let offset_ok = self
            .utc_offset_min
            .is_some_and(|m| m.abs() <= UTC_OFFSET_MAX_MIN);
        (id_ok
            && !self.name.is_empty()
            && self.format == FORMAT_ICAL
            && valid_url(&self.url)
            && self.extra_feeds.iter().all(|f| valid_url(&f.url))
            && self.day_cut_hour.is_none_or(|h| h <= DAY_CUT_MAX_H)
            && (own || (dated && offset_ok)))
            .then_some(self)
    }
}

/// \brief Conferences of a list file, without entries of an unknown format, unusable ones and repeated ids. `None`
///        for another schema, broken JSON or no usable entry.
pub fn parse_list(json: &[u8]) -> Option<Vec<Conference>> {
    let file: File = serde_json::from_slice(json).ok()?;
    if file.schema != SCHEMA {
        return None;
    }
    let mut list: Vec<Conference> = Vec::new();
    for value in file.conferences {
        let entry = serde_json::from_value::<Entry>(value)
            .ok()
            .and_then(Entry::checked);
        let Some(entry) = entry.filter(|e| e.id != OWN_ID) else {
            continue;
        };
        if list.len() < CONFERENCES_MAX && list.iter().all(|c| c.0.id != entry.id) {
            list.push(Conference(entry));
        }
    }
    (!list.is_empty()).then_some(list)
}

pub fn built_in() -> Vec<Conference> {
    parse_list(BUILT_IN).unwrap_or_default()
}

/// \brief Order for the selection: by start, those over before `today` (days since 1970) last, the latest first.
pub fn sort(list: &mut [Conference], today: Option<i64>) {
    list.sort_by_key(|c| {
        let (start, end) = c.days().unwrap_or_default();
        let past = today.is_some_and(|t| end < t);
        (past, if past { -start } else { start })
    });
}

impl Default for Conference {
    fn default() -> Self {
        built_in()
            .into_iter()
            .next()
            .unwrap_or_else(|| Self(Entry::default()))
    }
}

impl Conference {
    /// \brief The calendar at `url`, which the user typed; `None` when it is no usable https address.
    pub fn own(url: &str) -> Option<Self> {
        let entry = Entry {
            id: String::from(OWN_ID),
            name: String::from(host(url)),
            format: String::from(FORMAT_ICAL),
            url: String::from(url),
            ..Entry::default()
        };
        entry.checked().map(Self)
    }

    pub fn from_json(json: &[u8]) -> Option<Self> {
        serde_json::from_slice::<Entry>(json)
            .ok()?
            .checked()
            .map(Self)
    }

    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(&self.0).unwrap_or_default()
    }

    pub fn name(&self) -> &str {
        &self.0.name
    }

    pub fn url(&self) -> &str {
        &self.0.url
    }

    pub fn year(&self) -> i32 {
        self.0.year
    }

    /// \brief Attribution the source asks for.
    pub fn credit(&self) -> &str {
        &self.0.credit
    }

    pub fn is_own(&self) -> bool {
        self.0.id == OWN_ID
    }

    /// \brief Whether the features of the Chaos Communication Congress apply: hub favorites, info desk, weather.
    pub fn is_congress(&self) -> bool {
        self.0.flags.iter().any(|f| f == FLAG_CONGRESS)
    }

    /// \brief Whether the list entry `other` is this conference, with changes or without.
    pub fn same_as(&self, other: &Self) -> bool {
        self.tag() == other.tag()
    }

    /// \brief Identity in the cache: of the id, for an own calendar of its address.
    pub fn tag(&self) -> u64 {
        let id = if self.is_own() {
            self.url()
        } else {
            &self.0.id
        };
        fnv1a64(FNV_SEED, id.as_bytes())
    }

    /// \brief NVS key of a blob every conference has for itself.
    fn key(&self, plain: &str) -> String {
        if self.0.id == PLAIN_KEYS_ID {
            return String::from(plain);
        }
        let tag = self.tag();
        format!("{}_{:08x}", &plain[..1], (tag ^ (tag >> 32)) as u32)
    }

    pub fn favs_key(&self) -> String {
        self.key(crate::consts::NVS_FAVS)
    }

    pub fn alarms_key(&self) -> String {
        self.key(crate::consts::NVS_ALARMS)
    }

    /// \brief Number in shared favorites that tells badges with the same conference: the year of a congress.
    pub fn share_id(&self) -> i32 {
        let id = if self.is_congress() {
            self.year() as u16
        } else {
            self.tag() as u16 | SHARE_ID_OTHER
        };
        i32::from(id)
    }

    /// \brief How the conference counts time. An own calendar uses the offset of its events, else the badge's.
    pub fn zone(&self, calendar_offset_s: Option<i32>, badge_offset_s: i32) -> Zone {
        Zone {
            offset_s: self
                .0
                .utc_offset_min
                .map(|m| m * SECS_PER_MIN as i32)
                .or(calendar_offset_s)
                .unwrap_or(badge_offset_s),
            cutoff_h: self.0.day_cut_hour.unwrap_or(DAY_CUTOFF_H),
        }
    }

    /// \brief First and last day in days since 1970.
    fn days(&self) -> Option<(i64, i64)> {
        Some((parse_date(&self.0.start)?, parse_date(&self.0.end)?))
    }

    /// \brief Local midnight of the first day to the end of the last one, in UTC.
    pub fn span(&self, offset_s: i32) -> Option<(i64, i64)> {
        let (start, end) = self.days()?;
        let utc = |days: i64| days * SECS_PER_DAY - i64::from(offset_s);
        Some((utc(start), utc(end + 1)))
    }

    /// \brief Whether there are feeds besides the main programme.
    pub fn has_extra_feeds(&self) -> bool {
        self.0.extra_feeds.iter().any(|f| f.default)
    }

    /// \brief Names of the feeds besides the main programme.
    pub fn extra_labels(&self) -> Vec<String> {
        let feeds = self.0.extra_feeds.iter().filter(|f| f.default);
        feeds.map(|f| plain(&f.label, CONF_NAME_MAX)).collect()
    }

    /// \brief Addresses to load, the main programme first.
    pub fn feeds(&self, main_only: bool) -> Vec<String> {
        let extra = self
            .0
            .extra_feeds
            .iter()
            .filter(|f| f.default && !main_only);
        core::iter::once(&self.0.url)
            .chain(extra.map(|f| &f.url))
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts::CONFERENCES_FILE_MAX;
    use alloc::string::ToString;
    use alloc::vec;
    use serde_json::{json, Value};

    fn entry(id: &str, start: &str, end: &str) -> Value {
        json!({"id": id, "name": id, "year": 2027, "start": start, "end": end, "utc_offset_min": 60,
               "format": "ical", "url": format!("https://x.org/{id}")})
    }

    fn list(entries: Vec<Value>) -> Option<Vec<Conference>> {
        parse_list(
            json!({"schema": 1, "conferences": entries})
                .to_string()
                .as_bytes(),
        )
    }

    fn with(field: &str, value: Value) -> Value {
        let mut e = entry("a", "2027-01-30", "2027-01-31");
        e[field] = value;
        e
    }

    #[test]
    fn built_in_list_has_the_congress_first() {
        assert!(BUILT_IN.len() <= CONFERENCES_FILE_MAX);
        let list = built_in();
        let names: Vec<&str> = list.iter().map(Conference::name).collect();
        assert_eq!(names, ["40C3", "FOSDEM 2027"]);
        let c3 = Conference::default();
        assert!(c3.is_congress() && !list[1].is_congress());
        assert_eq!(
            (c3.favs_key(), c3.alarms_key()),
            ("favs".into(), "alarms".into())
        );
        assert_eq!(c3.share_id(), 2026);
        assert_eq!(c3.feeds(false).len(), 4);
        assert_eq!(c3.feeds(true), [c3.url()]);
        assert_eq!(
            c3.zone(None, 0),
            Zone {
                offset_s: 3600,
                cutoff_h: 6
            }
        );
        let (start, end) = c3.span(3600).unwrap();
        assert_eq!((start, end - start), (1_798_326_000, 4 * SECS_PER_DAY));
    }

    #[test]
    fn every_conference_has_keys_of_its_own() {
        let mut keys = vec![];
        let own = |u: &str| Conference::own(u).unwrap();
        for c in built_in()
            .into_iter()
            .chain([own("https://a.org/x.ics"), own("https://a.org/y.ics")])
        {
            keys.extend([c.favs_key(), c.alarms_key()]);
        }
        assert!(keys.iter().all(|k| k.len() <= 15), "{keys:?}");
        let n = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), n);
    }

    #[test]
    fn unknown_fields_and_formats_are_skipped() {
        let mut odd = entry("b", "2027-02-01", "2027-02-02");
        odd["future"] = json!({"x": [1]});
        let got = list(vec![with("format", json!("xcal")), odd]).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].name(), "b");
        assert!(parse_list(br#"{"schema": 2, "conferences": []}"#).is_none());
        assert!(parse_list(b"<html>404</html>").is_none());
        assert!(list(vec![]).is_none());
    }

    #[test]
    fn unusable_entries_are_skipped() {
        for (field, value) in [
            ("id", json!("")),
            ("id", json!("Own Id")),
            ("id", json!("own")),
            ("id", json!("x".repeat(CONF_ID_MAX + 1))),
            ("id", json!(7)),
            ("name", json!(" \n")),
            ("url", json!("http://x.org/a")),
            ("url", json!("https://u@x.org/a")),
            ("url", json!("https:///a")),
            (
                "url",
                json!(format!("https://x.org/{}", "a".repeat(URL_MAX))),
            ),
            ("extra_feeds", json!([{"url": "ftp://x"}])),
            ("start", json!("2027-02-30")),
            ("end", json!("2027-01-01")),
            ("utc_offset_min", json!(900)),
            ("utc_offset_min", json!(null)),
            ("day_cut_hour", json!(13)),
        ] {
            assert!(
                list(vec![with(field, value.clone())]).is_none(),
                "{field} {value}"
            );
        }
        let e = entry("a", "2027-01-30", "2027-01-31");
        assert_eq!(list(vec![e.clone(), e]).unwrap().len(), 1);
    }

    #[test]
    fn texts_are_made_printable_and_cut() {
        let long = format!("A\u{1b}[2J\n{}", "ä".repeat(CONF_NAME_MAX));
        let c = list(vec![with("name", json!(long))]).unwrap().remove(0);
        assert!(c.name().len() <= CONF_NAME_MAX);
        assert!(c.name().chars().all(|c| !c.is_control()));
    }

    #[test]
    fn past_conferences_come_last() {
        let mut l = list(vec![
            entry("old", "2026-01-01", "2026-01-02"),
            entry("late", "2027-06-01", "2027-06-02"),
            entry("now", "2027-01-30", "2027-01-31"),
            entry("older", "2025-01-01", "2025-01-02"),
        ])
        .unwrap();
        let ids = |l: &[Conference]| l.iter().map(|c| c.name().to_string()).collect::<Vec<_>>();
        sort(&mut l, parse_date("2027-01-31"));
        assert_eq!(ids(&l), ["now", "late", "old", "older"]);
        sort(&mut l, None);
        assert_eq!(ids(&l), ["older", "old", "now", "late"]);
    }

    #[test]
    fn own_calendar() {
        let c = Conference::own("https://cfp.x.org/e/schedule.ics").unwrap();
        assert_eq!(c.name(), "cfp.x.org");
        assert!(c.is_own() && !c.is_congress() && !c.has_extra_feeds());
        assert_eq!(c.zone(Some(7200), 0).offset_s, 7200);
        assert_eq!(c.zone(None, 60).offset_s, 60);
        assert_eq!(c.span(0), None);
        for bad in [
            "",
            "x.org/a",
            "http://x.org",
            "https://",
            "https://x.org/a b",
            "https://x/{year}",
        ] {
            assert!(Conference::own(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn selection_survives_storing() {
        for c in built_in()
            .into_iter()
            .chain(Conference::own("https://a.org/x.ics"))
        {
            assert_eq!(Conference::from_json(&c.to_json()), Some(c));
        }
        assert_eq!(Conference::from_json(b""), None);
    }
}
