//! \file
//! \brief The screens of the wallet, drawn as paper tickets on the canvas.

use crate::code::{Bitmap, Format};
use crate::layout::{window, wrap, Line, Style, SMALL_LINE};
use crate::pass::Field;
use alloc::format;
use alloc::string::String;
use cdc_badge_plugin::i18n::tr_key;
use cdc_badge_plugin::{canvas, Result};

const W: i16 = 296;
const H: i16 = 128;
/// Pixels per character.
const SMALL_W: i16 = 6;
const BOLD_W: i16 = 11;
const LARGE_W: i16 = 14;
/// Baseline below the top of a bold line.
const BOLD_ASCENT: i16 = 14;
const LARGE_ASCENT: i16 = 18;
const LARGE_LINE: i16 = 22;
/// Top of the line with the keys.
const FOOTER_Y: i16 = H - 9;

/// Cards on the home screen, and the height of all of them.
const CARDS: usize = 3;
const STACK_H: i16 = FOOTER_Y - 4;
/// What shows of a card that is not selected.
const STRIP_H: i16 = 20;
/// Part of a card below the one in front of it.
const OVERLAP: i16 = 8;
const RADIUS: i16 = 7;
const PAD: i16 = 11;
/// Perforation between the card and its stub.
const PERFORATION_X: i16 = 214;
const NOTCH: i16 = 6;
const DOT_PITCH: i16 = 6;

/// Modules and pixels per module of a code symbol, and its white frame.
const GLYPH: i16 = 13;
const GLYPH_SCALE: i16 = 3;
const GLYPH_FRAME: i16 = 4;
const GLYPH_BOX: i16 = GLYPH * GLYPH_SCALE + 2 * GLYPH_FRAME;

/// Side of the area for a square code.
pub const SQUARE: u16 = H as u16;
/// Area for a wide code: between the title band and the text below.
const BAND_H: i16 = 24;
const WIDE_Y: i16 = BAND_H + 4;
pub const WIDE_W: u16 = W as u16;
pub const WIDE_H: u16 = (H - WIDE_Y - 2 * SMALL_LINE - 4) as u16;
/// Left edge of the stub next to a square code.
const STUB_X: i16 = SQUARE as i16 + 8;
const TOOTH: i16 = 3;

/// Room for the lines of the details.
const DETAILS_Y: i16 = BAND_H + 4;
pub const DETAILS_H: i16 = H - DETAILS_Y;
pub const DETAILS_BOLD: usize = ((W - 2 * PAD) / BOLD_W) as usize;
pub const DETAILS_SMALL: usize = ((W - 2 * PAD) / SMALL_W) as usize;

/// Symbol on the stub of a card.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Symbol {
    Code(Format),
    /// A pass without a code.
    Text,
    /// A file that cannot be read.
    Broken,
}

impl Symbol {
    pub fn label(self) -> &'static str {
        match self {
            Self::Code(Format::Qr) => "QR",
            Self::Code(Format::Aztec) => "Aztec",
            Self::Code(Format::Pdf417) => "PDF417",
            Self::Code(Format::Code128) => "Code 128",
            Self::Text => tr_key("no_code_short"),
            Self::Broken => tr_key("broken_short"),
        }
    }

    /// Whether module `x`, `y` of the symbol is black.
    fn module(self, x: i16, y: i16) -> bool {
        const QR: [&[u8; GLYPH as usize]; GLYPH as usize] = [
            b"#####.#.#####",
            b"#...#..##...#",
            b"#.#.#.#.#.#.#",
            b"#...#.#.#...#",
            b"#####.#.#####",
            b".....##......",
            b"#.##..#.##.#.",
            b".....#..#.##.",
            b"#####..#.#..#",
            b"#...#.##..##.",
            b"#.#.#..##.#.#",
            b"#...#.#..#.#.",
            b"#####.##.##.#",
        ];
        const BARS: &[u8; GLYPH as usize] = b"##.#.##.#..##";
        const CENTER: i16 = GLYPH / 2;
        let ring = (x - CENTER).abs().max((y - CENTER).abs());
        match self {
            Self::Code(Format::Qr) => QR[y as usize][x as usize] == b'#',
            Self::Code(Format::Aztec) if ring < CENTER => ring % 2 == 0,
            Self::Code(Format::Aztec) => (x * 5 + y * 3) % 4 < 2,
            Self::Code(Format::Pdf417) => {
                let edge = !(2..GLYPH - 2).contains(&x);
                (2..GLYPH - 2).contains(&y) && (edge || (x * 3 + y / 2 * 5) % 7 < 3)
            }
            Self::Code(Format::Code128) => (1..GLYPH - 1).contains(&y) && BARS[x as usize] == b'#',
            Self::Text => y % 3 == 0 && x < GLYPH - y % 5,
            Self::Broken => ring == CENTER || x == y || x == GLYPH - 1 - y,
        }
    }
}

