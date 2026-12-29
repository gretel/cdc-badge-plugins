//! \file
//! \brief Badge side of the creatures: journal, pages, menus and practice
//!        battles. Built for the badge only.

use crate::arena::{self, Arena, Outcome, Prompt};
use crate::card::Id;
use crate::draw;
use crate::duel::{Mode, Step};
use crate::duel_ui::{self, Link};
use crate::field::Field;
use crate::guide::{self, List, Reader};
use crate::icons;
use crate::pack::{Failed, Files, Packs, FILE_MAX};
use crate::practice::Practice;
use crate::rules::{practice_xp_gain, Stat};
use crate::scan::{self, Job};
use crate::store::{Entry, Error, Head, Journal, Sort};
use crate::text::{date_time, literal};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::i18n::{fill, tr_key, tr_meta};
use cdc_badge_plugin::{
    canvas, describe, fs, log, msg, nvs, plugin_main, random, time, ui, PluginCell, Result,
};

plugin_main!();

pub const TAG: &str = "creatures";

/// Work per tick; a step that began in time runs to its end.
const TICK_BUDGET_MS: u64 = 60;
const FILE_LIST_MAX: usize = 4096;
const NVS_SORT: &str = "sort";
const TOAST_MS: u16 = 2500;

const ACTION_LIST_ITEM: u32 = 1;
const ACTION_CANVAS_SHOWN: u32 = 2;
const ACTION_CANVAS_HIDDEN: u32 = 3;
const ACTION_KEY: u32 = 4;
const ACTION_SEARCH: u32 = 5;
const ACTION_MENU: u32 = 6;
const ACTION_TRAIN: u32 = 7;
const ACTION_DELETE: u32 = 8;
const ACTION_GIVE_UP: u32 = 9;
const ACTION_MESSAGE: u32 = 10;
pub const ACTION_WRITE: u32 = 11;
/// The host reads it as "no action".
const NO_ACTION: u32 = 0;

const ITEM_PICTURE: u32 = 1;
const ITEM_FAVOURITE: u32 = 2;
const ITEM_SECRET: u32 = 3;
const ITEM_VALUES: u32 = 4;
const ITEM_FIGHT: u32 = 5;
const ITEM_DELETE: u32 = 6;
const ITEM_TEAM: u32 = 7;
const ITEM_TRAIN: u32 = 8;
const ITEM_PRACTICE: u32 = 9;
const ITEM_BATTLE: u32 = 10;
const ITEM_TRADE: u32 = 11;
const ITEM_WRITE: u32 = 12;
const ITEM_CARD: u32 = 13;

/// Items of the list menu; the smaller ones are indices of `SORT_KEYS`.
const ITEM_OVERVIEW: u32 = 100;
const ITEM_SEARCH: u32 = 101;
const SORT_KEYS: [&str; Sort::ALL.len()] = [
    "sort_newest",
    "sort_name",
    "sort_kind",
    "sort_event",
    "sort_favourites",
    "sort_level",
];
/// Longest name of a card.
const SEARCH_MAX: u16 = 24;
/// Trainable stats in the order of `draw::STATS`.
const TRAINABLE: [Stat; 4] = [Stat::Strike, Stat::Block, Stat::Charge, Stat::Hp];

/// The page on the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    List,
    Overview,
    /// A card that was just scanned.
    Find(Id),
    Detail(Id),
    Values(Id),
    Picture(Id),
    /// Waits for a tag that gets a copy.
    Write(Id),
    Practice,
    Offer,
    Duel,
}

impl Screen {
    /// The creature of a page about one.
    fn creature(self) -> Option<Id> {
        match self {
            Self::Find(id)
            | Self::Detail(id)
            | Self::Values(id)
            | Self::Picture(id)
            | Self::Write(id) => Some(id),
            _ => None,
        }
    }
}

pub struct State {
    entered: bool,
    /// Packs of the journal that are still to be read, and how many there are.
    unread: Vec<usize>,
    packs: usize,
    pub journal: Journal,
    /// The creature read last, that of the page.
    pub current: Option<Entry>,
    pub sort: Sort,
    /// Part of the names the list shows, empty for all.
    pub search: String,
    /// The creatures of the list in its order.
    order: Vec<Id>,
    /// Selected place in `order`.
    cursor: usize,
    pub field: Field,
    pub job: Job,
    pub screen: Screen,
    /// Nothing covers the canvas.
    canvas_visible: bool,
    /// Reader state in the header of the list.
    shown_state: &'static str,
    /// Alternative text of the page for speech output.
    alt: describe::Committed<Option<String>>,
    practice: Option<Practice>,
    practice_outcome: Option<Outcome>,
    /// Uptime at which a new find shows more than its shape, 0 when it does.
    pub reveal_ms: u64,
    pub link: Link,
}

