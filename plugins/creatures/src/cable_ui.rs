//! \file
//! \brief Battle and trade with an original badge over a cable at the SAO port: the
//!        UART and the pages.

use crate::app::{
    add_traded, ask_give_up, finish_battle, leave_fight, random_number, redraw, show, toast,
    Screen, State, STATE, TAG,
};
use crate::arena::{self, Arena, Outcome, Prompt};
use crate::cable::{Cable, Fault, Mode, View};
use crate::duel_ui::Link;
use crate::link::FRAME_MAX;
use crate::rules::{xp_gain, Creature, Hand, Move};
use crate::show::{Facts, Show};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::i18n::{fill, tr_key};
use cdc_badge_plugin::time::uptime_ms;
use cdc_badge_plugin::{log, uart, ui, Error, Result};

/// SAO GPIO1, one line for both directions.
const PIN: u8 = 15;
const BAUD: u32 = 115_200;
/// Time for the longest frame, 90 ms, and some more.
const WRITE_MS: u32 = 200;
const CHUNK: usize = 256;
/// The host reads it as "no action".
const NO_ACTION: u32 = 0;

pub struct Port {
    /// The session, also after its end as long as its page shows.
    cable: Option<Box<Cable>>,
    is_open: bool,
    /// What the page shows.
    view: Option<View>,
    outcome: Option<Outcome>,
}

impl Port {
    pub const fn new() -> Self {
        Self {
            cable: None,
            is_open: false,
            view: None,
            outcome: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    pub fn facts(&self) -> Option<Facts<'_>> {
        self.cable.as_ref()?.facts()
    }

    pub fn mine(&self) -> Option<&Creature> {
        self.cable.as_ref().map(|cable| cable.mine())
    }
}

pub fn start(mode: Mode, mine: Creature) {
    let config = uart::Config::n81(BAUD);
    if let Err(e) = uart::open(Some(PIN), Some(PIN), config, NO_ACTION) {
        log::error(TAG, &format!("uart: {:?}", e));
        let key = if e == Error::Busy {
            "sao_busy"
        } else {
            "sao_failed"
        };
        toast(key, ui::UI_ICON_ERROR);
        return;
    }
    {
        let mut st = STATE.borrow_mut();
        if !st.link.is_talking() {
            st.link = Link::new();
        }
        let owned = st.journal.heads().iter().map(|h| h.id).collect();
        let cable = Cable::new(mode, mine, st.badge, owned, random_number());
        st.cable = Port::new();
        st.show = Show::new(false);
        st.cable.view = Some(cable.view());
        st.cable.cable = Some(Box::new(cable));
        st.cable.is_open = true;
    }
    show(Screen::Cable);
}

/// The bytes that came since the last call.
fn read() -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut chunk = [0; CHUNK];
    while bytes.len() < 2 * FRAME_MAX {
        match uart::read(&mut chunk, 0) {
            Ok(n @ 1..) => bytes.extend(&chunk[..n]),
            _ => break,
        }
    }
    bytes
}

/// Runs the line. The time of a frame is spent in the write, 80 ms for a creature.
pub fn tick() {
    if !STATE.borrow().cable.is_open {
        return;
    }
    let received = read();
    let now = uptime_ms();
    let out = {
        let port = &mut STATE.borrow_mut().cable;
        port.cable.as_mut().and_then(|c| c.poll(now, &received))
    };
    if let Some(out) = out {
        log::if_err(TAG, uart::write(&out, WRITE_MS).map(|_| ()));
        if let Some(cable) = &mut STATE.borrow_mut().cable.cable {
            cable.on_sent(uptime_ms());
        }
    }
    on_view(now);
}

/// Does what the session asks for and shows its page when that changed.
fn on_view(now: u64) {
    let (view, last, is_gone) = {
        let st = STATE.borrow();
        let Some(cable) = &st.cable.cable else {
            return;
        };
        (cable.view(), st.cable.view, cable.is_gone(now))
    };
    if is_gone {
        close_port();
    }
    if view == View::Store {
        return store_copy();
    }
    if last == Some(view) {
        return;
    }
    STATE.borrow_mut().cable.view = Some(view);
    if let View::Over { won } = view {
        let battle = {
            let st = STATE.borrow();
            let cable = st.cable.cable.as_ref();
            cable.and_then(|c| Some((c.mine().card.id(), c.theirs()?.progress.level())))
        };
        if let Some((id, level)) = battle {
            let outcome = finish_battle(id, won, xp_gain(level, won));
            STATE.borrow_mut().cable.outcome = outcome;
        }
    }
    if STATE.borrow().screen == Screen::Cable {
        redraw();
    }
}

