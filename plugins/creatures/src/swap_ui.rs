//! \file
//! \brief The pages of a trade with another badge of this kind, and what a trade
//!        changes in the journal.

use crate::app::{
    add_traded, ask_give_up, leave_fight, random_u64, redraw, show, toast, Flash, Screen, State,
    STATE,
};
use crate::arena::{self, Arena, Prompt};
use crate::card::Id;
use crate::channel::Reason;
use crate::duel_ui::{propose, reason_key, Talk};
use crate::guide::{self, List, Mark, Preview, Row};
use crate::rules::Creature;
use crate::store::{self, MAX_ENTRIES};
use crate::swap::{Own, Step, Swap};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use cdc_badge_plugin::i18n::{fill, tr_key};
use cdc_badge_plugin::{ui, Result};

/// The own side of a trade as the journal is now.
pub fn own(st: &State) -> Own {
    Own {
        badge: st.badge,
        creatures: st.journal.listed(),
        places: MAX_ENTRIES.saturating_sub(st.journal.heads().len()),
    }
}

pub fn start() {
    let own = own(&STATE.borrow());
    propose(Screen::Swap, |seed| {
        Talk::Swap(Box::new(Swap::start(own, &seed)))
    });
}

/// Does what the trade asks for until it waits for a user or the other badge, sends
/// its next message and shows the page.
pub fn advance() {
    let mut copy = None;
    loop {
        let (step, partner) = match STATE.borrow().link.swap() {
            Some(swap) => (swap.step(), swap.partner()),
            None => return,
        };
        match step {
            Step::Give(id) => {
                let entry = STATE.borrow().journal.load(&Flash, id);
                if let Some(swap) = STATE.borrow_mut().link.swap_mut() {
                    swap.give(entry.map(|entry| entry.creature.card));
                }
            }
            Step::Store => {
                let card = {
                    let st = STATE.borrow();
                    let cards = st.link.swap().and_then(Swap::cards);
                    cards.map(|[_, theirs]| theirs.clone())
                };
                let Some(card) = card else {
                    return;
                };
                let id = card.id();
                let stored = add_traded(Creature::fresh(card, random_u64()), partner);
                if stored.is_ok() {
                    copy = Some(id);
                }
                if let Some(swap) = STATE.borrow_mut().link.swap_mut() {
                    swap.stored(stored.map_err(|e| match e {
                        store::Error::Known => Reason::Known,
                        store::Error::Full | store::Error::Storage => Reason::Storage,
                    }));
                }
            }
            _ => break,
        }
    }
    let (is_shown, is_declined) = {
        let mut st = STATE.borrow_mut();
        let link = &mut st.link;
        link.send_new();
        let mut is_declined = false;
        if let Some(Talk::Swap(swap)) = &mut link.talk {
            link.cursor = link.cursor.min(swap.offers().len().saturating_sub(1));
            is_declined = core::mem::take(&mut swap.is_declined);
        }
        (st.screen == Screen::Swap, is_declined)
    };
    match copy {
        Some(id) => show(Screen::Copy(id)),
        None if is_shown => redraw(),
        None => {}
    }
    if is_declined {
        toast("t_declined", ui::UI_ICON_INFO);
    }
}

/// How many swaps are possible, and why there are none.
pub fn summary(swap: &Swap) -> Vec<String> {
    let [own, theirs] = swap.counts().map(|n| format!("{}", n));
    let possible = swap.possible();
    let reason = match (swap.is_full(), swap.counts()) {
        _ if possible > 0 => "t_only",
        ([true, _], _) => "journal_full",
        ([_, true], _) => "t_full",
        (_, [0, _]) => "t_they_have_all",
        _ => "t_you_have_all",
    };
    let count = format!("{}", possible);
    let first = match possible {
        0 => tr_key("t_none").into(),
        1 => tr_key("t_possible_one").into(),
        _ => fill(tr_key("t_possible"), &[("n", &count)]),
    };
    let numbers = [("own", own.as_str()), ("theirs", theirs.as_str())];
    vec![first, fill(tr_key(reason), &numbers)]
}