impl State {
    const fn new() -> Self {
        Self {
            entered: false,
            unread: Vec::new(),
            packs: 0,
            journal: Journal::new(),
            current: None,
            sort: Sort::Newest,
            search: String::new(),
            order: Vec::new(),
            cursor: 0,
            field: Field::new(),
            job: Job::Poll,
            screen: Screen::List,
            canvas_visible: false,
            shown_state: "",
            alt: describe::Committed::new(),
            practice: None,
            practice_outcome: None,
            reveal_ms: 0,
            link: Link::new(),
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.unread.is_empty()
    }

    /// Whether cards are read now: on the pages of the journal, while nothing
    /// covers them.
    fn is_scanning(&self) -> bool {
        // A tag is not left half written.
        matches!(self.job, Job::Write { .. })
            || self.is_loaded()
                && self.canvas_visible
                && !self.link.is_sending()
                && !matches!(self.screen, Screen::Practice | Screen::Offer | Screen::Duel)
    }

    fn selected(&self) -> Option<Id> {
        self.order.get(self.cursor).copied()
    }

    /// Reads the creature `id`, unless it is the current one.
    pub fn load(&mut self, id: Id) -> Option<&Entry> {
        if self.current.as_ref().map(Entry::id) != Some(id) {
            self.current = self.journal.load(&Flash, id);
        }
        self.current.as_ref()
    }

    /// Selects a creature of the list, if it is there.
    fn select(&mut self, id: Id) {
        if let Some(place) = self.order.iter().position(|o| *o == id) {
            self.cursor = place;
        }
    }

    /// Brings the list up to date; the selected creature stays selected.
    pub fn sort_list(&mut self) {
        let selected = self.selected();
        self.order = self.journal.sorted(self.sort, &self.search);
        self.cursor = self.cursor.min(self.order.len().saturating_sub(1));
        if let Some(id) = selected {
            self.select(id);
        }
    }
}

pub static STATE: PluginCell<State> = PluginCell::new(State::new());

// --- Helpers ----------------------------------------------------------------

pub fn toast(key: &str, icon: u8) {
    log::if_err(TAG, ui::push_toast(tr_key(key), icon, TOAST_MS));
}

/// 0 while the clock is not set.
pub fn unix_time() -> i64 {
    if time::is_time_set() {
        time::unix_time()
    } else {
        0
    }
}

/// Local date and time of a scan, `None` when the clock was not set.
pub fn found_at(unix: i64) -> Option<String> {
    (unix > 0).then(|| date_time(unix, time::timezone_offset()))
}

pub fn random_bytes() -> Option<[u8; 32]> {
    let mut bytes = [0; 32];
    match random::fill(&mut bytes) {
        Ok(()) => Some(bytes),
        Err(e) => {
            log::error(TAG, &format!("random: {:?}", e));
            None
        }
    }
}

fn random_number() -> u32 {
    random::u32().unwrap_or_else(|_| time::uptime_ms() as u32)
}

// --- Journal ----------------------------------------------------------------

/// The folder of the plugin on the badge.
pub struct Flash;

impl Files for Flash {
    fn list(&self) -> Vec<String> {
        fs::list(FILE_LIST_MAX).unwrap_or_else(|e| {
            log::error(TAG, &format!("list: {:?}", e));
            Vec::new()
        })
    }

    fn read(&self, name: &str) -> core::result::Result<Option<Vec<u8>>, Failed> {
        fs::read(name, FILE_MAX).map_err(|e| failed(name, e))
    }

    fn write(&self, name: &str, data: &[u8]) -> core::result::Result<(), Failed> {
        fs::write(name, data).map_err(|e| failed(name, e))
    }

