//! \file
//! \brief A pass: read from a `.pkpass` archive or from the bare `pass.json` in
//!        which the wallet stores a scanned code.

use crate::code::Format;
use crate::{strings, zip};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use serde_json::{json, Map, Value};

/// Largest `pass.json` and `pass.strings`, unpacked.
const TEXT_FILE_MAX: usize = 64 * 1024;
const PASS_FILE: &[u8] = b"pass.json";
/// Name of the text file behind the folder of its language.
const STRINGS_FILE: &str = ".lproj/pass.strings";
const FALLBACK_LANG: &str = "en";
const ZIP_START: &[u8] = b"PK";
const UTF8_MARK: &[u8] = b"\xEF\xBB\xBF";
const STYLES: [&str; 5] = [
    "eventTicket",
    "boardingPass",
    "coupon",
    "storeCard",
    "generic",
];

/// Label and value.
pub type Field = (String, String);

/// The code of a pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    pub format: Format,
    pub data: Vec<u8>,
    /// Content to read, empty when it is no text.
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pass {
    pub name: String,
    /// Who issued it, empty when unknown.
    pub issuer: String,
    pub code: Option<Code>,
    /// Every field, in the order of the pass: front, then back.
    pub fields: Vec<Field>,
    /// The fields for the front of the card besides the name.
    pub highlights: Vec<Field>,
    /// Date and time, empty when it does not expire.
    pub expires: String,
    /// The same as Unix time.
    pub expires_at: Option<i64>,
}

/// Reads `file`, with the texts of language `lang` ("de") if the pass has them.
/// UTC times move by `utc_offset` seconds.
/// `None` when it is no readable pass.
pub fn load(file: &[u8], lang: &str, utc_offset: i32) -> Option<Pass> {
    if !file.starts_with(ZIP_START) {
        let reader = Reader {
            texts: Vec::new(),
            utc_offset,
        };
        return (file.len() <= TEXT_FILE_MAX).then(|| reader.pass(file))?;
    }
    let json = zip::read(file, |name| name == PASS_FILE, TEXT_FILE_MAX)?;
    Reader {
        texts: texts(file, lang),
        utc_offset,
    }
    .pass(&json)
}

/// Type and text of a code another plugin sends: the `format` of a pass, a
/// line feed, the text. `None` for an unknown type or no text.
pub fn parse_scan(payload: &str) -> Option<(Format, &str)> {
    let (format, text) = payload.split_once('\n')?;
    let format = Format::parse(format)?;
    (!text.is_empty()).then_some((format, text))
}

/// The file that stores the scanned code `text` as a pass called `name`.
pub fn from_scan(name: &str, format: Format, text: &str) -> String {
    json!({
        "formatVersion": 1,
        "description": name,
        "barcodes": [{
            "format": format.name(),
            "message": text,
            "messageEncoding": "utf-8",
        }],
    })
    .to_string()
}

/// Texts of the pass in `lang`, else in English, else in any language.
fn texts(archive: &[u8], lang: &str) -> Vec<(String, String)> {
    let of = |lang: &str| {
        let file = format!("{lang}{STRINGS_FILE}");
        zip::read(archive, |name| name == file.as_bytes(), TEXT_FILE_MAX)
    };
    let any = || {
        let is_strings = |name: &[u8]| name.ends_with(STRINGS_FILE.as_bytes());
        zip::read(archive, is_strings, TEXT_FILE_MAX)
    };
    let file = of(lang).or_else(|| of(FALLBACK_LANG)).or_else(any);
    file.map(|f| strings::parse(&f)).unwrap_or_default()
}

/// The groups of fields of a pass.
#[derive(Default)]
struct Groups {
    header: Vec<Field>,
    primary: Vec<Field>,
    secondary: Vec<Field>,
    auxiliary: Vec<Field>,
    back: Vec<Field>,
}

struct Reader {
    /// Key and translation.
    texts: Vec<(String, String)>,
    utc_offset: i32,
}