/// What the screens show of a pass.
pub struct Card<'a> {
    pub name: &'a str,
    /// Empty when there is none besides the name.
    pub issuer: &'a str,
    pub highlights: &'a [Field],
    pub symbol: Symbol,
    pub expired: bool,
}

#[derive(Clone, Copy)]
enum Font {
    Small,
    Bold,
    Large,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ink {
    Black,
    White,
}

/// Draws one line whose cell starts at `y`.
fn text(x: i16, y: i16, line: &str, font: Font, ink: Ink) -> Result<()> {
    let (id, ascent) = match font {
        Font::Small => (canvas::FONT_BUILTIN, 0),
        Font::Bold => (canvas::FONT_BOLD_9PT, BOLD_ASCENT),
        Font::Large => (canvas::FONT_BOLD_12PT, LARGE_ASCENT),
    };
    canvas::set_font(id)?;
    canvas::set_text_inverted(ink == Ink::White)?;
    canvas::draw_text(x, y + ascent, line)
}

fn text_right(right: i16, y: i16, line: &str, ink: Ink) -> Result<()> {
    text(right - small_width(line), y, line, Font::Small, ink)
}

fn small_width(line: &str) -> i16 {
    line.chars().count() as i16 * SMALL_W
}

/// The first line of `line` in `width` pixels.
fn cut(line: &str, width: i16, char_width: i16) -> String {
    let lines = wrap(line, (width / char_width) as usize, 1);
    lines.into_iter().next().unwrap_or_default()
}

fn footer(keys: &str, right: &str) -> Result<()> {
    text(PAD, FOOTER_Y, keys, Font::Small, Ink::Black)?;
    text_right(W - PAD, FOOTER_Y, right, Ink::Black)
}

/// Runs `shapes` with white ink.
fn in_white(shapes: impl FnOnce() -> Result<()>) -> Result<()> {
    canvas::set_ink_white(true)?;
    shapes()?;
    canvas::set_ink_white(false)
}

/// The symbol on a white tile.
fn symbol_tile(x: i16, y: i16, symbol: Symbol) -> Result<()> {
    in_white(|| canvas::draw_round_rect(x, y, GLYPH_BOX, GLYPH_BOX, GLYPH_FRAME, true))?;
    let side = (GLYPH * GLYPH_SCALE) as usize;
    let stride = side.div_ceil(8);
    let mut data = alloc::vec![0u8; stride * side];
    for py in 0..side {
        for px in 0..side {
            if symbol.module(px as i16 / GLYPH_SCALE, py as i16 / GLYPH_SCALE) {
                data[py * stride + px / 8] |= 0x80 >> (px % 8);
            }
        }
    }
    let side = side as i16;
    canvas::draw_bitmap(x + GLYPH_FRAME, y + GLYPH_FRAME, side, side, &data)
}

/// Black mark on a dark card for an expired pass.
fn expired_mark(right: i16, y: i16) -> Result<()> {
    let label = tr_key("expired");
    let width = small_width(label) + 6;
    in_white(|| canvas::draw_rect(right - width, y - 2, width, SMALL_LINE + 1, true))?;
    text(right - width + 3, y, label, Font::Small, Ink::Black)
}

/// A field as a small label above its value.
fn small_field(x: i16, y: i16, width: i16, (label, value): &Field) -> Result<()> {
    let line = |s: &str| cut(s, width, SMALL_W);
    text(x, y, &line(label), Font::Small, Ink::White)?;
    text(x, y + SMALL_LINE, &line(value), Font::Small, Ink::White)?;
    // The label is underlined, so it does not read as a value.
    let rule = small_width(&line(label));
    in_white(|| canvas::hline(x, y + SMALL_LINE - 2, rule))
}

/// The home screen: a stack of cards with the selected one in front.
pub fn home(cards: &[Card], selected: usize) -> Result<()> {
    canvas::clear()?;
    let shown = window(cards.len(), selected, CARDS);
    let front_h = STACK_H - STRIP_H * (shown.len() as i16 - 1);
    let mut y = 0;
    for i in shown {
        if i == selected {
            front_card(y, front_h, &cards[i])?;
            y += front_h;
        } else {
            let below = if i < selected { OVERLAP } else { 0 };
            strip(y, STRIP_H + below, &cards[i])?;
            y += STRIP_H;
        }
    }
    let position = format!("{}/{}", selected + 1, cards.len());
    footer(tr_key("home_keys"), &position)?;
    canvas::commit(false)
}

fn strip(y: i16, height: i16, card: &Card) -> Result<()> {
    in_white(|| canvas::draw_round_rect(2, y, W - 4, height, RADIUS, true))?;
    canvas::draw_round_rect(2, y, W - 4, height, RADIUS, false)?;
    let label = card.symbol.label();
    let room = W - 3 * PAD - small_width(label);
    text(
        PAD,
        y,
        &cut(card.name, room, BOLD_W),
        Font::Bold,
        Ink::Black,
    )?;
    text_right(W - PAD, y + 6, label, Ink::Black)
}

fn front_card(y: i16, height: i16, card: &Card) -> Result<()> {
    canvas::draw_round_rect(2, y, W - 4, height, RADIUS, true)?;
    in_white(|| {
        canvas::draw_circle(PERFORATION_X, y, NOTCH, true)?;
        canvas::draw_circle(PERFORATION_X, y + height - 1, NOTCH, true)?;
        let mut dot = y + NOTCH + 4;
        while dot < y + height - NOTCH - 4 {
            canvas::vline(PERFORATION_X, dot, DOT_PITCH / 2)?;
            dot += DOT_PITCH;
        }
        Ok(())
    })?;

    let room = PERFORATION_X - PAD - 6;
    let fields_y = y + height - 2 * SMALL_LINE - 4;
    let mut line_y = y + 6;
    if !card.issuer.is_empty() {
        let issuer = cut(card.issuer, room, SMALL_W);
        text(PAD, line_y, &issuer, Font::Small, Ink::White)?;
        line_y += SMALL_LINE;
    }
    // The name in large letters when it fits, else in as many lines as fit.
    let fits = |char_width: i16, line: i16| {
        let lines = ((fields_y - line_y) / line).max(1) as usize;
        wrap(card.name, (room / char_width) as usize, lines)
    };
    let large = fits(LARGE_W, LARGE_LINE);
    let whole = !large.last().is_some_and(|l| l.ends_with(".."));
    let (font, step, lines) = if whole {
        (Font::Large, LARGE_LINE, large)
    } else {
        (Font::Bold, 17, fits(BOLD_W, 17))
    };
    for line in &lines {
        text(PAD, line_y, line, font, Ink::White)?;
        line_y += step;
    }
    let width = room / 2;
    for (i, field) in card.highlights.iter().take(2).enumerate() {
        small_field(PAD + i as i16 * width, fields_y, width - SMALL_W, field)?;
    }

    let center = (PERFORATION_X + W - 2) / 2;
    let tile_y = y + (height - GLYPH_BOX - SMALL_LINE - 2) / 2;
    symbol_tile(center - GLYPH_BOX / 2, tile_y, card.symbol)?;
    let label_y = tile_y + GLYPH_BOX + 4;
    if card.expired {
        let half = small_width(tr_key("expired")) / 2 + 3;
        return expired_mark(center + half, label_y);
    }
    let label = card.symbol.label();
    let x = center - small_width(label) / 2;
    text(x, label_y, label, Font::Small, Ink::White)
}

/// A line of text while the badge is at work.
pub fn waiting(line: &str) -> Result<()> {
    canvas::clear()?;
    text(PAD, H / 2 - 8, line, Font::Bold, Ink::Black)?;
    canvas::commit(false)
}

/// The home screen without passes: a wallet and the ways to fill it.
pub fn empty(loading: bool) -> Result<()> {
    canvas::clear()?;
    if loading {
        return waiting(tr_key("loading"));
    }
    let (x, y) = (PAD, 26);
    // Two cards that look out of the wallet.
    canvas::draw_round_rect(x + 12, y - 14, 52, 30, 4, false)?;
    in_white(|| canvas::draw_round_rect(x + 6, y - 6, 64, 30, 4, true))?;
    canvas::draw_round_rect(x + 6, y - 6, 64, 30, 4, false)?;
    canvas::draw_round_rect(x, y + 4, 78, 54, RADIUS, true)?;
    in_white(|| {
        canvas::hline(x + 4, y + 12, 70)?;
        canvas::draw_round_rect(x + 52, y + 24, 30, 18, 5, true)
    })?;
    canvas::draw_round_rect(x + 54, y + 26, 26, 14, 4, true)?;
    in_white(|| canvas::draw_circle(x + 62, y + 32, 2, true))?;

    let left = 108;
    text(left, 14, tr_key("empty"), Font::Bold, Ink::Black)?;
    let columns = ((W - left) / SMALL_W) as usize;
    let mut line_y = 40;
    for line in wrap(tr_key("empty_hint"), columns, 6) {
        text(left, line_y, &line, Font::Small, Ink::Black)?;
        line_y += SMALL_LINE + 1;
    }
    footer(tr_key("empty_keys"), "")?;
    canvas::commit(false)
}

/// A square code over the full height next to a torn-off stub.
pub fn square_code(card: &Card, code: &Bitmap) -> Result<()> {
    canvas::clear()?;
    bitmap_centered(code, 0, SQUARE as i16, 0, H)?;
    canvas::draw_rect(STUB_X, 0, W - STUB_X, H, true)?;
    in_white(|| {
        for i in 0..=H / (4 * TOOTH) {
            canvas::draw_circle(STUB_X, i * 4 * TOOTH, TOOTH, true)?;
        }
        Ok(())
    })?;
    let left = STUB_X + PAD;
    let room = W - left - 4;
    let mut y = 6;
    if !card.issuer.is_empty() {
        text(
            left,
            y,
            &cut(card.issuer, room, SMALL_W),
            Font::Small,
            Ink::White,
        )?;
        y += SMALL_LINE;
    }
    for line in wrap(card.name, (room / BOLD_W) as usize, 3) {
        text(left, y, &line, Font::Bold, Ink::White)?;
        y += 17;
    }
    y += 4;
    if card.expired {
        expired_mark(left + small_width(tr_key("expired")) + 6, y + 2)?;
        y += 2 * SMALL_LINE;
    }
    for field in card.highlights {
        if y + 2 * SMALL_LINE > FOOTER_Y - 4 {
            break;
        }
        small_field(left, y, room, field)?;
        y += 2 * SMALL_LINE + 3;
    }
    text(left, FOOTER_Y, tr_key("code_keys"), Font::Small, Ink::White)?;
    canvas::commit(true)
}

/// A wide code below a band with the name.
pub fn wide_code(card: &Card, code: &Bitmap, content: &str) -> Result<()> {
    canvas::clear()?;
    let mark = small_width(tr_key("expired")) + PAD;
    let right = if card.expired { mark } else { 0 };
    band(&cut(card.name, W - 2 * PAD - right, BOLD_W))?;
    if card.expired {
        expired_mark(W - PAD, 8)?;
    }
    bitmap_centered(code, 0, W, WIDE_Y, WIDE_H as i16)?;
    let content = cut(content, W - 2 * PAD, SMALL_W);
    let x = (W - small_width(&content)) / 2;
    text(
        x,
        FOOTER_Y - SMALL_LINE - 1,
        &content,
        Font::Small,
        Ink::Black,
    )?;
    footer(tr_key("code_keys"), card.symbol.label())?;
    canvas::commit(true)
}

/// One page of the fields.
pub fn details(name: &str, page: &[Line], number: usize, count: usize) -> Result<()> {
    canvas::clear()?;
    let position = format!("{number}/{count}");
    let room = W - 3 * PAD - small_width(&position);
    band(&cut(name, room, BOLD_W))?;
    text_right(W - PAD, 8, &position, Ink::White)?;
    for line in page {
        let y = DETAILS_Y + line.y;
        match line.style {
            Style::Label => {
                canvas::draw_rect(PAD - 6, y + 1, 3, 6, true)?;
                text(PAD, y, &line.text, Font::Small, Ink::Black)?;
            }
            Style::Bold => text(PAD, y, &line.text, Font::Bold, Ink::Black)?,
            Style::Small => text(PAD, y, &line.text, Font::Small, Ink::Black)?,
        }
    }
    canvas::commit(false)
}

/// Black title band with a torn lower edge.
fn band(title: &str) -> Result<()> {
    canvas::draw_rect(0, 0, W, BAND_H, true)?;
    in_white(|| {
        for i in 0..=W / (4 * TOOTH) {
            canvas::draw_circle(i * 4 * TOOTH, BAND_H, TOOTH - 1, true)?;
        }
        Ok(())
    })?;
    text(PAD, 2, title, Font::Bold, Ink::White)
}

fn bitmap_centered(code: &Bitmap, x: i16, width: i16, y: i16, height: i16) -> Result<()> {
    let (w, h) = (code.width as i16, code.height as i16);
    canvas::draw_bitmap(x + (width - w) / 2, y + (height - h) / 2, w, h, &code.data)
}
