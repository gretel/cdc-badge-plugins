//! \file
//! \brief Text and card positions of the screens, independent of the drawing.

use crate::pass::Field;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::ops::Range;

/// Height of a line in the small and in the bold font.
pub const SMALL_LINE: i16 = 10;
pub const BOLD_LINE: i16 = 18;
/// Space between two fields of the details.
const FIELD_GAP: i16 = 4;
/// End of a cut text.
const CUT: &str = "..";

/// `text` in at most `max_lines` lines of `columns` characters, broken between
/// words where possible. A cut text ends with "..".
pub fn wrap(text: &str, columns: usize, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for paragraph in text.trim_end().lines() {
        let mut line = String::new();
        let mut used = 0;
        for word in paragraph.split_whitespace() {
            let len = word.chars().count();
            if used > 0 && used + 1 + len <= columns {
                line.push(' ');
                used += 1;
            } else if used > 0 {
                lines.push(core::mem::take(&mut line));
                used = 0;
            }
            for c in word.chars() {
                if used == columns {
                    lines.push(core::mem::take(&mut line));
                    used = 0;
                }
                line.push(c);
                used += 1;
            }
        }
        lines.push(line);
    }
    if lines.len() > max_lines {
        // The last line takes what fits of the rest.
        let rest = lines.split_off(max_lines.saturating_sub(1)).join(" ");
        let kept = columns.saturating_sub(CUT.len());
        lines.push(rest.chars().take(kept).chain(CUT.chars()).collect());
    }
    lines
}

/// The up to `rows` cards to show out of `len`, with `selected` among them,
/// in the middle where possible.
pub fn window(len: usize, selected: usize, rows: usize) -> Range<usize> {
    let start = selected
        .saturating_sub(rows / 2)
        .min(len.saturating_sub(rows));
    start..len.min(start + rows)
}

/// Font of a line of the details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Label,
    /// A value that fits into one bold line.
    Bold,
    /// A line of a longer value.
    Small,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Distance from the top of the page.
    pub y: i16,
    pub style: Style,
    pub text: String,
}

impl Style {
    fn height(self) -> i16 {
        match self {
            Self::Bold => BOLD_LINE,
            Self::Label | Self::Small => SMALL_LINE,
        }
    }
}

/// The fields as pages of `height` pixels, with room for `bold` and `small`
/// characters per line. A label stays with the start of its value.
pub fn detail_pages(fields: &[Field], height: i16, bold: usize, small: usize) -> Vec<Vec<Line>> {
    let mut pages: Vec<Vec<Line>> = Vec::new();
    let mut y = height;
    for (label, value) in fields {
        let one_line = value.chars().count() <= bold && !value.contains('\n');
        let mut lines = Vec::new();
        if !label.is_empty() {
            lines.extend(wrap(label, small, 1).into_iter().map(|l| (Style::Label, l)));
        }
        if one_line {
            lines.push((Style::Bold, value.to_string()));
        } else {
            let value = wrap(value, small, usize::MAX);
            lines.extend(value.into_iter().map(|l| (Style::Small, l)));
        }
        y += FIELD_GAP;
        for i in 0..lines.len() {
            // A label asks for room for the line after it too.
            let with = if lines[i].0 == Style::Label { 2 } else { 1 };
            let needed: i16 = lines[i..].iter().take(with).map(|l| l.0.height()).sum();
            if y + needed > height {
                pages.push(Vec::new());
                y = 0;
            }
            let (style, text) = (lines[i].0, core::mem::take(&mut lines[i].1));
            if let Some(page) = pages.last_mut() {
                page.push(Line { y, style, text });
            }
            y += style.height();
        }
    }
    pages
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_between_words() {
        assert_eq!(wrap("aa bb cc", 5, 3), ["aa bb", "cc"]);
        assert_eq!(wrap("a\n\nb\tc\r\n", 9, 5), ["a", "", "b c"]);
        assert_eq!(wrap("abcdefgh", 3, 3), ["abc", "def", "gh"]);
        assert_eq!(wrap("a bcdefgh", 4, 3), ["a", "bcde", "fgh"]);
        assert_eq!(wrap("", 5, 3), Vec::<String>::new());
    }

    #[test]
    fn wrap_marks_a_cut() {
        assert_eq!(wrap("aa bb cc", 5, 1), ["aa .."]);
        assert_eq!(wrap("aa b cccc", 5, 1), ["aa .."]);
        assert_eq!(
            wrap("\u{e4}\u{f6}\u{fc}\u{e4}\u{f6}\u{fc}", 4, 1),
            ["\u{e4}\u{f6}.."]
        );
        // The cut line is filled up with the start of the next word.
        assert_eq!(wrap("aa bb cccccc", 7, 1), ["aa bb.."]);
        assert_eq!(wrap("aa bbbbbbbb", 8, 1), ["aa bbb.."]);
        for lines in 1..5 {
            for line in wrap("Hello wonderful world of tickets", 7, lines) {
                assert!(line.chars().count() <= 7, "{line}");
            }
        }
    }

    #[test]
    fn window_holds_the_selected_card() {
        assert_eq!(window(0, 0, 3), 0..0);
        assert_eq!(window(2, 1, 3), 0..2);
        assert_eq!(window(9, 0, 3), 0..3);
        assert_eq!(window(9, 4, 3), 3..6);
        assert_eq!(window(9, 8, 3), 6..9);
    }

    fn fields(values: &[(&str, &str)]) -> Vec<Field> {
        values
            .iter()
            .map(|(l, v)| ((*l).into(), (*v).into()))
            .collect()
    }

    #[test]
    fn short_values_are_bold_long_ones_small() {
        let pages = detail_pages(
            &fields(&[("Row", "7"), ("", "a long value here")]),
            90,
            8,
            12,
        );
        let lines: Vec<_> = pages[0]
            .iter()
            .map(|l| (l.style, l.text.as_str()))
            .collect();
        assert_eq!(pages.len(), 1);
        assert_eq!(
            lines,
            [
                (Style::Label, "Row"),
                (Style::Bold, "7"),
                (Style::Small, "a long value"),
                (Style::Small, "here"),
            ]
        );
        assert!(pages[0].windows(2).all(|l| l[0].y < l[1].y));
    }

    #[test]
    fn pages_hold_every_line_within_the_height() {
        let long = "word ".repeat(200);
        let all = fields(&[("A", "1"), ("B", &long), ("C", "2"), ("D", "3")]);
        let pages = detail_pages(&all, 90, 8, 12);
        for page in &pages {
            for line in page {
                let h = if line.style == Style::Bold {
                    BOLD_LINE
                } else {
                    SMALL_LINE
                };
                assert!(line.y >= 0 && line.y + h <= 90, "{line:?}");
            }
            assert_eq!(page[0].y, 0);
            assert_ne!(page.last().unwrap().style, Style::Label);
        }
        let words: usize = pages
            .iter()
            .flatten()
            .map(|l| l.text.matches("word").count())
            .sum();
        assert_eq!(words, 200);
        assert!(detail_pages(&[], 90, 8, 12).is_empty());
    }
}
