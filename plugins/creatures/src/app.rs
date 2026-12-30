//! \file
//! \brief Badge side of the creatures: journal, pages, menus and daily battles.
//!        Built for the badge only.

use crate::arena::{self, Arena, Outcome, Prompt};
use crate::base;
use crate::cable::Mode;
use crate::cable_ui::{self, Port};
use crate::card::{BadgeId, Id};
use crate::daily::{local_day, Daily, From};
use crate::draw;
use crate::duel::Step;
use crate::duel_ui::{self, Link};
use crate::field::Field;
use crate::guide::{self, List, Mark, Preview, Row};
use crate::icons::{self, Icon, SIDE};
use crate::pack::{Failed, Files, Packs, FILE_MAX};
use crate::rules::{xp_gain, Creature, Stat};
use crate::scan::{self, Job};
use crate::show::{Facts, Show};
use crate::site::{self, Site};
use crate::stock::Stock;
use crate::store::{Entry, Error, Found, Head, Journal, Sort};
use crate::swap_ui;
use crate::text::{date_time, literal};
use alloc::boxed::Box;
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
const NVS_BADGE: &str = "badge_id";
/// Largest badge id.
const BADGE_MAX: u32 = 0xFF_FFFF;
/// Time without a new card after which signatures are checked, which holds up the
/// reader.
const CHECK_DELAY_MS: u64 = 4000;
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
const ACTION_DAILY: u32 = 12;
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
const ITEM_DAILY: u32 = 9;
const ITEM_BATTLE: u32 = 10;
const ITEM_TRADE: u32 = 11;
const ITEM_WRITE: u32 = 12;
const ITEM_CARD: u32 = 13;
const ITEM_CABLE_BATTLE: u32 = 14;
const ITEM_CABLE_TRADE: u32 = 15;

/// Items of the menu of a daily battle.
const DAILY_FIGHT: u32 = 1;
const DAILY_WATCH: u32 = 2;

/// Items of the list menu; the smaller ones are indices of `SORT_KEYS`, for the menu
/// of the sort orders.
const ITEM_OVERVIEW: u32 = 100;
const ITEM_SEARCH: u32 = 101;
const ITEM_NEXT_DAILY: u32 = 102;
const ITEM_STOCK: u32 = 103;
const ITEM_SORT: u32 = 104;
const SORT_KEYS: [&str; Sort::ALL.len()] = [
    "sort_newest",
    "sort_name",
    "sort_kind",
    "sort_event",
    "sort_favourites",
    "sort_level",
    "sort_daily",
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
    /// A copy that just came from another badge.
    Copy(Id),
    Daily,
    Offer,
    Duel,
    Swap,
    Cable,
}

impl Screen {
    /// The creature of a page about one.
    fn creature(self) -> Option<Id> {
        match self {
            Self::Find(id)
            | Self::Detail(id)
            | Self::Values(id)
            | Self::Picture(id)
            | Self::Write(id)
            | Self::Copy(id) => Some(id),
            _ => None,
        }
    }
}

pub struct State {
    entered: bool,
    /// The user was told at the start when the reader is missing.
    reader_checked: bool,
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
    /// What the last scan changed.
    pub found: Found,
    /// Uptime of the last find and of the last key.
    pub found_ms: u64,
    key_ms: u64,
    /// Uptime until which a message of the plugin may cover the page.
    toast_ms: u64,
    /// A signature could not be stored; no more are checked.
    check_failed: bool,
    pub badge: BadgeId,
    daily: Option<Box<Daily>>,
    /// What the page of a battle tells.
    pub show: Show,
    daily_outcome: Option<Outcome>,
    /// The badge plays the daily battles for both sides.
    is_watching: bool,
    /// The creature the menu of the daily battle is about.
    daily_id: Option<Id>,
    pub site: Site,
    /// Uptime at which a new find shows more than its shape, 0 when it does.
    pub reveal_ms: u64,
    pub link: Link,
    pub cable: Port,
}

