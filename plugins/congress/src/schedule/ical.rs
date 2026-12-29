//! \file
//! \brief Streaming iCal (RFC 5545 subset) parser fed in arbitrary byte chunks.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use crate::consts::{
    CAT_NOT_RECORDED, CAT_OFFICIAL, ICAL_CATEGORIES_MAX, ICAL_DEFAULT_DURATION_S,
    ICAL_DESC_LINE_MAX, ICAL_HEADING_MAX, ICAL_LINE_MAX, NAME_MAX,
};
use crate::core::bytes::{find, find_line_end, truncate_utf8};
use crate::core::civil::{local_to_utc, Zone, SECS_PER_DAY, SECS_PER_HOUR, SECS_PER_MIN};
use crate::core::hash::body_hash;
use crate::schedule::timezone::TimeZones;

const LOCATION_PLACEHOLDERS: [&str; 5] = ["tba", "tbd", "t.b.d.", "tba.", "tbd."];
const DATE_LEN: usize = 8;
const DATETIME_LEN: usize = 15;
const TIME_START: usize = 9;
const DAYS_PER_WEEK: i64 = 7;
/// Longest property name in `Prop::of`.
const PROPERTY_MAX: usize = 11;
/// Part of a line that holds a link.
const LINK: &[u8] = b"://";

/// \brief One parsed VEVENT.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IcalEvent {
    pub uid: String,
    pub summary: String,
    pub start: i64,
    pub end: i64,
    pub location: String,
    pub categories: Vec<String>,
    pub description: String,
}

#[derive(Default)]
struct Partial {
    ev: IcalEvent,
    start: Option<i64>,
    end: Option<i64>,
    duration: Option<i64>,
}

/// \brief Property the parser reads; the lines of all others are skipped unread.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Prop {
    Begin,
    End,
    Uid,
    Summary,
    Location,
    Description,
    Categories,
    Start,
    EndTime,
    Duration,
    /// Read inside a time zone only.
    TimeZone,
}

impl Prop {
    fn of(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"BEGIN" => Self::Begin,
            b"END" => Self::End,
            b"UID" => Self::Uid,
            b"SUMMARY" => Self::Summary,
            b"LOCATION" => Self::Location,
            b"DESCRIPTION" => Self::Description,
            b"CATEGORIES" => Self::Categories,
            b"DTSTART" => Self::Start,
            b"DTEND" => Self::EndTime,
            b"DURATION" => Self::Duration,
            b"TZID" | b"TZOFFSETTO" | b"RDATE" | b"RRULE" => Self::TimeZone,
            _ if name.iter().any(u8::is_ascii_lowercase) => {
                return Self::of(&name.to_ascii_uppercase());
            }
            _ => return None,
        })
    }

    /// \brief Bytes of the line that are kept.
    fn line_max(self) -> usize {
        match self {
            Self::Description => ICAL_DESC_LINE_MAX,
            _ => ICAL_LINE_MAX,
        }
    }
}

/// \brief What happens to the text of the pending line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Take {
    /// The property name is not complete yet.
    Undecided,
    Keep(Prop),
    Skip,
}

/// \brief Incremental parser; holds one pending unfolded line and the open event.
pub struct IcalParser {
    desc_max: usize,
    zone: Zone,
    zones: TimeZones,
    /// UTC offset of the last time that named a zone of the calendar.
    offset_s: Option<i32>,
    hash: u64,
    line: Vec<u8>,
    take: Take,
    at_line_start: bool,
    cur: Option<Partial>,
    sub_depth: u32,
    /// Open components other than VCALENDAR outside any event.
    outer_depth: u32,
    calendar_seen: bool,
    complete: bool,
}

impl IcalParser {
    /// \brief Create a parser; descriptions are cut to `desc_max` bytes. `zone` holds for times without a zone of
    ///        their own, an event with a date only starts when that day begins. `hash` is continued over the lines
    ///        that are read.
    pub fn new(desc_max: usize, zone: Zone, hash: u64) -> Self {
        Self {
            desc_max,
            zone,
            zones: TimeZones::default(),
            offset_s: None,
            hash,
            line: Vec::new(),
            take: Take::Undecided,
            at_line_start: true,
            cur: None,
            sub_depth: 0,
            outer_depth: 0,
            calendar_seen: false,
            complete: false,
        }
    }

