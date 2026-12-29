//! \file
//! \brief The codes of a pass as bitmaps scaled to the screen.

use alloc::vec;
use alloc::vec::Vec;
use anyd::codes::aztec::AztecEncoder;
use anyd::codes::code128::{Code128Encoder, Code128Input};
use anyd::codes::pdf417::{EcLevel as Pdf417Level, Pdf417Encoder};
use anyd::codes::qr::{EcLevel as QrLevel, QrEncoder};
use anyd::output::{BitMatrix, Encoding};
use anyd::traits::Encode;
use anyd::Segment;

/// White modules around a QR code. The screen around it is white too.
pub const QR_QUIET: u16 = 2;
const AZTEC_QUIET: u16 = 1;
const PDF417_QUIET: u16 = 2;
const CODE128_QUIET: u16 = 10;
/// Rows of modules `anyd` gives each row of a PDF417 code.
const PDF417_MATRIX_ROW: usize = 3;
/// Height of a PDF417 row in module widths: what the standard asks for, what
/// readers still take, and what brings nothing any more.
const PDF417_ROW_MIN: u16 = 3;
const PDF417_ROW_POOR: u16 = 2;
const PDF417_ROW_MAX: u16 = 5;
/// More data columns are wider than the screen.
const PDF417_COLUMNS: core::ops::RangeInclusive<usize> = 1..=12;
/// More bytes fit the screen in no type.
const DATA_MAX: usize = 2048;
/// 16 error correction codewords.
const PDF417_LEVEL: u8 = 3;

/// Code types a pass can carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Qr,
    Aztec,
    Pdf417,
    Code128,
}

impl Format {
    /// The type for a `format` value of `pass.json`.
    pub fn parse(name: &str) -> Option<Self> {
        let all = [Self::Qr, Self::Aztec, Self::Pdf417, Self::Code128];
        all.into_iter().find(|format| format.name() == name)
    }

    /// The `format` value of `pass.json`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Qr => "PKBarcodeFormatQR",
            Self::Aztec => "PKBarcodeFormatAztec",
            Self::Pdf417 => "PKBarcodeFormatPDF417",
            Self::Code128 => "PKBarcodeFormatCode128",
        }
    }
}

/// 1-bpp bitmap as `canvas::draw_bitmap` takes it: rows padded to whole bytes,
/// most significant bit first, a set bit is black.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bitmap {
    pub width: u16,
    pub height: u16,
    pub data: Vec<u8>,
}

