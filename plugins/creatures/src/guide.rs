//! \file
//! \brief The list of the journal as a field guide, and the overview of the
//!        collection.

use crate::icons::{self, Icon, SIDE};
use crate::paint::{
    band, framed, icon, kind_icon, label, meter, share, small, small_centred, small_right, BAND_H,
    CHAR_W, FOOTER_Y, LINE, PAD, SPRITE_W, W,
};
use crate::store::{Entry, Head, Overview, Sort, MAX_ENTRIES};
use alloc::format;
use alloc::string::String;
use cdc_badge_plugin::i18n::{fill, tr_key};
use cdc_badge_plugin::{canvas, Result};

/// Rows of a page.
const ROWS: usize = 6;
const ROW_Y: i16 = BAND_H + 2;
const ROW_H: i16 = 17;
/// Text and pictogram below the top of a row.
const ROW_TEXT: i16 = 5;
const ROW_ICON: i16 = 2;

/// Frame of the sprite, and the line below it.
const FRAME_X: i16 = 3;
const FRAME: i16 = SPRITE_W + 4;
const BELOW_Y: i16 = ROW_Y + FRAME + 4;

/// Columns of a row: arrow, number, pictogram, name, mark, scroll bar.
const ROW_X: i16 = FRAME_X + FRAME + 4;
const NUMBER_X: i16 = ROW_X + 8;
const ICON_X: i16 = NUMBER_X + 3 * CHAR_W + 4;
const NAME_X: i16 = ICON_X + SIDE as i16 + 4;
const MARK_X: i16 = BAR_X - 9;
const BAR_X: i16 = W - 4;
const BAR_MIN: i16 = 5;

/// Types in the overview: pictogram, bar, count.
const KIND_X: i16 = 186;
const KIND_H: i16 = 13;
const KIND_BAR_X: i16 = KIND_X + SIDE as i16 + 4;
const KIND_BAR_W: i16 = W - PAD - 4 * CHAR_W - KIND_BAR_X;
/// Column with the numbers of the overview.
const HERO_W: i16 = KIND_X - 14 - PAD;

/// What the header says about the reader.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Reader {
    /// Key of the words.
    pub key: &'static str,
    pub icon: &'static Icon<SIDE>,
    /// The words matter more than the sort order.
    pub is_urgent: bool,
}

pub struct List<'a> {
    pub heads: &'a [&'a Head],
    pub cursor: usize,
    /// The creature at `cursor`, `None` when it cannot be read.
    pub selected: Option<&'a Entry>,
    /// Creatures of the journal; `heads` may be a part of them.
    pub all: usize,
    pub sort: Sort,
    /// Key of the name of `sort`.
    pub order: &'a str,
    pub reader: Reader,
    /// Key of the text for a list without entries.
    pub empty: &'a str,
}

/// The place `key` leads to from `cursor`: 2 and 8 move a row, 4 and 6 a page.
pub fn step(cursor: usize, last: usize, key: u8) -> usize {
    match key {
        b'2' => cursor.saturating_sub(1),
        b'8' => (cursor + 1).min(last),
        b'4' => cursor.saturating_sub(ROWS),
        b'6' => (cursor + ROWS).min(last),
        _ => cursor,
    }
}

fn header(draw: impl FnOnce() -> Result<()>) -> Result<()> {
    canvas::clear()?;
    band(0, 0, W, BAND_H, draw)
}

pub fn list(page: &List) -> Result<()> {
    let count = if page.heads.len() == page.all {
        format!("{}", page.all)
    } else {
        format!("{}/{}", page.heads.len(), page.all)
    };
    header(|| {
        small(PAD, 3, &format!("{} {}", tr_key("journal"), count))?;
        let words = if page.reader.is_urgent {
            page.reader.key
        } else {
            page.order
        };
        let x = W - PAD - SIDE as i16;
        small_right(x - CHAR_W, 3, tr_key(words))?;
        icon(page.reader.icon, x, 1, 1)
    })?;
    if page.heads.is_empty() {
        empty(tr_key(page.empty))?;
    } else {
        if let Some(selected) = page.selected {
            preview(selected, page.sort)?;
        }
        let first = page.cursor / ROWS * ROWS;
        for (i, head) in page.heads.iter().enumerate().skip(first).take(ROWS) {
            let y = ROW_Y + (i - first) as i16 * ROW_H;
            row(head, y, i == page.cursor)?;
        }
        scroll_bar(first, page.heads.len())?;
    }
    small(PAD, FOOTER_Y, tr_key("list_keys"))?;
    canvas::commit(false)
}

/// The selected creature in a frame.
fn preview(entry: &Entry, sort: Sort) -> Result<()> {
    let card = &entry.creature.card;
    framed(card, FRAME_X, ROW_Y)?;
    let mut x = FRAME_X;
    if entry.favourite {
        icon(&icons::HEART, x, BELOW_Y - 2, 1)?;
        x += SIDE as i16 + 4;
    }
    small(x, BELOW_Y, &format!("{}x", entry.scans))?;
    let fact: String = match sort {
        Sort::Level => {
            let level = entry.creature.progress.level();
            format!("{} {}", tr_key("level"), level)
        }
        Sort::Event => format!("{:04X}", card.id().event),
        _ => return Ok(()),
    };
    small_right(FRAME_X + FRAME, BELOW_Y, &fact)
}

