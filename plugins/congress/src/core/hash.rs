//! \file
//! \brief FNV-1a 64-bit hash.

pub const FNV_SEED: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// \brief Continue an FNV-1a 64-bit hash over `bytes`, starting from `seed`.
pub fn fnv1a64(seed: u64, bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(seed, |h, &b| (h ^ u64::from(b)).wrapping_mul(FNV_PRIME))
}

/// \brief Continue a change-detection hash over `bytes`, eight bytes per round. The result depends on how a body
///        is split into calls; the pieces of equal bodies have to be equal.
pub fn body_hash(seed: u64, bytes: &[u8]) -> u64 {
    const ROTATE: u32 = 23;
    let (words, rest) = bytes.as_chunks::<{ size_of::<u64>() }>();
    let h = words.iter().fold(seed, |h, w| {
        (h.rotate_left(ROTATE) ^ u64::from_le_bytes(*w)).wrapping_mul(FNV_PRIME)
    });
    fnv1a64(h, rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_hash_sees_every_changed_byte() {
        let body: Vec<u8> = (0..61).collect();
        let h = body_hash(FNV_SEED, &body);
        assert_eq!(h, body_hash(FNV_SEED, &body));
        for i in 0..body.len() {
            for j in i + 1..body.len() {
                let mut changed = body.clone();
                changed[i] ^= 1;
                changed[j] ^= 1;
                assert_ne!(h, body_hash(FNV_SEED, &changed), "{i} {j}");
            }
        }
    }

    #[test]
    fn known_vectors() {
        assert_eq!(fnv1a64(FNV_SEED, b""), FNV_SEED);
        assert_eq!(fnv1a64(FNV_SEED, b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(FNV_SEED, b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn chaining_equals_concat() {
        let h = fnv1a64(fnv1a64(FNV_SEED, b"foo"), b"bar");
        assert_eq!(h, fnv1a64(FNV_SEED, b"foobar"));
    }
}
