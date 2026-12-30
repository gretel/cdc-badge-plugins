//! \file
//! \brief Draws the 16-colour sprite of a card as a black and white bitmap.
//!        Pure, host-testable.
//!
//! Palettes: https://codeberg.org/Mysteryhack/creature-code (`extras/types.json`),
//! MIT, Copyright (c) 2026 Mysteryhack.

use crate::card::{Card, SPRITE_SIDE};
use alloc::vec;
use alloc::vec::Vec;

/// 4x4 ordered-dither matrix; thresholds 0..15.
const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
/// Black pixels of 16 for the darkest and the lightest colour but white.
const INK_MAX: u32 = 16;
const INK_MIN: u32 = 3;
/// Palette index of white.
const WHITE: usize = 15;
/// A colour counts for the contrast of a sprite from this share of the pixels
/// on, in percent.
const SHARE_MIN: usize = 5;
/// Sprites with a smaller ink difference between those colours are stretched.
const CONTRAST_MIN: u32 = 6;

/// 0xRRGGBB of the colours 0 to 14 of each type; colour 15 is white.
const PALETTES: [[u32; WHITE]; 8] = [
    [
        0x1f1723, 0x3c2f52, 0xb22741, 0x4656a5, 0xf5464c, 0xd86830, 0x8c7f90, 0x4995f3, 0x3ec54b,
        0xf09548, 0xbcb0b3, 0xf79c88, 0x72deeb, 0xb4e656, 0xefd081,
    ],
    [
        0x53437f, 0x2c6f99, 0x8e586f, 0x00bcaa, 0x9968e2, 0x6d81ff, 0xff5470, 0xc48f9e, 0xa89fcc,
        0xbe9bff, 0xff9b71, 0x7fceff, 0xff9bb6, 0xffd9ae, 0xffd9e8,
    ],
    [
        0x000000, 0x00007e, 0x0000ff, 0x7e0000, 0x7e007e, 0x047e00, 0xfe0000, 0x047e7e, 0xfe00ff,
        0x7e7e00, 0x7e7e7e, 0x06ff04, 0x06ffff, 0xbebebe, 0xffff04,
    ],
    [
        0x232228, 0x284261, 0x1e7453, 0x754d45, 0x5f5854, 0x2485a6, 0xc65046, 0x55a058, 0x878573,
        0x54bad2, 0xa1bf41, 0xe6928a, 0xb8b095, 0xe3c054, 0xc3d5c7,
    ],
    [
        0x4b3d44, 0x774251, 0x4e5463, 0x645355, 0x9c524e, 0x846d59, 0x5b7d73, 0x7d7b62, 0x8c7c79,
        0xb97a60, 0xa88a5e, 0x8e9f7d, 0xaaa25d, 0xa99c8d, 0xcca87b,
    ],
    [
        0x000000, 0x181818, 0x282828, 0x383838, 0x474747, 0x565656, 0x646464, 0x717171, 0x7e7e7e,
        0x8c8c8c, 0x9b9b9b, 0xababab, 0xbdbdbd, 0xd1d1d1, 0xe7e7e7,
    ],
    [
        0x00033c, 0x602288, 0x003884, 0x2a2e79, 0x005260, 0xb10585, 0xff004e, 0xac29ce, 0x009d4a,
        0x008ac5, 0x4e6ea8, 0xff5cff, 0x0aff52, 0x00f7ff, 0xadd4fa,
    ],
    [
        0x28282e, 0x6c5671, 0x87a889, 0xf98284, 0xb0a9e4, 0xdea38b, 0xaccce4, 0xfeaae4, 0xd9c8bf,
        0xffc384, 0xb0eb93, 0xb3e3da, 0xe9f59d, 0xffe6c6, 0xfff7a0,
    ],
];

/// Brightness of a colour, 0 to 255000 (ITU-R BT.601).
fn luma(rgb: u32) -> u32 {
    299 * (rgb >> 16) + 587 * (rgb >> 8 & 0xFF) + 114 * (rgb & 0xFF)
}

/// Black pixels of 16 for each colour of a type, spread over the brightness
/// range of its palette.
fn inks(kind: u8) -> [u8; WHITE + 1] {
    let lumas = PALETTES[usize::from(kind) - 1].map(luma);
    let (dark, light) = range(lumas.into_iter());
    let mut inks = [0; WHITE + 1];
    for (ink, luma) in inks.iter_mut().zip(lumas) {
        *ink = (INK_MIN + (light - luma) * (INK_MAX - INK_MIN) / (light - dark)) as u8;
    }
    inks
}

fn range(values: impl Iterator<Item = u32>) -> (u32, u32) {
    values.fold((u32::MAX, 0), |(lo, hi), v| (lo.min(v), hi.max(v)))
}

/// Like [`inks`], but spread from black to white over the colours that count
/// in the sprite when these would look alike.
fn sprite_inks(card: &Card) -> [u8; WHITE + 1] {
    const PIXELS: usize = SPRITE_SIDE * SPRITE_SIDE;
    let kind = card.id().kind;
    let inks = inks(kind);
    let mut counts = [0; WHITE + 1];
    for i in 0..PIXELS {
        counts[usize::from(card.pixel(i % SPRITE_SIDE, i / SPRITE_SIDE))] += 1;
    }
    let palette = &PALETTES[usize::from(kind) - 1];
    let luma = |colour: usize| {
        palette
            .get(colour)
            .map_or(luma(0xFF_FF_FF), |rgb| luma(*rgb))
    };
    let used = (0..=WHITE).filter(|c| counts[*c] * 100 >= PIXELS * SHARE_MIN);
    let (dark, light) = range(used.clone().map(luma));
    let (least, most) = range(used.map(|c| inks[c].into()));
    if dark >= light || most - least >= CONTRAST_MIN {
        return inks;
    }
    core::array::from_fn(|c| {
        ((light - luma(c).clamp(dark, light)) * INK_MAX / (light - dark)) as u8
    })
}

