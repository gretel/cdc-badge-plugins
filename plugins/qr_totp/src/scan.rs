//! \file
//! \brief Turns the raw bytes of one scan into an otpauth URI, a reason why
//!        that cannot be used, or the text of any other code. Pure functions,
//!        host-testable.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// What one scan turned out to be.
#[derive(Debug, PartialEq, Eq)]
pub enum Scan {
    /// An `otpauth://totp/...` URI, trimmed. Holds a secret: wipe it.
    Uri(String),
    /// An `otpauth-migration://` export (Google Authenticator).
    Migration,
    /// An `otpauth://hotp/...` URI; the badge stores TOTP only.
    Hotp,
    /// Any other code: its text, empty for a scan without content.
    Text(String),
    /// Not valid UTF-8: length, offset of the first bad byte, and up to four
    /// bytes from there in hex.
    Encoding { len: usize, at: usize, hex: String },
}

/// Overwrites a buffer that may hold a secret before it is dropped.
pub fn wipe(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        // SAFETY: plain byte write; volatile keeps the compiler from eliding it.
        unsafe { core::ptr::write_volatile(b, 0) };
    }
}

/// Wipes and empties a string that may hold a secret.
pub fn wipe_string(s: &mut String) {
    // SAFETY: zero bytes are valid UTF-8.
    wipe(unsafe { s.as_bytes_mut() });
    s.clear();
}

/// Position of `needle` in `hay`, ASCII case ignored.
pub fn find_ci(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

/// The first `n` bytes as hex, for diagnostics.
pub fn hex_head(bytes: &[u8], n: usize) -> String {
    let mut out = String::new();
    for (i, b) in bytes.iter().take(n).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{:02X}", b));
    }
    out
}

/// The text of a scan: without byte order mark, white space around it and NUL
/// bytes. Bytes that are not UTF-8 are read as Latin-1, the other character set
/// of codes without a mark for it.
fn text_of(scan: &[u8]) -> String {
    let mut all = match core::str::from_utf8(scan) {
        Ok(text) => String::from(text),
        Err(_) => scan.iter().map(|b| char::from(*b)).collect(),
    };
    let mut text = String::from(all.trim_start_matches('\u{FEFF}').trim());
    wipe_string(&mut all);
    text.retain(|c| c != '\0');
    text
}

/// Removes the ECI escape the GM60 puts in front of codes that carry an ECI
/// segment (AIM convention: a backslash and six digits, `\000026` for UTF-8,
/// and every backslash of the data doubled). `None` when there is none.
pub fn strip_eci(scan: &[u8]) -> Option<Vec<u8>> {
    if scan.len() < 7 || scan[0] != b'\\' || !scan[1..7].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut out = Vec::with_capacity(scan.len() - 7);
    let mut rest = scan[7..].iter().peekable();
    while let Some(&c) = rest.next() {
        if c == b'\\' && rest.peek() == Some(&&b'\\') {
            rest.next();
        }
        out.push(c);
    }
    Some(out)
}

/// Classifies the bytes of one scan, terminator already removed.
pub fn classify(raw: &[u8]) -> Scan {
    match strip_eci(raw) {
        Some(mut clean) => {
            let result = classify_uri(&clean);
            wipe(&mut clean);
            result
        }
        None => classify_uri(raw),
    }
}

fn classify_uri(scan: &[u8]) -> Scan {
    // Some codes carry a byte order mark or other bytes before the URI;
    // start at the scheme wherever it is.
    let start = match find_ci(scan, b"otpauth") {
        Some(p) => p,
        None => {
            // Seen with an ECI-tagged code read by a GM60: the leading "o"
            // was missing. Put it back when the rest of the scheme is there.
            if let Some(p) = find_ci(scan, b"tpauth:") {
                let mut fixed = Vec::with_capacity(scan.len() - p + 1);
                fixed.push(b'o');
                fixed.extend_from_slice(&scan[p..]);
                let result = classify_uri(&fixed);
                wipe(&mut fixed);
                return result;
            }
            return Scan::Text(text_of(scan));
        }
    };
    let body = &scan[start..];
    let end = body.iter().rposition(|b| *b > b' ').map_or(0, |p| p + 1);
    let body = &body[..end];
    let text = match core::str::from_utf8(body) {
        Ok(t) => t,
        Err(e) => {
            // Usually a non-ASCII account or issuer name the scanner sent in
            // another character set. Report where, never the content.
            let at = e.valid_up_to();
            return Scan::Encoding {
                len: body.len(),
                at,
                hex: hex_head(&body[at..], 4),
            };
        }
    };
    let head = &body[..body.len().min(20)];
    if find_ci(head, b"otpauth-migration:") == Some(0) {
        return Scan::Migration;
    }
    if find_ci(head, b"otpauth://hotp") == Some(0) {
        return Scan::Hotp;
    }
    if find_ci(head, b"otpauth://") != Some(0) {
        return Scan::Text(text_of(scan));
    }
    Scan::Uri(String::from(text))
}

