//! \file
//! \brief Battle and trade with another badge: messages, offers and what a
//!        duel changes in the journal.
//!
//! The firmware carries the messages (`msg`). The first one opens its list of
//! badges and pairs the two with a code; the stored key and
//! `msg::FLAG_PERSIST` let later ones pass without a question while the badges
//! are unlocked. One duel has one peer: only its messages count.

use crate::app::{
    leave_fight, random_bytes, redraw, remove, save_failed, show, toast, unix_time, Flash, Screen,
    State, STATE, TAG,
};
use crate::arena::{Outcome, Prompt};
use crate::card::Id;
use crate::duel::{refuse, Duel, Error, Hello, Mode, Reason, Received, Step};
use crate::outbox::{Outbox, Todo};
use crate::rules::{xp_gain, Creature, Hand, Move};
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;
use cdc_badge_plugin::i18n::{fill, tr_key};
use cdc_badge_plugin::msg::{self, SendStatus, Sender};
use cdc_badge_plugin::{ble, log, ui};

pub const MESSAGE_TYPE: &str = "application/x-creatures-duel";

/// A duel another badge proposes.
pub struct Offer {
    hello: Hello,
    from: Sender,
    /// Index of the chosen creature in [`candidates`].
    pick: usize,
}

pub struct Link {
    pub duel: Option<Duel>,
    pub offer: Option<Offer>,
    pub outcome: Option<Outcome>,
    /// The other badge, known once it sent a message.
    peer: Option<([u8; 6], u8)>,
    outbox: Outbox,
    /// The last message could not be delivered.
    lost: bool,
    /// The own creature of a trade stays, because storing the change failed.
    kept: bool,
}

impl Link {
    pub const fn new() -> Self {
        Self {
            duel: None,
            offer: None,
            outcome: None,
            peer: None,
            outbox: Outbox::new(),
            lost: false,
            kept: false,
        }
    }

    pub fn is_sending(&self) -> bool {
        self.outbox.is_sending()
    }

    fn is_from_peer(&self, from: &Sender) -> bool {
        from.known && self.peer.is_none_or(|p| p == (from.addr, from.addr_type))
    }

    /// Queues what the duel has to send. Before the other badge is known there
    /// is nobody to send it to.
    fn send_outgoing(&mut self, now: u64) {
        let outgoing = self.duel.as_ref().and_then(Duel::outgoing);
        let message = outgoing.filter(|_| self.peer.is_some()).map(<[u8]>::to_vec);
        self.outbox.put(message, now);
        self.lost = false;
    }
}

fn uptime() -> u64 {
    cdc_badge_plugin::time::uptime_ms()
}

// --- Start ------------------------------------------------------------------

/// Proposes a duel; the firmware asks for the badge.
pub fn start(mode: Mode, mine: Creature) {
    if !ble::is_enabled() {
        toast("ble_off", ui::UI_ICON_ERROR);
        return;
    }
    let Some(seed) = random_bytes() else {
        return;
    };
    let duel = Duel::start(mode, mine, seed);
    let hello = duel.outgoing().map(<[u8]>::to_vec).unwrap_or_default();
    if let Err(e) = msg::send_interactive_with(MESSAGE_TYPE, &hello, msg::FLAG_PERSIST) {
        log::error(TAG, &format!("send: {:?}", e));
        toast("ble_busy", ui::UI_ICON_ERROR);
        return;
    }
    {
        let link = &mut STATE.borrow_mut().link;
        *link = Link::new();
        link.duel = Some(duel);
        link.outbox.put(Some(hello), uptime());
        link.outbox.set_sending();
    }
    show(Screen::Duel);
}

/// The creatures to choose from, the team first.
fn candidates(st: &State) -> Vec<Id> {
    let in_team = |id: &Id| st.journal.head(*id).is_some_and(|h| h.in_team);
    let (mut team, others): (Vec<Id>, Vec<Id>) = st
        .journal
        .sorted(st.sort, "")
        .into_iter()
        .partition(in_team);
    team.extend(others);
    team
}

/// The own creature picked for the offer.
pub fn picked(st: &State) -> Option<Id> {
    let pick = st.link.offer.as_ref()?.pick;
    candidates(st).get(pick).copied()
}

/// The same once it was read.
pub fn chosen(st: &State) -> Option<&Creature> {
    let id = picked(st)?;
    let entry = st.current.as_ref().filter(|e| e.id() == id)?;
    Some(&entry.creature)
}

fn on_hello(message: &[u8], from: Sender) {
    let parsed = Hello::parse(message);
    let refusal = {
        let mut st = STATE.borrow_mut();
        let in_duel = st.link.offer.is_some()
            || st.link.duel.as_ref().is_some_and(|d| !d.is_finished())
            || st.link.is_sending();
        if in_duel {
            return;
        }
        let free =
            st.is_loaded() && st.screen != Screen::Practice && !st.journal.heads().is_empty();
        match parsed {
            Ok(hello) if free => {
                st.link = Link::new();
                st.link.offer = Some(Offer {
                    hello,
                    from,
                    pick: 0,
                });
                None
            }
            Ok(_) => Some((from, Reason::Cancelled)),
            Err(Error::Version) => Some((from, Reason::Version)),
            Err(Error::Unexpected) => return,
        }
    };
    match refusal {
        None => show(Screen::Offer),
        Some((from, reason)) => {
            if reason == Reason::Version {
                toast("r_version", ui::UI_ICON_ERROR);
            }
            send_refusal(refuse(message, reason), &from);
        }
    }
}