impl Reader {
    fn pass(&self, json: &[u8]) -> Option<Pass> {
        let json = json.strip_prefix(UTF8_MARK).unwrap_or(json);
        let root: Value = serde_json::from_slice(json).ok()?;
        let root = root.as_object()?;
        let style = STYLES
            .iter()
            .find_map(|s| Some((*s, root.get(*s)?.as_object()?)));
        let groups = style.map(|(_, body)| self.groups(body)).unwrap_or_default();
        let text = |key| self.text(root.get(key));
        let issuer = text("organizationName");
        let primary = |i: usize| groups.primary.get(i).map_or("", |(_, value)| value);
        let title = match style {
            Some(("eventTicket", _)) => primary(0).to_string(),
            Some(("boardingPass", _)) if groups.primary.len() > 1 => {
                format!("{} - {}", primary(0), primary(1))
            }
            _ => String::new(),
        };
        let name = [title, text("logoText"), issuer.clone(), text("description")]
            .into_iter()
            .find(|name| !name.is_empty())
            .unwrap_or_default();
        let expires = date_time(&text("expirationDate"), self.utc_offset);
        let (expires, expires_at) = expires.unzip();
        let highlights = [&groups.header, &groups.auxiliary, &groups.secondary];
        Some(Pass {
            name,
            issuer,
            code: code(root),
            expires_at,
            highlights: highlights.into_iter().flatten().cloned().collect(),
            expires: expires.unwrap_or_default(),
            fields: [
                groups.header,
                groups.primary,
                groups.secondary,
                groups.auxiliary,
                groups.back,
            ]
            .concat(),
        })
    }

    fn groups(&self, style: &Map<String, Value>) -> Groups {
        let group = |key| {
            let fields = style.get(key).and_then(Value::as_array);
            let fields = fields.map(Vec::as_slice).unwrap_or_default();
            fields.iter().filter_map(|f| self.field(f)).collect()
        };
        Groups {
            header: group("headerFields"),
            primary: group("primaryFields"),
            secondary: group("secondaryFields"),
            auxiliary: group("auxiliaryFields"),
            back: group("backFields"),
        }
    }

    /// `None` for a field without a value.
    fn field(&self, field: &Value) -> Option<Field> {
        let mut value = match field.get("value")? {
            Value::Number(n) => n.to_string(),
            text => self.text(Some(text)),
        };
        if value.is_empty() {
            return None;
        }
        if let Some((date, _)) = date_time(&value, self.utc_offset) {
            value = date;
        }
        if let Some(currency) = field.get("currencyCode").and_then(Value::as_str) {
            value = format!("{value} {currency}");
        }
        Some((self.text(field.get("label")), value))
    }

    /// The translated text without control characters, empty for anything that
    /// is no text.
    fn text(&self, value: Option<&Value>) -> String {
        let key = value.and_then(Value::as_str).unwrap_or_default();
        let translated = self.texts.iter().find(|(k, _)| k == key);
        let text = translated.map_or(key, |(_, text)| text).trim();
        text.chars().filter(|c| !is_unreadable(*c)).collect()
    }
}

const DAY: i64 = 24 * 60 * 60;

/// `2026-12-30T16:00:00+01:00` as `2026-12-30 16:00` and Unix time. The text
/// keeps the time at the place of the pass; a UTC time is moved by
/// `utc_offset` seconds, and a time without a zone counts as one there. `None`
/// for any other text.
fn date_time(text: &str, utc_offset: i32) -> Option<(String, i64)> {
    const SHAPE: &[u8] = b"0000-00-00T00:00";
    let fits = |(c, shape): (&u8, &u8)| match shape {
        b'0' => c.is_ascii_digit(),
        sign => c == sign,
    };
    let start = text.as_bytes().get(..SHAPE.len())?;
    if !start.iter().zip(SHAPE).all(fits) {
        return None;
    }
    let number = |at: usize, len: usize| text[at..at + len].parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 2)?, number(8, 2)?);
    let (hour, minute) = (number(11, 2)?, number(14, 2)?);
    let valid = (1..=12).contains(&month) && (1..=31).contains(&day) && hour < 24 && minute < 60;
    if !valid {
        return None;
    }
    let seconds = |c: char| c.is_ascii_digit() || c == ':' || c == '.';
    let zone = text[SHAPE.len()..].trim_start_matches(seconds);
    let offset = match zone.as_bytes() {
        [] => i64::from(utc_offset),
        b"Z" => 0,
        [sign @ (b'+' | b'-'), rest @ ..] => {
            let digit = |i: usize| rest.get(i).filter(|c| c.is_ascii_digit()).map(|c| c - b'0');
            let minutes = if rest.get(2) == Some(&b':') { 3 } else { 2 };
            let pair = |i| Some(i64::from(digit(i)? * 10 + digit(i + 1)?));
            let offset = pair(0)? * 3600 + pair(minutes)? * 60;
            if *sign == b'-' {
                -offset
            } else {
                offset
            }
        }
        _ => return None,
    };
    let unix = days(year, month, day) * DAY + hour * 3600 + minute * 60 - offset;
    let shown = if zone == "Z" {
        local_text(unix + i64::from(utc_offset))
    } else {
        text[..SHAPE.len()].replace('T', " ")
    };
    Some((shown, unix))
}