    /// \brief Consume the next body chunk; `out` is called for every completed event.
    pub fn feed(&mut self, chunk: &[u8], out: &mut dyn FnMut(IcalEvent)) {
        let mut rest = chunk;
        while !rest.is_empty() {
            if self.take == Take::Skip {
                rest = self.skip(rest);
                continue;
            }
            if self.at_line_start && !matches!(rest[0], b' ' | b'\t' | b'\r' | b'\n') {
                self.flush(out);
                match take_of(&rest[..rest.len().min(PROPERTY_MAX + 1)]) {
                    Take::Skip => {
                        self.take = Take::Skip;
                        self.at_line_start = false;
                        continue;
                    }
                    Take::Keep(prop) => {
                        if let Some(end) = whole_line(rest, prop.line_max()) {
                            let line = &rest[..end];
                            let line = line.strip_suffix(b"\r").unwrap_or(line);
                            self.handle_line(prop, line, out);
                            rest = &rest[end + 1..];
                            continue;
                        }
                    }
                    Take::Undecided => {}
                }
            }
            if let Take::Keep(prop) = self.take {
                rest = self.folds(rest, prop.line_max());
                if rest.is_empty() {
                    return;
                }
            }
            let end = find(b'\n', rest);
            let line = &rest[..end.unwrap_or(rest.len())];
            self.text(line.strip_suffix(b"\r").unwrap_or(line), out);
            self.at_line_start |= end.is_some();
            rest = end.map_or(&[], |end| &rest[end + 1..]);
        }
    }

