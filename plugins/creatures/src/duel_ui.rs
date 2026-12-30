//! \file
//! \brief Battle and trade with another badge of this kind: messages, offers and the
//!        pages of a battle.
//!
//! The firmware carries the messages (`msg`). The first one opens its list of
//! badges and pairs the two with a code; the stored key and
//! `msg::FLAG_PERSIST` let later ones pass without a question while the badges
//! are unlocked. One conversation has one peer: only its messages count.

use crate::app::{leave_fight, random_bytes, redraw, show, toast, Screen, State, STATE, TAG};
use crate::arena::{Outcome, Prompt};
use crate::card::Id;
use crate::channel::{refuse, Conversation, Error, Reason, Received};
use crate::duel::{Duel, Hello, Step};
use crate::outbox::{Outbox, Todo};
use crate::rules::{xp_gain, Creature, Hand, Move};
use crate::show::Show;
use crate::swap::{self, Swap};
use crate::swap_ui;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use cdc_badge_plugin::i18n::{fill, tr_key};
use cdc_badge_plugin::msg::{self, SendStatus, Sender};
use cdc_badge_plugin::{ble, log, ui};

pub const MESSAGE_TYPE: &str = "application/x-creatures-duel";

/// What two badges do together.
pub enum Talk {
    Duel(Box<Duel>),
    Swap(Box<Swap>),
}

impl Talk {
    fn get(&self) -> &dyn Conversation {
        match self {
            Self::Duel(duel) => &**duel,
            Self::Swap(swap) => &**swap,
        }
    }

    fn get_mut(&mut self) -> &mut dyn Conversation {
        match self {
            Self::Duel(duel) => &mut **duel,
            Self::Swap(swap) => &mut **swap,
        }
    }
}

enum Proposal {
    /// A battle, and the index of the chosen creature in [`candidates`].
    Battle(Box<Hello>, usize),
    /// A trade as it starts when the user accepts.
    Trade(Box<Swap>),
}

/// What another badge proposes.
pub struct Offer {
    proposal: Proposal,
    from: Sender,
    refusal: Option<Vec<u8>>,
}

pub struct Link {
    pub talk: Option<Talk>,
    pub offer: Option<Offer>,
    pub outcome: Option<Outcome>,
    /// Selected place in the list of a trade.
    pub cursor: usize,
    /// The other badge, known once it sent a message.
    peer: Option<([u8; 6], u8)>,
    outbox: Outbox,
    /// The last message could not be delivered.
    pub lost: bool,
}

impl Link {
    pub const fn new() -> Self {
        Self {
            talk: None,
            offer: None,
            outcome: None,
            cursor: 0,
            peer: None,
            outbox: Outbox::new(),
            lost: false,
        }
    }

    pub fn duel(&self) -> Option<&Duel> {
        match &self.talk {
            Some(Talk::Duel(duel)) => Some(duel),
            _ => None,
        }
    }

    pub fn swap(&self) -> Option<&Swap> {
        match &self.talk {
            Some(Talk::Swap(swap)) => Some(swap),
            _ => None,
        }
    }

    pub fn swap_mut(&mut self) -> Option<&mut Swap> {
        match &mut self.talk {
            Some(Talk::Swap(swap)) => Some(swap),
            _ => None,
        }
    }

    pub fn is_sending(&self) -> bool {
        self.outbox.is_sending()
    }

    /// A battle or trade is not over yet, or its last message is on its way.
    pub fn is_talking(&self) -> bool {
        self.is_sending() || self.talk.as_ref().is_some_and(|t| !t.get().is_finished())
    }

    fn is_from_peer(&self, from: &Sender) -> bool {
        from.known && self.peer.is_none_or(|p| p == (from.addr, from.addr_type))
    }

    fn outgoing(&self) -> Option<&[u8]> {
        self.talk.as_ref()?.get().channel().outgoing()
    }