/// The shape of the creature in solid black: all but the colour that covers most
/// of the border. A bitmap like that of [`render`].
pub fn silhouette(card: &Card, scale: usize, mirrored: bool) -> Vec<u8> {
    let last = SPRITE_SIDE - 1;
    let mut counts = [0; WHITE + 1];
    for i in 0..last {
        for (x, y) in [(i, 0), (last, i), (last - i, last), (0, last - i)] {
            counts[usize::from(card.pixel(x, y))] += 1;
        }
    }
    let ground = (0..=WHITE).max_by_key(|c| counts[*c]).unwrap_or(WHITE);
    let mut inks = [INK_MAX as u8; WHITE + 1];
    inks[ground] = 0;
    draw(card, scale, mirrored, &inks)
}

/// Bitmap for `canvas::draw_bitmap` with sides of `SPRITE_SIDE * scale`
/// pixels: byte-padded rows, MSB first, set bit = black. `mirrored` swaps left
/// and right.
pub fn render(card: &Card, scale: usize, mirrored: bool) -> Vec<u8> {
    draw(card, scale, mirrored, &sprite_inks(card))
}

fn draw(card: &Card, scale: usize, mirrored: bool, inks: &[u8; WHITE + 1]) -> Vec<u8> {
    let side = SPRITE_SIDE * scale;
    let stride = side.div_ceil(8);
    let mut out = vec![0; stride * side];
    for y in 0..side {
        for x in 0..side {
            let from = if mirrored { side - 1 - x } else { x };
            let ink = inks[usize::from(card.pixel(from / scale, y / scale))];
            if BAYER[y % 4][x % 4] < ink {
                out[y * stride + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::{sample, PAYLOAD_LEN};

    /// A card whose whole sprite has one colour.
    fn plain(colour: u8, kind: u8) -> Card {
        let mut p: [u8; PAYLOAD_LEN] = *sample::card(1, kind).payload();
        p[9..731].fill(colour << 4 | colour);
        Card::from_payload(&p).unwrap()
    }

    fn black(bitmap: &[u8]) -> u32 {
        bitmap.iter().map(|b| b.count_ones()).sum()
    }

    #[test]
    fn sizes() {
        let card = sample::card(1, 1);
        assert_eq!(
            [1, 2, 3].map(|s| render(&card, s, false).len()),
            [5 * 38, 10 * 76, 15 * 114]
        );
    }

    #[test]
    fn white_stays_white_and_every_colour_shows() {
        for kind in 1..=8 {
            assert_eq!(black(&render(&plain(15, kind), 2, false)), 0);
            let ink: Vec<u32> = (0..15)
                .map(|c| black(&render(&plain(c, kind), 2, false)))
                .collect();
            assert!(ink.iter().all(|i| *i > 76 * 76 / 8));
            assert_eq!(ink.iter().max(), Some(&(76 * 76)));
        }
    }

    #[test]
    fn darker_colours_get_more_ink() {
        // The colours of the type Ghost go from black to light grey.
        let inks = inks(6);
        assert!(inks.is_sorted_by(|a, b| a >= b));
        assert_eq!((inks[0], inks[14], inks[15]), (16, 3, 0));
    }

    /// A card of the type Daemon with `percent` of the pixels in colour 8, the
    /// others in colour 1, and a few in `extra`.
    fn two_colours(percent: usize, extra: u8) -> Card {
        let mut p = *sample::card(1, 7).payload();
        let pixels = &mut p[9..731];
        pixels.fill(0x11);
        let end = pixels.len() * percent / 100;
        pixels[..end].fill(0x88);
        pixels[700..].fill(extra << 4 | extra);
        Card::from_payload(&p).unwrap()
    }

    #[test]
    fn colours_that_look_alike_are_stretched() {
        let plain = inks(7);
        assert_eq!((plain[1], plain[8]), (12, 9));
        let stretched = sprite_inks(&two_colours(34, 0));
        assert_eq!((stretched[1], stretched[8]), (16, 0));
        // Rare colours outside the range take its ends.
        assert_eq!((stretched[0], stretched[14]), (16, 0));
        // One colour alone has no contrast to stretch.
        assert_eq!(sprite_inks(&two_colours(2, 0)), plain);
        let mut p = *two_colours(34, 0).payload();
        p[600..731].fill(0xFF);
        assert_eq!(sprite_inks(&Card::from_payload(&p).unwrap()), plain);
    }

    #[test]
    fn a_silhouette_leaves_out_the_ground() {
        let mut p = *plain(7, 6).payload();
        // Three pixels in the middle.
        p[9 + 19 * 19..][..2].copy_from_slice(&[0x12, 0x37]);
        let shape = silhouette(&Card::from_payload(&p).unwrap(), 1, false);
        assert_eq!(black(&shape), 3);
        assert_eq!(black(&silhouette(&plain(3, 1), 2, false)), 0);
    }

    #[test]
    fn pixels_keep_their_place() {
        let mut p = *plain(15, 6).payload();
        // Pixel (3, 1): the left half of byte (38 + 3) / 2 is pixel (2, 1).
        p[9 + 20] = 0xF0;
        let card = Card::from_payload(&p).unwrap();
        for (mirrored, columns) in [(false, 9..12), (true, 102..105)] {
            let bitmap = render(&card, 3, mirrored);
            for y in 0..114 {
                for x in 0..114 {
                    let set = bitmap[y * 15 + x / 8] & (0x80 >> (x % 8)) != 0;
                    assert_eq!(set, columns.contains(&x) && (3..6).contains(&y));
                }
            }
        }
    }
}