fn send_refusal(message: Option<Vec<u8>>, to: &Sender) {
    let link = &mut STATE.borrow_mut().link;
    *link = Link::new();
    link.peer = Some((to.addr, to.addr_type));
    link.outbox.put(message, uptime());
}

/// Moves the choice of the own creature.
pub fn change_pick(forward: bool) {
    {
        let mut st = STATE.borrow_mut();
        let count = candidates(&st).len();
        if let Some(offer) = &mut st.link.offer {
            let step = if forward { 1 } else { count.saturating_sub(1) };
            offer.pick = (offer.pick + step) % count.max(1);
        }
    }
    redraw();
}

pub fn accept_offer() {
    let Some(seed) = random_bytes() else {
        return;
    };
    {
        let mut st = STATE.borrow_mut();
        let Some(mine) = chosen(&st).cloned() else {
            return;
        };
        let Some(offer) = st.link.offer.take() else {
            return;
        };
        st.link.peer = Some((offer.from.addr, offer.from.addr_type));
        st.link.duel = Some(Duel::join(offer.hello, mine, seed));
        st.link.send_outgoing(uptime());
    }
    show(Screen::Duel);
}

pub fn decline_offer() {
    let offer = STATE.borrow_mut().link.offer.take();
    if let Some(offer) = offer {
        send_refusal(Some(offer.hello.refusal(Reason::Cancelled)), &offer.from);
    }
}

// --- Messages ---------------------------------------------------------------

pub fn on_message() {
    let (message, from) = match (msg::consume(msg::PAYLOAD_MAX), msg::sender()) {
        (Ok(received), Ok(sender)) => (received.data, sender),
        (received, sender) => {
            let error = (received.err(), sender.err());
            log::error(TAG, &format!("message: {:?}", error));
            return;
        }
    };
    let received = {
        let mut st = STATE.borrow_mut();
        let link = &mut st.link;
        let from_peer = link.is_from_peer(&from);
        match &mut link.duel {
            Some(duel) if from_peer => {
                let finished = duel.is_finished();
                let received = duel.receive(&message);
                if received.is_ok() {
                    link.peer = Some((from.addr, from.addr_type));
                }
                Some((received, finished))
            }
            _ => None,
        }
    };
    match received {
        Some((Ok(Received::Progress), false)) => on_progress(),
        // The other badge ends a duel that is over here.
        Some((Ok(Received::Progress), true)) => {}
        Some((Ok(Received::Repeated), _)) => STATE.borrow_mut().link.send_outgoing(uptime()),
        Some((Err(_), _)) | None => on_hello(&message, from),
    }
}

/// Does what the duel asks for and sends its next message.
fn on_progress() {
    let (step, mine, theirs) = {
        let st = STATE.borrow();
        let Some(duel) = &st.link.duel else {
            return;
        };
        (duel.step(), duel.mine().card.id(), duel.theirs().cloned())
    };
    let (mut send, mut kept) = (true, false);
    match (step, theirs) {
        (Step::Over { won }, Some(theirs)) => {
            let points = xp_gain(theirs.progress.level(), won);
            let outcome = crate::app::finish_battle(mine, won, points);
            STATE.borrow_mut().link.outcome = outcome;
        }
        (Step::Take, Some(theirs)) => {
            if !store(theirs) {
                if let Some(duel) = &mut STATE.borrow_mut().link.duel {
                    duel.abort(Reason::Cancelled);
                }
            }
        }
        // Without the message the other badge keeps its creature.
        (Step::Swap, Some(theirs)) => {
            send = store(theirs);
            kept = !(send && remove(mine));
        }
        (Step::Release, _) => kept = !remove(mine),
        _ => {}
    }
    {
        let link = &mut STATE.borrow_mut().link;
        link.kept = kept;
        if send {
            link.send_outgoing(uptime());
        }
    }
    if STATE.borrow().screen == Screen::Duel {
        redraw();
    }
}

/// Adds the creature of the other badge to the journal; `false` after a message
/// when that failed.
fn store(creature: Creature) -> bool {
    let received = {
        let mut st = STATE.borrow_mut();
        let received = st.journal.receive(&Flash, creature, unix_time());
        // The current creature may have changed.
        st.current = None;
        st.sort_list();
        received
    };
    received.map_err(save_failed).is_ok()
}

