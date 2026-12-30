//! \file
//! \brief Lists of creatures as a field guide, pages with a few lines, and the
//!        overview of the collection.

use crate::card::KIND_NAMES;
use crate::icons::{self, Icon, SIDE};
use crate::paint::{
    band, framed, icon, kind_icon, label, meter, share, small, small_centred, small_right, BAND_H,
    CHAR_W, FOOTER_Y, LINE, PAD, SPRITE_W, W,
};
use crate::store::{Entry, Overview, Sort, MAX_ENTRIES};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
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
/// Size of the pictogram in place of a picture.
const KIND_SCALE: usize = 5;

/// Types in the overview: pictogram, bar, count.
const KIND_X: i16 = 186;
const KIND_H: i16 = 13;
const KIND_BAR_X: i16 = KIND_X + SIDE as i16 + 4;
const KIND_BAR_W: i16 = W - PAD - 4 * CHAR_W - KIND_BAR_X;
/// Column with the numbers of the overview.
const HERO_W: i16 = KIND_X - 14 - PAD;

/// Mark at the end of a row.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    None,
    Favourite,
    Traded,
    Unsigned,
}

pub struct Row<'a> {
    pub number: usize,
    pub kind: u8,
    pub name: &'a str,
    pub mark: Mark,
}

/// What the frame on the left shows about the selected row.
pub enum Preview<'a> {
    None,
    Creature(&'a Entry, Sort),
    /// A creature without a picture.
    Kind(u8),
}

pub struct List<'a> {
    /// Texts of the header, and a pictogram at its end.
    pub title: String,
    pub words: String,
    pub icon: Option<&'a Icon<SIDE>>,
    pub rows: Vec<Row<'a>>,
    pub cursor: usize,
    pub preview: Preview<'a>,
    /// Text for a list without rows.
    pub empty: &'a str,
    pub footer: &'a str,
}