fn store_copy() {
    let copy = {
        let st = STATE.borrow();
        let cable = st.cable.cable.as_ref();
        cable.and_then(|c| Some((c.theirs()?.clone(), c.giver())))
    };
    let Some((creature, giver)) = copy else {
        return;
    };
    let id = creature.card.id();
    let stored = add_traded(creature, giver).is_ok();
    if let Some(cable) = &mut STATE.borrow_mut().cable.cable {
        cable.stored(stored);
    }
    if stored {
        show(Screen::Copy(id));
    }
}

fn close_port() {
    STATE.borrow_mut().cable.is_open = false;
    log::if_err(TAG, uart::close());
}

/// Tells the other badge that this one leaves the plugin.
pub fn close() {
    let rest = {
        let port = &mut STATE.borrow_mut().cable;
        let cable = port.cable.as_mut().filter(|_| port.is_open);
        cable.map(|cable| cable.flush())
    };
    if let Some(rest) = rest {
        log::if_err(TAG, uart::write(&rest, WRITE_MS).map(|_| ()));
        close_port();
    }
}

/// Ends the session of the page.
pub fn give_up() {
    if let Some(cable) = &mut STATE.borrow_mut().cable.cable {
        cable.leave(uptime_ms());
    }
}

// --- Page -------------------------------------------------------------------

pub fn draw(st: &State) -> Result<()> {
    let Some(cable) = &st.cable.cable else {
        return Ok(());
    };
    let view = cable.view();
    let title = tr_key(match cable.mode() {
        Mode::Battle => "m_cable_battle",
        Mode::Trade => "m_cable_trade",
    });
    if let (View::Over { won }, Some(outcome)) = (view, &st.cable.outcome) {
        let winner = cable.theirs().filter(|_| !won).unwrap_or(cable.mine());
        return arena::outcome(&winner.card, outcome, tr_key("back_keys"));
    }
    let lines = |keys: &[&str]| -> Vec<String> { keys.iter().map(|k| tr_key(k).into()).collect() };
    let prompt = match view {
        View::Waiting { badges, ready } => {
            let count = format!("{}", badges);
            let status = match (badges, ready) {
                (0, _) => tr_key("c_nobody").into(),
                (_, 0 | 1) => fill(tr_key("c_badges"), &[("n", &count)]),
                _ => tr_key("c_too_many").into(),
            };
            return arena::cable(title, &cable.mine().card, &status);
        }
        View::Countdown(left) => {
            let left = format!("{}", left);
            let line = fill(tr_key("c_countdown"), &[("n", &left)]);
            Prompt::Notes([line, tr_key("back").into()].into())
        }
        View::Hand { .. } => Prompt::Hands,
        View::Move { .. } => Prompt::Moves,
        View::Wait { .. } | View::Agreed => Prompt::Notes(lines(&["waiting", "wait_keys"])),
        View::Ask => Prompt::Swap(lines(&["c_ask", "c_replaces", "trade_keys"])),
        View::Store | View::Over { .. } | View::Traded => Prompt::Notes(lines(&["back_keys"])),
        View::Failed(fault) => Prompt::Notes(lines(&[fault_key(fault), "back_keys"])),
    };
    let arena = Arena {
        mine: cable.mine(),
        theirs: cable.theirs(),
        battle: st.show.battle(),
        side: 0,
        note: "",
    };
    arena::arena(&arena, &prompt)
}

fn fault_key(fault: Fault) -> &'static str {
    match fault {
        Fault::Gone => "c_gone",
        Fault::Lost => "not_reachable",
        Fault::Desync => "r_desync",
        Fault::Cheat => "r_cheat",
        Fault::Changed => "c_changed",
        Fault::Known => "r_known",
        Fault::Storage => "not_saved",
        Fault::Cancelled => "r_cancelled",
    }
}

pub fn on_key(key: u8) {
    let view = STATE.borrow().cable.view;
    let choice = usize::from(key.wrapping_sub(b'1'));
    let changed = match (view, key) {
        (Some(View::Over { .. } | View::Traded | View::Failed(_)) | None, b'Y' | b'N') => {
            return leave_fight();
        }
        (Some(View::Waiting { .. } | View::Countdown(_) | View::Ask), b'N') => {
            give_up();
            return leave_fight();
        }
        (_, b'N') => return ask_give_up("ask_give_up"),
        _ => {
            let port = &mut STATE.borrow_mut().cable;
            let Some(cable) = &mut port.cable else {
                return;
            };
            match view {
                Some(View::Hand { .. }) => {
                    Hand::ALL.get(choice).is_some_and(|h| cable.choose_hand(*h))
                }
                Some(View::Move { .. }) => {
                    Move::ALL.get(choice).is_some_and(|m| cable.choose_move(*m))
                }
                Some(View::Ask) if key == b'Y' => {
                    cable.agree();
                    true
                }
                _ => false,
            }
        }
    };
    if changed {
        on_view(uptime_ms());
    }
}
