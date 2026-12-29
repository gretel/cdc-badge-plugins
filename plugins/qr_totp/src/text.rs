//! \file
//! \brief Text for the badge's screens: wrapped pages and the time of a scan.
//!        Pure, host-testable.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Characters per line of the info view, which breaks at spaces only.
const COLUMNS: usize = 44;
const GROUP_SEPARATOR: char = '\u{1D}';
/// Characters per page; the info view holds 2047.
pub const PAGE_CHARS: usize = 1900;

/// `text` with words longer than a line broken, cut into pages for the info
/// view.
pub fn pages(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut page = String::new();
    let (mut chars, mut word) = (0, 0);
    // GS1 codes separate their fields with the group separator.
    let shown = text
        .chars()
        .map(|c| if c == GROUP_SEPARATOR { '\n' } else { c });
    for c in shown.filter(|c| *c == '\n' || !c.is_control()) {
        if chars >= PAGE_CHARS {
            out.push(core::mem::take(&mut page));
            (chars, word) = (0, 0);
        }
        if c == ' ' || c == '\n' {
            word = 0;
        } else {
            if word == COLUMNS {
                page.push('\n');
                chars += 1;
                word = 0;
            }
            word += 1;
        }
        page.push(c);
        chars += 1;
    }
    if !page.is_empty() {
        out.push(page);
    }
    out
}

/// Protects `&`, because the host decodes HTML entities in every text it shows.
pub fn literal(text: &str) -> String {
    text.replace('&', "&amp;")
}

/// `2026-12-28 14:03` for a Unix time and the offset of local time from UTC in
/// seconds.
pub fn date_time(unix: i64, offset_s: i32) -> String {
    let local = unix + i64::from(offset_s);
    let (days, secs) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    // Days to a Gregorian date with years that start in March, in 400-year eras.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = era * 400 + yoe + i64::from(month <= 2);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        year,
        month,
        day,
        secs / 3600,
        secs % 3600 / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::MAX_SCAN;

    #[test]
    fn long_words_are_broken() {
        let url = "x".repeat(100);
        let page = pages(&format!("a\r\n{}", url)).remove(0);
        assert!(page.split('\n').all(|l| l.len() <= COLUMNS));
        assert_eq!(page.replace('\n', ""), format!("a{}", url));
        assert_eq!(pages("two words"), ["two words"]);
        assert_eq!(pages("0104012\u{1D}10AB"), ["0104012\n10AB"]);
        assert!(pages("").is_empty());
    }

    #[test]
    fn largest_code_makes_four_pages() {
        let pages = pages(&"1".repeat(MAX_SCAN));
        assert_eq!(pages.len(), 4);
        assert!(pages.iter().all(|p| p.chars().count() <= PAGE_CHARS + 1));
        let digits: usize = pages.iter().map(|p| p.matches('1').count()).sum();
        assert_eq!(digits, MAX_SCAN);
    }

    #[test]
    fn entities_stay_as_scanned() {
        assert_eq!(literal("a?b=1&lt;=2"), "a?b=1&amp;lt;=2");
    }

    #[test]
    fn dates() {
        assert_eq!(date_time(0, 0), "1970-01-01 00:00");
        assert_eq!(date_time(951_782_400, 0), "2000-02-29 00:00");
        assert_eq!(date_time(1_798_466_580, 3600), "2026-12-28 15:03");
        assert_eq!(date_time(1_798_675_200, -60), "2026-12-30 23:59");
    }
}