    fn remove(&self, name: &str) -> core::result::Result<(), Failed> {
        fs::remove(name).map_err(|e| failed(name, e))
    }
}

fn failed(name: &str, e: cdc_badge_plugin::Error) -> Failed {
    log::error(TAG, &format!("{}: {:?}", name, e));
    Failed
}

/// Tells why a creature was not stored.
pub fn save_failed(e: Error) {
    let key = match e {
        Error::Full => "journal_full",
        Error::Storage => "not_saved",
    };
    toast(key, ui::UI_ICON_ERROR);
}

/// Changes and stores a creature. `None` after a message when that failed.
pub fn change<T>(id: Id, f: impl FnOnce(&mut Entry) -> T) -> Option<T> {
    let changed = {
        let mut st = STATE.borrow_mut();
        let entry = st.load(id).cloned();
        entry.ok_or(Error::Storage).and_then(|mut entry| {
            let result = f(&mut entry);
            st.journal.save(&Flash, &entry)?;
            st.current = Some(entry);
            st.sort_list();
            Ok(result)
        })
    };
    changed.map_err(save_failed).ok()
}

/// Removes a creature that was deleted or traded away; `false` after a message
/// when that failed.
pub fn remove(id: Id) -> bool {
    let removed = {
        let mut st = STATE.borrow_mut();
        let removed = st.journal.remove(&Flash, id);
        st.sort_list();
        removed
    };
    removed.map_err(save_failed).is_ok()
}

/// Books a battle of the own creature `id`.
pub fn finish_battle(id: Id, won: bool, points: u8) -> Option<Outcome> {
    change(id, |entry| {
        let levels = entry.finish_battle(won, points);
        let progress = &entry.creature.progress;
        Outcome {
            won,
            points,
            level: progress.level(),
            xp: progress.xp(),
            cost: progress.next_level_cost(),
            level_up: levels > 0,
            can_train: progress.open_training() > 0,
        }
    })
}

fn start_loading() {
    let sort = nvs::get_u32(NVS_SORT).ok().flatten().unwrap_or(0);
    let mut st = STATE.borrow_mut();
    st.unread = Packs::stored(&Flash);
    st.packs = st.unread.len();
    st.sort = *Sort::ALL.get(sort as usize).unwrap_or(&Sort::Newest);
}

/// Reads the next pack; `false` when there is none.
fn load_next() -> bool {
    let lost = {
        let st = &mut *STATE.borrow_mut();
        let Some(pack) = st.unread.pop() else {
            return false;
        };
        st.journal.open(&Flash, pack)
    };
    if lost > 0 {
        log::error(TAG, &format!("{} damaged creatures", lost));
        toast("damaged", ui::UI_ICON_ERROR);
    }
    true
}

/// Checks the signature of one card that was not checked yet.
fn check_signature() {
    let card = {
        let mut st = STATE.borrow_mut();
        let unchecked = st.journal.heads().iter().find(|h| h.genuine.is_none());
        let Some(id) = unchecked.map(|h| h.id) else {
            return;
        };
        match st.load(id) {
            Some(entry) => entry.creature.card.clone(),
            None => return,
        }
    };
    let (id, genuine) = (card.id(), card.is_genuine());
    change(id, |entry| entry.genuine = Some(genuine));
    if STATE.borrow().screen == Screen::Detail(id) {
        redraw();
    }
}

// --- List -------------------------------------------------------------------

fn reader_state(st: &State) -> &'static str {
    match st.field.reader {
        _ if !st.is_loaded() => "st_loading",
        None if st.field.held => "st_held",
        None => "st_none",
        _ if matches!(st.job, Job::Read { .. }) => "st_reading",
        _ if st.field.several => "st_several",
        _ => "st_ready",
    }
}

/// Shows the list again when the state in its header is out of date.
fn redraw_state() {
    let changed = {
        let st = STATE.borrow();
        st.screen == Screen::List && st.shown_state != reader_state(&st)
    };
    if changed {
        redraw();
    }
}

fn sort_key(sort: Sort) -> &'static str {
    let place = Sort::ALL.iter().position(|s| *s == sort).unwrap_or(0);
    SORT_KEYS[place]
}

/// How the header of the list shows a state of the reader.
fn reader(key: &'static str) -> Reader {
    let icon = match key {
        "st_none" => &icons::READER_OFF,
        "st_ready" => &icons::READER_ON,
        _ => &icons::READER_BUSY,
    };
    Reader {
        key,
        icon,
        is_urgent: !matches!(key, "st_none" | "st_ready"),
    }
}

fn on_list_key(key: u8) {
    let (moved, selected) = {
        let mut st = STATE.borrow_mut();
        let last = st.order.len().saturating_sub(1);
        let place = guide::step(st.cursor, last, key);
        let moved = core::mem::replace(&mut st.cursor, place) != place;
        (moved, st.selected())
    };
    match (key, selected) {
        (b'N', _) => log::if_err(TAG, ui::pop()),
        (b'3', _) => log::if_err(TAG, open_list_menu()),
        (b'Y', Some(id)) => show(Screen::Detail(id)),
        _ if moved => redraw(),
        _ => {}
    }
}