    /// Queues what is to be sent. Before the other badge is known there is nobody to
    /// send it to.
    fn send_outgoing(&mut self) {
        let outgoing = self.outgoing().filter(|_| self.peer.is_some());
        let message = outgoing.map(<[u8]>::to_vec);
        self.outbox.put(message, uptime());
        self.lost = false;
    }

    /// Queues the message to be sent unless it is queued already.
    pub fn send_new(&mut self) {
        if self.outgoing() != self.outbox.message() && self.outgoing().is_some() {
            self.send_outgoing();
        }
    }

    /// Gives the message that was not delivered new tries.
    pub fn retry(&mut self) {
        self.lost = false;
        self.outbox.retry(uptime());
    }
}

fn uptime() -> u64 {
    cdc_badge_plugin::time::uptime_ms()
}

// --- Start ------------------------------------------------------------------

/// Proposes what `begin` starts with fresh random data; the firmware asks for the
/// badge.
pub fn propose(screen: Screen, begin: impl FnOnce([u8; 32]) -> Talk) {
    if !ble::is_enabled() {
        toast("ble_off", ui::UI_ICON_ERROR);
        return;
    }
    let Some(seed) = random_bytes() else {
        return;
    };
    let talk = begin(seed);
    let hello = talk.get().channel().outgoing().unwrap_or_default().to_vec();
    if let Err(e) = msg::send_interactive_with(MESSAGE_TYPE, &hello, msg::FLAG_PERSIST) {
        log::error(TAG, &format!("send: {:?}", e));
        toast("ble_busy", ui::UI_ICON_ERROR);
        return;
    }
    {
        let mut st = STATE.borrow_mut();
        st.show = Show::new(false);
        let link = &mut st.link;
        *link = Link::new();
        link.talk = Some(talk);
        link.outbox.put(Some(hello), uptime());
        link.outbox.set_sending();
    }
    show(screen);
}

pub fn start_battle(mine: Creature) {
    propose(Screen::Duel, |seed| {
        Talk::Duel(Box::new(Duel::start(mine, seed)))
    });
}

/// The creatures to choose from, the team first.
fn candidates(st: &State) -> Vec<Id> {
    let in_team = |id: &Id| st.journal.head(*id).is_some_and(|h| h.in_team);
    let (mut team, others): (Vec<Id>, Vec<Id>) = st
        .journal
        .sorted(st.sort, "", None)
        .into_iter()
        .partition(in_team);
    team.extend(others);
    team
}

/// The own creature picked for the battle offered.
pub fn picked(st: &State) -> Option<Id> {
    match st.link.offer.as_ref()?.proposal {
        Proposal::Battle(_, pick) => candidates(st).get(pick).copied(),
        Proposal::Trade(_) => None,
    }
}

/// The same once it was read.
pub fn chosen(st: &State) -> Option<&Creature> {
    let id = picked(st)?;
    let entry = st.current.as_ref().filter(|e| e.id() == id)?;
    Some(&entry.creature)
}

fn proposal(st: &State, message: &[u8]) -> Result<Proposal, Error> {
    Ok(match Hello::parse(message)? {
        Some(hello) => Proposal::Battle(Box::new(hello), 0),
        None => {
            let hello = swap::Hello::parse(message)?;
            Proposal::Trade(Box::new(Swap::join(hello, swap_ui::own(st))))
        }
    })
}