    /// \brief Append the whole folds `rest` begins with to the pending line while it is shorter than `max` bytes;
    ///        returns what follows them.
    fn folds<'a>(&mut self, mut rest: &'a [u8], max: usize) -> &'a [u8] {
        while self.at_line_start && matches!(rest.first(), Some(b' ' | b'\t')) {
            let Some(end) = find(b'\n', rest).filter(|end| self.line.len() + end < max) else {
                break;
            };
            let text = &rest[1..end];
            self.line
                .extend_from_slice(text.strip_suffix(b"\r").unwrap_or(text));
            rest = &rest[end + 1..];
        }
        rest
    }

    /// \brief Drop the text of a skipped line with its folds; returns what follows it.
    fn skip<'a>(&mut self, rest: &'a [u8]) -> &'a [u8] {
        let folded = |s: &[u8]| {
            s.first()
                .is_none_or(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n'))
        };
        let mut at = 0;
        if !(self.at_line_start && !folded(rest)) {
            loop {
                let Some(i) = find_line_end(&rest[at..]) else {
                    self.at_line_start = rest.last() == Some(&b'\n');
                    return &[];
                };
                at += i;
                if !folded(&rest[at..]) {
                    break;
                }
            }
        }
        self.at_line_start = true;
        self.take = Take::Undecided;
        &rest[at..]
    }

    /// \brief Append `text`, which holds no line break, to the pending line; at a line start it continues the
    ///        line when folded, else it begins the next one.
    fn text(&mut self, mut text: &[u8], out: &mut dyn FnMut(IcalEvent)) {
        let Some(first) = text.first() else {
            return;
        };
        if self.at_line_start {
            self.at_line_start = false;
            if matches!(first, b' ' | b'\t') {
                text = &text[1..];
            } else {
                self.flush(out);
            }
        }
        if self.take == Take::Undecided {
            let need = (PROPERTY_MAX + 1).saturating_sub(self.line.len());
            let (head, tail) = text.split_at(need.min(text.len()));
            self.line.extend_from_slice(head);
            text = tail;
            self.take = take_of(&self.line);
        }
        match self.take {
            Take::Keep(prop) => {
                let max = prop.line_max();
                let room = max.saturating_sub(self.line.len());
                self.line.extend_from_slice(&text[..text.len().min(room)]);
                if self.line.len() >= max && prop == Prop::Description {
                    self.flush(out);
                    self.take = Take::Skip;
                }
            }
            Take::Skip => self.line.clear(),
            Take::Undecided => {}
        }
    }

    /// \brief Hash over the lines read so far, continued from the one given to `new`.
    pub fn hash(&self) -> u64 {
        self.hash
    }

    /// \brief UTC offset of the calendar's own time zone, when its events name one.
    pub fn offset_s(&self) -> Option<i32> {
        self.offset_s
    }

    /// \brief Whether `BEGIN:VCALENDAR` was seen, i.e. the body is an iCal calendar.
    pub fn calendar_seen(&self) -> bool {
        self.calendar_seen
    }

    /// \brief Whether `END:VCALENDAR` was seen with no event open; meaningful after `finish`.
    pub fn complete(&self) -> bool {
        self.complete
    }

    /// \brief Process the last pending line at end of body.
    pub fn finish(&mut self, out: &mut dyn FnMut(IcalEvent)) {
        self.flush(out);
    }

    fn flush(&mut self, out: &mut dyn FnMut(IcalEvent)) {
        let take = core::mem::replace(&mut self.take, Take::Undecided);
        let Take::Keep(prop) = take else {
            self.line.clear();
            return;
        };
        let line = core::mem::take(&mut self.line);
        self.handle_line(prop, &line, out);
        self.line = line;
        self.line.clear();
    }

    fn handle_line(&mut self, prop: Prop, line: &[u8], out: &mut dyn FnMut(IcalEvent)) {
        let Some(name_end) = name_end(line) else {
            return;
        };
        self.hash = body_hash(self.hash, line);
        let (name, rest) = line.split_at(name_end);
        let Some((params, value)) = split_property(rest) else {
            return;
        };
        if prop == Prop::Description {
            if let Some(p) = self.cur.as_mut().filter(|_| self.sub_depth == 0) {
                p.ev.description = description(value, self.desc_max);
            }
            return;
        }
        let value = lossy(value);
        let (is_begin, is_end) = (prop == Prop::Begin, prop == Prop::End);
        let kind = if is_begin || is_end { value.trim() } else { "" };
        if (is_begin || is_end) && kind.eq_ignore_ascii_case("VCALENDAR") {
            let discarded = self.cur.take().is_some();
            self.sub_depth = 0;
            self.outer_depth = 0;
            self.zones.close();
            self.calendar_seen |= is_begin;
            self.complete = is_end && !discarded;
            return;
        }
        if is_begin {
            if self.cur.is_some() {
                self.sub_depth += 1;
            } else if kind.eq_ignore_ascii_case("VEVENT") && self.outer_depth == 0 {
                self.cur = Some(Partial::default());
                self.sub_depth = 0;
            } else {
                self.outer_depth += 1;
                self.zones.begin(kind);
            }
            return;
        }
        if is_end {
            if self.cur.is_none() {
                self.zones.end(kind);
                self.outer_depth = self.outer_depth.saturating_sub(1);
            } else if self.sub_depth > 0 {
                self.sub_depth -= 1;
            } else if kind.eq_ignore_ascii_case("VEVENT") {
                if let Some(p) = self.cur.take() {
                    self.emit(p, out);
                }
            }
            return;
        }
        if self.sub_depth > 0 {
            return;
        }
        let time = if self.cur.is_some() && matches!(prop, Prop::Start | Prop::EndTime) {
            self.time(params, &value)
        } else {
            None
        };
        let Some(p) = self.cur.as_mut() else {
            self.zones.property(name, &value);
            return;
        };
        match prop {
            Prop::Uid => p.ev.uid = unescape(&value),
            Prop::Summary => p.ev.summary = unescape(&value),
            Prop::Location => p.ev.location = unescape(&value),
            Prop::Categories => {
                for c in split_categories(&value) {
                    add_category(&mut p.ev.categories, c);
                }
            }
            Prop::Start => p.start = time,
            Prop::EndTime => p.end = time,
            Prop::Duration => p.duration = parse_duration(&value),
            Prop::Description | Prop::Begin | Prop::End | Prop::TimeZone => {}
        }
    }

    /// \brief UTC time of a DTSTART or DTEND value with its parameters.
    fn time(&mut self, params: &[u8], value: &str) -> Option<i64> {
        let t = parse_time(value)?;
        if t.utc {
            return Some(t.local);
        }
        if t.date_only {
            let begin = i64::from(self.zone.cutoff_h) * SECS_PER_HOUR;
            return Some(t.local + begin - i64::from(self.zone.offset_s));
        }
        let named = tzid(params).and_then(|id| self.zones.offset_at(id, t.local));
        self.offset_s = named.or(self.offset_s);
        Some(t.local - i64::from(named.unwrap_or(self.zone.offset_s)))
    }

    fn emit(&self, p: Partial, out: &mut dyn FnMut(IcalEvent)) {
        let Some(start) = p.start else {
            return;
        };
        let mut ev = p.ev;
        ev.start = start;
        let duration = p.duration.unwrap_or(ICAL_DEFAULT_DURATION_S);
        ev.end = p.end.unwrap_or_else(|| start.saturating_add(duration));
        let loc = ev.location.trim();
        if LOCATION_PLACEHOLDERS
            .iter()
            .any(|t| loc.eq_ignore_ascii_case(t))
        {
            ev.location.clear();
        }
        out(ev);
    }
}

/// \brief End of the line `rest` starts with, when it is not longer than `max` and `rest` shows that no fold follows.
fn whole_line(rest: &[u8], max: usize) -> Option<usize> {
    let end = find(b'\n', &rest[..rest.len().min(max)])?;
    let next = rest.get(end + 1)?;
    (!matches!(next, b' ' | b'\t' | b'\r' | b'\n')).then_some(end)
}

/// \brief What happens to the line that begins with `line`.
fn take_of(line: &[u8]) -> Take {
    match name_end(line) {
        Some(end) => Prop::of(&line[..end]).map_or(Take::Skip, Take::Keep),
        None if line.len() > PROPERTY_MAX => Take::Skip,
        None => Take::Undecided,
    }
}

