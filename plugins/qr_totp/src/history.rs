//! \file
//! \brief The list of the last scans, newest first, and its storage format:
//!        one record per scan, so a new scan writes one record. Pure,
//!        host-testable.

use crate::code::Code;
use crate::kind::stored_text;
use crate::scan::wipe_string;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Scans kept, and storage slots.
pub const MAX_ENTRIES: usize = 50;
/// Text bytes kept over all scans; the oldest scans go first.
pub const MAX_BYTES: usize = 48 * 1024;
/// Time a scanned otpauth URI stays in RAM.
pub const OTP_TTL_MS: u64 = 120_000;

/// Record layout: format, id (u32 LE), Unix time (i64 LE), code type,
/// UTF-8 text. A record of [`FORMAT_UNTYPED`] has no code type.
const FORMAT: u8 = 2;
const FORMAT_UNTYPED: u8 = 1;
const ID_AT: usize = 1;
const TIME_AT: usize = 5;
const CODE_AT: usize = 13;
const TEXT_AT: usize = 14;
/// No record is larger.
pub const RECORD_MAX: usize = TEXT_AT + MAX_BYTES;

#[derive(Debug, PartialEq, Eq)]
pub enum Body {
    /// Any code but a 2FA one. `slot` is the storage slot, `None` for a text
    /// that must not be stored.
    Text {
        text: String,
        code: Code,
        slot: Option<u8>,
    },
    /// A 2FA code: what may be shown, and the URI (a secret) until it is wiped.
    Otp {
        info: OtpInfo,
        uri: String,
        until_ms: u64,
        /// The badge took the code.
        added: bool,
    },
}

/// The parts of a 2FA code that are no secret.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct OtpInfo {
    pub issuer: String,
    pub name: String,
    /// 0 when the code names none.
    pub digits: u32,
    /// Seconds per code, 0 when the code names none.
    pub period: u32,
    pub algorithm: &'static str,
}

impl OtpInfo {
    /// Issuer and name in one line.
    pub fn account(&self) -> String {
        if self.issuer.is_empty() {
            self.name.clone()
        } else {
            format!("{}: {}", self.issuer, self.name)
        }
    }

    /// `(i18n key of the label, value)` of each line to show.
    pub fn lines(&self) -> Vec<(&'static str, String)> {
        let or = |value: u32, default: u32| if value == 0 { default } else { value };
        let mut lines = vec![
            ("f_issuer", self.issuer.clone()),
            ("f_account", self.name.clone()),
            ("f_digits", format!("{}", or(self.digits, 6))),
            ("f_period", format!("{} s", or(self.period, 30))),
            ("f_algorithm", String::from(self.algorithm)),
        ];
        lines.retain(|(_, value)| !value.is_empty());
        lines
    }
}

/// One scan. Its texts are wiped when it is dropped.
#[derive(Debug)]
pub struct Entry {
    /// Higher for a newer scan, never 0.
    pub id: u32,
    /// Unix time of the scan, 0 when the clock was not set.
    pub at: i64,
    pub body: Body,
}

impl Entry {
    fn size(&self) -> usize {
        match &self.body {
            Body::Text { text, .. } => text.len(),
            Body::Otp { info, uri, .. } => info.issuer.len() + info.name.len() + uri.len(),
        }
    }

    pub fn slot(&self) -> Option<u8> {
        match self.body {
            Body::Text { slot, .. } => slot,
            Body::Otp { .. } => None,
        }
    }

    /// The slot and the bytes to store in it, `None` for a scan that stays in
    /// RAM.
    pub fn record(&self) -> Option<(u8, Vec<u8>)> {
        let slot = self.slot()?;
        let Body::Text { text, code, .. } = &self.body else {
            return None;
        };
        let text = stored_text(text)?;
        let mut out = Vec::with_capacity(TEXT_AT + text.len());
        out.push(FORMAT);
        out.extend_from_slice(&self.id.to_le_bytes());
        out.extend_from_slice(&self.at.to_le_bytes());
        out.push(*code as u8);
        out.extend_from_slice(text.as_bytes());
        Some((slot, out))
    }