fn open_list_menu() -> Result<()> {
    let (sort, searching) = {
        let st = STATE.borrow();
        (st.sort, !st.search.is_empty())
    };
    let search = if searching { "m_show_all" } else { "m_search" };
    let menu = ui::ContextMenuBuilder::new(tr_meta("name"))
        .on_select(ACTION_LIST_ITEM)
        .item(tr_key("m_overview"), ITEM_OVERVIEW, ui::UI_ICON_NONE)
        .item(tr_key(search), ITEM_SEARCH, ui::UI_ICON_NONE);
    SORT_KEYS
        .into_iter()
        .zip(Sort::ALL)
        .zip(0..)
        .fold(menu, |menu, ((key, item), index)| {
            let icon = if item == sort {
                ui::UI_ICON_SUCCESS
            } else {
                ui::UI_ICON_NONE
            };
            menu.item(tr_key(key), index, icon)
        })
        .push()
}

fn on_list_item(item: u32) -> Result<()> {
    match item {
        ITEM_OVERVIEW => {
            show(Screen::Overview);
            return Ok(());
        }
        ITEM_SEARCH if STATE.borrow().search.is_empty() => {
            return ui::push_t9_input(tr_key("m_search"), None, SEARCH_MAX, ACTION_SEARCH)
        }
        ITEM_SEARCH => STATE.borrow_mut().search.clear(),
        index => {
            let Some(sort) = Sort::ALL.get(index as usize) else {
                return Ok(());
            };
            STATE.borrow_mut().sort = *sort;
            nvs::set_u32(NVS_SORT, index)?;
        }
    }
    STATE.borrow_mut().sort_list();
    redraw();
    Ok(())
}

fn on_search() -> Result<()> {
    let text = ui::consume_input_text(usize::from(SEARCH_MAX))?.unwrap_or_default();
    {
        let mut st = STATE.borrow_mut();
        st.search = text.trim().into();
        st.sort_list();
    }
    redraw();
    Ok(())
}

// --- Pages ------------------------------------------------------------------

/// Shows a page; the list selects the creature of it.
pub fn show(screen: Screen) {
    {
        let mut st = STATE.borrow_mut();
        st.screen = screen;
        if let Some(id) = screen.creature() {
            st.select(id);
        }
    }
    redraw();
}

/// Draws the page on the canvas.
pub fn redraw() {
    {
        let mut st = STATE.borrow_mut();
        st.shown_state = reader_state(&st);
        let id = match st.screen {
            Screen::List => st.selected(),
            Screen::Offer => duel_ui::picked(&st),
            screen => screen.creature(),
        };
        if let Some(id) = id {
            st.load(id);
        }
    }
    log::if_err(TAG, draw_page(&STATE.borrow()));
    describe_page();
}

/// Tells speech output what the pictures of the page show.
fn describe_page() {
    let mut st = STATE.borrow_mut();
    if !st.canvas_visible {
        return;
    }
    let text = match st.screen {
        Screen::List => st.current.as_ref().map(|entry| {
            let card = &entry.creature.card;
            let place = format!("{}/{}", st.cursor + 1, st.order.len());
            let state = tr_key(st.shown_state).into();
            let mut words = Vec::from([state, place, card.name(), card.kind_name().into()]);
            words.extend(entry.favourite.then(|| tr_key("favourite").into()));
            describe::words(&words)
        }),
        Screen::Picture(id) | Screen::Find(id) => st.journal.head(id).map(|h| h.name.clone()),
        _ => None,
    };
    log::if_err(TAG, st.alt.set_alt(text));
}

