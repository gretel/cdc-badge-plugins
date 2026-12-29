//! \file
//! \brief The type of a scanned code. The scanner puts a mark and an
//!        identifier of the type in front of the data. Pure, host-testable.

/// First byte of a scan that names its type: a control byte that no code in
/// use starts with. A scanner without the plugin's settings sends no mark.
pub const MARK: u8 = 0x01;

/// The discriminant is the byte in a stored record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    /// The scanner named none.
    Unknown = 0,
    Qr = 1,
    DataMatrix = 2,
    Pdf417 = 3,
    /// Any one-dimensional code. Scanner firmware V1.08 mixes up their
    /// identifiers, so they are not told apart by them.
    Barcode = 4,
}

impl Code {
    /// Takes the mark and the identifier off a scan. The matrix codes have the
    /// letters of the GM60 manual (appendix C), or `1`, LF and `5` from
    /// firmware V1.08.
    pub fn split(scan: &[u8]) -> (Self, &[u8]) {
        let [MARK, id, data @ ..] = scan else {
            return (Code::Unknown, scan);
        };
        let code = match id {
            b'Q' | b'1' => Code::Qr,
            b'u' | b'\n' => Code::DataMatrix,
            b'r' | b'5' => Code::Pdf417,
            _ => Code::Barcode,
        };
        (code, data)
    }

    pub fn from_stored(byte: u8) -> Self {
        [Code::Qr, Code::DataMatrix, Code::Pdf417, Code::Barcode]
            .into_iter()
            .find(|code| *code as u8 == byte)
            .unwrap_or(Code::Unknown)
    }

    /// `format` of a pass that shows a scan of this type again. A pass knows no
    /// Data Matrix, and of the barcodes only Code 128.
    pub fn pass_format(self) -> &'static str {
        match self {
            Code::Unknown | Code::Qr | Code::DataMatrix => "PKBarcodeFormatQR",
            Code::Pdf417 => "PKBarcodeFormatPDF417",
            Code::Barcode => "PKBarcodeFormatCode128",
        }
    }

    /// Name of the type, `None` for a QR code, an unknown type and a barcode
    /// that is no article number.
    pub fn name(self, text: &str) -> Option<&'static str> {
        match self {
            Code::Unknown | Code::Qr => None,
            Code::DataMatrix => Some("Data Matrix"),
            Code::Pdf417 => Some("PDF417"),
            Code::Barcode => article_number(text),
        }
    }
}

/// Type of an article number with the right check digit.
fn article_number(text: &str) -> Option<&'static str> {
    let name = match text.len() {
        8 => "EAN-8",
        12 => "UPC-A",
        13 => "EAN-13",
        _ => return None,
    };
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let sum: u32 = text
        .bytes()
        .rev()
        .zip([1, 3].into_iter().cycle())
        .map(|(digit, weight)| u32::from(digit - b'0') * weight)
        .sum();
    sum.is_multiple_of(10).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    // As sent by a GM6x with firmware V1.08.
    #[test]
    fn the_identifier_names_the_type() {
        for (scan, code, data) in [
            (&b"\x011Badge Test QR"[..], Code::Qr, &b"Badge Test QR"[..]),
            (b"\x01\nBadge Test DM", Code::DataMatrix, b"Badge Test DM"),
            (b"\x015Badge PDF", Code::Pdf417, b"Badge PDF"),
            (b"\x01\x004006381333931", Code::Barcode, b"4006381333931"),
            (b"\x01jBADGE39", Code::Barcode, b"BADGE39"),
            (b"\x01Qhi", Code::Qr, b"hi"),
            (b"\x011", Code::Qr, b""),
        ] {
            assert_eq!(Code::split(scan), (code, data));
        }
    }

    #[test]
    fn the_wallet_shows_the_type_a_reader_expects() {
        assert_eq!(Code::Qr.pass_format(), "PKBarcodeFormatQR");
        assert_eq!(Code::Unknown.pass_format(), "PKBarcodeFormatQR");
        assert_eq!(Code::DataMatrix.pass_format(), "PKBarcodeFormatQR");
        assert_eq!(Code::Pdf417.pass_format(), "PKBarcodeFormatPDF417");
        assert_eq!(Code::Barcode.pass_format(), "PKBarcodeFormatCode128");
    }

    #[test]
    fn a_scan_without_the_mark_stays_whole() {
        for scan in [&b"1hi"[..], b"", b"\x01"] {
            assert_eq!(Code::split(scan), (Code::Unknown, scan));
        }
    }

    #[test]
    fn article_numbers_need_their_check_digit() {
        let name = |text| Code::Barcode.name(text);
        assert_eq!(name("4006381333931"), Some("EAN-13"));
        assert_eq!(name("96385074"), Some("EAN-8"));
        assert_eq!(name("036000291452"), Some("UPC-A"));
        for other in ["4006381333932", "BADGE128", "12345678", "BADGE39", ""] {
            assert_eq!(name(other), None, "{}", other);
        }
        assert_eq!(Code::Qr.name("4006381333931"), None);
        assert_eq!(Code::Pdf417.name("x"), Some("PDF417"));
    }

    #[test]
    fn types_survive_the_storage() {
        for code in [
            Code::Unknown,
            Code::Qr,
            Code::DataMatrix,
            Code::Pdf417,
            Code::Barcode,
        ] {
            assert_eq!(Code::from_stored(code as u8), code);
        }
        assert_eq!(Code::from_stored(99), Code::Unknown);
    }
}
