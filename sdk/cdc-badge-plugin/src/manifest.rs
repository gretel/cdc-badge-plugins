//! \file
//! \brief Reads the plugin's host API level from its `meta.json` at compile
//!        time, for [`crate::plugin_main`].

use crate::{HOST_API_LEVEL_MAJOR, HOST_API_LEVEL_MINOR, HOST_API_LEVEL_PATCH};

const KEY: &[u8] = b"host_api_level_min";

/// \brief Host API level `[major, minor, patch]` a manifest declares.
///
/// Takes the top-level `host_api_level_min` as the firmware does:
/// `MAJOR.MINOR` or `MAJOR.MINOR.PATCH`, a missing patch is 0. A missing or
/// malformed value and a level this SDK does not have panic, which is a
/// compile error in a constant.
/// \param json Text of `meta.json`.
pub const fn api_level(json: &str) -> [u16; 3] {
    let json = json.as_bytes();
    let mut depth = 0;
    let mut i = 0;
    while i < json.len() {
        match json[i] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            b'"' => {
                let end = string_end(json, i + 1);
                let colon = skip_space(json, end + 1);
                let is_key = colon < json.len() && json[colon] == b':';
                if depth == 1 && is_key && equals(json, i + 1, end, KEY) {
                    let value = skip_space(json, colon + 1);
                    if value >= json.len() || json[value] != b'"' {
                        panic!("meta.json: host_api_level_min must be a string");
                    }
                    return provided(parse(json, value + 1, string_end(json, value + 1)));
                }
                i = end;
            }
            _ => {}
        }
        i += 1;
    }
    panic!("meta.json: host_api_level_min is missing")
}

/// Position of the quote that ends the string starting at `i`.
const fn string_end(json: &[u8], mut i: usize) -> usize {
    while i < json.len() && json[i] != b'"' {
        i += if json[i] == b'\\' { 2 } else { 1 };
    }
    if i >= json.len() {
        panic!("meta.json: a string does not end");
    }
    i
}

const fn skip_space(json: &[u8], mut i: usize) -> usize {
    while i < json.len() && json[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

const fn equals(json: &[u8], start: usize, end: usize, key: &[u8]) -> bool {
    if end - start != key.len() {
        return false;
    }
    let mut i = 0;
    while i < key.len() {
        if json[start + i] != key[i] {
            return false;
        }
        i += 1;
    }
    true
}

const fn parse(json: &[u8], start: usize, end: usize) -> [u16; 3] {
    let mut parts = [0u32; 3];
    let (mut part, mut digits) = (0, 0);
    let mut i = start;
    while i < end {
        match json[i] {
            c @ b'0'..=b'9' if digits < 5 => {
                parts[part] = parts[part] * 10 + (c - b'0') as u32;
                digits += 1;
            }
            b'.' if digits > 0 && part < 2 => {
                part += 1;
                digits = 0;
            }
            _ => malformed(),
        }
        i += 1;
    }
    let max = u16::MAX as u32;
    if part == 0 || digits == 0 || parts[0] > max || parts[1] > max || parts[2] > max {
        malformed();
    }
    [parts[0] as u16, parts[1] as u16, parts[2] as u16]
}

const fn malformed() -> ! {
    panic!("meta.json: host_api_level_min must be MAJOR.MINOR or MAJOR.MINOR.PATCH")
}

const fn provided(level: [u16; 3]) -> [u16; 3] {
    let [major, minor, patch] = level;
    let newer = minor > HOST_API_LEVEL_MINOR
        || (minor == HOST_API_LEVEL_MINOR && patch > HOST_API_LEVEL_PATCH);
    if major != HOST_API_LEVEL_MAJOR || newer {
        panic!("meta.json: this SDK does not have the level in host_api_level_min");
    }
    level
}

#[cfg(test)]
mod tests {
    use super::api_level;
    extern crate std;
    use std::format;
    use std::panic::catch_unwind;

    const CURRENT: [u16; 3] = api_level(
        r#"{ "id": "x", "i18n": { "host_api_level_min": "0.1" },
             "note": "\"host_api_level_min\": \"0.2\"", "tags": ["host_api_level_min"],
             "host_api_level_min" : "0.9.3", "version": "0.1.0" }"#,
    );

    #[test]
    fn takes_the_top_level_key() {
        assert_eq!(CURRENT, [0, 9, 3]);
        assert_eq!(api_level(r#"{"host_api_level_min":"0.9"}"#), [0, 9, 0]);
    }

    #[test]
    fn refuses_missing_and_malformed_levels() {
        for json in [
            "",
            "{}",
            r#"{"a":{"host_api_level_min":"0.9"}}"#,
            r#"{"host_api_level_min":0.9}"#,
            r#"{"host_api_level_min""#,
            r#"{"host_api_level_min":"0.9"#,
        ] {
            assert!(catch_unwind(|| api_level(json)).is_err(), "{}", json);
        }
        for level in [
            "", "0", "0.", ".9", "0.9.", "0..9", "0.9.3.1", "0.9a", " 0.9", "0.99999", "0.100000",
            "1.0", "0.10", "0.9.99",
        ] {
            let json = format!(r#"{{"host_api_level_min":"{}"}}"#, level);
            assert!(catch_unwind(|| api_level(&json)).is_err(), "{}", level);
        }
    }
}