pub fn draw(st: &State, swap: &Swap) -> Result<()> {
    let partner = swap.partner().text();
    let title = match &partner {
        Some(badge) => fill(tr_key("t_title"), &[("id", badge)]),
        None => tr_key("m_trade").into(),
    };
    let notes = |lines: Vec<String>, keys: &str| guide::notes(&title, &lines, tr_key(keys));
    match swap.step() {
        _ if st.link.lost => notes(vec![tr_key("not_reachable").into()], "lost_keys"),
        Step::Pick | Step::Picked | Step::Give(_) => draw_list(st, swap),
        Step::Ask | Step::Store => draw_ask(swap),
        Step::Wait => notes(vec![tr_key("waiting").into()], "leave_keys"),
        Step::Over => {
            let mut lines = summary(swap);
            if swap.done > 0 {
                let done = format!("{}", swap.done);
                lines.insert(0, fill(tr_key("t_done"), &[("n", &done)]));
            }
            notes(lines, "back_keys")
        }
        Step::Aborted(reason) => {
            let mut lines = vec![tr_key(reason_key(reason)).into()];
            if swap.done > 0 {
                let done = format!("{}", swap.done);
                lines.push(fill(tr_key("t_done"), &[("n", &done)]));
            }
            notes(lines, "again_keys")
        }
    }
}

fn draw_list(st: &State, swap: &Swap) -> Result<()> {
    let is_picked = swap.step() != Step::Pick;
    let place = |id: Option<Id>| swap.offers().iter().position(|c| Some(c.id) == id);
    let cursor = place(swap.picked()).unwrap_or(st.link.cursor);
    let rows = swap.offers().iter().enumerate().map(|(i, c)| Row {
        number: i + 1,
        kind: c.id.kind,
        name: &c.name,
        mark: Mark::None,
    });
    let count = format!("{}", swap.possible());
    guide::list(&List {
        title: tr_key("t_theirs").into(),
        words: fill(tr_key("t_swaps"), &[("n", &count)]),
        icon: None,
        rows: rows.collect(),
        cursor,
        preview: swap
            .offers()
            .get(cursor)
            .map_or(Preview::None, |c| Preview::Kind(c.id.kind)),
        empty: "",
        footer: tr_key(if is_picked {
            "t_wait_keys"
        } else {
            "t_list_keys"
        }),
    })
}

fn draw_ask(swap: &Swap) -> Result<()> {
    let Some([given, got]) = swap.cards() else {
        return Ok(());
    };
    // A copy starts at level 1.
    let [mine, theirs] = [given, got].map(|card| Creature::fresh(card.clone(), 1));
    let arena = Arena {
        mine: &mine,
        theirs: Some(&theirs),
        battle: None,
        side: 0,
        note: "",
    };
    let lines = ["t_ask", "t_copies", "t_ask_keys"].map(|key| tr_key(key).into());
    arena::arena(&arena, &Prompt::Swap(lines.into()))
}

pub fn on_key(key: u8) {
    let (step, lost, count) = {
        let st = STATE.borrow();
        let Some(swap) = st.link.swap() else {
            drop(st);
            return leave_fight();
        };
        (swap.step(), st.link.lost, swap.offers().len())
    };
    match (step, key) {
        (_, b'Y') if lost => {
            STATE.borrow_mut().link.retry();
            redraw();
        }
        (Step::Over, b'Y' | b'N') | (Step::Aborted(_), b'N') => leave_fight(),
        (Step::Aborted(_), b'Y') => start(),
        (Step::Ask, b'Y') => {
            {
                let st = &mut *STATE.borrow_mut();
                let journal = &st.journal;
                if let Some(swap) = st.link.swap_mut() {
                    swap.agree(|id| journal.head(id).is_some());
                }
            }
            advance();
        }
        (Step::Ask, b'N') => {
            if let Some(swap) = STATE.borrow_mut().link.swap_mut() {
                swap.decline();
            }
            advance();
        }
        (Step::Pick, b'Y') => {
            {
                let link = &mut STATE.borrow_mut().link;
                let cursor = link.cursor;
                if let Some(swap) = link.swap_mut() {
                    if let Some(id) = swap.offers().get(cursor).map(|c| c.id) {
                        swap.pick(id);
                    }
                }
            }
            advance();
        }
        (_, b'N') => ask_give_up("ask_leave_trade"),
        (Step::Pick, _) => {
            let moved = {
                let link = &mut STATE.borrow_mut().link;
                let place = guide::step(link.cursor, count.saturating_sub(1), key);
                core::mem::replace(&mut link.cursor, place) != place
            };
            if moved {
                redraw();
            }
        }
        _ => {}
    }
}