    fn from_record(slot: u8, record: &[u8]) -> Option<Self> {
        let (code, text_at) = match *record.first()? {
            FORMAT => (Code::from_stored(*record.get(CODE_AT)?), TEXT_AT),
            FORMAT_UNTYPED => (Code::Unknown, CODE_AT),
            _ => return None,
        };
        Some(Self {
            id: u32::from_le_bytes(record.get(ID_AT..TIME_AT)?.try_into().ok()?),
            at: i64::from_le_bytes(record.get(TIME_AT..CODE_AT)?.try_into().ok()?),
            body: Body::Text {
                text: String::from_utf8(record[text_at..].to_vec()).ok()?,
                code,
                slot: Some(slot),
            },
        })
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        match &mut self.body {
            Body::Text { text, .. } => wipe_string(text),
            Body::Otp { uri, .. } => wipe_string(uri),
        }
    }
}

/// What an add did.
#[derive(Debug, PartialEq, Eq)]
pub struct Added {
    /// Id of the scan, new or merged; its record is to be stored.
    pub id: u32,
    /// Slots whose records are to be erased.
    pub freed: Vec<u8>,
}

#[derive(Default)]
pub struct History {
    entries: Vec<Entry>,
    /// Highest id given out, so that a scan that moved gets a new one.
    last_id: u32,
}