fn name_end(line: &[u8]) -> Option<usize> {
    line.iter().position(|c| matches!(c, b':' | b';'))
}

/// \brief Value of the TZID parameter in `;NAME=value;...`.
fn tzid(params: &[u8]) -> Option<&str> {
    const TZID: &[u8] = b"TZID=";
    let value = params.split(|&c| c == b';').find_map(|p| {
        let (name, value) = p.split_at_checked(TZID.len())?;
        name.eq_ignore_ascii_case(TZID).then_some(value)
    })?;
    Some(core::str::from_utf8(value).ok()?.trim_matches('"'))
}

/// \brief Split a content line at the first colon outside double quotes.
fn split_property(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut quoted = false;
    for (i, &c) in line.iter().enumerate() {
        match c {
            b'"' => quoted = !quoted,
            b':' if !quoted => return Some((&line[..i], &line[i + 1..])),
            _ => {}
        }
    }
    None
}

/// \brief `String::from_utf8_lossy` with the fast whole-slice check for valid text.
fn lossy(b: &[u8]) -> Cow<'_, str> {
    core::str::from_utf8(b).map_or_else(|_| String::from_utf8_lossy(b), Cow::Borrowed)
}

fn unescape(s: &str) -> String {
    let Some(first) = find(b'\\', s.as_bytes()) else {
        return String::from(s);
    };
    let mut out = String::with_capacity(s.len());
    let mut from = 0;
    let mut at = first;
    while let Some(c) = s[at + 1..].chars().next() {
        out.push_str(&s[from..at]);
        // The character after the backslash stays as it is, except for a line break.
        from = at + 1;
        if matches!(c, 'n' | 'N') {
            out.push('\n');
            from += 1;
        }
        let next = at + 1 + c.len_utf8();
        match find(b'\\', &s.as_bytes()[next..]) {
            Some(i) => at = next + i,
            None => {
                out.push_str(&s[from..]);
                return out;
            }
        }
    }
    out.push_str(&s[from..at]);
    out
}

fn is_marker(c: &str) -> bool {
    c.eq_ignore_ascii_case(CAT_OFFICIAL) || c.eq_ignore_ascii_case(CAT_NOT_RECORDED)
}

/// \brief Append `c` cut to `NAME_MAX` bytes; the category cap applies to other categories, markers are kept once.
fn add_category(list: &mut Vec<String>, mut c: String) {
    c.truncate(truncate_utf8(&c, NAME_MAX).len());
    if is_marker(&c) {
        if !list.iter().any(|x| x.eq_ignore_ascii_case(&c)) {
            list.push(c);
        }
    } else if list.iter().filter(|x| !is_marker(x)).count() < ICAL_CATEGORIES_MAX {
        list.push(c);
    }
}

/// \brief The categories of a CATEGORIES value; escaped commas do not separate.
fn split_categories(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut push = |part: &str| {
        let part = unescape(part);
        let part = part.trim();
        if !part.is_empty() {
            parts.push(String::from(part));
        }
    };
    let (mut from, mut at) = (0, 0);
    while let Some(i) = s
        .get(at..)
        .and_then(|rest| rest.bytes().position(|b| matches!(b, b',' | b'\\')))
    {
        if s.as_bytes()[at + i] == b',' {
            push(&s[from..at + i]);
            from = at + i + 1;
            at = from;
        } else {
            // Skip the backslash and the ASCII character it escapes.
            at += i
                + 1
                + usize::from(matches!(s.as_bytes().get(at + i + 1), Some(c) if c.is_ascii()));
        }
    }
    push(&s[from..]);
    parts
}

pub(super) fn digits(b: &[u8]) -> Option<u32> {
    b.iter().try_fold(0u32, |acc, &c| {
        c.is_ascii_digit().then(|| acc * 10 + u32::from(c - b'0'))
    })
}

/// \brief A parsed date or date and time.
pub(super) struct Time {
    /// Seconds since 1970 as if the written time were UTC.
    pub local: i64,
    pub utc: bool,
    pub date_only: bool,
}

/// \brief Parse `YYYYMMDD` or `YYYYMMDDTHHMMSS[Z]`.
pub(super) fn parse_time(v: &str) -> Option<Time> {
    let b = v.trim().as_bytes();
    let y = digits(b.get(0..4)?)? as i32;
    let mo = digits(b.get(4..6)?)? as u8;
    let d = digits(b.get(6..DATE_LEN)?)? as u8;
    if b.len() == DATE_LEN {
        return Some(Time {
            local: local_to_utc(y, mo, d, 0, 0, 0),
            utc: false,
            date_only: true,
        });
    }
    if b.len() < DATETIME_LEN || b[DATE_LEN] != b'T' {
        return None;
    }
    let hh = digits(&b[TIME_START..TIME_START + 2])? as u8;
    let mm = digits(&b[TIME_START + 2..TIME_START + 4])? as u8;
    let ss = digits(&b[TIME_START + 4..DATETIME_LEN])?;
    Some(Time {
        local: local_to_utc(y, mo, d, hh, mm, 0) + i64::from(ss),
        utc: b.get(DATETIME_LEN) == Some(&b'Z'),
        date_only: false,
    })
}