/// The place `key` leads to from `cursor`: 2 and 8 move a row, 4 and 6 a page.
/// Both go on at the other end of the list.
pub fn step(cursor: usize, last: usize, key: u8) -> usize {
    match key {
        b'2' | b'4' if cursor == 0 => last,
        b'6' | b'8' if cursor >= last => 0,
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
    header(|| {
        small(PAD, 3, &page.title)?;
        let mut right = W - PAD;
        if let Some(mark) = page.icon {
            right -= SIDE as i16;
            icon(mark, right, 1, 1)?;
            right -= CHAR_W;
        }
        small_right(right, 3, &page.words)
    })?;
    if page.rows.is_empty() {
        empty(page.empty)?;
    } else {
        match page.preview {
            Preview::None => {}
            Preview::Creature(entry, sort) => preview(entry, sort)?,
            Preview::Kind(kind) => {
                canvas::draw_rect(FRAME_X, ROW_Y, FRAME, FRAME, false)?;
                let gap = (FRAME - (SIDE * KIND_SCALE) as i16) / 2;
                icon(icons::kind(kind), FRAME_X + gap, ROW_Y + gap, KIND_SCALE)?;
                let name = KIND_NAMES[usize::from(kind) - 1];
                small_centred(FRAME_X + FRAME / 2, BELOW_Y, name)?;
            }
        }
        let first = page.cursor / ROWS * ROWS;
        for (i, line) in page.rows.iter().enumerate().skip(first).take(ROWS) {
            let y = ROW_Y + (i - first) as i16 * ROW_H;
            row(line, y, i == page.cursor)?;
        }
        scroll_bar(first, page.rows.len())?;
    }
    small(PAD, FOOTER_Y, page.footer)?;
    canvas::commit(false)
}

/// The selected creature in a frame.
fn preview(entry: &Entry, sort: Sort) -> Result<()> {
    let card = &entry.creature.card;
    framed(card, FRAME_X, ROW_Y)?;
    let mut x = FRAME_X;
    for (is_on, mark) in [
        (entry.favourite, &icons::HEART),
        (entry.giver().is_some(), &icons::TRADED),
    ] {
        if is_on {
            icon(mark, x, BELOW_Y - 2, 1)?;
            x += SIDE as i16 + 4;
        }
    }
    if entry.giver().is_none() {
        small(x, BELOW_Y, &format!("{}x", entry.scans))?;
    }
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

fn row(line: &Row, y: i16, selected: bool) -> Result<()> {
    if selected {
        return band(ROW_X, y, BAR_X - 2 - ROW_X, ROW_H - 1, || {
            let (x, middle) = (ROW_X + 2, y + ROW_H / 2 - 1);
            canvas::draw_triangle(x, middle - 4, x, middle + 4, x + 4, middle, true)?;
            row(line, y, false)
        });
    }
    small(NUMBER_X, y + ROW_TEXT, &format!("{:03}", line.number))?;
    kind_icon(line.kind, ICON_X, y + ROW_ICON)?;
    small(NAME_X, y + ROW_TEXT, line.name)?;
    match line.mark {
        Mark::None => Ok(()),
        Mark::Favourite => small(MARK_X, y + ROW_TEXT, "\u{2665}"),
        Mark::Unsigned => small(MARK_X, y + ROW_TEXT, "!"),
        Mark::Traded => {
            let (x, y) = (MARK_X - 1, y + ROW_TEXT - 1);
            canvas::draw_rect(x, y, 6, 7, false)?;
            canvas::draw_rect(x + 3, y + 3, 5, 6, true)
        }
    }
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

/// A page with a title and at most five lines.
pub fn notes(title: &str, lines: &[String], footer: &str) -> Result<()> {
    header(|| small(PAD, 3, title))?;
    all_kinds(24)?;
    for (line, y) in lines.iter().zip((46..FOOTER_Y).step_by(LINE as usize + 2)) {
        small_centred(W / 2, y, line)?;
    }
    small(PAD, FOOTER_Y, footer)?;
    canvas::commit(false)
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
/// says nothing about missing ones. `date` gives the text of a time, `badge` is the
/// own badge id, `battles` the daily battles that are left.
pub fn overview(
    o: &Overview,
    date: fn(i64) -> Option<String>,
    badge: &str,
    battles: Option<usize>,
) -> Result<()> {
    let number = |n: usize| format!("{}", n);
    header(|| {
        small(PAD, 3, tr_key("m_overview"))?;
        small_right(W - PAD, 3, &fill(tr_key("own_badge"), &[("id", badge)]))
    })?;
    canvas::set_font(canvas::FONT_BOLD_24PT)?;
    canvas::draw_text(PAD, 47, &number(o.creatures))?;
    let facts = [
        ("o_traded", number(o.traded)),
        ("o_signed", number(o.signed)),
        ("o_scans", format!("{}", o.scans)),
    ];
    for ((key, n), y) in facts.iter().zip((17..).step_by(14)) {
        let text = fill(tr_key(key), &[("n", n)]);
        let x = PAD + HERO_W - text.chars().count() as i16 * CHAR_W - 7;
        label(x, y, &text)?;
    }
    let events = if o.events == 1 { "o_event" } else { "o_events" };
    small(PAD, 59, &fill(tr_key(events), &[("n", &number(o.events))]))?;
    let places = format!("{}/{}", o.creatures, MAX_ENTRIES);
    let bar = HERO_W - (places.len() as i16 + 1) * CHAR_W;
    meter(PAD, 69, bar, 7, o.creatures as u32, MAX_ENTRIES as u32)?;
    small_right(PAD + HERO_W, 69, &places)?;
    if let Some(battles) = battles {
        small(
            PAD,
            79,
            &fill(tr_key("o_battles"), &[("n", &number(battles))]),
        )?;
    }
    for ((key, head), y) in [("o_first", o.first), ("o_latest", o.latest)]
        .into_iter()
        .zip([90, 108])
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