fn draw_page(st: &State) -> Result<()> {
    match (st.screen, &st.current) {
        (Screen::List, _) if !st.is_loaded() => {
            guide::title_page(st.packs - st.unread.len(), st.packs)
        }
        (Screen::List, _) => draw_list(st),
        (Screen::Overview, _) => guide::overview(&st.journal.overview(), found_at),
        (Screen::Detail(id), Some(entry)) => {
            let found = found_at(entry.first_scan);
            let found = found.as_deref().unwrap_or(tr_key("no_date"));
            draw::detail(entry, found, number(st, id))
        }
        (Screen::Find(_), Some(entry)) if entry.scans > 1 => {
            let found = found_at(entry.first_scan);
            let day = found.as_deref().and_then(|at| at.split(' ').next());
            draw::seen_again(entry, day.unwrap_or(tr_key("no_date")))
        }
        (Screen::Find(id), Some(entry)) => {
            draw::new_find(&entry.creature.card, number(st, id), st.reveal_ms > 0)
        }
        (Screen::Values(id), Some(entry)) => draw::values(entry, number(st, id)),
        (Screen::Picture(_), Some(entry)) => draw::full(&entry.creature.card),
        (Screen::Write(id), Some(entry)) => {
            let writing = matches!(st.job, Job::Write { .. });
            draw::write(&entry.creature.card, number(st, id), writing)
        }
        (
            Screen::Find(_)
            | Screen::Detail(_)
            | Screen::Values(_)
            | Screen::Picture(_)
            | Screen::Write(_),
            None,
        ) => draw::missing(),
        (Screen::Practice, _) => draw_practice(st),
        (Screen::Offer, _) => match (duel_ui::chosen(st), duel_ui::offer_prompt(st)) {
            (Some(mine), Some((theirs, prompt))) => {
                let arena = Arena {
                    mine,
                    theirs: Some(theirs),
                    battle: None,
                    side: 0,
                    last: None,
                };
                arena::arena(&arena, &prompt)
            }
            _ => Ok(()),
        },
        (Screen::Duel, _) => match &st.link.duel {
            Some(duel) => {
                if let (Step::Over { won }, Some(outcome)) = (duel.step(), &st.link.outcome) {
                    let winner = if won {
                        Some(duel.mine())
                    } else {
                        duel.theirs()
                    };
                    return arena::outcome(&winner.unwrap_or(duel.mine()).card, outcome);
                }
                let arena = Arena {
                    mine: duel.mine(),
                    theirs: duel.theirs(),
                    battle: duel.battle(),
                    side: duel.side(),
                    last: duel.last(),
                };
                arena::arena(&arena, &duel_ui::prompt(st, duel))
            }
            None => Ok(()),
        },
    }
}

/// Number of a creature in the collection.
fn number(st: &State, id: Id) -> usize {
    st.journal
        .head(id)
        .map_or(0, |head| usize::from(head.number))
}

fn draw_list(st: &State) -> Result<()> {
    let all = st.journal.heads().len();
    let order = st.order.iter();
    let heads: Vec<&Head> = order.filter_map(|id| st.journal.head(*id)).collect();
    let empty = match st.shown_state {
        _ if all > 0 => "not_found",
        "st_none" => "wiring",
        "st_held" => "port_used",
        _ => "empty",
    };
    guide::list(&List {
        heads: &heads,
        selected: st.current.as_ref(),
        cursor: st.cursor,
        all,
        sort: st.sort,
        order: sort_key(st.sort),
        reader: reader(st.shown_state),
        empty,
    })
}

fn draw_practice(st: &State) -> Result<()> {
    let Some(practice) = &st.practice else {
        return Ok(());
    };
    let arena = Arena {
        mine: &practice.mine,
        theirs: Some(&practice.theirs),
        battle: practice.battle.as_ref(),
        side: 0,
        last: practice.last,
    };
    if let Some(outcome) = &st.practice_outcome {
        let winner = if outcome.won {
            &practice.mine
        } else {
            &practice.theirs
        };
        return arena::outcome(&winner.card, outcome);
    }
    let prompt = match &practice.battle {
        Some(_) => Prompt::Moves,
        None => Prompt::Hands,
    };
    arena::arena(&arena, &prompt)
}

/// Goes from the page of a battle or trade to the battle values of the own
/// creature, or to the one that came for it.
pub fn leave_fight() {
    let next = {
        let mut st = STATE.borrow_mut();
        let mine = match (st.screen, &st.practice, &st.link.duel) {
            (Screen::Practice, Some(practice), _) => Some(practice.mine.card.id()),
            (Screen::Duel, _, Some(duel)) => Some(duel.mine().card.id()),
            _ => None,
        };
        let theirs = match (st.screen, &st.link.duel) {
            (Screen::Duel, Some(duel)) => duel.theirs().map(|c| c.card.id()),
            _ => None,
        };
        st.practice = None;
        st.practice_outcome = None;
        [mine.map(Screen::Values), theirs.map(Screen::Detail)]
            .into_iter()
            .flatten()
            .find(|page| {
                page.creature()
                    .is_some_and(|id| st.journal.head(id).is_some())
            })
    };
    match next {
        Some(page) => show(page),
        None => show(Screen::List),
    }
}