/// \brief Seconds of a positive RFC 5545 duration, for example `PT1H30M` or `P1D`.
fn parse_duration(v: &str) -> Option<i64> {
    let mut rest = v.trim().trim_start_matches('+').strip_prefix('P')?;
    let mut secs = 0i64;
    while !rest.is_empty() {
        if let Some(time) = rest.strip_prefix('T') {
            rest = time;
            continue;
        }
        let end = rest.find(|c: char| !c.is_ascii_digit())?;
        let n: i64 = rest[..end].parse().ok()?;
        let unit = match rest.as_bytes()[end] {
            b'W' => DAYS_PER_WEEK * SECS_PER_DAY,
            b'D' => SECS_PER_DAY,
            b'H' => SECS_PER_HOUR,
            b'M' => SECS_PER_MIN,
            b'S' => 1,
            _ => return None,
        };
        secs = secs.checked_add(n.checked_mul(unit)?)?;
        rest = rest.get(end + 1..)?;
    }
    Some(secs)
}

/// \brief Position of the next escaped line break in an escaped text.
fn escaped_break(raw: &[u8]) -> Option<usize> {
    let mut at = 0;
    loop {
        at += find(b'\\', &raw[at..])?;
        match raw.get(at + 1)? {
            b'n' | b'N' => return Some(at),
            _ => at += 2,
        }
    }
}

