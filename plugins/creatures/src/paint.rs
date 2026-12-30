//! \file
//! \brief What the pages share: texts, frames, banners, bars and pictograms.

use crate::card::{Card, SPRITE_SIDE};
use crate::icons::{self, Icon};
use crate::sprite;
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::{canvas, Result};

pub const W: i16 = 296;
pub const H: i16 = 128;
pub const PAD: i16 = 4;
/// Pixels of a character and of a line in the small font.
pub const CHAR_W: i16 = 6;
pub const LINE: i16 = 11;
/// Pixels of a character and of a line in the bold font, and its baseline below the
/// top of a line.
pub const BOLD_W: i16 = 11;
pub const BOLD_LINE: i16 = 16;
const BOLD_ASCENT: i16 = 12;
const LARGE_W: i16 = 14;
const LARGE_ASCENT: i16 = 16;
/// Top of the line with the keys.
pub const FOOTER_Y: i16 = H - 9;

/// Height of an inverted band across the page, and of a banner with bold text.
pub const BAND_H: i16 = 14;
pub const BANNER_H: i16 = 18;
const RADIUS: i16 = 5;

/// Sprite sizes: next to text, and as the main thing of a page.
pub const SCALE: usize = 2;
pub const SCALE_LARGE: usize = 3;
pub const SPRITE_W: i16 = (SPRITE_SIDE * SCALE) as i16;
const LARGE: i16 = (SPRITE_SIDE * SCALE_LARGE) as i16;

/// Stage with a large sprite, and the column next to it.
const STAGE_X: i16 = 11;
const STAGE_W: i16 = LARGE + 8;
const STAGE_Y: i16 = (H - STAGE_W) / 2;
const RAYS_W: i16 = 2 * STAGE_X + STAGE_W;
pub const SIDE_X: i16 = RAYS_W + 6;
pub const SIDE_W: i16 = W - SIDE_X - 3;

pub fn width(line: &str) -> i16 {
    line.chars().count() as i16 * CHAR_W
}

pub fn small(x: i16, y: i16, line: &str) -> Result<()> {
    canvas::set_font(canvas::FONT_BUILTIN)?;
    canvas::draw_text(x, y, line)
}

pub fn small_right(right: i16, y: i16, line: &str) -> Result<()> {
    small(right - width(line), y, line)
}

pub fn small_centred(middle: i16, y: i16, line: &str) -> Result<()> {
    small(middle - width(line) / 2, y, line)
}

pub fn bold(x: i16, y: i16, line: &str) -> Result<()> {
    canvas::set_font(canvas::FONT_BOLD_9PT)?;
    canvas::draw_text(x, y + BOLD_ASCENT, line)
}

/// The first lines of `text` with at most `columns` characters, broken at spaces
/// where possible.
pub fn wrap(text: &str, columns: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split(' ') {
        let mut word: Vec<char> = word.chars().collect();
        if let Some(line) = lines.last_mut() {
            if line.chars().count() + 1 + word.len() <= columns {
                line.push(' ');
                line.extend(word);
                continue;
            }
        }
        while word.len() > columns {
            lines.push(word.drain(..columns).collect());
        }
        lines.push(word.into_iter().collect());
    }
    lines
}

/// Whether `lines` break `text` only at its spaces.
fn is_whole(lines: &[String], text: &str) -> bool {
    lines.join(" ") == text
}

/// A name in the largest font that shows all of it in `width` pixels and two bold
/// lines of height.
pub fn title(x: i16, y: i16, width: i16, name: &str) -> Result<()> {
    let count = name.chars().count() as i16;
    if count * LARGE_W <= width {
        canvas::set_font(canvas::FONT_BOLD_12PT)?;
        return canvas::draw_text(x, y + LARGE_ASCENT + 4, name);
    }
    if count * BOLD_W <= width {
        return bold(x, y + BOLD_LINE / 2, name);
    }
    let lines = wrap(name, (width / BOLD_W) as usize);
    if lines.len() == 2 && is_whole(&lines, name) {
        for (line, y) in lines.iter().zip([y, y + BOLD_LINE]) {
            bold(x, y, line)?;
        }
        return Ok(());
    }
    let lines = wrap(name, (width / CHAR_W) as usize);
    for (line, y) in lines.iter().zip([y + 5, y + 5 + LINE]) {
        small(x, y, line)?;
    }
    Ok(())
}

/// Runs `draw` with white shapes and white text.
pub fn inverted(draw: impl FnOnce() -> Result<()>) -> Result<()> {
    canvas::set_ink_white(true)?;
    canvas::set_text_inverted(true)?;
    draw()?;
    canvas::set_ink_white(false)?;
    canvas::set_text_inverted(false)
}

/// Black box with white content.
pub fn band(x: i16, y: i16, w: i16, h: i16, draw: impl FnOnce() -> Result<()>) -> Result<()> {
    canvas::draw_rect(x, y, w, h, true)?;
    inverted(draw)
}

/// Banner of the column next to the stage.
pub fn banner(text: &str) -> Result<()> {
    let count = text.chars().count() as i16;
    band(SIDE_X, STAGE_Y, SIDE_W, BANNER_H, || {
        bold(SIDE_X + (SIDE_W - count * BOLD_W) / 2, STAGE_Y + 3, text)
    })
}

/// Rounded double frame.
pub fn frame(x: i16, y: i16, w: i16, h: i16) -> Result<()> {
    canvas::draw_round_rect(x, y, w, h, RADIUS, false)?;
    canvas::draw_round_rect(x + 2, y + 2, w - 4, h - 4, RADIUS - 2, false)
}