/// The query parameter names of an otpauth URI, to say which field a rejected
/// URI has without showing any value. A parameter without `=` shows as `-`.
pub fn param_names(uri: &str) -> String {
    let mut out = String::new();
    for kv in uri.split(['?', '&']).skip(1) {
        if !out.is_empty() {
            out.push(',');
        }
        out.push_str(kv.split_once('=').map_or("-", |(k, _)| k));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Dummy secret from RFC examples, not a real account.
    const URI: &str = "otpauth://totp/Test:alice?secret=JBSWY3DPEHPK3PXP&issuer=Test";

    fn uri(s: &str) -> Scan {
        Scan::Uri(String::from(s))
    }

    #[test]
    fn plain_uri() {
        assert_eq!(classify(URI.as_bytes()), uri(URI));
    }

    #[test]
    fn trailing_whitespace_trimmed() {
        let raw = format!("{}\r\n ", URI);
        assert_eq!(classify(raw.as_bytes()), uri(URI));
    }

    #[test]
    fn leading_bom_skipped() {
        let mut raw = Vec::from(&b"\xEF\xBB\xBF"[..]);
        raw.extend_from_slice(URI.as_bytes());
        assert_eq!(classify(&raw), uri(URI));
    }

    #[test]
    fn eci_escape_removed() {
        let raw = format!("\\000026{}", URI);
        assert_eq!(classify(raw.as_bytes()), uri(URI));
    }

    #[test]
    fn eci_escape_with_missing_o() {
        let raw = format!("\\000026{}", &URI[1..]);
        assert_eq!(classify(raw.as_bytes()), uri(URI));
    }

    #[test]
    fn eci_doubled_backslash_undone() {
        let raw = "\\000026otpauth://totp/a\\\\b?secret=JBSWY3DPEHPK3PXP";
        assert_eq!(
            classify(raw.as_bytes()),
            uri("otpauth://totp/a\\b?secret=JBSWY3DPEHPK3PXP")
        );
    }

    #[test]
    fn backslash_without_digits_is_kept() {
        assert_eq!(strip_eci(b"\\abc"), None);
        assert_eq!(strip_eci(b"\\00002"), None);
    }

    #[test]
    fn scheme_case_ignored() {
        let raw = "OTPAUTH://TOTP/x?secret=JBSWY3DPEHPK3PXP";
        assert_eq!(classify(raw.as_bytes()), uri(raw));
    }

    #[test]
    fn migration_rejected() {
        assert_eq!(
            classify(b"otpauth-migration://offline?data=AAAA"),
            Scan::Migration
        );
    }

    #[test]
    fn hotp_rejected() {
        assert_eq!(
            classify(b"otpauth://hotp/x?secret=JBSWY3DPEHPK3PXP&counter=1"),
            Scan::Hotp
        );
    }

    #[test]
    fn other_code_is_text() {
        let text = |raw: &[u8]| match classify(raw) {
            Scan::Text(t) => t,
            other => panic!("{:?}", other),
        };
        assert_eq!(text(b"https://example.org/\r\n"), "https://example.org/");
        assert_eq!(text(b"\xEF\xBB\xBFa\r\nb\0\r"), "a\r\nb");
        assert_eq!(text(b"\\000026gr\xC3\xBCn\\\\x"), "gr\u{FC}n\\x");
        assert_eq!(text(b"J\xF6rg M\xFCller"), "Jörg Müller");
        assert_eq!(text(b"\r\n"), "");
        assert_eq!(text(b"my otpauth notes"), "my otpauth notes");
    }

    #[test]
    fn invalid_utf8_reported_without_content() {
        let raw = b"otpauth://totp/M\xFCller?secret=JBSWY3DPEHPK3PXP";
        match classify(raw) {
            Scan::Encoding { len, at, hex } => {
                assert_eq!(len, raw.len());
                assert_eq!(at, 16);
                assert!(hex.starts_with("FC"));
            }
            other => panic!("{:?}", other),
        }
    }

    #[test]
    fn param_names_hide_values() {
        assert_eq!(param_names(URI), "secret,issuer");
    }

    #[test]
    fn param_without_equals_hidden() {
        assert_eq!(
            param_names("otpauth://totp/x?JBSWY3DPEHPK3PXP&issuer=Test"),
            "-,issuer"
        );
    }

    #[test]
    fn wipe_clears() {
        let mut s = String::from(URI);
        wipe_string(&mut s);
        assert!(s.is_empty());
    }
}
