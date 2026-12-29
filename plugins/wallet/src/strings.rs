//! \file
//! \brief The texts of a pass in one language: `pass.strings` files with lines
//!        like `"key" = "text";`.

use alloc::string::String;
use alloc::vec::Vec;
use core::str::Chars;

/// Key and text of each entry. Takes UTF-8, and UTF-16 with a byte order mark.
pub fn parse(file: &[u8]) -> Vec<(String, String)> {
    let text = decode(file);
    let mut rest = text.chars();
    let mut out = Vec::new();
    while let Some(key) = quoted(&mut rest) {
        let Some(value) = quoted(&mut rest) else {
            break;
        };
        out.push((key, value));
    }
    out
}

fn decode(file: &[u8]) -> String {
    let utf16 = |body: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = body.as_chunks().0.iter().map(|c| unit(*c)).collect();
        String::from_utf16_lossy(&units)
    };
    match file {
        [0xFF, 0xFE, body @ ..] => utf16(body, u16::from_le_bytes),
        [0xFE, 0xFF, body @ ..] => utf16(body, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, body @ ..] | body => String::from_utf8_lossy(body).into_owned(),
    }
}

/// The next text in quotes, skipping comments and signs before it. `None` at
/// the end of the file, also when the closing quote is missing.
fn quoted(rest: &mut Chars) -> Option<String> {
    loop {
        match rest.next()? {
            '"' => break,
            '/' => match rest.next()? {
                '/' => while rest.next()? != '\n' {},
                '*' => {
                    let end = rest.as_str().find("*/")?;
                    *rest = rest.as_str()[end + 2..].chars();
                }
                _ => {}
            },
            _ => {}
        }
    }
    let mut out = String::new();
    loop {
        match rest.next()? {
            '"' => return Some(out),
            '\\' => out.push(match rest.next()? {
                'n' => '\n',
                't' => '\t',
                other => other,
            }),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str =
        "/* Texts */\n\"gate\" = \"T\u{fc}r \\\"A\\\"\";\n// more\n\"two\"=\"a\\nb\\\\\" ;\n";

    fn check(file: &[u8]) {
        let want = [("gate", "T\u{fc}r \"A\""), ("two", "a\nb\\")];
        let got = parse(file);
        let got: Vec<_> = got.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn utf8_with_and_without_mark() {
        check(FILE.as_bytes());
        check(&[b"\xEF\xBB\xBF", FILE.as_bytes()].concat());
    }

    #[test]
    fn utf16_both_orders() {
        let units: Vec<u16> = core::iter::once(0xFEFF)
            .chain(FILE.encode_utf16())
            .collect();
        check(
            &units
                .iter()
                .flat_map(|u| u.to_le_bytes())
                .collect::<Vec<_>>(),
        );
        check(
            &units
                .iter()
                .flat_map(|u| u.to_be_bytes())
                .collect::<Vec<_>>(),
        );
    }

    #[test]
    fn cut_files_keep_the_whole_entries() {
        assert_eq!(parse(b"\"a\" = \"b\";\n\"c\" = \"d").len(), 1);
        assert_eq!(parse(b"\"a\""), []);
        assert_eq!(parse(b""), []);
    }
}