/// Days from 1970-01-01 to a date of the Gregorian calendar. Years begin in
/// March here, so the leap day is the last one.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    365 * year + year / 4 - year / 100 + year / 400 + day_of_year - 719_468
}

/// `seconds` since 1970 as `2026-12-30 16:00`.
fn local_text(seconds: i64) -> String {
    let date = seconds.div_euclid(DAY);
    let minutes = seconds.rem_euclid(DAY) / 60;
    // The estimate is at most one year too high.
    let mut year = 1970 + date.div_euclid(365);
    while days(year, 1, 1) > date {
        year -= 1;
    }
    let month = (1..=12)
        .rev()
        .find(|m| days(year, *m, 1) <= date)
        .unwrap_or(1);
    let day = date - days(year, month, 1) + 1;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        minutes / 60,
        minutes % 60
    )
}

/// The first code of a type the wallet can show.
fn code(root: &Map<String, Value>) -> Option<Code> {
    let list = root.get("barcodes").and_then(Value::as_array);
    let list = list.map(Vec::as_slice).unwrap_or_default();
    list.iter().chain(root.get("barcode")).find_map(|entry| {
        let get = |key| entry.get(key).and_then(Value::as_str);
        let format = Format::parse(get("format")?)?;
        let message = get("message").filter(|m| !m.is_empty())?;
        let readable = |t: &&str| !t.is_empty() && !t.contains(is_unreadable);
        let text = get("altText").filter(readable);
        let text = text.or(Some(message).filter(readable));
        Some(Code {
            format,
            data: bytes(message, get("messageEncoding").unwrap_or_default()),
            text: text.unwrap_or_default().to_string(),
        })
    })
}

fn is_unreadable(c: char) -> bool {
    c.is_control() && !matches!(c, '\n' | '\r' | '\t')
}