fn on_key(key: u8) {
    let screen = STATE.borrow().screen;
    match (screen, key) {
        (Screen::List, _) => on_list_key(key),
        (Screen::Overview, b'Y' | b'N') => show(Screen::List),
        (Screen::Overview, _) => {}
        (Screen::Find(id), _) => show(Screen::Detail(id)),
        (Screen::Detail(_), b'N') => show(Screen::List),
        (Screen::Detail(id), b'Y' | b'3') => log::if_err(TAG, open_menu(id)),
        (Screen::Detail(id), b'5') => show(Screen::Values(id)),
        (Screen::Detail(id), b'4' | b'6') => browse(Screen::Detail, id, key == b'6'),
        (Screen::Values(id), b'4' | b'6') => browse(Screen::Values, id, key == b'6'),
        (Screen::Values(id), b'5' | b'N') => show(Screen::Detail(id)),
        (Screen::Values(id), b'Y' | b'3') => log::if_err(TAG, open_fight_menu(id)),
        (Screen::Picture(id), b'Y' | b'N') => show(Screen::Detail(id)),
        (Screen::Write(id), b'N') => {
            let writing = matches!(STATE.borrow().job, Job::Write { .. });
            if !writing {
                show(Screen::Detail(id));
            }
        }
        (Screen::Detail(_) | Screen::Values(_) | Screen::Picture(_) | Screen::Write(_), _) => {}
        (Screen::Practice, _) => on_practice_key(key),
        (Screen::Offer, b'4') => duel_ui::change_pick(false),
        (Screen::Offer, b'6') => duel_ui::change_pick(true),
        (Screen::Offer, b'Y') => duel_ui::accept_offer(),
        (Screen::Offer, b'N') => {
            duel_ui::decline_offer();
            show(Screen::List);
        }
        (Screen::Offer, _) => {}
        (Screen::Duel, _) => {
            let finished = match &STATE.borrow().link.duel {
                Some(duel) => duel.is_finished(),
                None => true,
            };
            match (key, finished) {
                (b'Y' | b'N', true) => leave_fight(),
                (b'N', false) => ask_give_up(),
                _ => duel_ui::on_key(key),
            }
        }
    }
}

/// Shows `page` of the creature before or after `id` in the list.
fn browse(page: fn(Id) -> Screen, id: Id, forward: bool) {
    let next = {
        let st = STATE.borrow();
        let count = st.order.len();
        let Some(place) = st.order.iter().position(|o| *o == id) else {
            return;
        };
        let step = if forward { 1 } else { count - 1 };
        st.order[(place + step) % count]
    };
    if next != id {
        show(page(next));
    }
}

fn ask_give_up() {
    let asked = ui::push_confirm(tr_key("ask_give_up"), ui::UI_ICON_ALERT, ACTION_GIVE_UP);
    log::if_err(TAG, asked);
}

fn on_give_up() {
    let screen = STATE.borrow().screen;
    match screen {
        Screen::Practice => {}
        Screen::Duel => duel_ui::give_up(),
        _ => return,
    }
    leave_fight();
}

// --- Menu of a creature -----------------------------------------------------

fn push_menu(title: &str, items: &[(&str, u32)]) -> Result<()> {
    items
        .iter()
        .fold(
            ui::ContextMenuBuilder::new(title).on_select(ACTION_MENU),
            |menu, (key, item)| menu.item(tr_key(key), *item, ui::UI_ICON_NONE),
        )
        .push()
}

fn open_menu(id: Id) -> Result<()> {
    let Some(entry) = STATE.borrow_mut().load(id).cloned() else {
        return Ok(());
    };
    let favourite = if entry.favourite {
        "m_favourite_off"
    } else {
        "m_favourite_on"
    };
    let items = [
        ("m_picture", ITEM_PICTURE),
        (favourite, ITEM_FAVOURITE),
        ("m_secret", ITEM_SECRET),
        ("m_write", ITEM_WRITE),
        ("m_card", ITEM_CARD),
        ("m_values", ITEM_VALUES),
        ("m_fight", ITEM_FIGHT),
        ("m_delete", ITEM_DELETE),
    ];
    push_menu(&entry.creature.card.name(), &items)
}

