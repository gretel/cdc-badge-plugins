//! \file
//! \brief Opponents for the daily battle that the plugin brings along, for a small
//!        journal without internet. `base/make_base.py` makes them. Pure,
//!        host-testable.

use crate::card::{Card, FRONT_LEN};

static FRONTS: &[u8] = include_bytes!("base.bin");
pub const COUNT: usize = FRONTS.len() / FRONT_LEN;
const _: () = assert!(COUNT > 0 && FRONTS.len().is_multiple_of(FRONT_LEN));

/// One of the creatures; any number gives one.
pub fn card(number: u32) -> Option<Card> {
    let (fronts, _) = FRONTS.as_chunks::<FRONT_LEN>();
    Card::from_front(&fronts[number as usize % COUNT])
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::BTreeSet;

    #[test]
    fn all_are_complete() {
        let cards: Vec<Card> = (0..COUNT as u32).map(|n| card(n).unwrap()).collect();
        assert_eq!(cards.len(), 20);
        for card in &cards {
            assert!(!card.name().is_empty());
            assert!(card.traits().iter().all(|name| !name.is_empty()));
            assert!(card.battle_kind().is_some());
        }
        let distinct = |key: fn(&Card) -> String| cards.iter().map(key).collect::<BTreeSet<_>>();
        assert_eq!(distinct(Card::name).len(), COUNT);
        assert_eq!(distinct(|c| format!("{:?}", c.id())).len(), COUNT);
        // Every type is there.
        assert_eq!(distinct(|c| c.kind_name().into()).len(), 8);
        assert_eq!(card(COUNT as u32), card(0));
    }
}
