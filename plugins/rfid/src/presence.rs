//! \file
//! \brief Tells a new tag in the field from the one that was handled last. Pure,
//!        host-testable.

use alloc::vec::Vec;

/// Polls in a row without an answer until a tag counts as taken away.
const GONE_POLLS: u8 = 3;
/// First byte of a UID that the tag makes up anew after each reset of the field.
const RANDOM_UID: u8 = 0x08;

#[derive(Default)]
pub struct Presence {
    /// UID of the tag that was handled and may still be there.
    handled: Option<Vec<u8>>,
    /// UID of the tag that was new last.
    last: Vec<u8>,
    missed: u8,
}

impl Presence {
    pub const fn new() -> Self {
        Self {
            handled: None,
            last: Vec::new(),
            missed: 0,
        }
    }

    /// A poll found this tag. `true` unless it is the handled one.
    pub fn is_new(&mut self, uid: &[u8]) -> bool {
        self.missed = 0;
        let is_random = |uid: &[u8]| uid.len() == 4 && uid[0] == RANDOM_UID;
        let is_same = |handled: &Vec<u8>| handled == uid || is_random(handled) && is_random(uid);
        if self.handled.as_ref().is_some_and(is_same) {
            return false;
        }
        self.last = uid.to_vec();
        true
    }

    /// A poll got no answer.
    pub fn miss(&mut self) {
        self.missed = self.missed.saturating_add(1);
        if self.missed >= GONE_POLLS {
            self.handled = None;
        }
    }

    /// The tag that was new last is handled until it is taken away, or no tag is.
    pub fn set_handled(&mut self, handled: bool) {
        self.handled = handled.then(|| self.last.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &[u8] = &[4, 1, 2, 3, 4, 5, 6];
    const B: &[u8] = &[4, 9, 9, 9, 9, 9, 9];

    /// After the tag was found and handled.
    fn handled(uid: &[u8]) -> Presence {
        let mut p = Presence::new();
        assert!(p.is_new(uid));
        p.set_handled(true);
        p
    }

    #[test]
    fn a_tag_that_stays_is_handled_once() {
        let mut p = handled(A);
        assert!((0..10).all(|_| !p.is_new(A)));
        // Until it was handled it is new each time.
        let mut p = Presence::new();
        assert!(p.is_new(A) && p.is_new(A));
    }

    #[test]
    fn a_quick_swap_is_noticed_at_once() {
        for missed in 0..GONE_POLLS {
            let mut p = handled(A);
            (0..missed).for_each(|_| p.miss());
            assert!(p.is_new(B));
            p.set_handled(true);
            assert!(!p.is_new(B));
            assert!(p.is_new(A));
        }
    }

    #[test]
    fn a_tag_taken_away_is_new_again() {
        let mut p = handled(A);
        for _ in 1..GONE_POLLS {
            p.miss();
        }
        assert!(!p.is_new(A));
        // The count starts again with each answer.
        for _ in 0..GONE_POLLS {
            assert!(!p.is_new(A));
            p.miss();
        }
        for _ in 0..GONE_POLLS {
            p.miss();
        }
        assert!(p.is_new(A));
    }

    #[test]
    fn random_uids_count_as_one_tag() {
        let mut p = handled(&[8, 1, 2, 3]);
        assert!(!p.is_new(&[8, 7, 7, 7]) && !p.is_new(&[8, 5, 5, 5]));
        assert!(p.is_new(&[4, 1, 2, 3]));
        assert!(p.is_new(&[8, 1, 2, 3, 4, 5, 6]));
    }

    #[test]
    fn a_forgotten_tag_is_new() {
        let mut p = handled(A);
        p.set_handled(false);
        assert!(p.is_new(A));
        // Another one that could not be used does not hide the handled one.
        let mut p = handled(A);
        assert!(p.is_new(B));
        assert!(!p.is_new(A));
    }
}
