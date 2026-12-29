//! \file
//! \brief Reads the contact of a vCard 2.1, 3.0, 4.0 or MECARD code and writes
//!        it as the vCard 4.0 text the badge stores. Pure, host-testable.

use crate::kind::{fields, split_unescaped, strip_prefix_ci};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Longest card the badge's store takes, in bytes.
pub const CARD_MAX: usize = 767;
/// Longest display name in characters.
const NAME_MAX: usize = 90;

/// Properties kept, the most important first: a full card drops from the end.
/// With each the i18n key of its label, empty for one that is not shown.
const KEPT: [(&str, &str); 11] = [
    ("FN", "f_name"),
    ("N", ""),
    ("ORG", "f_org"),
    ("TEL", "f_tel"),
    ("EMAIL", "f_mail"),
    ("URL", "f_url"),
    ("TITLE", "f_title"),
    ("IMPP", "f_chat"),
    ("X-SOCIALPROFILE", "f_chat"),
    ("ADR", "f_address"),
    ("NOTE", "f_note"),
];
/// Properties that say nothing about the person.
const SILENT: [&str; 5] = ["BEGIN", "VERSION", "PRODID", "REV", "UID"];

struct Prop {
    name: &'static str,
    /// CELL, HOME or WORK for a TEL, else empty.
    kind: &'static str,
    /// Escaped as in a vCard, on one line.
    value: String,
}

/// A contact. It always has an FN.
pub struct Contact {
    props: Vec<Prop>,
    /// Names of the properties that are not kept.
    dropped: Vec<String>,
}

impl Contact {
    /// `None` when `text` is no contact code or names nobody.
    pub fn parse(text: &str) -> Option<Self> {
        let mut contact = Contact {
            props: Vec::new(),
            dropped: Vec::new(),
        };
        if let Some(body) = strip_prefix_ci(text, "mecard:") {
            contact.read_mecard(body);
        } else {
            strip_prefix_ci(text, "begin:vcard")?;
            contact.read_vcard(text);
        }
        contact.name_it()?;
        Some(contact)
    }

    fn read_vcard(&mut self, text: &str) {
        for line in logical_lines(text) {
            let Some((head, value)) = split_property(&line) else {
                continue;
            };
            let mut params = head.split(';');
            let name = params.next().unwrap_or_default();
            // A group such as "item1." goes in front of the name.
            let name = name.rsplit('.').next().unwrap_or_default().trim();
            if name.eq_ignore_ascii_case("END") {
                break;
            }
            let value = if is_quoted_printable(head) {
                String::from_utf8_lossy(&decode_quoted_printable(value)).into_owned()
            } else {
                String::from(value)
            };
            self.add(name, tel_kind(params), &value);
        }
    }

    fn read_mecard(&mut self, body: &str) {
        for (key, value) in fields(body) {
            let text = escape(&value);
            match key.to_ascii_uppercase().as_str() {
                "N" => match value.split_once(',') {
                    Some((family, given)) => {
                        let (family, given) = (escape(family.trim()), escape(given.trim()));
                        self.add("N", "", &format!("{};{};;;", family, given));
                    }
                    None => self.add("FN", "", &text),
                },
                "ADR" => self.add("ADR", "", &format!(";;{};;;;", text)),
                "URL" => self.add("URL", "", &value),
                key => self.add(key, "CELL", &text),
            }
        }
    }