/// The bytes of `message`: Latin-1 unless the pass asks for UTF-8 or a
/// character has no place in Latin-1.
fn bytes(message: &str, encoding: &str) -> Vec<u8> {
    let latin1 = || message.chars().map(|c| u8::try_from(u32::from(c)).ok());
    if encoding.eq_ignore_ascii_case("utf-8") {
        return message.as_bytes().to_vec();
    }
    latin1()
        .collect::<Option<_>>()
        .unwrap_or_else(|| message.as_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zip::testing::archive;

    const EVENT: &str = r#"{
        "formatVersion": 1, "description": "Ticket", "organizationName": "Example Org",
        "eventTicket": {
            "backFields": [{"key": "mail", "label": "MAIL", "value": "a@example.org"}],
            "headerFields": [{"key": "row", "label": "Row", "value": 7}],
            "primaryFields": [{"key": "e", "label": "Event", "value": "Big Event"}],
            "secondaryFields": [{"key": "p", "label": "Product", "value": "Standard"}],
            "auxiliaryFields": [
                {"key": "f", "label": "From", "value": "2026-12-27T10:00+01:00", "dateStyle": "PKDateStyleShort"},
                {"key": "c", "label": "Price", "value": 12.5, "currencyCode": "EUR"}]
        },
        "barcode": {"format": "PKBarcodeFormatQR", "message": "abc123", "messageEncoding": "iso-8859-1"},
        "expirationDate": "2026-12-30T16:00:00+01:00"
    }"#;

    fn pair(label: &str, value: &str) -> Field {
        (label.into(), value.into())
    }

    fn with_barcode(barcode: &str) -> Option<Code> {
        let json = format!(r#"{{"description": "x", {barcode}}}"#);
        load(json.as_bytes(), "en", 0).unwrap().code
    }

    #[test]
    fn event_ticket() {
        let pass = load(&archive(&[("pass.json", EVENT.as_bytes())], true), "en", 0).unwrap();
        assert_eq!(pass.name, "Big Event");
        assert_eq!(pass.issuer, "Example Org");
        let code = pass.code.unwrap();
        assert_eq!(
            (code.format, code.data.as_slice()),
            (Format::Qr, &b"abc123"[..])
        );
        assert_eq!(code.text, "abc123");
        assert_eq!(pass.expires, "2026-12-30 16:00");
        // 15:00 UTC.
        assert_eq!(pass.expires_at, Some(1_798_642_800));
        assert_eq!(
            pass.fields,
            [
                pair("Row", "7"),
                pair("Event", "Big Event"),
                pair("Product", "Standard"),
                pair("From", "2026-12-27 10:00"),
                pair("Price", "12.5 EUR"),
                pair("MAIL", "a@example.org"),
            ]
        );
        assert_eq!(
            pass.highlights,
            [
                pair("Row", "7"),
                pair("From", "2026-12-27 10:00"),
                pair("Price", "12.5 EUR"),
                pair("Product", "Standard"),
            ]
        );
    }

    #[test]
    fn boarding_pass_is_named_after_its_route() {
        let json = br#"{"organizationName": "Air", "boardingPass": {"primaryFields": [
            {"key": "a", "label": "Frankfurt", "value": "FRA"},
            {"key": "b", "label": "Munich", "value": "MUC"}]}}"#;
        assert_eq!(load(json, "en", 0).unwrap().name, "FRA - MUC");
    }

    #[test]
    fn name_of_other_passes() {
        let name = |json: &str| load(json.as_bytes(), "en", 0).unwrap().name;
        let store = r#""storeCard": {"primaryFields": [{"key": "b", "value": "12 points"}]}"#;
        assert_eq!(
            name(&format!(
                r#"{{"logoText": "Shop", "organizationName": "Org", {store}}}"#
            )),
            "Shop"
        );
        assert_eq!(
            name(&format!(
                r#"{{"logoText": "", "organizationName": "Org", {store}}}"#
            )),
            "Org"
        );
        assert_eq!(name(r#"{"description": "Text"}"#), "Text");
        assert_eq!(name("{}"), "");
    }

    #[test]
    fn barcodes_win_over_barcode() {
        let code = with_barcode(
            r#""barcode": {"format": "PKBarcodeFormatQR", "message": "old"},
               "barcodes": [{"format": "PKBarcodeFormatNew", "message": "?"},
                            {"format": "PKBarcodeFormatAztec", "message": "new"}]"#,
        )
        .unwrap();
        assert_eq!((code.format, code.text.as_str()), (Format::Aztec, "new"));
        let code = with_barcode(
            r#""barcodes": [], "barcode": {"format": "PKBarcodeFormatPDF417", "message": "old"}"#,
        );
        assert_eq!(code.unwrap().format, Format::Pdf417);
        assert_eq!(with_barcode(r#""barcodes": 5"#), None);
    }

    #[test]
    fn message_bytes_follow_the_encoding() {
        let data = |encoding: &str, message: &str| {
            with_barcode(&format!(
                r#""barcode": {{"format": "PKBarcodeFormatAztec", "message": "{message}" {encoding}}}"#
            ))
            .unwrap()
        };
        let latin = data(r#", "messageEncoding": "iso-8859-1""#, r"\u00e9\u0000");
        assert_eq!(latin.data, [0xE9, 0x00]);
        assert_eq!(latin.text, "");
        assert_eq!(data("", r"\u00e9").data, [0xE9]);
        assert_eq!(
            data(r#", "messageEncoding": "UTF-8""#, r"\u00e9").data,
            [0xC3, 0xA9]
        );
        assert_eq!(data("", r"\u20ac").data, "\u{20ac}".as_bytes());
    }

    #[test]
    fn alt_text_is_what_people_read() {
        let code = with_barcode(
            r#""barcode": {"format": "PKBarcodeFormatQR", "message": "m", "altText": "No. 5"}"#,
        );
        assert_eq!(code.unwrap().text, "No. 5");
    }

    #[test]
    fn texts_in_the_language_of_the_badge() {
        let json = br#"{"logoText": "NAME", "generic": {"backFields": [
            {"key": "a", "label": "L", "value": "V"}]}}"#;
        let files: [(&str, &[u8]); 3] = [
            ("pass.json", json),
            (
                "en.lproj/pass.strings",
                br#""NAME" = "Card"; "L" = "Seat"; "V" = "left";"#,
            ),
            (
                "de.lproj/pass.strings",
                br#""NAME" = "Karte"; "L" = "Platz"; "V" = "links";"#,
            ),
        ];
        let field = |zip: &[u8], lang| {
            let pass = load(zip, lang, 0).unwrap();
            (pass.name, pass.fields[0].clone())
        };
        let all = archive(&files, true);
        assert_eq!(field(&all, "de"), ("Karte".into(), pair("Platz", "links")));
        assert_eq!(field(&all, "fr"), ("Card".into(), pair("Seat", "left")));
        let german = archive(&[files[0], files[2]], true);
        assert_eq!(field(&german, "en").0, "Karte");
    }

    #[test]
    fn unreadable_files() {
        for file in [&b""[..], b"PK", b"no pass", b"[1]", b"{\"a\":", b"\xff\xfe"] {
            assert_eq!(load(file, "en", 0), None);
        }
        assert_eq!(
            load(&archive(&[("other.json", b"{}")], true), "en", 0),
            None
        );
        let zip = archive(&[("pass.json", EVENT.as_bytes())], true);
        for end in 0..zip.len() {
            assert_eq!(load(&zip[..end], "en", 0), None);
        }
    }

    #[test]
    fn wrong_types_are_left_out() {
        let json = br#"{"logoText": 5, "description": "d", "generic": {"primaryFields": {},
            "backFields": [3, {"key": "a"}, {"key": "b", "value": null}, {"key": "c", "value": "ok"}]}}"#;
        let pass = load(json, "en", 0).unwrap();
        assert_eq!(
            (pass.name.as_str(), pass.fields),
            ("d", vec![pair("", "ok")])
        );
    }

    #[test]
    fn a_sent_code_names_its_type() {
        let sent = "PKBarcodeFormatCode128\n4006381333931";
        assert_eq!(parse_scan(sent), Some((Format::Code128, "4006381333931")));
        assert_eq!(
            parse_scan("PKBarcodeFormatQR\na\nb"),
            Some((Format::Qr, "a\nb"))
        );
        for bad in [
            "",
            "text",
            "PKBarcodeFormatQR",
            "PKBarcodeFormatQR\n",
            "Other\nx",
        ] {
            assert_eq!(parse_scan(bad), None);
        }
    }

    #[test]
    fn a_stored_scan_is_a_pass() {
        let text = "WIFI:S:\"a\\b\";;\n\u{fc}";
        let pass = load(
            from_scan("Caf\u{e9} \"1\"", Format::Pdf417, text).as_bytes(),
            "en",
            0,
        )
        .unwrap();
        assert_eq!(pass.name, "Caf\u{e9} \"1\"");
        let code = pass.code.unwrap();
        assert_eq!(
            (code.format, code.data.as_slice()),
            (Format::Pdf417, text.as_bytes())
        );
        assert_eq!(code.text, text);
    }

    #[test]
    fn a_large_bare_file_is_no_pass() {
        let nested = format!(r#"{{"a": [{}[]]}}"#, "[],".repeat(100_000));
        assert_eq!(load(nested.as_bytes(), "en", 0), None);
    }

    #[test]
    fn control_characters_are_dropped() {
        let json = br#"{"logoText": "A\u0000B\u0007", "generic": {"backFields": [
            {"key": "a", "label": "L\u0000", "value": "one\ntwo\u0000"}]}}"#;
        let pass = load(json, "en", 0).unwrap();
        assert_eq!(pass.name, "AB");
        assert_eq!(pass.fields, [pair("L", "one\ntwo")]);
    }

    #[test]
    fn times_and_their_zones() {
        const HOUR: i32 = 3600;
        let expires = |date: &str| {
            let json = format!(r#"{{"expirationDate": "{date}"}}"#);
            let pass = load(json.as_bytes(), "en", HOUR).unwrap();
            (pass.expires, pass.expires_at)
        };
        let at = Some(1_798_642_800);
        // UTC reads in the time zone of the badge, any other time as written.
        for date in [
            "2026-12-30T15:00Z",
            "2026-12-30T15:00:00Z",
            "2026-12-30T15:00:00.000Z",
        ] {
            assert_eq!(expires(date), ("2026-12-30 16:00".into(), at), "{date}");
        }
        assert_eq!(
            expires("2026-12-30T10:00:00-05:00"),
            ("2026-12-30 10:00".into(), at)
        );
        assert_eq!(expires("2026-12-30T16:00"), ("2026-12-30 16:00".into(), at));
        assert_eq!(expires("2027-12-31T23:30Z").0, "2028-01-01 00:30");
        assert_eq!(expires("2028-02-28T23:30Z").0, "2028-02-29 00:30");
        assert_eq!(expires("2026-99-99T15:00Z"), (String::new(), None));
        assert_eq!(expires("soon"), (String::new(), None));
    }
}