impl History {
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
            last_id: 0,
        }
    }

    /// Adds a stored record; a broken one is left out.
    pub fn restore(&mut self, slot: u8, record: &[u8]) {
        if let Some(entry) = Entry::from_record(slot, record) {
            self.last_id = self.last_id.max(entry.id);
            let at = self.entries.partition_point(|e| e.id > entry.id);
            self.entries.insert(at, entry);
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, id: u32) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Adds a scanned text. A scan with the same text moves to the front instead.
    pub fn add_text(&mut self, text: String, code: Code, at: i64) -> Added {
        let stored = stored_text(&text);
        // A stored WiFi code comes back without its password.
        let same = |e: &Entry| {
            matches!(&e.body, Body::Text { text: old, .. }
                if *old == text || stored.as_ref() == Some(old))
        };
        let freed = self.take(same);
        let slot = stored.map(|_| 0);
        self.insert(at, Body::Text { text, code, slot }, freed)
    }

    /// Adds a 2FA code read at `now_ms` in place of an older one for the same
    /// account.
    pub fn add_otp(&mut self, info: OtpInfo, uri: String, at: i64, now_ms: u64) -> Added {
        let account = info.account();
        let same =
            |e: &Entry| matches!(&e.body, Body::Otp { info, .. } if info.account() == account);
        let freed = self.take(same);
        self.insert(
            at,
            Body::Otp {
                info,
                uri,
                until_ms: now_ms + OTP_TTL_MS,
                added: false,
            },
            freed,
        )
    }

    /// Takes out the scan that matches and returns its slot.
    fn take(&mut self, same: impl Fn(&Entry) -> bool) -> Vec<u8> {
        let found = self.entries.iter().position(same);
        found
            .and_then(|i| self.entries.remove(i).slot())
            .into_iter()
            .collect()
    }

    /// Puts a scan in front, drops the oldest ones past the limits and gives
    /// a text to be stored a slot, one of `freed` first.
    fn insert(&mut self, at: i64, body: Body, mut freed: Vec<u8>) -> Added {
        self.last_id += 1;
        let id = self.last_id;
        self.entries.insert(0, Entry { id, at, body });
        while self.entries.len() > 1
            && (self.entries.len() > MAX_ENTRIES
                || self.entries.iter().map(Entry::size).sum::<usize>() > MAX_BYTES)
        {
            freed.extend(self.entries.pop().and_then(|e| e.slot()));
        }
        let (new, old) = self.entries.split_at_mut(1);
        if let Body::Text { slot: Some(s), .. } = &mut new[0].body {
            // At most MAX_ENTRIES - 1 slots are taken, so one is free.
            let free = |s: &u8| old.iter().all(|e| e.slot() != Some(*s));
            *s = freed
                .first()
                .copied()
                .or_else(|| (0..MAX_ENTRIES as u8).find(free))
                .unwrap_or(0);
            freed.retain(|f| f != s);
        }
        Added { id, freed }
    }

    /// Removes a scan and returns the slot to erase.
    pub fn remove(&mut self, id: u32) -> Option<u8> {
        let i = self.entries.iter().position(|e| e.id == id)?;
        self.entries.remove(i).slot()
    }

    /// Wipes the URI of a 2FA code the badge took.
    pub fn mark_added(&mut self, id: u32) {
        for e in self.entries.iter_mut().filter(|e| e.id == id) {
            if let Body::Otp { uri, added, .. } = &mut e.body {
                wipe_string(uri);
                *added = true;
            }
        }
    }

    /// Wipes every URI whose time is up; `true` when there was one.
    pub fn expire(&mut self, now_ms: u64) -> bool {
        let mut any = false;
        for e in &mut self.entries {
            if let Body::Otp { uri, until_ms, .. } = &mut e.body {
                if now_ms >= *until_ms && !uri.is_empty() {
                    wipe_string(uri);
                    any = true;
                }
            }
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(h: &mut History, text: &str) -> Added {
        h.add_text(String::from(text), Code::Qr, 7)
    }

    fn info(name: &str) -> OtpInfo {
        OtpInfo {
            issuer: "Test".into(),
            name: name.into(),
            algorithm: "SHA1",
            ..OtpInfo::default()
        }
    }

    fn texts(h: &History) -> Vec<&str> {
        h.entries()
            .iter()
            .map(|e| match &e.body {
                Body::Text { text, .. } => text.as_str(),
                Body::Otp { info, .. } => info.name.as_str(),
            })
            .collect()
    }

    fn reload(h: &History) -> History {
        let mut restored = History::new();
        for (slot, record) in h.entries().iter().rev().filter_map(Entry::record) {
            restored.restore(slot, &record);
        }
        restored
    }

    #[test]
    fn a_repeat_moves_to_the_front() {
        let mut h = History::new();
        let first = add(&mut h, "a").id;
        for other in ["b", "c"] {
            add(&mut h, other);
        }
        let slot = h.get(first).unwrap().slot();
        let again = h.add_text("a".into(), Code::Qr, 9);
        assert_eq!(texts(&h), ["a", "c", "b"]);
        assert_eq!(again.freed, []);
        let moved = h.get(again.id).unwrap();
        assert_eq!((moved.at, moved.slot()), (9, slot));
        assert_eq!(texts(&reload(&h)), ["a", "c", "b"]);
        add(&mut h, "a");
        assert_eq!(texts(&h), ["a", "c", "b"]);
    }

    #[test]
    fn oldest_goes_and_its_slot_is_used_again() {
        let mut h = History::new();
        for i in 0..MAX_ENTRIES {
            add(&mut h, &format!("{}", i));
        }
        let oldest = h.entries().last().unwrap().slot();
        let added = add(&mut h, "new");
        assert!(added.freed.is_empty());
        assert_eq!(h.entries().len(), MAX_ENTRIES);
        assert_eq!(h.get(added.id).unwrap().slot(), oldest);
        assert_eq!(texts(&h)[MAX_ENTRIES - 1], "1");
    }

    #[test]
    fn total_size_is_limited() {
        let mut h = History::new();
        for i in 0..3 {
            add(&mut h, &format!("{}{}", i, "s".repeat(99)));
        }
        for i in 0..6 {
            add(&mut h, &format!("{}{}", i, "x".repeat(6999)));
        }
        // 300 + 42000 + 7000 bytes: two of the small scans have to go, the
        // new one takes the slot of the first of them.
        let added = add(&mut h, &"z".repeat(7000));
        assert_eq!(h.entries().len(), 8);
        assert_eq!(added.freed, vec![1]);
        assert_eq!(h.get(added.id).unwrap().slot(), Some(0));
    }

    #[test]
    fn survives_a_restart() {
        let mut h = History::new();
        add(&mut h, "grün\r\nx");
        add(&mut h, "b");
        let mut r = reload(&h);
        assert_eq!(texts(&r), ["b", "grün\r\nx"]);
        assert_eq!(r.entries()[1].at, 7);
        assert!(add(&mut r, "c").id > h.entries()[0].id);
    }

    #[test]
    fn the_code_type_is_stored() {
        let code = |h: &History| match &h.entries()[0].body {
            Body::Text { code, .. } => *code,
            Body::Otp { .. } => unreachable!(),
        };
        let mut h = History::new();
        h.add_text("4006381333931".into(), Code::Barcode, 7);
        assert_eq!(code(&reload(&h)), Code::Barcode);
        let (slot, mut record) = h.entries()[0].record().unwrap();
        record[0] = FORMAT_UNTYPED;
        record.remove(CODE_AT);
        let mut old = History::new();
        old.restore(slot, &record);
        assert_eq!(
            (texts(&old), code(&old)),
            (vec!["4006381333931"], Code::Unknown)
        );
        assert_eq!(old.entries()[0].at, 7);
    }

    #[test]
    fn broken_records_are_left_out() {
        let mut h = History::new();
        for bad in [vec![], vec![9; 40], vec![FORMAT, 1, 2]] {
            h.restore(0, &bad);
        }
        assert!(h.entries().is_empty());
    }

    #[test]
    fn wifi_comes_back_without_password_and_takes_it_again() {
        const FULL: &str = "WIFI:T:WPA;S:net;P:hunter2;;";
        let mut h = History::new();
        let id = add(&mut h, FULL).id;
        let (_, record) = h.get(id).unwrap().record().unwrap();
        assert!(!record.windows(7).any(|w| w == b"hunter2"));
        let mut r = reload(&h);
        assert_eq!(texts(&r), ["WIFI:T:WPA;S:net;;"]);
        assert!(add(&mut r, FULL).id > id);
        assert_eq!(texts(&r), [FULL]);
    }

    #[test]
    fn secrets_stay_in_ram() {
        let mut h = History::new();
        add(&mut h, "https://a.b/?secret=x");
        h.add_otp(info("alice"), "otpauth://totp/x?secret=A".into(), 1, 0);
        assert!(h.entries().iter().all(|e| e.record().is_none()));
        assert!(reload(&h).entries().is_empty());
    }

    #[test]
    fn otp_uri_is_wiped_in_time() {
        let uri = |h: &History, id| match &h.get(id).unwrap().body {
            Body::Otp { uri, .. } => uri.clone(),
            other => panic!("{:?}", other),
        };
        let mut h = History::new();
        let first = h.add_otp(info("alice"), "u1".into(), 1, 0).id;
        assert!(!h.expire(OTP_TTL_MS - 1));
        assert_eq!(uri(&h, first), "u1");
        assert!(h.expire(OTP_TTL_MS));
        assert!(!h.expire(OTP_TTL_MS + 1));
        assert_eq!(uri(&h, first), "");
        let again = h.add_otp(info("alice"), "u2".into(), 1, OTP_TTL_MS).id;
        assert_eq!(h.entries().len(), 1);
        assert_eq!(uri(&h, again), "u2");
        h.mark_added(again);
        assert_eq!(uri(&h, again), "");
        assert!(matches!(
            h.get(again).unwrap().body,
            Body::Otp { added: true, .. }
        ));
        h.add_otp(info("bob"), "u3".into(), 1, 0);
        assert_eq!(texts(&h), ["bob", "alice"]);
    }

    #[test]
    fn otp_details_have_defaults() {
        let mut i = info("alice");
        assert_eq!(i.account(), "Test: alice");
        assert_eq!(
            i.lines()[2..4],
            [("f_digits", "6".into()), ("f_period", "30 s".into())]
        );
        (i.issuer, i.digits, i.period) = (String::new(), 8, 60);
        assert_eq!(i.account(), "alice");
        assert_eq!(
            i.lines()[1..3],
            [("f_digits", "8".into()), ("f_period", "60 s".into())]
        );
    }

    #[test]
    fn remove_returns_the_slot() {
        let mut h = History::new();
        let id = add(&mut h, "a").id;
        assert_eq!(h.remove(id), Some(0));
        assert_eq!(h.remove(id), None);
    }
}
