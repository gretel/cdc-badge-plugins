//! \file
//! \brief Genes: percent a creature has more or less of each stat. Pure,
//!        host-testable.
//!
//! Ported from https://codeberg.org/Mysteryhack/creature-fw, commit 6d56a14
//! (`src/Creature.cpp`, `src/Creature.hpp`).
//! SPDX-License-Identifier: GPL-3.0-or-later
//! Copyright (C) 2026 MysteryHack

/// Largest gene of each stat, either way, in the order of `rules::Stat`.
pub const LIMITS: [i8; 4] = [15, 20, 40, 15];
/// The power of all genes together is within this, either way.
const POWER_LIMIT: i16 = 30;
const ATTEMPTS: usize = 64;

/// Power of the genes 0 to the limit and -1 to minus the limit: 1000 * weight *
/// ln(1 + gene / 100), rounded.
struct Power {
    up: &'static [i16],
    down: &'static [i16],
}

const POWER_100: Power = Power {
    up: &[
        0, 10, 20, 30, 39, 49, 58, 68, 77, 86, 95, 104, 113, 122, 131, 140,
    ],
    down: &[
        -10, -20, -30, -41, -51, -62, -73, -83, -94, -105, -117, -128, -139, -151, -163,
    ],
};
const POWER_35: Power = Power {
    up: &[
        0, 3, 7, 10, 14, 17, 20, 24, 27, 30, 33, 37, 40, 43, 46, 49, 52, 55, 58, 61, 64,
    ],
    down: &[
        -4, -7, -11, -14, -18, -22, -25, -29, -33, -37, -41, -45, -49, -53, -57, -61, -65, -69,
        -74, -78,
    ],
};
const POWER_30: Power = Power {
    up: &[
        0, 3, 6, 9, 12, 15, 17, 20, 23, 26, 29, 31, 34, 37, 39, 42, 45, 47, 50, 52, 55, 57, 60, 62,
        65, 67, 69, 72, 74, 76, 79, 81, 83, 86, 88, 90, 92, 94, 97, 99, 101,
    ],
    down: &[
        -3, -6, -9, -12, -15, -19, -22, -25, -28, -32, -35, -38, -42, -45, -49, -52, -56, -60, -63,
        -67, -71, -75, -78, -82, -86, -90, -94, -99, -103, -107, -111, -116, -120, -125, -129,
        -134, -139, -143, -148, -153,
    ],
};
const POWERS: [Power; 4] = [POWER_100, POWER_35, POWER_30, POWER_100];

/// `rand` of newlib, which the original badge uses.
#[derive(Debug, Clone)]
pub struct Random(u64);

impl Random {
    pub const fn new(seed: u32) -> Self {
        Self(seed as u64)
    }

    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 32) as u32 & 0x7FFF_FFFF
    }

    /// A number from `low` on and below `high`, which is larger.
    pub fn range(&mut self, low: i32, high: i32) -> i32 {
        (self.next() % (high - low) as u32) as i32 + low
    }
}

fn power(genes: [i8; 4]) -> i16 {
    let of = |(gene, power): (i8, &Power)| {
        let place = usize::from(gene.unsigned_abs());
        let value = if gene < 0 {
            power.down.get(place - 1)
        } else {
            power.up.get(place)
        };
        value.copied().unwrap_or(0)
    };
    genes.into_iter().zip(&POWERS).map(of).sum()
}

/// The genes of a card with this secret text; every copy of it has the same.
/// The original badge rolls any genes for the one secret in 2^32 with the seed
/// 0, here they are those of that seed.
pub fn roll(secret: &[u8]) -> [i8; 4] {
    let djb2 = |seed: u32, byte: &u8| seed.wrapping_mul(33).wrapping_add(u32::from(*byte));
    let mut random = Random::new(secret.iter().fold(5381, djb2));
    (0..ATTEMPTS)
        .map(|_| LIMITS.map(|l| random.range(-i32::from(l), i32::from(l) + 1) as i8))
        .find(|genes| power(*genes).abs() <= POWER_LIMIT)
        .unwrap_or_default()
}

/// Genes of another badge, brought into the limits.
pub fn clamp(genes: [i8; 4]) -> [i8; 4] {
    core::array::from_fn(|i| genes[i].clamp(-LIMITS[i], LIMITS[i]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_newlib() {
        let mut random = Random::new(1);
        let numbers = [0; 3].map(|_| random.next());
        assert_eq!(numbers, [1_481_765_933, 1_085_377_743, 1_270_216_262]);
    }

    #[test]
    fn genes_stay_in_the_limits() {
        let mut different = 0;
        for i in 0..500u32 {
            let genes = roll(&i.to_le_bytes());
            assert_eq!(clamp(genes), genes);
            assert!(power(genes).abs() <= POWER_LIMIT);
            different += u32::from(genes != roll(&(i + 1).to_le_bytes()));
        }
        assert!(different > 490);
        assert_eq!(clamp([-128, 127, 40, 16]), [-15, 20, 40, 15]);
    }

    #[test]
    fn the_tables_cover_the_limits() {
        for (power, limit) in POWERS.iter().zip(LIMITS) {
            let sizes = (power.up.len(), power.down.len());
            assert_eq!(sizes, (limit as usize + 1, limit as usize));
        }
        assert_eq!(power([-15, 20, -40, 15]), -163 + 64 - 153 + 140);
    }
}