impl State {
    const fn new() -> Self {
        Self {
            entered: false,
            reader_checked: false,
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
            found: Found::New,
            found_ms: 0,
            key_ms: 0,
            toast_ms: 0,
            check_failed: false,
            badge: BadgeId::UNKNOWN,
            daily: None,
            show: Show::new(false),
            daily_outcome: None,
            is_watching: false,
            daily_id: None,
            site: Site::new(),
            reveal_ms: 0,
            link: Link::new(),
            cable: Port::new(),
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.unread.is_empty()
    }

    /// Whether cards are read now: on the pages of the journal, while nothing
    /// covers them.
    fn is_scanning(&self) -> bool {
        let is_visible = self.canvas_visible || time::uptime_ms() < self.toast_ms;
        // A trade tells the other badge what the journal has.
        let is_talking = self.link.is_talking() || self.cable.is_open();
        // A tag is not left half written.
        matches!(self.job, Job::Write { .. })
            || self.is_loaded()
                && is_visible
                && !is_talking
                && !matches!(
                    self.screen,
                    Screen::Daily | Screen::Offer | Screen::Duel | Screen::Swap | Screen::Cable
                )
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

    /// The battle of the page.
    fn facts(&self) -> Option<Facts<'_>> {
        match self.screen {
            Screen::Daily => self.daily.as_ref().map(|daily| daily.facts()),
            Screen::Duel => self.link.duel().map(|duel| duel.facts()),
            Screen::Cable => self.cable.facts(),
            _ => None,
        }
    }

    /// Tells the page of a battle what happened. `true` when that is new.
    fn follow_battle(&mut self, now: u64) -> bool {
        let was_playing = self.show.is_playing();
        let mut show = core::mem::replace(&mut self.show, Show::new(false));
        if let Some(facts) = self.facts() {
            show.update(&facts, now);
        }
        self.show = show;
        !was_playing && self.show.is_playing()
    }

    /// The page tells what happened in a battle.
    fn is_telling(&self) -> bool {
        matches!(self.screen, Screen::Daily | Screen::Duel | Screen::Cable)
            && self.show.is_playing()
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
        self.order = self.journal.sorted(self.sort, &self.search, today());
        self.cursor = self.cursor.min(self.order.len().saturating_sub(1));
        if let Some(id) = selected {
            self.select(id);
        }
    }
}

pub static STATE: PluginCell<State> = PluginCell::new(State::new());

// --- Helpers ----------------------------------------------------------------

pub fn toast(key: &str, icon: u8) {
    STATE.borrow_mut().toast_ms = time::uptime_ms() + u64::from(TOAST_MS);
    log::if_err(TAG, ui::push_toast(tr_key(key), icon, TOAST_MS));
}

/// The local day, `None` while the clock is not set.
pub fn today() -> Option<u16> {
    local_day(unix_time(), time::timezone_offset())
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

pub fn random_number() -> u32 {
    random::u32().unwrap_or_else(|_| time::uptime_ms() as u32)
}

pub fn random_u64() -> u64 {
    u64::from(random_number()) << 32 | u64::from(random_number())
}

/// The id of this badge, made up once and then kept.
fn badge_id() -> BadgeId {
    let stored = nvs::get_u32(NVS_BADGE).ok().flatten();
    let number = stored.filter(|n| (1..=BADGE_MAX).contains(n));
    BadgeId::from_number(number.unwrap_or_else(|| {
        let new = 1 + random_number() % BADGE_MAX;
        log::if_err(TAG, nvs::set_u32(NVS_BADGE, new));
        new
    }))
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
        Error::Known => "r_known",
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

/// Adds a copy that the badge `giver` gave, with a message when that failed.
pub fn add_traded(creature: Creature, giver: BadgeId) -> core::result::Result<(), Error> {
    let traded = {
        let mut st = STATE.borrow_mut();
        let traded = st.journal.add_traded(&Flash, creature, giver, unix_time());
        st.sort_list();
        traded
    };
    traded.map(|_| ()).inspect_err(|e| save_failed(*e))
}

/// Removes a creature; `false` after a message when that failed.
fn remove(id: Id) -> bool {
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
    change(id, |entry| outcome(entry, won, points))
}

fn outcome(entry: &mut Entry, won: bool, points: u8) -> Outcome {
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
}

fn start_loading() {
    let sort = nvs::get_u32(NVS_SORT).ok().flatten().unwrap_or(0);
    let mut st = STATE.borrow_mut();
    st.unread = Packs::stored(&Flash);
    st.packs = st.unread.len();
    st.sort = *Sort::ALL.get(sort as usize).unwrap_or(&Sort::Newest);
    st.badge = badge_id();
    st.site.stock = Stock::open(&Flash);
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
        if st.check_failed {
            return;
        }
        let is_unchecked = |h: &&Head| h.genuine.is_none() && !h.traded;
        let Some(id) = st.journal.heads().iter().find(is_unchecked).map(|h| h.id) else {
            return;
        };
        match st.load(id).map(|entry| entry.creature.card.clone()) {
            Some(card) => card,
            None => {
                st.check_failed = true;
                return;
            }
        }
    };
    let (id, genuine) = (card.id(), card.is_genuine());
    let stored = change(id, |entry| entry.genuine = Some(genuine));
    STATE.borrow_mut().check_failed = stored.is_none();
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

/// Warns once after the start when the badge finds no reader.
fn check_reader(now: u64) {
    let key = {
        let mut st = STATE.borrow_mut();
        if core::mem::replace(&mut st.reader_checked, true) {
            return;
        }
        if st.field.reader.is_none() {
            st.field.find(now);
        }
        match st.field.reader {
            Some(_) => return,
            None if st.field.held => "port_used",
            None => "wiring",
        }
    };
    redraw_state();
    log::if_err(TAG, ui::push_info(tr_meta("name"), tr_key(key)));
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

/// What the header of the list says about the reader.
struct Reader {
    /// Key of the words.
    key: &'static str,
    icon: &'static Icon<SIDE>,
    /// The words matter more than the sort order.
    is_urgent: bool,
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
    let (searching, all, open) = {
        let st = STATE.borrow();
        let open = today().map(|today| st.journal.open_battles(today));
        (!st.search.is_empty(), st.journal.heads().len(), open)
    };
    let numbers = [open.unwrap_or(0), all].map(|n| format!("{}", n));
    let [open, all] = &numbers;
    let daily = fill(tr_key("m_daily_left"), &[("n", open), ("all", all)]);
    let has_daily = today().is_none() || next_daily(&STATE.borrow()).is_some();
    let search = if searching { "m_show_all" } else { "m_search" };
    let mut menu = ui::ContextMenuBuilder::new(tr_meta("name"))
        .on_select(ACTION_LIST_ITEM)
        .item(tr_key("m_overview"), ITEM_OVERVIEW, ui::UI_ICON_NONE)
        .item(tr_key(search), ITEM_SEARCH, ui::UI_ICON_NONE)
        .item(tr_key("m_sort"), ITEM_SORT, ui::UI_ICON_NONE);
    if has_daily {
        menu = menu.item(&daily, ITEM_NEXT_DAILY, ui::UI_ICON_NONE);
    }
    menu.item(tr_key("m_stock"), ITEM_STOCK, ui::UI_ICON_NONE)
        .push()
}

fn open_sort_menu() -> Result<()> {
    let sort = STATE.borrow().sort;
    let menu = ui::ContextMenuBuilder::new(tr_key("m_sort")).on_select(ACTION_LIST_ITEM);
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
        ITEM_SORT => return open_sort_menu(),
        ITEM_NEXT_DAILY => return open_next_daily(),
        ITEM_STOCK => {
            site::ask();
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
        st.follow_battle(time::uptime_ms());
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
        Screen::Picture(id) | Screen::Find(id) | Screen::Copy(id) => {
            st.journal.head(id).map(|h| h.name.clone())
        }
        _ => None,
    };
    log::if_err(TAG, st.alt.set_alt(text));
}

/// Shows the next picture of a battle when it is time.
fn tick_battle(now: u64) {
    let changed = {
        let mut st = STATE.borrow_mut();
        let is_new = st.follow_battle(now);
        is_new || st.canvas_visible && st.is_telling() && st.show.tick(now)
    };
    if changed {
        redraw();
    }
}

/// `N` ends all that the page of a battle still tells, another key one thing of it.
fn on_battle_key(key: u8) {
    {
        let show = &mut STATE.borrow_mut().show;
        let now = time::uptime_ms();
        if key == b'N' {
            show.skip_all(now);
        } else {
            show.skip(now);
        }
    }
    redraw();
}

fn draw_battle(st: &State) -> Result<()> {
    let (Some(facts), Some((beat, picture))) = (st.facts(), st.show.now()) else {
        return Ok(());
    };
    let arena = Arena {
        mine: facts.mine,
        theirs: facts.theirs,
        battle: st.show.battle(),
        side: facts.side,
        note: "",
    };
    arena::scene(&arena, beat, picture)
}

fn draw_page(st: &State) -> Result<()> {
    if st.is_telling() {
        return draw_battle(st);
    }
    match (st.screen, &st.current) {
        (Screen::List, _) if !st.is_loaded() => {
            guide::title_page(st.packs - st.unread.len(), st.packs)
        }
        (Screen::List, _) => draw_list(st),
        (Screen::Overview, _) => {
            let badge = st.badge.text().unwrap_or_default();
            let battles = today().map(|today| st.journal.open_battles(today));
            guide::overview(&st.journal.overview(), found_at, &badge, battles)
        }
        (Screen::Detail(id), Some(entry)) => {
            let found = found_at(entry.first_scan);
            let found = found.as_deref().unwrap_or(tr_key("no_date"));
            draw::detail(entry, found, number(st, id))
        }
        (Screen::Find(id), Some(entry)) => {
            let card = &entry.creature.card;
            match st.found {
                Found::New => draw::new_find(card, number(st, id), st.reveal_ms > 0),
                Found::Upgraded => draw::upgraded(card, number(st, id)),
                Found::Known => {
                    let found = found_at(entry.first_scan);
                    let day = found.as_deref().and_then(|at| at.split(' ').next());
                    draw::seen_again(entry, day.unwrap_or(tr_key("no_date")))
                }
            }
        }
        (Screen::Copy(id), Some(entry)) => {
            let giver = entry.giver().unwrap_or(BadgeId::UNKNOWN);
            draw::new_copy(&entry.creature.card, number(st, id), giver)
        }
        (Screen::Values(id), Some(entry)) => {
            let daily = match today() {
                None => "daily_no_clock",
                Some(today) if entry.fought == today => "daily_done",
                Some(_) => "daily_open",
            };
            draw::values(entry, number(st, id), daily)
        }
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
            | Screen::Write(_)
            | Screen::Copy(_),
            None,
        ) => draw::missing(),
        (Screen::Daily, _) => draw_daily(st),
        (Screen::Cable, _) => cable_ui::draw(st),
        (Screen::Swap, _) => match st.link.swap() {
            Some(swap) => swap_ui::draw(st, swap),
            None => Ok(()),
        },
        (Screen::Offer, _) => match (duel_ui::chosen(st), duel_ui::battle_offer(st)) {
            (Some(mine), Some((theirs, prompt))) => {
                let arena = Arena {
                    mine,
                    theirs: Some(theirs),
                    battle: None,
                    side: 0,
                    note: "",
                };
                arena::arena(&arena, &prompt)
            }
            _ => match duel_ui::trade_offer(st) {
                Some(lines) => guide::notes(tr_key("m_trade"), &lines, tr_key("offer_keys")),
                None => Ok(()),
            },
        },
        (Screen::Duel, _) => match st.link.duel() {
            Some(duel) => {
                if let (Step::Over { won }, Some(outcome)) = (duel.step(), &st.link.outcome) {
                    let winner = duel.theirs().filter(|_| !won).unwrap_or(duel.mine());
                    return arena::outcome(&winner.card, outcome, tr_key("back_keys"));
                }
                let arena = Arena {
                    mine: duel.mine(),
                    theirs: duel.theirs(),
                    battle: st.show.battle(),
                    side: duel.side(),
                    note: "",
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

fn row(head: &Head) -> Row<'_> {
    Row {
        number: head.number.into(),
        kind: head.id.kind,
        name: &head.name,
        mark: match head.genuine {
            _ if head.favourite => Mark::Favourite,
            _ if head.traded => Mark::Traded,
            Some(false) => Mark::Unsigned,
            _ => Mark::None,
        },
    }
}

fn draw_list(st: &State) -> Result<()> {
    let all = st.journal.heads().len();
    let heads = st.order.iter().filter_map(|id| st.journal.head(*id));
    let rows: Vec<Row> = heads.map(row).collect();
    let empty = match st.shown_state {
        _ if all > 0 => "not_found",
        "st_none" => "wiring",
        "st_held" => "port_used",
        _ => "empty",
    };
    let count = if rows.len() == all {
        format!("{}", all)
    } else {
        format!("{}/{}", rows.len(), all)
    };
    let reader = reader(st.shown_state);
    let words = if reader.is_urgent {
        reader.key
    } else {
        sort_key(st.sort)
    };
    guide::list(&List {
        title: format!("{} {}", tr_key("journal"), count),
        words: tr_key(words).into(),
        icon: Some(reader.icon),
        rows,
        cursor: st.cursor,
        preview: match &st.current {
            Some(entry) => Preview::Creature(entry, st.sort),
            None => Preview::None,
        },
        empty: tr_key(empty),
        footer: tr_key("list_keys"),
    })
}

fn draw_daily(st: &State) -> Result<()> {
    let Some(daily) = &st.daily else {
        return Ok(());
    };
    if let Some(outcome) = &st.daily_outcome {
        let winner = if outcome.won {
            &daily.mine
        } else {
            &daily.theirs
        };
        let keys = if next_daily(st).is_some() {
            "daily_next_keys"
        } else {
            "back_keys"
        };
        return arena::outcome(&winner.card, outcome, tr_key(keys));
    }
    let arena = Arena {
        mine: &daily.mine,
        theirs: Some(&daily.theirs),
        battle: st.show.battle(),
        side: 0,
        note: if daily.from == From::Site {
            tr_key("s_from")
        } else {
            ""
        },
    };
    let prompt = match &daily.battle {
        Some(_) => Prompt::Moves,
        None => Prompt::Hands,
    };
    arena::arena(&arena, &prompt)
}

/// Goes from the page of a battle or trade to the battle values of the own creature,
/// or to the list.
pub fn leave_fight() {
    let next = {
        let mut st = STATE.borrow_mut();
        let mine = match st.screen {
            Screen::Daily => st.daily.as_ref().map(|daily| &daily.mine),
            Screen::Duel => st.link.duel().map(|duel| duel.mine()),
            Screen::Cable => st.cable.mine(),
            _ => None,
        };
        let id = mine.map(|creature| creature.card.id());
        (st.daily, st.daily_outcome) = (None, None);
        id.filter(|id| st.journal.head(*id).is_some())
    };
    show(next.map_or(Screen::List, Screen::Values));
}

fn on_key(key: u8) {
    let (screen, is_telling) = {
        let mut st = STATE.borrow_mut();
        (st.key_ms, st.toast_ms) = (time::uptime_ms(), 0);
        (st.screen, st.is_telling())
    };
    if is_telling {
        return on_battle_key(key);
    }
    match (screen, key) {
        (Screen::List, _) => on_list_key(key),
        (Screen::Overview, b'Y' | b'N') => show(Screen::List),
        (Screen::Overview, _) => {}
        (Screen::Find(id), _) => show(Screen::Detail(id)),
        (Screen::Detail(_), b'N') => show(Screen::List),
        (Screen::Detail(id), b'Y') => log::if_err(TAG, open_menu(id)),
        (Screen::Detail(id), b'3') => log::if_err(TAG, open_fight_menu(id)),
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
        (Screen::Copy(id), _) => {
            let is_trading = STATE.borrow().link.swap().is_some();
            show(if is_trading {
                Screen::Swap
            } else {
                Screen::Detail(id)
            });
        }
        (Screen::Daily, _) => on_daily_key(key),
        (Screen::Offer, _) => duel_ui::on_offer_key(key),
        (Screen::Duel, _) => duel_ui::on_key(key),
        (Screen::Swap, _) => swap_ui::on_key(key),
        (Screen::Cable, _) => cable_ui::on_key(key),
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

/// Asks before a battle or trade is left; `key` is that of the question.
pub fn ask_give_up(key: &str) {
    let asked = ui::push_confirm(tr_key(key), ui::UI_ICON_ALERT, ACTION_GIVE_UP);
    log::if_err(TAG, asked);
}

fn on_give_up() {
    let screen = STATE.borrow().screen;
    match screen {
        Screen::Daily => {}
        Screen::Duel | Screen::Swap => duel_ui::give_up(),
        Screen::Cable => cable_ui::give_up(),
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
    let mut items = Vec::from([
        ("m_picture", ITEM_PICTURE),
        (favourite, ITEM_FAVOURITE),
        ("m_secret", ITEM_SECRET),
    ]);
    if entry.original().is_some() {
        items.push(("m_write", ITEM_WRITE));
    }
    items.extend([
        ("m_card", ITEM_CARD),
        ("m_values", ITEM_VALUES),
        ("m_fight", ITEM_FIGHT),
        ("m_delete", ITEM_DELETE),
    ]);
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
    // Without a clock the entry stays and tells what is missing.
    if today() != Some(entry.fought) {
        items.push(("m_daily", ITEM_DAILY));
    }
    items.extend([
        ("m_battle", ITEM_BATTLE),
        ("m_trade", ITEM_TRADE),
        ("m_cable_battle", ITEM_CABLE_BATTLE),
        ("m_cable_trade", ITEM_CABLE_TRADE),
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
        ITEM_DAILY => return open_daily(id),
        ITEM_BATTLE => duel_ui::start_battle(entry.creature),
        ITEM_TRADE => swap_ui::start(),
        ITEM_CABLE_BATTLE => cable_ui::start(Mode::Battle, entry.creature),
        ITEM_CABLE_TRADE => cable_ui::start(Mode::Trade, entry.creature),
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
    let Some(original) = entry.original() else {
        let giver = entry.giver().and_then(BadgeId::text);
        let text = match giver {
            Some(badge) => fill(tr_key("traded_by"), &[("id", &badge)]),
            None => tr_key("traded_by_unknown").into(),
        };
        return ui::push_info(name, text);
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

// --- Daily battle -----------------------------------------------------------

/// The first creature in the order of the list that may still fight today.
fn next_daily(st: &State) -> Option<Id> {
    let today = today()?;
    let is_open = |id: &&Id| st.journal.head(**id).is_some_and(|h| h.fought != today);
    st.order.iter().find(is_open).copied()
}

fn open_next_daily() -> Result<()> {
    let next = next_daily(&STATE.borrow());
    match next {
        Some(id) => return open_daily(id),
        None => toast("clock_unset", ui::UI_ICON_ERROR),
    }
    Ok(())
}

/// Asks who plays for the creature `id`.
fn open_daily(id: Id) -> Result<()> {
    let name = {
        let mut st = STATE.borrow_mut();
        st.daily_id = Some(id);
        match st.journal.head(id) {
            Some(head) => head.name.clone(),
            None => return Ok(()),
        }
    };
    match today() {
        None => toast("clock_unset", ui::UI_ICON_ERROR),
        Some(_) => {
            return ui::ContextMenuBuilder::new(&name)
                .on_select(ACTION_DAILY)
                .item(tr_key("daily_fight"), DAILY_FIGHT, ui::UI_ICON_NONE)
                .item(tr_key("daily_watch"), DAILY_WATCH, ui::UI_ICON_NONE)
                .push()
        }
    }
    Ok(())
}

/// An opponent: another creature of the journal, one of the site or one the plugin
/// brings along, each source that has some as often as the others.
fn opponent(st: &State, mine: &Entry) -> Option<(crate::card::Card, From)> {
    let heads = st.journal.heads().iter().map(|h| h.id);
    let others: Vec<Id> = heads.filter(|id| *id != mine.id()).collect();
    let mut sources = Vec::from([From::Base]);
    sources.extend((!others.is_empty()).then_some(From::Journal));
    sources.extend((!st.site.stock.is_empty()).then_some(From::Site));
    let card = |from| match from {
        From::Base => None,
        From::Site => st.site.random_card(),
        From::Journal => {
            let id = others[random_number() as usize % others.len()];
            Some(st.journal.load(&Flash, id)?.creature.card)
        }
    };
    let from = sources[random_number() as usize % sources.len()];
    // One that cannot be read is replaced.
    card(from)
        .map(|card| (card, from))
        .or_else(|| Some((base::card(random_number())?, From::Base)))
}

/// Uses the daily battle of a creature and starts it. When the badge plays, the
/// whole battle is over in this call.
fn start_daily(id: Id, is_watching: bool) {
    let Some(today) = today() else {
        return toast("clock_unset", ui::UI_ICON_ERROR);
    };
    let started = {
        let mut st = STATE.borrow_mut();
        st.is_watching = is_watching;
        let Some(mine) = st.load(id).cloned() else {
            return;
        };
        let Some((card, from)) = opponent(&st, &mine) else {
            return;
        };
        Daily::new(mine.creature, card, from, random_number())
    };
    let mut daily = Box::new(started);
    if is_watching {
        daily.finish();
    }
    // One write uses the battle, before it begins or together with its result.
    let result = daily.won().map(|won| {
        let level = daily.theirs.progress.level();
        (won, xp_gain(level, won))
    });
    let outcome = change(id, |entry| {
        let is_open = entry.use_daily_battle(today);
        is_open.then(|| result.map(|(won, points)| outcome(entry, won, points)))
    });
    let Some(Some(outcome)) = outcome else {
        return;
    };
    {
        let mut st = STATE.borrow_mut();
        st.daily = Some(daily);
        st.show = Show::new(is_watching);
        st.daily_outcome = outcome;
    }
    show(Screen::Daily);
}

fn on_daily_key(key: u8) {
    let (ended, next, is_watching) = {
        let st = STATE.borrow();
        (st.daily_outcome.is_some(), next_daily(&st), st.is_watching)
    };
    match (key, next) {
        (b'Y', Some(next)) if ended => start_daily(next, is_watching),
        (b'Y' | b'N', _) if ended => leave_fight(),
        (b'N', _) => ask_give_up("ask_give_up"),
        (b'1'..=b'3', _) if !ended => {
            let result = {
                let mut st = STATE.borrow_mut();
                let Some(daily) = &mut st.daily else {
                    return;
                };
                if !daily.choose(key - b'1') {
                    return;
                }
                let level = daily.theirs.progress.level();
                daily.won().map(|won| (daily.mine.card.id(), won, level))
            };
            if let Some((id, won, level)) = result {
                let outcome = finish_battle(id, won, xp_gain(level, won));
                STATE.borrow_mut().daily_outcome = outcome;
            }
            redraw();
        }
        _ => {}
    }
}

// --- Lifecycle --------------------------------------------------------------

fn close() {
    duel_ui::close();
    cable_ui::close();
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
    check_reader(uptime_ms);
    duel_ui::tick(uptime_ms);
    cable_ui::tick();
    tick_battle(uptime_ms);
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
        let (key_ms, found_ms) = {
            let st = STATE.borrow();
            (st.key_ms, st.found_ms)
        };
        if uptime_ms >= found_ms + CHECK_DELAY_MS {
            check_signature();
        }
        site::tick(uptime_ms, key_ms.max(found_ms));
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
        ACTION_DAILY => {
            let id = STATE.borrow().daily_id;
            if let Some(id) = id {
                start_daily(id, user_data == DAILY_WATCH);
            }
        }
        ACTION_SEARCH if confirmed => log::if_err(TAG, on_search()),
        ACTION_DELETE if confirmed => delete(),
        ACTION_GIVE_UP if confirmed => on_give_up(),
        ACTION_WRITE => scan::on_write_answer(confirmed),
        ACTION_MESSAGE => duel_ui::on_message(),
        _ => {}
    }
    0
}