    /// Takes over one property; `value` is escaped as in a vCard.
    fn add(&mut self, name: &str, tel_kind: &'static str, value: &str) {
        let value = value.trim();
        if value.chars().all(|c| c == ';' || c == ' ') {
            return;
        }
        let Some((name, _)) = KEPT.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)) else {
            if !SILENT.iter().any(|s| s.eq_ignore_ascii_case(name)) {
                note(&mut self.dropped, name);
            }
            return;
        };
        if matches!(*name, "FN" | "N") && self.first(name).is_some() {
            return;
        }
        let (kind, value) = if *name == "TEL" {
            (tel_kind, strip_prefix_ci(value, "tel:").unwrap_or(value))
        } else {
            ("", value)
        };
        // Some phones escape the colon of a URL as in a text value.
        let value = if is_uri(name) {
            single_line(&unescape(value))
        } else {
            single_line(value)
        };
        self.props.push(Prop { name, kind, value });
    }

    fn first(&self, name: &str) -> Option<&str> {
        self.props
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.value.as_str())
    }

    /// Makes sure there is one FN of a sane length: from the name parts, the
    /// organisation, a mail address or a number when the code has none.
    fn name_it(&mut self) -> Option<()> {
        let from_parts = |n: &str| {
            let parts = split_unescaped(n, ';');
            let given = parts.get(1).copied().unwrap_or_default();
            let full = format!("{} {}", unescape(given), unescape(parts[0]));
            String::from(full.trim())
        };
        let name = self
            .first("FN")
            .map(unescape)
            .or_else(|| self.first("N").map(from_parts))
            .filter(|n| !n.trim().is_empty())
            .or_else(|| self.first("ORG").map(readable))
            .or_else(|| self.first("EMAIL").map(unescape))
            .or_else(|| self.first("TEL").map(unescape))?;
        let name: String = name.trim().chars().take(NAME_MAX).collect();
        self.props.retain(|p| p.name != "FN");
        self.props.push(Prop {
            name: "FN",
            kind: "",
            value: escape(&name),
        });
        Some(())
    }

    pub fn name(&self) -> String {
        self.first("FN").map(unescape).unwrap_or_default()
    }

    /// The properties in the order of [`KEPT`], with their label keys.
    fn sorted(&self) -> impl Iterator<Item = (&'static str, &Prop)> {
        KEPT.iter().flat_map(move |(name, label)| {
            let of_name = self.props.iter().filter(move |p| p.name == *name);
            of_name.map(move |p| (*label, p))
        })
    }

    /// `(i18n key of the label, value)` of each line to show.
    pub fn lines(&self) -> Vec<(&'static str, String)> {
        self.sorted()
            .filter(|(label, _)| !label.is_empty())
            .map(|(label, p)| {
                let shown = if is_uri(p.name) {
                    p.value.clone()
                } else {
                    readable(&p.value)
                };
                (label, shown)
            })
            .collect()
    }

    /// The vCard 4.0 text, at most [`CARD_MAX`] bytes, and the names of the
    /// properties that are not in it.
    pub fn to_vcard(&self) -> (String, Vec<String>) {
        const TAIL: &str = "END:VCARD\r\n";
        let mut card = String::from("BEGIN:VCARD\r\nVERSION:4.0\r\n");
        let mut left_out = self.dropped.clone();
        for (_, p) in self.sorted() {
            let kind = match p.kind {
                "" => String::new(),
                kind => format!(";TYPE={}", kind),
            };
            let line = format!("{}{}:{}\r\n", p.name, kind, p.value);
            if card.len() + line.len() + TAIL.len() <= CARD_MAX {
                card.push_str(&line);
            } else {
                note(&mut left_out, p.name);
            }
        }
        card.push_str(TAIL);
        (card, left_out)
    }
}

/// The value is a URI, which is not escaped.
fn is_uri(name: &str) -> bool {
    matches!(name, "URL" | "IMPP" | "X-SOCIALPROFILE")
}

/// Adds a property name once.
fn note(names: &mut Vec<String>, name: &str) {
    let name = name.to_ascii_uppercase();
    if !names.contains(&name) {
        names.push(name);
    }
}

/// The lines of a card with folded lines (RFC 6350 3.2) and soft line breaks
/// of quoted-printable values joined.
fn logical_lines(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.replace("\r\n", "\n").split(['\n', '\r']) {
        if let Some(last) = out.last_mut() {
            if last.ends_with('=') && is_quoted_printable(last) {
                last.pop();
                last.push_str(line);
                continue;
            }
            if let Some(rest) = line.strip_prefix([' ', '\t']) {
                last.push_str(rest);
                continue;
            }
        }
        out.push(String::from(line));
    }
    out
}

/// Splits a line at the first colon outside quotes.
fn split_property(line: &str) -> Option<(&str, &str)> {
    let mut quoted = false;
    let at = line.find(|c| {
        quoted ^= c == '"';
        c == ':' && !quoted
    })?;
    Some((&line[..at], &line[at + 1..]))
}

fn is_quoted_printable(line: &str) -> bool {
    let head = split_property(line).map_or(line, |(head, _)| head);
    head.to_ascii_uppercase().contains("QUOTED-PRINTABLE")
}

fn decode_quoted_printable(value: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    let mut rest = value.as_bytes();
    while let [first, tail @ ..] = rest {
        let hex = tail.get(..2).and_then(|h| core::str::from_utf8(h).ok());
        let byte = hex.and_then(|h| u8::from_str_radix(h, 16).ok());
        match byte {
            Some(b) if *first == b'=' => {
                out.push(b);
                rest = &tail[2..];
            }
            _ => {
                out.push(*first);
                rest = tail;
            }
        }
    }
    out
}

/// The kind of number the badge shows: `TYPE=WORK,VOICE`, `type=CELL` or the
/// bare `CELL` of vCard 2.1; CELL when the card names none.
fn tel_kind<'a>(params: impl Iterator<Item = &'a str>) -> &'static str {
    let types: Vec<String> = params
        .map(|p| {
            strip_prefix_ci(p, "type=")
                .unwrap_or(p)
                .to_ascii_uppercase()
        })
        .collect();
    let has = |kind: &&str| {
        let mut names = types.iter().flat_map(|t| t.split(','));
        names.any(|t| t.trim_matches('"') == *kind)
    };
    ["CELL", "WORK", "HOME"]
        .into_iter()
        .find(has)
        .unwrap_or("CELL")
}