fn row(head: &Head, y: i16, selected: bool) -> Result<()> {
    if selected {
        return band(ROW_X, y, BAR_X - 2 - ROW_X, ROW_H - 1, || {
            let (x, middle) = (ROW_X + 2, y + ROW_H / 2 - 1);
            canvas::draw_triangle(x, middle - 4, x, middle + 4, x + 4, middle, true)?;
            row(head, y, false)
        });
    }
    small(NUMBER_X, y + ROW_TEXT, &format!("{:03}", head.number))?;
    kind_icon(head.id.kind, ICON_X, y + ROW_ICON)?;
    small(NAME_X, y + ROW_TEXT, &head.name)?;
    let mark = match head.genuine {
        _ if head.favourite => "\u{2665}",
        Some(false) => "!",
        _ => "",
    };
    small(MARK_X, y + ROW_TEXT, mark)
}

fn scroll_bar(first: usize, count: usize) -> Result<()> {
    if count <= ROWS {
        return Ok(());
    }
    let height = ROWS as i16 * ROW_H;
    let at = |place: usize| (place * height as usize / count) as i16;
    canvas::vline(BAR_X + 1, ROW_Y, height)?;
    let end = (first + ROWS).min(count);
    let mark = (at(end) - at(first)).max(BAR_MIN);
    let top = at(first).min(height - mark);
    canvas::draw_rect(BAR_X, ROW_Y + top, 3, mark, true)
}

/// The eight types in a row.
fn all_kinds(y: i16) -> Result<()> {
    const PITCH: i16 = 28;
    let left = (W - 7 * PITCH - SIDE as i16) / 2;
    for (kind, x) in (1..=8).zip((left..).step_by(PITCH as usize)) {
        kind_icon(kind, x, y)?;
    }
    Ok(())
}

/// The types above a few centred lines.
fn empty(text: &str) -> Result<()> {
    all_kinds(34)?;
    for (line, y) in text.lines().zip((60..FOOTER_Y).step_by(LINE as usize)) {
        small_centred(W / 2, y, line)?;
    }
    Ok(())
}

/// Shown while the journal is read: `done` of `all` files.
pub fn title_page(done: usize, all: usize) -> Result<()> {
    const BAR_W: i16 = 208;
    let name = tr_key("journal");
    canvas::clear()?;
    canvas::set_font(canvas::FONT_BOLD_24PT)?;
    canvas::draw_text_aligned(0, 52, W, name, canvas::ALIGN_CENTER)?;
    all_kinds(68)?;
    meter((W - BAR_W) / 2, 94, BAR_W, 9, done as u32, all as u32)?;
    small_centred(W / 2, 108, tr_key("st_loading"))?;
    canvas::commit(false)
}

/// The collection in numbers. There is no public list of all cards, so the page
/// says nothing about missing ones. `date` gives the text of a time.
pub fn overview(o: &Overview, date: fn(i64) -> Option<String>) -> Result<()> {
    let number = |n: usize| format!("{}", n);
    header(|| small(PAD, 3, tr_key("m_overview")))?;
    canvas::set_font(canvas::FONT_BOLD_24PT)?;
    canvas::draw_text(PAD, 47, &number(o.creatures))?;
    let facts = [
        ("o_signed", number(o.signed)),
        ("o_scans", format!("{}", o.scans)),
    ];
    for ((key, n), y) in facts.iter().zip([23, 38]) {
        let text = fill(tr_key(key), &[("n", n)]);
        let x = PAD + HERO_W - text.chars().count() as i16 * CHAR_W - 7;
        label(x, y, &text)?;
    }
    let events = if o.events == 1 { "o_event" } else { "o_events" };
    small(PAD, 56, &fill(tr_key(events), &[("n", &number(o.events))]))?;
    meter(PAD, 67, HERO_W, 7, o.creatures as u32, MAX_ENTRIES as u32)?;
    let (used, all) = (number(o.creatures), number(MAX_ENTRIES));
    let places = [("n", used.as_str()), ("all", all.as_str())];
    small(PAD, 76, &fill(tr_key("o_places"), &places))?;
    for ((key, head), y) in [("o_first", o.first), ("o_latest", o.latest)]
        .into_iter()
        .zip([88, 108])
    {
        let Some((head, at)) = head.and_then(|h| Some((h, date(h.first_scan)?))) else {
            continue;
        };
        let day = at.split(' ').next().unwrap_or_default();
        small(PAD, y, &fill(tr_key(key), &[("date", day)]))?;
        small(PAD, y + LINE - 2, &head.name)?;
    }
    let most = o.kinds.iter().max().copied().unwrap_or(0) as u32;
    for (kind, count) in (1..).zip(o.kinds) {
        let y = ROW_Y + i16::from(kind - 1) * KIND_H;
        kind_icon(kind, KIND_X, y)?;
        let bar = share(KIND_BAR_W, count as u32, most);
        canvas::draw_rect(KIND_BAR_X, y + 2, bar, 8, true)?;
        small_right(W - PAD, y + 2, &number(count))?;
    }
    canvas::commit(false)
}