/// Rounded label as wide as its text.
pub fn label(x: i16, y: i16, text: &str) -> Result<()> {
    canvas::draw_round_rect(x, y, width(text) + 7, LINE + 2, 4, false)?;
    small(x + 4, y + 3, text)
}

/// Bar filled by `value` of `max`.
pub fn meter(x: i16, y: i16, w: i16, h: i16, value: u32, max: u32) -> Result<()> {
    canvas::draw_rect(x, y, w, h, false)?;
    canvas::draw_rect(x, y, share(w, value, max), h, true)
}

/// Part of `width` for `value` of `max`; at least a pixel for a value above 0.
pub fn share(width: i16, value: u32, max: u32) -> i16 {
    let part = u64::from(value) * width as u64 / u64::from(max.max(1));
    (part as i16).clamp(i16::from(value > 0), width)
}

pub fn icon<const N: usize>(icon: &Icon<N>, x: i16, y: i16, scale: usize) -> Result<()> {
    let side = (N * scale) as i16;
    canvas::draw_bitmap(x, y, side, side, &icons::bitmap(icon, scale))
}

pub fn kind_icon(kind: u8, x: i16, y: i16) -> Result<()> {
    icon(icons::kind(kind), x, y, 1)
}

pub fn picture(card: &Card, x: i16, y: i16, scale: usize, mirrored: bool) -> Result<()> {
    let side = (SPRITE_SIDE * scale) as i16;
    canvas::draw_bitmap(x, y, side, side, &sprite::render(card, scale, mirrored))
}

/// Sprite in a thin frame.
pub fn framed(card: &Card, x: i16, y: i16) -> Result<()> {
    canvas::draw_rect(x, y, SPRITE_W + 4, SPRITE_W + 4, false)?;
    picture(card, x + 2, y + 2, SCALE, false)
}

/// How a creature stands on the stage.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pose {
    Plain,
    /// With rays behind it.
    Shining,
    /// Its black shape with rays behind it.
    Hidden,
}

/// Large sprite in a double frame on the left of an empty page.
pub fn stage(card: &Card, pose: Pose) -> Result<()> {
    canvas::clear()?;
    let (x, y) = (STAGE_X, STAGE_Y);
    if pose != Pose::Plain {
        rays()?;
        canvas::set_ink_white(true)?;
        canvas::draw_rect(x - 2, y - 2, STAGE_W + 4, STAGE_W + 4, true)?;
        canvas::set_ink_white(false)?;
    }
    frame(x, y, STAGE_W, STAGE_W)?;
    if pose == Pose::Hidden {
        let shape = sprite::silhouette(card, SCALE_LARGE, false);
        return canvas::draw_bitmap(x + 4, y + 4, LARGE, LARGE, &shape);
    }
    picture(card, x + 4, y + 4, SCALE_LARGE, false)
}

/// Wedges on both sides of the stage that point away from its middle.
fn rays() -> Result<()> {
    const WEDGES: i16 = 9;
    const PITCH: i16 = H / WEDGES;
    let (left, right) = (STAGE_X, STAGE_X + STAGE_W);
    for y in (0..WEDGES).map(|i| i * PITCH + PITCH / 2) {
        // Slope of the ray through the edge of the stage.
        let far = y + (y - H / 2) / 6;
        for (near_x, far_x) in [(left, 0), (right, RAYS_W - 1)] {
            canvas::draw_triangle(near_x, y, far_x, far - 3, far_x, far + 3, true)?;
        }
    }
    Ok(())
}

/// Two cards, one on the other, for a traded creature. `x`, `y` is the middle.
pub fn traded(x: i16, y: i16) -> Result<()> {
    const CARD_W: i16 = 17;
    const CARD_H: i16 = 22;
    for (left, top, is_front) in [(x - 14, y - 12, false), (x - 3, y - 4, true)] {
        canvas::set_ink_white(true)?;
        canvas::draw_rect(left - 2, top - 2, CARD_W + 4, CARD_H + 4, true)?;
        canvas::set_ink_white(false)?;
        canvas::draw_round_rect(left, top, CARD_W, CARD_H, 3, is_front)?;
        canvas::set_ink_white(is_front)?;
        // A picture and a line of text.
        canvas::draw_rect(left + 3, top + 3, CARD_W - 6, 9, is_front)?;
        canvas::hline(left + 3, top + 15, CARD_W - 6)?;
        canvas::hline(left + 3, top + 18, CARD_W - 9)?;
        canvas::set_ink_white(false)?;
    }
    Ok(())
}

/// Rosette with a check, for a signed card. `x`, `y` is its middle.
pub fn seal(x: i16, y: i16) -> Result<()> {
    const PETALS: [(i16, i16); 8] = [
        (9, 0),
        (6, 6),
        (0, 9),
        (-6, 6),
        (-9, 0),
        (-6, -6),
        (0, -9),
        (6, -6),
    ];
    canvas::draw_triangle(x - 8, y + 4, x - 9, y + 20, x - 1, y + 13, true)?;
    canvas::draw_triangle(x + 8, y + 4, x + 9, y + 20, x + 1, y + 13, true)?;
    for (dx, dy) in PETALS {
        canvas::draw_circle(x + dx, y + dy, 4, true)?;
    }
    canvas::set_ink_white(true)?;
    canvas::draw_circle(x, y, 8, true)?;
    canvas::set_ink_white(false)?;
    canvas::draw_circle(x, y, 7, false)?;
    for dy in 0..2 {
        canvas::draw_line(x - 4, y + dy, x - 1, y + 3 + dy)?;
        canvas::draw_line(x - 1, y + 3 + dy, x + 4, y - 3 + dy)?;
    }
    Ok(())
}