impl Bitmap {
    /// Draws `columns` x `rows` modules, each `scale.0` x `scale.1` pixels,
    /// with `quiet` white pixels to each side and above and below.
    fn draw(
        (columns, rows): (u16, u16),
        scale: (u16, u16),
        quiet: (u16, u16),
        black: impl Fn(usize, usize) -> bool,
    ) -> Self {
        let width = columns * scale.0 + 2 * quiet.0;
        let height = rows * scale.1 + 2 * quiet.1;
        let stride = usize::from(width).div_ceil(8);
        let mut data = vec![0; stride * usize::from(height)];
        for y in 0..rows * scale.1 {
            for x in 0..columns * scale.0 {
                if black(usize::from(x / scale.0), usize::from(y / scale.1)) {
                    let (x, y) = (usize::from(x + quiet.0), usize::from(y + quiet.1));
                    data[y * stride + x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        Self {
            width,
            height,
            data,
        }
    }
}

/// `data` as a code of `format` with its quiet zone, at the largest whole
/// module size within `max_w` x `max_h` pixels. `None` when the type cannot
/// carry the data or the code does not fit.
pub fn fit(format: Format, data: &[u8], max_w: u16, max_h: u16) -> Option<Bitmap> {
    if data.is_empty() || data.len() > DATA_MAX {
        return None;
    }
    match format {
        Format::Qr => {
            let encoder = QrEncoder::new();
            let symbol = encoder.build(vec![Segment::byte(data)], QrLevel::L).ok()?;
            square(
                &matrix(encoder.encode(&symbol).ok()?)?,
                QR_QUIET,
                max_w,
                max_h,
            )
        }
        Format::Aztec => {
            let encoder = AztecEncoder::new();
            let symbol = encoder.build(vec![Segment::byte(data)]).ok()?;
            square(
                &matrix(encoder.encode(&symbol).ok()?)?,
                AZTEC_QUIET,
                max_w,
                max_h,
            )
        }
        Format::Pdf417 => pdf417(data, max_w, max_h),
        Format::Code128 => code128(data, max_w, max_h),
    }
}

fn matrix(encoding: Encoding) -> Option<BitMatrix> {
    match encoding {
        Encoding::Matrix(m) => Some(m),
        Encoding::Linear(_) => None,
    }
}

fn square(m: &BitMatrix, quiet: u16, max_w: u16, max_h: u16) -> Option<Bitmap> {
    let side = u16::try_from(m.width()).ok()?;
    let scale = max_w.min(max_h) / (side + 2 * quiet);
    if scale == 0 {
        return None;
    }
    let quiet = quiet * scale;
    Some(Bitmap::draw(
        (side, side),
        (scale, scale),
        (quiet, quiet),
        |x, y| m.get(x, y),
    ))
}

/// Takes the number of columns that gives full rows, then the widest modules,
/// then the highest rows.
fn pdf417(data: &[u8], max_w: u16, max_h: u16) -> Option<Bitmap> {
    let printable = data.iter().all(|b| (b' '..=b'~').contains(b));
    let segments = vec![if printable {
        Segment::alphanumeric(data)
    } else {
        Segment::byte(data)
    }];
    let level = Pdf417Level::new(PDF417_LEVEL)?;
    let encoder = Pdf417Encoder::new();
    let mut best: Option<((bool, u16, u16), BitMatrix)> = None;
    for columns in PDF417_COLUMNS {
        let symbol = encoder.build_sized(segments.clone(), level, Some(columns));
        let Some(m) = symbol
            .and_then(|s| encoder.encode(&s))
            .ok()
            .and_then(matrix)
        else {
            continue;
        };
        let width = u16::try_from(m.width()).ok()? + 2 * PDF417_QUIET;
        let rows = u16::try_from(m.height() / PDF417_MATRIX_ROW).ok()?;
        for scale in 1..=max_w / width {
            let free = max_h.saturating_sub(2 * PDF417_QUIET * scale);
            let row = (free / rows).min(PDF417_ROW_MAX * scale);
            let rank = (row >= PDF417_ROW_MIN * scale, scale, row);
            if row >= PDF417_ROW_POOR * scale && best.as_ref().is_none_or(|(r, _)| rank > *r) {
                best = Some((rank, m.clone()));
            }
        }
    }
    let ((_, scale, row), m) = best?;
    let quiet = PDF417_QUIET * scale;
    Some(Bitmap::draw(
        (
            u16::try_from(m.width()).ok()?,
            u16::try_from(m.height() / PDF417_MATRIX_ROW).ok()?,
        ),
        (scale, row),
        (quiet, quiet),
        |x, y| m.get(x, y * PDF417_MATRIX_ROW),
    ))
}

fn code128(data: &[u8], max_w: u16, max_h: u16) -> Option<Bitmap> {
    let encoder = Code128Encoder::new();
    let input: Vec<_> = data.iter().map(|&b| Code128Input::Data(b)).collect();
    let Encoding::Linear(bars) = encoder.encode(&encoder.build(&input).ok()?).ok()? else {
        return None;
    };
    let columns = u16::try_from(bars.modules.len()).ok()?;
    let scale = max_w / (columns + 2 * CODE128_QUIET);
    if scale == 0 || max_h == 0 {
        return None;
    }
    Some(Bitmap::draw(
        (columns, 1),
        (scale, max_h),
        (CODE128_QUIET * scale, 0),
        |x, _| bars.modules[x],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Format; 4] = [Format::Qr, Format::Aztec, Format::Pdf417, Format::Code128];
    const MATRIX: [Format; 3] = [Format::Qr, Format::Aztec, Format::Pdf417];
    const TICKET: &[u8] = b"abcdefghijklmnopqrstuvwxyz01234567890123";

    /// Lengths of the runs of equal pixels in row `y`, the first one white.
    fn runs(b: &Bitmap, y: u16) -> Vec<usize> {
        let stride = usize::from(b.width).div_ceil(8);
        let black = |x: usize| b.data[usize::from(y) * stride + x / 8] & (0x80 >> (x % 8)) != 0;
        let mut runs = vec![0];
        let mut last = false;
        for x in 0..usize::from(b.width) {
            if black(x) != last {
                runs.push(0);
                last = !last;
            }
            *runs.last_mut().unwrap() += 1;
        }
        runs
    }

    #[test]
    fn format_names_of_a_pass() {
        assert_eq!(Format::parse("PKBarcodeFormatQR"), Some(Format::Qr));
        assert_eq!(Format::parse("PKBarcodeFormatAztec"), Some(Format::Aztec));
        assert_eq!(Format::parse("PKBarcodeFormatPDF417"), Some(Format::Pdf417));
        assert_eq!(
            Format::parse("PKBarcodeFormatCode128"),
            Some(Format::Code128)
        );
        assert_eq!(Format::parse("PKBarcodeFormatEAN"), None);
    }

    #[test]
    fn every_matrix_format_fits_a_ticket_code() {
        for format in MATRIX {
            let b = fit(format, TICKET, 296, 112).unwrap_or_else(|| panic!("{format:?}"));
            assert!(b.width <= 296 && b.height <= 112, "{format:?}");
            assert_eq!(
                b.data.len(),
                usize::from(b.width).div_ceil(8) * usize::from(b.height)
            );
        }
        // 29 modules and 2 white ones per side at 3 pixels each.
        assert_eq!(fit(Format::Qr, TICKET, 296, 112).unwrap().width, 33 * 3);
    }

    #[test]
    fn binary_data_is_encoded() {
        for format in MATRIX {
            assert!(
                fit(format, &[0x00, 0xE9, 0xFF], 296, 112).is_some(),
                "{format:?}"
            );
        }
    }

    #[test]
    fn too_much_or_no_data() {
        assert!(fit(Format::Code128, &[b'x'; 60], 296, 112).is_none());
        assert!(fit(Format::Pdf417, &[b'x'; 2000], 296, 112).is_none());
        for format in ALL {
            // The width of 5953 letters in Code 128 is above 65535 modules.
            for len in [5953, 100_000] {
                assert!(
                    fit(format, &vec![b'x'; len], 296, 112).is_none(),
                    "{format:?}"
                );
            }
            assert!(fit(format, b"", 296, 112).is_none(), "{format:?}");
        }
    }

    #[test]
    fn code128_keeps_the_quiet_zone_and_takes_the_height() {
        let b = fit(Format::Code128, b"123456", 296, 100).unwrap();
        assert_eq!(b.height, 100);
        // 68 modules and 10 white ones per side at 3 pixels each.
        assert_eq!(b.width, 88 * 3);
        let runs = runs(&b, 50);
        assert_eq!((runs[0], *runs.last().unwrap()), (30, 30));
    }

    #[test]
    fn a_large_ticket_still_fits_as_aztec() {
        // Size of a signed train ticket.
        let data: Vec<u8> = (0..400u32).map(|i| (i * 7919 >> 3) as u8).collect();
        assert!(fit(Format::Aztec, &data, 128, 128).is_some());
    }
}