/// Menu for battle and trade.
fn open_fight_menu(id: Id) -> Result<()> {
    let Some(entry) = STATE.borrow_mut().load(id).cloned() else {
        return Ok(());
    };
    let team = if entry.in_team {
        "m_team_out"
    } else {
        "m_team_in"
    };
    let mut items = Vec::from([(team, ITEM_TEAM)]);
    if entry.creature.progress.open_training() > 0 {
        items.push(("m_train", ITEM_TRAIN));
    }
    items.extend([
        ("m_practice", ITEM_PRACTICE),
        ("m_battle", ITEM_BATTLE),
        ("m_trade", ITEM_TRADE),
    ]);
    push_menu(tr_key("m_fight"), &items)
}

fn on_menu(item: u32) -> Result<()> {
    let Some(id) = STATE.borrow().screen.creature() else {
        return Ok(());
    };
    let Some(entry) = STATE.borrow_mut().load(id).cloned() else {
        return Ok(());
    };
    match item {
        ITEM_PICTURE => show(Screen::Picture(id)),
        ITEM_FAVOURITE => {
            change(id, |entry| entry.favourite = !entry.favourite);
            redraw();
        }
        ITEM_WRITE => {
            // The tag on the reader may be meant.
            STATE.borrow_mut().field.set_handled(false);
            show(Screen::Write(id));
        }
        ITEM_CARD => return show_card(&entry),
        ITEM_VALUES => show(Screen::Values(id)),
        ITEM_FIGHT => return open_fight_menu(id),
        ITEM_TEAM => {
            if entry.in_team || STATE.borrow().journal.team_has_room() {
                change(id, |entry| entry.in_team = !entry.in_team);
                show(Screen::Values(id));
            } else {
                toast("team_full", ui::UI_ICON_ERROR);
            }
        }
        ITEM_TRAIN => return open_training_menu(&entry),
        ITEM_PRACTICE => start_practice(entry),
        ITEM_BATTLE => duel_ui::start(Mode::Battle, entry.creature),
        ITEM_TRADE => duel_ui::start(Mode::Trade, entry.creature),
        ITEM_SECRET => {
            let card = &entry.creature.card;
            let secret = card.secret();
            let text = if secret.trim().is_empty() {
                tr_key("no_secret").into()
            } else {
                literal(&secret)
            };
            return ui::push_info(card.name(), text);
        }
        ITEM_DELETE => {
            let name = entry.creature.card.name();
            let ask = fill(tr_key("ask_delete"), &[("name", &name)]);
            return ui::push_confirm(ask, ui::UI_ICON_ALERT, ACTION_DELETE);
        }
        _ => {}
    }
    Ok(())
}

/// Everything known about the original tag.
fn show_card(entry: &Entry) -> Result<()> {
    let name = entry.creature.card.name();
    let Some(original) = &entry.original else {
        return ui::push_info(name, tr_key("no_original"));
    };
    let rows = original.rows();
    let list = ui::ListBuilder::new(format!("{}: {}", name, tr_key("m_card")));
    rows.iter()
        .fold(list, |l, row| l.item(literal(row), 0, ui::UI_ICON_NONE))
        .push()
}

fn delete() {
    let Some(id) = STATE.borrow().screen.creature() else {
        return;
    };
    if remove(id) {
        show(Screen::List);
    }
}

fn open_training_menu(entry: &Entry) -> Result<()> {
    let progress = &entry.creature.progress;
    let points = format!("{}", progress.open_training());
    let title = fill(tr_key("train_points"), &[("n", &points)]);
    draw::STATS
        .into_iter()
        .zip(progress.training())
        .zip(0..)
        .fold(
            ui::ContextMenuBuilder::new(&title).on_select(ACTION_TRAIN),
            |menu, ((key, trained), index)| {
                let label = format!("{} +{}", tr_key(key), trained);
                menu.item(label, index, ui::UI_ICON_NONE)
            },
        )
        .push()
}

fn on_train(index: u32) {
    let Some(id) = STATE.borrow().screen.creature() else {
        return;
    };
    let Some(stat) = TRAINABLE.get(index as usize) else {
        return;
    };
    if change(id, |entry| entry.creature.progress.train(*stat)).is_some() {
        show(Screen::Values(id));
    }
}

// --- Practice ---------------------------------------------------------------