/// Sends, repeats and times out.
pub fn tick(now: u64) {
    let todo = {
        let link = &mut STATE.borrow_mut().link;
        let status = if link.outbox.is_sending() {
            msg::send_status().unwrap_or(SendStatus::Idle)
        } else {
            SendStatus::Idle
        };
        let mut todo = link.outbox.poll(now, status);
        if todo == Todo::Send {
            if let (Some((addr, addr_type)), Some(message)) = (link.peer, link.outbox.message()) {
                let sent =
                    msg::send_with(addr, addr_type, MESSAGE_TYPE, message, msg::FLAG_PERSIST);
                if let Err(e) = sent {
                    log::error(TAG, &format!("send: {:?}", e));
                    todo = link.outbox.refused(now);
                }
            }
        }
        let expired = link.duel.as_mut().is_some_and(|d| d.tick(now));
        if expired {
            link.send_outgoing(now);
        }
        // The list of badges was left, or the chosen one did not take the
        // proposal: the firmware told why.
        let unanswered =
            link.peer.is_none() && !link.is_sending() && link.outbox.message().is_some();
        if unanswered {
            link.outbox.put(None, now);
            if let Some(duel) = &mut link.duel {
                duel.abort(Reason::Cancelled);
            }
        }
        link.lost |= todo == Todo::GiveUp && !unanswered;
        (unanswered, expired || todo == Todo::GiveUp)
    };
    if STATE.borrow().screen != Screen::Duel {
        return;
    }
    match todo {
        (true, _) => leave_fight(),
        (false, true) => redraw(),
        _ => {}
    }
}

// --- Screen -----------------------------------------------------------------

pub fn offer_prompt(st: &State) -> Option<(&Creature, Prompt)> {
    let offer = st.link.offer.as_ref()?;
    let key = match offer.hello.mode {
        Mode::Battle => "wants_battle",
        Mode::Trade => "wants_trade",
    };
    let lines = vec![
        fill(tr_key(key), &[("name", &offer.from.name)]),
        tr_key("offer_choose").into(),
        tr_key("offer_keys").into(),
    ];
    Some((&offer.hello.creature, Prompt::Notes(lines)))
}

pub fn prompt(st: &State, duel: &Duel) -> Prompt {
    let note = |keys: &[&str]| Prompt::Notes(keys.iter().map(|k| tr_key(k).into()).collect());
    match duel.step() {
        _ if st.link.lost && !duel.is_finished() => note(&["not_reachable", "lost_keys"]),
        Step::Hand => Prompt::Hands,
        Step::Move => Prompt::Moves,
        Step::Wait | Step::Take => note(&["waiting", "wait_keys"]),
        Step::Agree => note(&["ask_trade", "trade_keys"]),
        // The page of the result takes its place once that is stored.
        Step::Over { .. } => note(&["back_keys"]),
        Step::Swap | Step::Release if st.link.kept => note(&["kept", "back_keys"]),
        Step::Swap | Step::Release => note(&["traded", "back_keys"]),
        Step::Aborted(reason) => note(&[reason_key(reason), "back_keys"]),
    }
}

fn reason_key(reason: Reason) -> &'static str {
    match reason {
        Reason::Cancelled => "r_cancelled",
        Reason::Version => "r_version",
        Reason::Timeout => "r_timeout",
        Reason::Desync => "r_desync",
        Reason::Cheat => "r_cheat",
        Reason::SameCreature => "r_same",
    }
}

/// A key other than N on the page of a duel.
pub fn on_key(key: u8) {
    let choice = usize::from(key.wrapping_sub(b'1'));
    let mut full = false;
    let changed = {
        let mut st = STATE.borrow_mut();
        let State { link, journal, .. } = &mut *st;
        let Some(duel) = &mut link.duel else {
            return;
        };
        let changed = match (duel.step(), key) {
            _ if link.lost => {
                if key == b'Y' {
                    link.lost = false;
                    link.outbox.retry(uptime());
                }
                !link.lost
            }
            (Step::Hand, _) => Hand::ALL.get(choice).is_some_and(|h| duel.choose_hand(*h)),
            (Step::Move, _) => Move::ALL.get(choice).is_some_and(|m| duel.choose_move(*m)),
            (Step::Agree, b'Y') => {
                full = duel
                    .theirs()
                    .is_some_and(|c| !journal.has_room(c.card.id()));
                !full && duel.agree()
            }
            _ => false,
        };
        if changed && duel.outgoing() != link.outbox.message() {
            link.send_outgoing(uptime());
        }
        changed
    };
    if full {
        toast("journal_full", ui::UI_ICON_ERROR);
    }
    if changed {
        redraw();
    }
}

/// Ends the running duel and tells the other badge.
pub fn give_up() {
    let link = &mut STATE.borrow_mut().link;
    if let Some(duel) = &mut link.duel {
        if !duel.is_finished() {
            duel.abort(Reason::Cancelled);
            link.send_outgoing(uptime());
        }
    }
}

/// Tells the other badge that this one leaves the plugin.
pub fn close() {
    let link = &mut STATE.borrow_mut().link;
    let running = link.duel.as_mut().filter(|d| !d.is_finished());
    if let (Some(duel), Some((addr, addr_type))) = (running, link.peer) {
        duel.abort(Reason::Cancelled);
        let message = duel.outgoing().unwrap_or_default();
        let sent = msg::send_with(addr, addr_type, MESSAGE_TYPE, message, msg::FLAG_PERSIST);
        log::if_err(TAG, sent);
    }
}
