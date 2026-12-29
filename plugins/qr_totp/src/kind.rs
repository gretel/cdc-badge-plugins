//! \file
//! \brief What the text of a code is, its one-line title and the part of it
//!        that may be stored. Pure, host-testable.

use crate::contact::Contact;
use crate::scan::find_ci;
use alloc::string::String;
use alloc::vec::Vec;

/// Longest title in characters.
const TITLE_MAX: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Url,
    Wifi,
    Contact,
    Geo,
    Phone,
    Mail,
    Sms,
    Event,
    Text,
}

/// Prefixes in lower case and the kind they stand for.
const PREFIXES: [(&str, Kind); 14] = [
    ("http://", Kind::Url),
    ("https://", Kind::Url),
    ("www.", Kind::Url),
    ("wifi:", Kind::Wifi),
    ("begin:vcard", Kind::Contact),
    ("mecard:", Kind::Contact),
    ("geo:", Kind::Geo),
    ("tel:", Kind::Phone),
    ("mailto:", Kind::Mail),
    ("matmsg:", Kind::Mail),
    ("smsto:", Kind::Sms),
    ("sms:", Kind::Sms),
    ("begin:vevent", Kind::Event),
    ("begin:vcalendar", Kind::Event),
];

impl Kind {
    pub fn of(text: &str) -> Self {
        PREFIXES
            .iter()
            .find(|(p, _)| strip_prefix_ci(text, p).is_some())
            .map_or(Kind::Text, |(_, k)| *k)
    }

    /// Key of the kind's name in the i18n table.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Url => "k_url",
            Kind::Wifi => "k_wifi",
            Kind::Contact => "k_contact",
            Kind::Geo => "k_geo",
            Kind::Phone => "k_phone",
            Kind::Mail => "k_mail",
            Kind::Sms => "k_sms",
            Kind::Event => "k_event",
            Kind::Text => "k_text",
        }
    }
}

/// `text` without `prefix`, ASCII case ignored.
pub fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// Splits at every `sep` without a backslash in front.
pub fn split_unescaped(text: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == sep {
            out.push(&text[start..i]);
            start = i + c.len_utf8();
        }
    }
    out.push(&text[start..]);
    out
}

/// Drops the backslash of each escaped character.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        out.extend(if c == '\\' { chars.next() } else { Some(c) });
    }
    out
}

/// The `KEY:value;` fields of a `WIFI:` or `MECARD:` code, without the scheme.
pub fn fields(body: &str) -> Vec<(&str, String)> {
    split_unescaped(body, ';')
        .into_iter()
        .filter_map(|f| f.split_once(':'))
        .map(|(k, v)| (k.trim(), unescape(v)))
        .filter(|(_, v)| !v.is_empty())
        .collect()
}

/// Network data of a `WIFI:` code.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Wifi {
    pub ssid: String,
    pub security: String,
    pub password: String,
}

impl Wifi {
    pub fn parse(text: &str) -> Option<Self> {
        let mut wifi = Wifi::default();
        for (key, value) in fields(strip_prefix_ci(text, "wifi:")?) {
            match key {
                "S" | "s" => wifi.ssid = value,
                "T" | "t" => wifi.security = value,
                "P" | "p" => wifi.password = value,
                _ => {}
            }
        }
        Some(wifi)
    }

    /// The network needs a password and the text does not hold it.
    pub fn lacks_password(&self) -> bool {
        self.password.is_empty()
            && !self.security.is_empty()
            && !self.security.eq_ignore_ascii_case("nopass")
    }
}

/// The part of `text` that may go to flash: a `WIFI:` code without its
/// password, nothing of a text that carries a 2FA secret.
pub fn stored_text(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    if find_ci(bytes, b"otpauth").is_some() || find_ci(bytes, b"secret=").is_some() {
        return None;
    }
    if Kind::of(text) != Kind::Wifi {
        return Some(String::from(text));
    }
    let (scheme, body) = text.split_at("wifi:".len());
    let kept: Vec<&str> = split_unescaped(body, ';')
        .into_iter()
        .filter(|f| {
            f.split_once(':')
                .is_none_or(|(key, _)| !key.trim().eq_ignore_ascii_case("p"))
        })
        .collect();
    Some([scheme, &kept.join(";")].concat())
}