/// Starts a battle against another creature of the journal, or against the
/// same one when there is no other.
fn start_practice(entry: Entry) {
    {
        let mut st = STATE.borrow_mut();
        let heads = st.journal.heads().iter().map(|h| h.id);
        let others: Vec<Id> = heads.filter(|id| *id != entry.id()).collect();
        let opponent = match others.len() {
            0 => None,
            n => st.load(others[random_number() as usize % n]),
        };
        let opponent = opponent.unwrap_or(&entry).creature.card.clone();
        let practice = Practice::new(entry.creature, opponent, random_number());
        st.practice = Some(practice);
        st.practice_outcome = None;
    }
    show(Screen::Practice);
}

fn on_practice_key(key: u8) {
    let ended = STATE.borrow().practice_outcome.is_some();
    match key {
        b'Y' | b'N' if ended => leave_fight(),
        b'N' => ask_give_up(),
        b'1'..=b'3' if !ended => {
            let (result, id, level) = {
                let mut st = STATE.borrow_mut();
                let Some(practice) = &mut st.practice else {
                    return;
                };
                if !practice.choose(key - b'1', random_number()) {
                    return;
                }
                let level = practice.theirs.progress.level();
                (practice.won(), practice.mine.card.id(), level)
            };
            if let Some(won) = result {
                let outcome = finish_battle(id, won, practice_xp_gain(level, won));
                STATE.borrow_mut().practice_outcome = outcome;
            }
            redraw();
        }
        _ => {}
    }
}

// --- Lifecycle --------------------------------------------------------------

fn close() {
    duel_ui::close();
    let mut st = STATE.borrow_mut();
    if let Some(reader) = st.field.reader.take() {
        let _ = reader.field(false);
    }
    *st = State::new();
}

#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn plugin_deinit() -> i32 {
    close();
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    if !STATE.borrow().entered {
        start_loading();
        log::if_err(
            TAG,
            msg::register_handler(duel_ui::MESSAGE_TYPE, ACTION_MESSAGE),
        );
        let mut st = STATE.borrow_mut();
        st.entered = true;
        st.field.find(time::uptime_ms());
        let opened = canvas::push("", ACTION_KEY, NO_ACTION)
            .and_then(|()| ui::set_view_lifecycle(ACTION_CANVAS_HIDDEN, ACTION_CANVAS_SHOWN));
        st.canvas_visible = opened.is_ok();
        log::if_err(TAG, opened);
    }
    redraw();
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    close();
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_tick(uptime_ms: u64) -> i32 {
    if !STATE.borrow().entered {
        return 0;
    }
    let start = time::uptime_ms();
    let in_budget = || time::uptime_ms() - start < TICK_BUDGET_MS;
    if !STATE.borrow().is_loaded() {
        let quarter = |st: &State| st.unread.len() * 4 / st.packs.max(1);
        let before = quarter(&STATE.borrow());
        while load_next() && in_budget() {}
        if STATE.borrow().is_loaded() {
            STATE.borrow_mut().sort_list();
        }
        if quarter(&STATE.borrow()) != before {
            redraw();
        }
        return 0;
    }
    duel_ui::tick(uptime_ms);
    if !STATE.borrow().is_scanning() {
        scan::cancel_read();
    }
    let mut busy = false;
    while in_budget() && STATE.borrow().is_scanning() {
        busy = scan::step(uptime_ms);
        redraw_state();
        if !busy {
            break;
        }
    }
    let reveal_ms = STATE.borrow().reveal_ms;
    if reveal_ms > 0 {
        if uptime_ms >= reveal_ms {
            STATE.borrow_mut().reveal_ms = 0;
            redraw();
        }
    } else if !busy && STATE.borrow().is_scanning() {
        check_signature();
    }
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, _idx: u32, user_data: u32) -> i32 {
    let confirmed = user_data == 1;
    match action_id {
        ACTION_LIST_ITEM => log::if_err(TAG, on_list_item(user_data)),
        ACTION_CANVAS_SHOWN => {
            STATE.borrow_mut().canvas_visible = true;
            describe_page();
        }
        ACTION_CANVAS_HIDDEN => STATE.borrow_mut().canvas_visible = false,
        ACTION_KEY => on_key(user_data as u8),
        ACTION_MENU => log::if_err(TAG, on_menu(user_data)),
        ACTION_TRAIN => on_train(user_data),
        ACTION_SEARCH if confirmed => log::if_err(TAG, on_search()),
        ACTION_DELETE if confirmed => delete(),
        ACTION_GIVE_UP if confirmed => on_give_up(),
        ACTION_WRITE => scan::on_write_answer(confirmed),
        ACTION_MESSAGE => duel_ui::on_message(),
        _ => {}
    }
    0
}