/// Line breaks as `\n`, other control characters dropped.
fn single_line(value: &str) -> String {
    let mut out = value.replace("\r\n", "\n").replace('\n', "\\n");
    out.retain(|c| !c.is_control());
    out
}

/// Escapes text for a vCard value (RFC 6350 3.4).
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | ',' | ';') {
            out.push('\\');
        }
        out.push(c);
    }
    single_line(&out)
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(c) => out.push(c),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}

/// A value with its components joined by commas.
fn readable(value: &str) -> String {
    let parts: Vec<String> = split_unescaped(value, ';')
        .into_iter()
        .map(|p| String::from(unescape(p).trim()))
        .filter(|p| !p.is_empty())
        .collect();
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(text: &str) -> (String, Vec<String>) {
        Contact::parse(text).unwrap().to_vcard()
    }

    const IPHONE: &str =
        "BEGIN:VCARD\r\nVERSION:3.0\r\nPRODID:-//Apple Inc.//iPhone OS 17.5//EN\r\n\
        N:M\u{FC}ller;J\u{F6}rg;;Dr.;\r\nFN:Dr. J\u{F6}rg M\u{FC}ller\r\nORG:Beispiel GmbH;\r\n\
        TITLE:Leiter\\, Technik\r\nitem1.EMAIL;type=INTERNET;type=pref:joerg@example.org\r\n\
        item1.X-ABLabel:_$!<Other>!$_\r\nTEL;type=CELL;type=VOICE;type=pref:+49 170 1234567\r\n\
        TEL;type=WORK;type=VOICE:+49 30 123456\r\n\
        item2.ADR;type=WORK;type=pref:;;Hauptstr. 1;Berlin;;10115;Deutschland\r\n\
        item3.URL;type=pref:https\\://example.org\r\n\
        PHOTO;ENCODING=b;TYPE=JPEG:/9j/4AAQSkZJRgABAQAAAQABAAD/\r\n 4QBMRXhpZgAA\r\n\
        BDAY:1980-01-01\r\nEND:VCARD\r\n";

    #[test]
    fn iphone_card() {
        let (text, left_out) = card(IPHONE);
        assert_eq!(
            text,
            "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Dr. J\u{F6}rg M\u{FC}ller\r\n\
             N:M\u{FC}ller;J\u{F6}rg;;Dr.;\r\nORG:Beispiel GmbH;\r\n\
             TEL;TYPE=CELL:+49 170 1234567\r\nTEL;TYPE=WORK:+49 30 123456\r\n\
             EMAIL:joerg@example.org\r\nURL:https://example.org\r\n\
             TITLE:Leiter\\, Technik\r\n\
             ADR:;;Hauptstr. 1;Berlin;;10115;Deutschland\r\nEND:VCARD\r\n"
        );
        assert_eq!(left_out, ["X-ABLABEL", "PHOTO", "BDAY"]);
        let lines = Contact::parse(IPHONE).unwrap().lines();
        assert_eq!(lines[0], ("f_name", "Dr. J\u{F6}rg M\u{FC}ller".into()));
        assert_eq!(lines[1], ("f_org", "Beispiel GmbH".into()));
        for line in [
            ("f_title", "Leiter, Technik"),
            ("f_url", "https://example.org"),
            ("f_address", "Hauptstr. 1, Berlin, 10115, Deutschland"),
        ] {
            assert!(lines.contains(&(line.0, line.1.into())), "{:?}", line);
        }
    }

    #[test]
    fn android_card() {
        let (text, left_out) = card(
            "BEGIN:VCARD\nVERSION:3.0\nN:Doe;Jane;;;\nFN:Jane Doe\nTEL;TYPE=CELL:+1-555-0100\n\
             EMAIL;TYPE=HOME:jane@example.org\nEND:VCARD",
        );
        assert_eq!(
            text,
            "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Jane Doe\r\nN:Doe;Jane;;;\r\n\
             TEL;TYPE=CELL:+1-555-0100\r\nEMAIL:jane@example.org\r\nEND:VCARD\r\n"
        );
        assert!(left_out.is_empty());
    }

    /// Fictional person, as a GM6x with UTF-8 output sent it.
    const SCANNED: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:M\u{FC}ller;J\u{F6}rg;;;\r\n\
        FN:J\u{F6}rg M\u{FC}ller\r\nORG:Pr\u{FC}fstelle S\u{FC}\u{DF}waren\r\nTITLE:Tester\r\n\
        TEL;TYPE=CELL:+49 170 0000000\r\nEMAIL:test@example.org\r\n\
        URL:https://example.org/\u{E4}\r\nEND:VCARD\r\n";

    #[test]
    fn scanned_frame_to_card() {
        use crate::collect::{Collector, Event};
        use crate::scan::{classify, Scan};
        assert_eq!(SCANNED.len(), 0xC8);
        let mut c = Collector::new();
        c.feed(&[b"\x04\x00\xC8", SCANNED.as_bytes()].concat(), 0);
        let Some(Event::Scan(bytes)) = c.poll(0) else {
            panic!("no scan");
        };
        let Scan::Text(text) = classify(&bytes) else {
            panic!("no text");
        };
        let (text, left_out) = card(&text);
        assert!(text.contains("FN:J\u{F6}rg M\u{FC}ller\r\n"));
        assert!(text.contains("ORG:Pr\u{FC}fstelle S\u{FC}\u{DF}waren\r\n"));
        assert!(text.contains("URL:https://example.org/\u{E4}\r\n"));
        assert!(left_out.is_empty());
    }

    #[test]
    fn version_2_1_quoted_printable() {
        let (text, _) = card(
            "BEGIN:VCARD\r\nVERSION:2.1\r\n\
             N;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:M=C3=BCller;J=C3=\r\n=B6rg;;;\r\n\
             TEL;WORK;VOICE:030 1\r\nTEL:0170 2\r\n\
             NOTE;ENCODING=QUOTED-PRINTABLE:a=0D=0Ab=3Dc\r\nEND:VCARD\r\n",
        );
        assert_eq!(
            text,
            "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:J\u{F6}rg M\u{FC}ller\r\n\
             N:M\u{FC}ller;J\u{F6}rg;;;\r\nTEL;TYPE=WORK:030 1\r\nTEL;TYPE=CELL:0170 2\r\n\
             NOTE:a\\nb=c\r\nEND:VCARD\r\n"
        );
    }

    #[test]
    fn version_4_0_with_folding_and_uri_number() {
        let (text, _) = card(
            "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Ada Love\r\n lace\r\n\
             TEL;VALUE=uri;TYPE=\"voice,home\":tel:+44-1\r\n\
             EMAIL;LABEL=\"a:b\":ada@example.org\r\nEND:VCARD\r\n",
        );
        assert_eq!(
            text,
            "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Ada Lovelace\r\nTEL;TYPE=HOME:+44-1\r\n\
             EMAIL:ada@example.org\r\nEND:VCARD\r\n"
        );
    }

    #[test]
    fn mecard() {
        let (text, left_out) = card(
            r"MECARD:N:Doe,John;TEL:13035551212;EMAIL:john@example.org;ADR:1 Main St, Town;URL:http\://example.org;ORG:A\;B;BDAY:19700310;;",
        );
        assert_eq!(
            text,
            "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:John Doe\r\nN:Doe;John;;;\r\nORG:A\\;B\r\n\
             TEL;TYPE=CELL:13035551212\r\nEMAIL:john@example.org\r\nURL:http://example.org\r\n\
             ADR:;;1 Main St\\, Town;;;;\r\nEND:VCARD\r\n"
        );
        assert_eq!(left_out, ["BDAY"]);
        assert_eq!(Contact::parse("MECARD:N:Cher;;").unwrap().name(), "Cher");
    }

    #[test]
    fn full_card_drops_the_least_important() {
        let text = format!(
            "BEGIN:VCARD\nVERSION:3.0\nNOTE:{}\nFN:{}\nTEL:1\nEND:VCARD",
            "n".repeat(700),
            "f".repeat(700)
        );
        let (card, left_out) = card(&text);
        assert!(card.len() <= CARD_MAX);
        assert!(card.contains(&format!("FN:{}\r\n", "f".repeat(NAME_MAX))));
        assert!(card.contains("TEL;TYPE=CELL:1\r\n"));
        assert_eq!(left_out, ["NOTE"]);
    }

    #[test]
    fn name_falls_back() {
        let name = |t: &str| Contact::parse(t).map(|c| c.name());
        let org = "BEGIN:VCARD\nORG:Acme;Lab\nTEL:1\nEND:VCARD";
        assert_eq!(name(org).as_deref(), Some("Acme, Lab"));
        assert_eq!(name("BEGIN:VCARD\nTEL:1\nEND:VCARD").as_deref(), Some("1"));
        assert_eq!(name("BEGIN:VCARD\nN:;;;;\nEND:VCARD"), None);
        assert_eq!(name("BEGIN:VCARD"), None);
        assert_eq!(name("hello"), None);
    }

    #[test]
    fn only_the_first_card_counts() {
        let two = "BEGIN:VCARD\nFN:A\nEND:VCARD\nBEGIN:VCARD\nFN:B\nTEL:2\nEND:VCARD";
        let (text, _) = card(two);
        assert_eq!(text, "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:A\r\nEND:VCARD\r\n");
    }
}