/// \brief Text of a DESCRIPTION value without the hub's link preamble, a block of lines with a link each, cut to
///        `max` bytes on a char boundary.
fn description(raw: &[u8], max: usize) -> String {
    const BREAK: usize = 2;
    let mut links = 0;
    while let Some(end) = escaped_break(&raw[links..]) {
        let line = &raw[links..links + end];
        if !line.windows(LINK.len()).any(|w| w == LINK) {
            break;
        }
        links += end + BREAK;
    }
    let mut text = raw;
    if links > 0 && matches!(raw[links..], [b'\\', b'n' | b'N', ..]) {
        text = &raw[links + BREAK..];
        let head = &text[..text.len().min(ICAL_HEADING_MAX)];
        if let Some(end) = escaped_break(head).filter(|&end| head[..end].ends_with(b":")) {
            text = &text[end + BREAK..];
        }
    }
    // The escapes in the text shorten it.
    let text = &text[..text.len().min(max + max / 4)];
    let mut text = unescape(&lossy(text));
    text.truncate(truncate_utf8(&text, max).len());
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = concat!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\n",
        "BEGIN:VEVENT\r\n",
        "SUMMARY:Opening\\, the show\r\n",
        "DTSTART:20261227T100000Z\r\n",
        "DTEND:20261227T103000Z\r\n",
        "UID:00000000-0000-4000-8000-000000000001\r\n",
        "CATEGORIES:official,Ethics\\, Society and Politics\r\n",
        "DESCRIPTION:Alle Details: https://example.org/hub/de/event/opening-the-sho\r\n",
        " w/\\n\\nBeschreibung:\\nThis talk is synthetic and long enough to need a fol\r\n",
        " d, with a \\; and a \\\\ inside.\r\n",
        "LOCATION:access\r\n",
        "URL:https://example.org/hub/en/event/opening-the-show/\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );

    const WITH_VALARM: &str = concat!(
        "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:A\nDTSTART:20261227T100000Z\n",
        "BEGIN:VALARM\nSUMMARY:alarm\nDTSTART:20000101T000000Z\nEND:VALARM\n",
        "END:VEVENT\nEND:VCALENDAR\n",
    );

    const UMLAUT_DESC: &str =
        "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nDESCRIPTION:aaa\u{e4}\u{e4}\u{e4}\nEND:VEVENT\n";

    const TBA_LOC: &str = "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nLOCATION: TBA \nEND:VEVENT\n";

    fn zone(offset_s: i32) -> Zone {
        Zone {
            offset_s,
            cutoff_h: 6,
        }
    }

    fn run(chunks: &[&[u8]], desc_max: usize, offset: i32) -> Vec<IcalEvent> {
        let mut p = IcalParser::new(desc_max, zone(offset), 0);
        let mut v = Vec::new();
        for c in chunks {
            p.feed(c, &mut |e| v.push(e));
        }
        p.finish(&mut |e| v.push(e));
        v
    }

    fn parse_all(s: &str) -> Vec<IcalEvent> {
        run(&[s.as_bytes()], 280, 3600)
    }

    fn parse_split(s: &str, at: usize) -> Vec<IcalEvent> {
        let (a, b) = s.as_bytes().split_at(at);
        run(&[a, b], 280, 3600)
    }

    fn parse_desc(s: &str, max: usize) -> Vec<IcalEvent> {
        run(&[s.as_bytes()], max, 3600)
    }

    #[test]
    fn hub_event() {
        let ev = parse_all(FIXTURE);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].summary, "Opening, the show");
        assert_eq!(ev[0].start, 1_798_365_600);
        assert_eq!(ev[0].end, 1_798_367_400);
        assert_eq!(ev[0].location, "access");
        assert_eq!(
            ev[0].categories,
            vec!["official", "Ethics, Society and Politics"]
        );
        assert!(ev[0].description.starts_with("This talk"));
        assert!(ev[0].description.ends_with("a ; and a \\ inside."));
    }

    #[test]
    fn folding_across_chunks() {
        let all = parse_all(FIXTURE);
        for split in 1..FIXTURE.len() {
            assert_eq!(parse_split(FIXTURE, split), all, "split {split}");
        }
    }

    #[test]
    fn lf_only() {
        assert_eq!(
            parse_all(&FIXTURE.replace("\r\n", "\n")),
            parse_all(FIXTURE)
        );
    }

    #[test]
    fn valarm_ignored() {
        let ev = parse_all(WITH_VALARM);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].summary, "A");
        assert_eq!(ev[0].start, 1_798_365_600);
    }

    #[test]
    fn desc_cut_on_char() {
        let ev = parse_desc(UMLAUT_DESC, 5);
        assert!(ev[0].description.len() <= 5);
        assert_eq!(ev[0].description, "aaa\u{e4}");
    }

    #[test]
    fn tba_location() {
        assert_eq!(parse_all(TBA_LOC)[0].location, "");
    }

    #[test]
    fn local_and_date_times() {
        let ev = parse_all(
            "BEGIN:VEVENT\nDTSTART;TZID=X:20261227T110000\nEND:VEVENT\n\
             BEGIN:VEVENT\nDTSTART;VALUE=DATE:20261227\nEND:VEVENT\n\
             BEGIN:VEVENT\nSUMMARY:no start\nEND:VEVENT\n",
        );
        assert_eq!(ev.len(), 2);
        assert_eq!(ev[0].start, 1_798_365_600);
        assert_eq!(ev[0].end, 1_798_365_600 + 1800);
        assert_eq!(ev[1].start, 1_798_365_600 - 5 * 3600, "when the day begins");
    }

    #[test]
    fn long_line_is_cut() {
        let s = alloc::format!(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nSUMMARY:{}\nEND:VEVENT\n",
            "x".repeat(20_000)
        );
        assert_eq!(
            parse_all(&s)[0].summary.len(),
            ICAL_LINE_MAX - "SUMMARY:".len()
        );
    }

    #[test]
    fn short_heading_dropped() {
        let ev = parse_all(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nDESCRIPTION:see http://x\\n\\nAbstract:\\nBody\nEND:VEVENT\n",
        );
        assert_eq!(ev[0].description, "Body");
    }

    #[test]
    fn complete_only_after_end_of_calendar() {
        let done = |s: &str| {
            let mut p = IcalParser::new(100, zone(0), 0);
            p.feed(s.as_bytes(), &mut |_| {});
            p.finish(&mut |_| {});
            p.complete()
        };
        assert!(done(FIXTURE));
        assert!(!done(&FIXTURE[..FIXTURE.len() - 20]));
        assert!(!done(""));
        assert!(!done(
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20261227T100000Z\nEND:VCALENDAR\n"
        ));
    }

    fn done(s: &str) -> bool {
        let mut p = IcalParser::new(100, zone(0), 0);
        p.feed(s.as_bytes(), &mut |_| {});
        p.finish(&mut |_| {});
        p.complete()
    }

    #[test]
    fn repeated_categories_extend() {
        let ev = parse_all(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nCATEGORIES:a,b\nCATEGORIES:c\nEND:VEVENT\n",
        );
        assert_eq!(ev[0].categories, vec!["a", "b", "c"]);
    }

    #[test]
    fn escaped_comma_in_categories() {
        let ev =
            parse_all("BEGIN:VEVENT\nDTSTART:20261227T100000Z\nCATEGORIES:x\\,y,z\nEND:VEVENT\n");
        assert_eq!(ev[0].categories, vec!["x,y", "z"]);
    }

    #[test]
    fn lowercase_property_names() {
        let ev = parse_all("begin:vevent\ndtstart:20261227T100000Z\nsummary:low\nend:vevent\n");
        assert_eq!(ev[0].summary, "low");
    }

    #[test]
    fn event_nested_in_other_component_ignored() {
        let ev = parse_all(
            "BEGIN:VCALENDAR\nBEGIN:VTODO\nBEGIN:VEVENT\nDTSTART:20261227T100000Z\nEND:VEVENT\nEND:VTODO\n\
             BEGIN:VEVENT\nDTSTART:20261227T110000Z\nSUMMARY:real\nEND:VEVENT\nEND:VCALENDAR\n",
        );
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].summary, "real");
        assert!(done(
            "BEGIN:VCALENDAR\nBEGIN:VTIMEZONE\nBEGIN:STANDARD\nEND:STANDARD\nEND:VTIMEZONE\nEND:VCALENDAR\n"
        ));
    }

    #[test]
    fn last_line_without_newline() {
        let ev = parse_all("BEGIN:VEVENT\nDTSTART:20261227T100000Z\nSUMMARY:tail\nEND:VEVENT");
        assert_eq!(ev[0].summary, "tail");
    }

    #[test]
    fn chunk_split_in_overlong_line() {
        let long = "x".repeat(ICAL_LINE_MAX + 500);
        let head = alloc::format!(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nSUMMARY:{}",
            &long[..600]
        );
        let tail = alloc::format!("{}\nLOCATION:room\nEND:VEVENT\n", &long[600..]);
        let ev = run(&[head.as_bytes(), tail.as_bytes()], 280, 3600);
        assert_eq!(ev[0].summary.len(), ICAL_LINE_MAX - "SUMMARY:".len());
        assert_eq!(ev[0].location, "room");
    }

    #[test]
    fn non_matching_preamble_kept() {
        let ev = parse_all(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nDESCRIPTION:Beschreibung:\\nBody\nEND:VEVENT\n",
        );
        assert_eq!(ev[0].description, "Beschreibung:\nBody");
    }

    #[test]
    fn categories_are_capped() {
        let line = |n: usize| {
            let items: Vec<String> = (0..n).map(|i| alloc::format!("c{i}")).collect();
            alloc::format!("CATEGORIES:{}\n", items.join(","))
        };
        let s = alloc::format!(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\n{}{}END:VEVENT\n",
            line(10),
            line(30)
        );
        let ev = parse_all(&s);
        assert_eq!(ev[0].categories.len(), ICAL_CATEGORIES_MAX);
        assert_eq!(ev[0].categories[0], "c0");
        assert_eq!(ev[0].categories[10], "c0");
    }

    #[test]
    fn unclosed_component_does_not_leak_into_next_calendar() {
        let s = "BEGIN:VCALENDAR\nBEGIN:VTIMEZONE\nEND:VCALENDAR\n\
                 BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20261227T100000Z\nSUMMARY:ok\nEND:VEVENT\n";
        let ev = parse_all(s);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].summary, "ok");
        assert!(!done(s));
        assert!(done(&alloc::format!("{s}END:VCALENDAR\n")));
    }

    #[test]
    fn long_categories_are_cut() {
        let s = alloc::format!(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nCATEGORIES:{}\nEND:VEVENT\n",
            "c".repeat(ICAL_LINE_MAX)
        );
        assert_eq!(parse_all(&s)[0].categories[0].len(), NAME_MAX);
    }

    #[test]
    fn markers_survive_the_category_cap() {
        let mut items: Vec<String> = (0..20).map(|i| alloc::format!("c{i}")).collect();
        items.push("Official".into());
        items.push("not recorded".into());
        let s = alloc::format!(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nCATEGORIES:{}\nEND:VEVENT\n",
            items.join(",")
        );
        let c = &parse_all(&s)[0].categories;
        assert_eq!(c.len(), ICAL_CATEGORIES_MAX + 2);
        assert!(c.iter().any(|x| x == "Official"));
        assert!(c.iter().any(|x| x == "not recorded"));
    }

    #[test]
    fn end_calendar_with_open_event_discards_it() {
        let s = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20261227T100000Z\nSUMMARY:cut\nEND:VCALENDAR\n\
                 BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20261227T110000Z\nSUMMARY:next\nEND:VEVENT\n";
        let ev = parse_all(s);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].summary, "next");
        assert!(!done("BEGIN:VCALENDAR\nBEGIN:VEVENT\nEND:VCALENDAR\n"));
        assert!(done(&alloc::format!("{s}END:VCALENDAR\n")));
    }

    #[test]
    fn begin_calendar_with_open_event_starts_clean() {
        let s = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nBEGIN:VALARM\nBEGIN:VCALENDAR\n\
                 BEGIN:VEVENT\nDTSTART:20261227T110000Z\nSUMMARY:fresh\nEND:VEVENT\nEND:VCALENDAR\n";
        let ev = parse_all(s);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].summary, "fresh");
        assert!(done(s));
    }

    #[test]
    fn calendar_seen_only_with_begin() {
        let seen = |s: &str| {
            let mut p = IcalParser::new(100, zone(0), 0);
            p.feed(s.as_bytes(), &mut |_| {});
            p.finish(&mut |_| {});
            p.calendar_seen()
        };
        assert!(seen("BEGIN:VCALENDAR\nVERSION:2.0\n"));
        assert!(!seen("<html>not a feed</html>"));
        assert!(!seen("BEGIN:VEVENT\nEND:VEVENT\n"));
    }

    #[test]
    fn end_calendar_trailing_whitespace() {
        assert!(done("BEGIN:VCALENDAR\nEND:VCALENDAR  \r\n"));
        assert!(done("BEGIN:VCALENDAR\r\nEND:VCALENDAR \t"));
    }

    #[test]
    fn duration_sets_the_end() {
        for (value, want) in [
            ("PT2H", 7200),
            ("PT1H30M", 5400),
            ("P1DT1S", 86_401),
            ("P1W", 604_800),
            ("+PT5M", 300),
            ("PTX", ICAL_DEFAULT_DURATION_S),
            ("-PT5M", ICAL_DEFAULT_DURATION_S),
        ] {
            let ev = parse_all(&alloc::format!(
                "BEGIN:VEVENT\nDTSTART:20260713T150000Z\nDURATION:{value}\nEND:VEVENT\n"
            ));
            assert_eq!(ev[0].end - ev[0].start, want, "{value}");
        }
    }

    #[test]
    fn long_descriptions_are_read_only_as_far_as_they_are_kept() {
        let folded = "\r\n word word word".repeat(1000);
        let s = alloc::format!(
            "BEGIN:VEVENT\r\nDTSTART:20261227T100000Z\r\nDESCRIPTION:begin{folded}\r\n\
             LOCATION:room\r\nURL:https://x{folded}\r\nSUMMARY:after\r\nEND:VEVENT\r\n"
        );
        let all = parse_all(&s);
        assert_eq!(all[0].location, "room");
        assert_eq!(all[0].summary, "after");
        assert_eq!(all[0].description.len(), 280);
        for at in (1..s.len()).step_by(7) {
            assert_eq!(parse_split(&s, at), all, "split {at}");
        }
    }

    #[test]
    fn hash_ignores_what_is_not_read() {
        let hash = |s: &str| {
            let mut p = IcalParser::new(100, zone(0), 0);
            p.feed(s.as_bytes(), &mut |_| {});
            p.finish(&mut |_| {});
            p.hash()
        };
        let with =
            |stamp: &str| FIXTURE.replace("UID:", &alloc::format!("DTSTAMP:{stamp}\r\nUID:"));
        assert_eq!(
            hash(&with("20261227T000000Z")),
            hash(&with("20261228T000000Z"))
        );
        assert_ne!(hash(FIXTURE), hash(&FIXTURE.replace("access", "inspect")));
    }

    #[test]
    fn two_link_lines_are_dropped() {
        let ev = parse_all(
            "BEGIN:VEVENT\nDTSTART:20261227T100000Z\nDESCRIPTION:Full details: https://a\\nc3nav: https://b\\n\\nDescription:\\nBody\nEND:VEVENT\n",
        );
        assert_eq!(ev[0].description, "Body");
    }

    #[test]
    fn times_follow_the_zone_of_the_calendar() {
        let s = "BEGIN:VCALENDAR\nBEGIN:VTIMEZONE\nTZID:Poland\n\
                 BEGIN:STANDARD\nDTSTART:20251026T030000\nRDATE:20261025T030000\nTZOFFSETTO:+0100\nEND:STANDARD\n\
                 BEGIN:DAYLIGHT\nDTSTART:20260329T030000\nTZOFFSETTO:+0200\nEND:DAYLIGHT\nEND:VTIMEZONE\n\
                 BEGIN:VEVENT\nDTSTART;TZID=Poland:20260713T083000\nEND:VEVENT\n\
                 BEGIN:VEVENT\nDTSTART;TZID=\"Poland\":20261227T083000\nEND:VEVENT\n\
                 BEGIN:VEVENT\nDTSTART;TZID=Other:20261227T083000\nEND:VEVENT\nEND:VCALENDAR\n";
        let mut p = IcalParser::new(100, zone(0), 0);
        let mut starts = Vec::new();
        p.feed(s.as_bytes(), &mut |e| starts.push(e.start));
        let utc = |h: i64, m: i64| (h * 60 + m) * 60;
        let day = |m, d| local_to_utc(2026, m, d, 0, 0, 0);
        assert_eq!(
            starts,
            vec![
                day(7, 13) + utc(6, 30),
                day(12, 27) + utc(7, 30),
                day(12, 27) + utc(8, 30)
            ]
        );
        assert_eq!(p.offset_s(), Some(3600));
    }
}
