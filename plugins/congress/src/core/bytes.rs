//! \file
//! \brief Bounds-checked little-endian reader and FNV-sealed blobs.

use super::hash::{fnv1a64, FNV_SEED};
use alloc::string::String;
use alloc::vec::Vec;

pub const TRAILER_LEN: usize = 8;

/// \brief Append the FNV-1a 64 trailer.
pub fn seal(mut body: Vec<u8>) -> Vec<u8> {
    let h = fnv1a64(FNV_SEED, &body);
    body.extend_from_slice(&h.to_le_bytes());
    body
}

/// \brief Verify and strip the FNV trailer.
pub fn unseal(b: &[u8]) -> Option<&[u8]> {
    let (body, tail) = b.split_at(b.len().checked_sub(TRAILER_LEN)?);
    let want = u64::from_le_bytes(tail.try_into().ok()?);
    (fnv1a64(FNV_SEED, body) == want).then_some(body)
}

/// \brief Cursor over a byte slice; every read fails with `None` instead of panicking.
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }

    pub fn remaining(&self) -> usize {
        self.0.len()
    }

    pub fn arr<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    pub fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    pub fn i16(&mut self) -> Option<i16> {
        Some(i16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    pub fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    pub fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    /// \brief `len` bytes as UTF-8, rejecting a `len` above `max`.
    pub fn text(&mut self, len: usize, max: usize) -> Option<String> {
        if len > max {
            return None;
        }
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }
}

const WORD: usize = size_of::<u64>();
const LOW_BITS: u64 = u64::from_le_bytes([0x01; WORD]);
const HIGH_BITS: u64 = u64::from_le_bytes([0x80; WORD]);

/// \brief Whether `word` has a byte that is zero in it XOR `pattern`: such a byte borrows into its highest bit.
#[inline(always)]
fn has(word: &[u8; WORD], pattern: u64) -> bool {
    let x = u64::from_le_bytes(*word) ^ pattern;
    x.wrapping_sub(LOW_BITS) & !x & HIGH_BITS != 0
}

/// \brief `s` with every control character replaced by a space; `\n` stays when `newlines` is set.
pub fn printable(s: &str, newlines: bool) -> String {
    /// Lead byte of the control characters U+0080 to U+009F, among others.
    const C1_LEAD: u8 = 0xC2;
    const DEL: u8 = 0x7F;
    let plain = |b: u8| (b >= b' ' && b != DEL && b != C1_LEAD) || (newlines && b == b'\n');
    // Eight bytes at a time; only a word that may hold another byte is looked at byte by byte.
    let plain_word = |w: &[u8; WORD]| {
        let below_space = u64::from_le_bytes(*w).wrapping_sub(LOW_BITS * u64::from(b' '))
            & !u64::from_le_bytes(*w)
            & HIGH_BITS;
        (below_space == 0
            && !has(w, LOW_BITS * u64::from(DEL))
            && !has(w, LOW_BITS * u64::from(C1_LEAD)))
            || w.iter().copied().all(plain)
    };
    let (words, tail) = s.as_bytes().as_chunks::<WORD>();
    if words.iter().all(plain_word) && tail.iter().copied().all(plain) {
        return String::from(s);
    }
    s.chars()
        .map(|c| {
            if c.is_control() && !(newlines && c == '\n') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// \brief Position of the first `byte` in `s`, looked for in eight bytes at a time.
pub fn find(byte: u8, s: &[u8]) -> Option<usize> {
    let pattern = u64::from_le_bytes([byte; WORD]);
    let mut from = 0;
    for w in s.as_chunks::<WORD>().0 {
        if has(w, pattern) {
            break;
        }
        from += WORD;
    }
    s[from..].iter().position(|&b| b == byte).map(|i| from + i)
}

/// \brief Position after the first line feed in `s` that no space, tab or line break follows; `None` when there is
///        none or the byte after it is not in `s`.
pub fn find_line_end(s: &[u8]) -> Option<usize> {
    const PATTERN: u64 = u64::from_le_bytes([b'\n'; WORD]);
    let ends = |i: usize| {
        s[i] == b'\n'
            && s.get(i + 1)
                .is_some_and(|c| !matches!(c, b' ' | b'\t' | b'\r' | b'\n'))
    };
    let (words, _) = s.as_chunks::<WORD>();
    let mut at = 0;
    for w in words {
        if has(w, PATTERN) {
            if let Some(i) = (at..at + WORD).find(|&i| ends(i)) {
                return Some(i + 1);
            }
        }
        at += WORD;
    }
    (at..s.len()).find(|&i| ends(i)).map(|i| i + 1)
}

/// \brief Cut `s` to at most `max` bytes on a char boundary.
pub fn truncate_utf8(s: &str, max: usize) -> &str {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_roundtrip_and_corruption() {
        let b = seal(alloc::vec![1, 2, 3]);
        assert_eq!(unseal(&b), Some(&[1u8, 2, 3][..]));
        let mut bad = b.clone();
        bad[0] ^= 1;
        assert_eq!(unseal(&bad), None);
        assert_eq!(unseal(&b[..4]), None);
    }

    #[test]
    fn truncate_on_boundary() {
        assert_eq!(truncate_utf8("aäb", 2), "a");
        assert_eq!(truncate_utf8("ab", 9), "ab");
    }

    #[test]
    fn find_first() {
        for len in 0..40 {
            let mut s = alloc::vec![0x0B, 0x8A, 0xFF, 0x09].repeat(10);
            s.truncate(len);
            assert_eq!(find(b'\n', &s), None);
            for at in 0..len {
                let mut s = s.clone();
                s[at] = b'\n';
                s[len - 1] = b'\n';
                assert_eq!(find(b'\n', &s), Some(at.min(len - 1)), "{len} {at}");
            }
        }
    }

    #[test]
    fn line_ends_are_not_folds() {
        for pad in 0..20 {
            let s = [&b"x".repeat(pad)[..], b"\r\n a\n\tb\r\n\r\nNEXT:1\nZ"].concat();
            let next = pad + b"\r\n a\n\tb\r\n\r\n".len();
            assert_eq!(find_line_end(&s), Some(next), "{pad}");
            assert_eq!(find_line_end(&s[..next]), None, "{pad}");
            assert_eq!(find_line_end(&s[next..]), Some(7), "{pad}");
        }
    }

    #[test]
    fn printable_replaces_control_characters() {
        assert_eq!(printable("a\nb\r\t\u{1b}c\u{85}", false), "a b   c ");
        assert_eq!(printable("a\nb\r", true), "a\nb ");
    }

    #[test]
    fn reader_short_input() {
        let mut r = Reader(&[1]);
        assert_eq!(r.u16(), None);
        assert_eq!(r.u8(), Some(1));
        assert_eq!(r.u8(), None);
    }
}