fn on_hello(message: &[u8], from: Sender) {
    let refusal = {
        let mut st = STATE.borrow_mut();
        if st.link.offer.is_some() || st.link.is_talking() {
            return;
        }
        let is_free = st.is_loaded()
            && !st.cable.is_open()
            && st.screen != Screen::Daily
            && !st.journal.heads().is_empty();
        match proposal(&st, message) {
            Ok(proposal) if is_free => {
                st.link = Link::new();
                st.link.offer = Some(Offer {
                    proposal,
                    from,
                    refusal: refuse(message, Reason::Cancelled),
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
fn change_pick(forward: bool) {
    {
        let mut st = STATE.borrow_mut();
        let count = candidates(&st).len();
        if let Some(Proposal::Battle(_, pick)) = st.link.offer.as_mut().map(|o| &mut o.proposal) {
            let step = if forward { 1 } else { count.saturating_sub(1) };
            *pick = (*pick + step) % count.max(1);
        }
    }
    redraw();
}

pub fn on_offer_key(key: u8) {
    match key {
        b'4' => change_pick(false),
        b'6' => change_pick(true),
        b'Y' => accept_offer(),
        b'N' => {
            let offer = STATE.borrow_mut().link.offer.take();
            if let Some(offer) = offer {
                send_refusal(offer.refusal, &offer.from);
            }
            show(Screen::List);
        }
        _ => {}
    }
}

fn accept_offer() {
    let Some(seed) = random_bytes() else {
        return;
    };
    let screen = {
        let mut st = STATE.borrow_mut();
        let mine = chosen(&st).cloned();
        let Some(offer) = st.link.offer.take() else {
            return;
        };
        let (talk, screen) = match (offer.proposal, mine) {
            (Proposal::Battle(hello, _), Some(mine)) => {
                let duel = Duel::join(*hello, mine, seed);
                (Talk::Duel(Box::new(duel)), Screen::Duel)
            }
            (Proposal::Trade(swap), _) => (Talk::Swap(swap), Screen::Swap),
            (proposal, None) => {
                st.link.offer = Some(Offer { proposal, ..offer });
                return;
            }
        };
        st.link.peer = Some((offer.from.addr, offer.from.addr_type));
        st.link.talk = Some(talk);
        st.show = Show::new(false);
        st.link.send_outgoing();
        screen
    };
    show(screen);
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
        let link = &mut STATE.borrow_mut().link;
        let from_peer = link.is_from_peer(&from);
        match &mut link.talk {
            Some(talk) if from_peer => {
                let finished = talk.get().is_finished();
                let received = talk.get_mut().receive(&message);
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
        // The other badge ends what is over here.
        Some((Ok(Received::Progress), true)) => {}
        Some((Ok(Received::Repeated), _)) => STATE.borrow_mut().link.send_outgoing(),
        Some((Err(_), _)) | None => on_hello(&message, from),
    }
}

/// Does what the battle or trade asks for and sends its next message.
fn on_progress() {
    let result = {
        let st = STATE.borrow();
        st.link.duel().and_then(|duel| match duel.step() {
            Step::Over { won } => {
                let level = duel.theirs()?.progress.level();
                Some((duel.mine().card.id(), won, xp_gain(level, won)))
            }
            _ => None,
        })
    };
    if let Some((mine, won, points)) = result {
        let outcome = crate::app::finish_battle(mine, won, points);
        STATE.borrow_mut().link.outcome = outcome;
    }
    STATE.borrow_mut().link.send_outgoing();
    if STATE.borrow().link.swap().is_some() {
        swap_ui::advance();
    } else if STATE.borrow().screen == Screen::Duel {
        redraw();
    }
}

/// Sends, repeats and times out.
pub fn tick(now: u64) {
    let (unanswered, changed) = {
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
        let expired = link.talk.as_mut().is_some_and(|t| t.get_mut().tick(now));
        if expired {
            link.send_outgoing();
        }
        // The list of badges was left, or the chosen one did not take the
        // proposal: the firmware told why.
        let unanswered =
            link.peer.is_none() && !link.is_sending() && link.outbox.message().is_some();
        if unanswered {
            link.outbox.put(None, now);
            if let Some(talk) = &mut link.talk {
                talk.get_mut().abort(Reason::Cancelled);
            }
        }
        link.lost |= todo == Todo::GiveUp && !unanswered;
        (unanswered, expired || todo == Todo::GiveUp)
    };
    if !matches!(STATE.borrow().screen, Screen::Duel | Screen::Swap) {
        return;
    }
    if unanswered {
        leave_fight();
    } else if changed {
        redraw();
    }
}

// --- Screen -----------------------------------------------------------------

/// The other creature and the lines for a battle that is offered.
pub fn battle_offer(st: &State) -> Option<(&Creature, Prompt)> {
    let offer = st.link.offer.as_ref()?;
    let Proposal::Battle(hello, _) = &offer.proposal else {
        return None;
    };
    let lines = vec![
        fill(tr_key("wants_battle"), &[("name", &offer.from.name)]),
        tr_key("offer_choose").into(),
        tr_key("offer_keys").into(),
    ];
    Some((&hello.creature, Prompt::Notes(lines)))
}

/// The lines for a trade that is offered.
pub fn trade_offer(st: &State) -> Option<Vec<String>> {
    let offer = st.link.offer.as_ref()?;
    let Proposal::Trade(swap) = &offer.proposal else {
        return None;
    };
    let mut lines = vec![fill(tr_key("wants_trade"), &[("name", &offer.from.name)])];
    lines.extend(swap_ui::summary(swap));
    Some(lines)
}

pub fn prompt(st: &State, duel: &Duel) -> Prompt {
    let note = |keys: &[&str]| Prompt::Notes(keys.iter().map(|k| tr_key(k).into()).collect());
    match duel.step() {
        _ if st.link.lost && !duel.is_finished() => note(&["not_reachable", "lost_keys"]),
        Step::Hand => Prompt::Hands,
        Step::Move => Prompt::Moves,
        Step::Wait => note(&["waiting", "wait_keys"]),
        // The page of the result takes its place once that is stored.
        Step::Over { .. } => note(&["back_keys"]),
        Step::Aborted(reason) => note(&[reason_key(reason), "back_keys"]),
    }
}

pub fn reason_key(reason: Reason) -> &'static str {
    match reason {
        Reason::Cancelled => "r_cancelled",
        Reason::Version => "r_version",
        Reason::Timeout => "r_timeout",
        Reason::Desync => "r_desync",
        Reason::Cheat => "r_cheat",
        Reason::Known => "r_known",
        Reason::Storage => "not_saved",
    }
}

/// A key on the page of a battle.
pub fn on_key(key: u8) {
    let choice = usize::from(key.wrapping_sub(b'1'));
    let is_finished = STATE
        .borrow()
        .link
        .duel()
        .is_none_or(Conversation::is_finished);
    match key {
        b'Y' | b'N' if is_finished => return leave_fight(),
        b'N' => return crate::app::ask_give_up("ask_give_up"),
        _ => {}
    }
    let changed = {
        let link = &mut STATE.borrow_mut().link;
        if link.lost {
            if key == b'Y' {
                link.retry();
            }
            !link.lost
        } else if let Some(Talk::Duel(duel)) = &mut link.talk {
            let chosen = match duel.step() {
                Step::Hand => Hand::ALL.get(choice).is_some_and(|h| duel.choose_hand(*h)),
                Step::Move => Move::ALL.get(choice).is_some_and(|m| duel.choose_move(*m)),
                _ => false,
            };
            link.send_new();
            chosen
        } else {
            false
        }
    };
    if changed {
        redraw();
    }
}

/// Ends the running battle or trade and tells the other badge.
pub fn give_up() {
    let link = &mut STATE.borrow_mut().link;
    if let Some(talk) = &mut link.talk {
        if !talk.get().is_finished() {
            talk.get_mut().abort(Reason::Cancelled);
            link.send_outgoing();
        }
    }
}

/// Tells the other badge that this one leaves the plugin.
pub fn close() {
    let link = &mut STATE.borrow_mut().link;
    let running = link.talk.as_mut().filter(|t| !t.get().is_finished());
    if let (Some(talk), Some((addr, addr_type))) = (running, link.peer) {
        talk.get_mut().abort(Reason::Cancelled);
        let message = talk.get().channel().outgoing().unwrap_or_default();
        let sent = msg::send_with(addr, addr_type, MESSAGE_TYPE, message, msg::FLAG_PERSIST);
        log::if_err(TAG, sent);
    }
}