/// One line that tells the code from others; never shows a WiFi password.
pub fn title(text: &str) -> String {
    let line = match Kind::of(text) {
        Kind::Wifi => Wifi::parse(text).map(|w| w.ssid),
        Kind::Contact => Contact::parse(text).map(|c| c.name()),
        Kind::Event => text
            .lines()
            .find_map(|l| strip_prefix_ci(l, "summary:"))
            .map(String::from),
        Kind::Text => None,
        _ => PREFIXES
            .iter()
            .filter(|(p, _)| *p != "www.")
            .find_map(|(p, _)| strip_prefix_ci(text, p))
            .map(String::from),
    };
    one_line(line.as_deref().unwrap_or(text))
}

/// The first [`TITLE_MAX`] characters with line breaks shown as spaces.
fn one_line(text: &str) -> String {
    text.trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(TITLE_MAX)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIFI: &str = r"WIFI:T:WPA;S:Caf\;e;P:pa\;ss\\w;H:false;;";

    #[test]
    fn kinds() {
        for (text, kind) in [
            ("https://example.org", Kind::Url),
            ("HTTP://EXAMPLE.ORG", Kind::Url),
            ("www.example.org", Kind::Url),
            (WIFI, Kind::Wifi),
            ("BEGIN:VCARD\r\n", Kind::Contact),
            ("MECARD:N:A;;", Kind::Contact),
            ("geo:52.5,13.4", Kind::Geo),
            ("tel:+49123", Kind::Phone),
            ("mailto:a@b.c", Kind::Mail),
            ("SMSTO:123:hi", Kind::Sms),
            ("BEGIN:VEVENT\nSUMMARY:Talk", Kind::Event),
            ("httpx", Kind::Text),
            ("ääääääää", Kind::Text),
            ("", Kind::Text),
        ] {
            assert_eq!(Kind::of(text), kind, "{}", text);
        }
    }

    #[test]
    fn titles() {
        assert_eq!(title("https://example.org/a"), "example.org/a");
        assert_eq!(title("www.example.org"), "www.example.org");
        assert_eq!(title(WIFI), "Caf;e");
        assert_eq!(title("MECARD:N:Doe,Jane;;"), "Jane Doe");
        assert_eq!(title("BEGIN:VEVENT\r\nSUMMARY:Talk\r\n"), "Talk");
        assert_eq!(title("a\r\nb"), "a  b");
        assert_eq!(title(&"ü".repeat(200)).chars().count(), TITLE_MAX);
    }

    #[test]
    fn wifi_fields() {
        let w = Wifi::parse(WIFI).unwrap();
        assert_eq!(w.ssid, "Caf;e");
        assert_eq!(w.password, r"pa;ss\w");
        assert!(!w.lacks_password());
        for open in ["WIFI:T:nopass;S:open;;", "WIFI:S:open;;"] {
            assert!(!Wifi::parse(open).unwrap().lacks_password());
        }
    }

    #[test]
    fn wifi_password_is_not_stored() {
        let stored = stored_text(WIFI).unwrap();
        assert_eq!(stored, r"WIFI:T:WPA;S:Caf\;e;H:false;;");
        assert!(Wifi::parse(&stored).unwrap().lacks_password());
        assert_eq!(stored_text(&stored), Some(stored));
        assert_eq!(stored_text("wifi:p:x;S:a;;").unwrap(), "wifi:S:a;;");
        assert_eq!(stored_text("WIFI:S:a; P :x;;").unwrap(), "WIFI:S:a;;");
    }

    #[test]
    fn secrets_are_not_stored() {
        assert_eq!(stored_text("https://a.b/?Secret=JBSWY3DP"), None);
        assert_eq!(stored_text("xotpauth-migration://offline?data=A"), None);
        assert_eq!(stored_text("hello").unwrap(), "hello");
    }
}
