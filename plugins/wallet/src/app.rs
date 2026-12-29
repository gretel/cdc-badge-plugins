//! \file
//! \brief Badge side of the wallet: files, screens, menus, commands and the
//!        exchange with the QR reader. Built for the badge only.

use crate::cli::{self, Command};
use crate::code::{fit, Bitmap, Format, QR_QUIET};
use crate::draw::{self, Card, Symbol};
use crate::layout::{detail_pages, wrap, Line};
use crate::names::{can_open, is_pass, scan_file, Names, NAMES_FILE};
use crate::pass::{self, Code, Field, Pass};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use cdc_badge_plugin::i18n::{current_language, fill, tr_key, tr_meta, Language};
use cdc_badge_plugin::{
    canvas, cmd, describe, feature, fs, log, plugin_main, qr, time, ui, Error, PluginCell, Result,
};

plugin_main!();

const TAG: &str = "wallet";

/// Feature of this plugin: stores a code, see `pass::parse_scan`.
const FEATURE_ADD: &str = "wallet_add";
/// Feature of the QR reader: sends the next code to `FEATURE_ADD`.
const FEATURE_SCAN: &str = "qr_scan";
/// Status of a job the user cancelled or that could not be stored.
const STATUS_NOT_STORED: i32 = 1;

const ACTION_KEY: u32 = 1;
const ACTION_MENU: u32 = 2;
const ACTION_RENAME: u32 = 3;
const ACTION_DELETE: u32 = 4;
const ACTION_DELETE_ALL: u32 = 5;
const ACTION_ADD: u32 = 6;
const ACTION_ADD_NAME: u32 = 7;
/// The host reads it as "no action".
const NO_ACTION: u32 = 0;

const ITEM_SCAN: u32 = 1;
const ITEM_DETAILS: u32 = 2;
const ITEM_RENAME: u32 = 3;
const ITEM_DELETE: u32 = 4;
const ITEM_DELETE_ALL: u32 = 5;

const KEY_UP: u8 = b'2';
const KEY_DOWN: u8 = b'8';
const KEY_MENU: u8 = b'3';
const KEY_YES: u8 = b'Y';
const KEY_NO: u8 = b'N';

const FILE_MAX: usize = 1024 * 1024;
const NAMES_MAX: usize = 32 * 1024;
/// Room for the names of all files in the folder.
const LIST_MAX: usize = 16 * 1024;
const NAME_CHARS: u16 = 40;
/// Characters of a menu title.
const MENU_CHARS: usize = 30;
const TOAST_MS: u16 = 2000;

/// A file of the wallet: its pass, or the i18n key of why there is none.
struct Item {
    file: String,
    pass: core::result::Result<Pass, &'static str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Home,
    Code,
    Details(usize),
}

struct State {
    entered: bool,
    /// Files still to be read.
    to_load: Vec<String>,
    /// Sorted by name.
    items: Vec<Item>,
    names: Names,
    selected: usize,
    screen: Screen,
    /// Type and content of a scanned code that waits for its name, and the name
    /// suggested for it.
    scanned: Option<(Format, String, String)>,
    /// File the open question or text entry is about.
    asked: String,
    /// Codes drawn so far at their size on the screen by file, `None` for one
    /// that does not fit.
    bitmaps: Vec<(String, Option<Bitmap>)>,
    /// The code screen waits for its code, which the next tick draws.
    drawing: bool,
}

impl State {
    const fn new() -> Self {
        Self {
            entered: false,
            to_load: Vec::new(),
            items: Vec::new(),
            names: Names::new(),
            selected: 0,
            screen: Screen::Home,
            scanned: None,
            asked: String::new(),
            bitmaps: Vec::new(),
            drawing: false,
        }
    }

    fn name<'a>(&'a self, item: &'a Item) -> &'a str {
        let own = item.pass.as_ref().map_or("", |p| p.name.as_str());
        let own = if own.is_empty() { &item.file } else { own };
        self.names.get(&item.file).unwrap_or(own)
    }

    fn current(&self) -> Option<&Item> {
        self.items.get(self.selected)
    }

    fn position(&self, file: &str) -> Option<usize> {
        self.items.iter().position(|i| i.file == file)
    }

    /// Sorts by name and shows `file` on the home screen.
    fn sort_and_select(&mut self, file: Option<String>) {
        let mut items = core::mem::take(&mut self.items);
        items.sort_by_cached_key(|i| self.name(i).to_lowercase());
        self.items = items;
        let selected = file.and_then(|f| self.position(&f));
        self.selected = selected.unwrap_or(0);
        self.screen = Screen::Home;
    }

    /// The drawn code of `item`; the outer `None` while it is not drawn yet.
    fn bitmap(&self, item: &Item) -> Option<Option<&Bitmap>> {
        let drawn = self.bitmaps.iter().find(|(file, _)| *file == item.file);
        drawn.map(|(_, bitmap)| bitmap.as_ref())
    }

    /// Draws the code of the selected pass unless that is done.
    fn draw_code(&mut self) {
        let Some(item) = self.items.get(self.selected) else {
            return;
        };
        if self.bitmap(item).is_none() {
            let bitmap = code_bitmap(item);
            let file = item.file.clone();
            self.bitmaps.push((file, bitmap));
        }
    }

    /// Fields of `item` as pages. That its code does not fit shows once it was
    /// tried.
    fn pages(&self, item: &Item) -> Vec<Vec<Line>> {
        pages(item, self.bitmap(item) != Some(None))
    }

    /// `now` is Unix time, 0 while the clock is not set.
    fn card<'a>(&'a self, item: &'a Item, now: i64) -> Card<'a> {
        let name = self.name(item);
        match &item.pass {
            Ok(pass) => Card {
                name,
                issuer: if pass.issuer == name {
                    ""
                } else {
                    &pass.issuer
                },
                highlights: &pass.highlights,
                symbol: pass
                    .code
                    .as_ref()
                    .map_or(Symbol::Text, |c| Symbol::Code(c.format)),
                expired: now > 0 && pass.expires_at.is_some_and(|at| at < now),
            },
            Err(_) => Card {
                name,
                issuer: "",
                highlights: &[],
                symbol: Symbol::Broken,
                expired: false,
            },
        }
    }
}

static STATE: PluginCell<State> = PluginCell::new(State::new());

fn toast(key: &str, icon: u8) {
    log::if_err(TAG, ui::push_toast(tr_key(key), icon, TOAST_MS));
}

// --- Files --------------------------------------------------------------------

fn start_loading() {
    let files = fs::list(LIST_MAX).unwrap_or_else(|e| {
        log::error(TAG, &format!("folder not read: {:?}", e));
        Vec::new()
    });
    let names = match fs::read(NAMES_FILE, NAMES_MAX) {
        Ok(json) => json.map(|j| Names::parse(&j)).unwrap_or_default(),
        Err(e) => {
            log::error(TAG, &format!("names not read: {:?}", e));
            Names::new()
        }
    };
    let mut st = STATE.borrow_mut();
    st.to_load = files.into_iter().filter(|f| is_pass(f)).collect();
    st.items.clear();
    st.bitmaps.clear();
    st.screen = Screen::Home;
    st.names = names;
    st.selected = 0;
}

fn load(file: &str) -> core::result::Result<Pass, &'static str> {
    if !can_open(file) {
        return Err("why_name");
    }
    let read = || {
        let size = fs::size(file)?.ok_or(Error::NotFound)?;
        if size > FILE_MAX {
            return Err(Error::NoMemory);
        }
        fs::read(file, size)?.ok_or(Error::NotFound)
    };
    let lang = match current_language() {
        Language::De => "de",
        _ => "en",
    };
    match read() {
        Ok(content) => pass::load(&content, lang, time::timezone_offset()).ok_or("why_broken"),
        Err(Error::NoMemory) => Err("why_large"),
        Err(e) => {
            log::error(TAG, &format!("{file} not read: {e:?}"));
            Err("why_broken")
        }
    }
}

/// Reads the next file. `false` when there is none.
fn load_next() -> bool {
    let Some(file) = STATE.borrow_mut().to_load.pop() else {
        return false;
    };
    let pass = load(&file);
    let mut st = STATE.borrow_mut();
    st.items.push(Item { file, pass });
    if st.to_load.is_empty() {
        st.sort_and_select(None);
    }
    true
}

fn load_all() {
    while load_next() {}
}

fn store_names() -> Result<()> {
    let json = STATE.borrow().names.to_json();
    fs::write_str(NAMES_FILE, &json)
}

/// Stores a scanned code and selects it.
fn add(name: &str, format: Format, text: &str) -> Result<String> {
    load_all();
    let (file, _) = scan_file(&fs::list(LIST_MAX)?);
    let json = pass::from_scan(name, format, text);
    if let Err(e) = fs::write_str(&file, &json) {
        // Nothing or a part of the file is there.
        let _ = fs::remove(&file);
        return Err(e);
    }
    // A name left from an earlier file of this name.
    if STATE.borrow_mut().names.remove(&file) {
        log::if_err(TAG, store_names());
    }
    let pass = load(&file);
    let mut st = STATE.borrow_mut();
    st.bitmaps.retain(|(f, _)| *f != file);
    st.items.push(Item {
        file: file.clone(),
        pass,
    });
    st.sort_and_select(Some(file.clone()));
    Ok(file)
}

fn rename(file: &str, name: &str) -> Result<()> {
    STATE.borrow_mut().names.set(file, name);
    let stored = store_names();
    STATE.borrow_mut().sort_and_select(Some(file.to_string()));
    stored
}

fn delete(file: &str) -> Result<()> {
    fs::remove(file)?;
    let named = {
        let mut st = STATE.borrow_mut();
        st.items.retain(|i| i.file != file);
        st.selected = st.selected.min(st.items.len().saturating_sub(1));
        st.screen = Screen::Home;
        st.names.remove(file)
    };
    if named {
        // The pass is gone either way.
        log::if_err(TAG, store_names());
    }
    Ok(())
}

/// Deletes every pass it can, and returns the first failure.
fn delete_all() -> Result<()> {
    load_all();
    let files: Vec<_> = STATE
        .borrow()
        .items
        .iter()
        .map(|i| i.file.clone())
        .collect();
    files.iter().map(|f| delete(f)).fold(Ok(()), Result::and)
}

// --- Screens --------------------------------------------------------------------

/// The code of a pass at the size of its place on the screen.
fn code_bitmap(item: &Item) -> Option<Bitmap> {
    let code = item.pass.as_ref().ok()?.code.as_ref()?;
    let (w, h) = if is_wide(code) {
        (draw::WIDE_W, draw::WIDE_H)
    } else {
        (draw::SQUARE, draw::SQUARE)
    };
    // The badge draws a QR code much faster, but takes only text.
    let native = match code.format {
        Format::Qr => core::str::from_utf8(&code.data).ok().and_then(native_qr),
        _ => None,
    };
    native.or_else(|| fit(code.format, &code.data, w, h))
}

/// A QR code from the firmware, `None` when it does not take the text.
fn native_qr(text: &str) -> Option<Bitmap> {
    let modules = qr::measure(text, 0, qr::Ecc::Low).ok()?;
    let scale = draw::SQUARE / (modules + 2 * QR_QUIET);
    if scale == 0 {
        return None;
    }
    let code = qr::render_bitmap(text, 0, qr::Ecc::Low, scale as u8, QR_QUIET as u8).ok()?;
    Some(Bitmap {
        width: code.side_px,
        height: code.side_px,
        data: code.data,
    })
}

fn is_wide(code: &Code) -> bool {
    matches!(code.format, Format::Pdf417 | Format::Code128)
}

/// Every field of the details: first why there is no code, last the file.
fn detail_fields(item: &Item, code_fits: bool) -> Vec<Field> {
    let field = |key, value: &str| (tr_key(key).to_string(), value.to_string());
    let note = |key| (String::new(), tr_key(key).to_string());
    let mut fields = Vec::new();
    match &item.pass {
        Ok(pass) => {
            match &pass.code {
                None => fields.push(note("why_no_code")),
                Some(_) if !code_fits => fields.push(note("why_no_fit")),
                Some(_) => {}
            }
            fields.extend(pass.fields.iter().cloned());
            if !pass.expires.is_empty() {
                fields.push(field("expires", &pass.expires));
            }
            if let Some(code) = pass.code.as_ref().filter(|c| !c.text.is_empty()) {
                fields.push(field("content", &code.text));
            }
        }
        Err(why) => fields.push(note(*why)),
    }
    fields.push(field("file", &item.file));
    fields
}

fn pages(item: &Item, code_fits: bool) -> Vec<Vec<Line>> {
    detail_pages(
        &detail_fields(item, code_fits),
        draw::DETAILS_H,
        draw::DETAILS_BOLD,
        draw::DETAILS_SMALL,
    )
}

fn redraw() {
    if STATE.borrow().entered {
        log::if_err(TAG, draw_screen());
    }
}

fn draw_screen() -> Result<()> {
    let now = time::unix_time();
    let st = STATE.borrow();
    let Some(item) = st.current() else {
        let loading = !st.to_load.is_empty();
        draw::empty(loading)?;
        let words = match loading {
            true => tr_key("loading").to_string(),
            false => describe::words(&[tr_key("empty"), tr_key("empty_hint")]),
        };
        return describe::set_alt(Some(&words));
    };
    let card = st.card(item, now);
    let mut words = alloc::vec![card.name.to_string()];
    match st.screen {
        Screen::Home => {
            let cards: Vec<_> = st.items.iter().map(|i| st.card(i, now)).collect();
            draw::home(&cards, st.selected)?;
            words.push(card.symbol.label().to_string());
            words.push(format!("{}/{}", st.selected + 1, cards.len()));
        }
        Screen::Code => {
            let code = item.pass.as_ref().ok().and_then(|p| p.code.as_ref());
            let Some((code, bitmap)) = code.zip(st.bitmap(item).flatten()) else {
                draw::waiting(tr_key("drawing"))?;
                return describe::set_alt(Some(tr_key("drawing")));
            };
            if is_wide(code) {
                draw::wide_code(&card, bitmap, &code.text)?;
            } else {
                draw::square_code(&card, bitmap)?;
            }
            words.push(card.symbol.label().to_string());
        }
        Screen::Details(page) => {
            let pages = st.pages(item);
            let page = page.min(pages.len().saturating_sub(1));
            draw::details(card.name, &pages[page], page + 1, pages.len())?;
            words.push(format!("{}/{}", page + 1, pages.len()));
            words.extend(pages[page].iter().map(|l| l.text.clone()));
        }
    }
    if card.expired {
        words.insert(1, tr_key("expired").to_string());
    }
    describe::set_alt(Some(&describe::words(&words)))
}

fn on_key(key: u8) {
    if key != KEY_NO && !STATE.borrow().to_load.is_empty() {
        return;
    }
    let next = {
        let st = STATE.borrow();
        let Some(item) = st.current() else {
            drop(st);
            return match key {
                KEY_YES => scan(),
                KEY_MENU => log::if_err(TAG, open_menu()),
                KEY_NO => log::if_err(TAG, ui::pop()),
                _ => {}
            };
        };
        let (selected, last) = (st.selected, st.items.len() - 1);
        match (st.screen, key) {
            (_, KEY_MENU) => {
                drop(st);
                return log::if_err(TAG, open_menu());
            }
            (Screen::Home, KEY_NO) => {
                drop(st);
                return log::if_err(TAG, ui::pop());
            }
            (Screen::Home, KEY_UP) => (
                if selected == 0 { last } else { selected - 1 },
                Screen::Home,
            ),
            (Screen::Home, KEY_DOWN) => (
                if selected == last { 0 } else { selected + 1 },
                Screen::Home,
            ),
            (Screen::Home, KEY_YES) => {
                drop(st);
                return show_code();
            }
            (Screen::Code, KEY_YES) => (selected, Screen::Details(0)),
            (Screen::Code | Screen::Details(_), KEY_NO) => (selected, Screen::Home),
            (Screen::Details(page), KEY_UP) if page > 0 => (selected, Screen::Details(page - 1)),
            (Screen::Details(page), KEY_DOWN) if page + 1 < st.pages(item).len() => {
                (selected, Screen::Details(page + 1))
            }
            _ => return,
        }
    };
    {
        let mut st = STATE.borrow_mut();
        if (st.selected, st.screen) == next {
            return;
        }
        (st.selected, st.screen) = next;
    }
    redraw();
}

/// Shows the code of the selected pass, or its fields if there is no code to
/// show. A code that takes time is drawn on the next tick.
fn show_code() {
    let is_slow = {
        let st = STATE.borrow();
        let new = st.current().filter(|item| st.bitmap(item).is_none());
        let code = new.and_then(|item| item.pass.as_ref().ok()?.code.as_ref());
        code.is_some_and(|code| code.format != Format::Qr)
    };
    {
        let mut st = STATE.borrow_mut();
        st.screen = Screen::Code;
        st.drawing = is_slow;
    }
    if is_slow {
        redraw();
    } else {
        finish_code();
    }
}

fn finish_code() {
    {
        let mut st = STATE.borrow_mut();
        st.drawing = false;
        st.draw_code();
        // The user may have gone back meanwhile.
        if st.screen != Screen::Code {
            return;
        }
        let shows = st.current().and_then(|i| st.bitmap(i).flatten()).is_some();
        if !shows {
            st.screen = Screen::Details(0);
        }
    }
    redraw();
}

fn open_menu() -> Result<()> {
    let name = {
        let st = STATE.borrow();
        st.current().map(|item| st.name(item).to_string())
    };
    let title = wrap(name.as_deref().unwrap_or(tr_meta("name")), MENU_CHARS, 1).concat();
    let mut menu = ui::ContextMenuBuilder::new(&title).on_select(ACTION_MENU);
    let mut items = alloc::vec![("m_scan", ITEM_SCAN)];
    if name.is_some() {
        items.extend([
            ("m_details", ITEM_DETAILS),
            ("m_rename", ITEM_RENAME),
            ("m_delete", ITEM_DELETE),
            ("m_delete_all", ITEM_DELETE_ALL),
        ]);
    }
    for (key, id) in items {
        menu = menu.item(tr_key(key), id, ui::UI_ICON_NONE);
    }
    menu.push()
}

fn on_menu(item: u32) -> Result<()> {
    let (name, count) = {
        let st = STATE.borrow();
        let name = st.current().map(|item| st.name(item).to_string());
        (name.unwrap_or_default(), st.items.len())
    };
    match item {
        ITEM_SCAN => scan(),
        ITEM_DETAILS => {
            STATE.borrow_mut().screen = Screen::Details(0);
            redraw();
        }
        ITEM_RENAME => {
            ask_about_current();
            ui::push_t9_input(tr_key("name_title"), Some(&name), NAME_CHARS, ACTION_RENAME)?;
        }
        ITEM_DELETE => {
            ask_about_current();
            let ask = fill(tr_key("ask_delete"), &[("name", &name)]);
            ui::push_confirm(ask, ui::UI_ICON_ALERT, ACTION_DELETE)?;
        }
        ITEM_DELETE_ALL => {
            let ask = fill(tr_key("ask_delete_all"), &[("n", &count.to_string())]);
            ui::push_confirm(ask, ui::UI_ICON_ALERT, ACTION_DELETE_ALL)?;
        }
        _ => {}
    }
    Ok(())
}

fn ask_about_current() {
    let mut st = STATE.borrow_mut();
    st.asked = st.current().map_or(String::new(), |i| i.file.clone());
}

fn on_renamed() -> Result<()> {
    let name = ui::consume_input_text(NAME_CHARS.into())?;
    let file = STATE.borrow().asked.clone();
    if let Some(name) = name.filter(|_| STATE.borrow().position(&file).is_some()) {
        if let Err(e) = rename(&file, name.trim()) {
            log::error(TAG, &format!("names not stored: {e:?}"));
            toast("not_saved", ui::UI_ICON_ERROR);
        }
        redraw();
    }
    Ok(())
}

fn on_deleted(result: Result<()>) {
    redraw();
    match result {
        Ok(()) => toast("deleted", ui::UI_ICON_SUCCESS),
        Err(e) => {
            log::error(TAG, &format!("not deleted: {e:?}"));
            toast("delete_failed", ui::UI_ICON_ERROR);
        }
    }
}

// --- QR reader --------------------------------------------------------------------

/// Opens the QR reader; the code comes back as a job of `FEATURE_ADD`. Without
/// the reader the badge says so.
fn scan() {
    log::if_err(TAG, feature::use_ext_feature(FEATURE_SCAN, &[], NO_ACTION));
}

/// Asks for the name of a code another plugin sent.
fn on_job() -> Result<()> {
    let Some(job) = feature::consume_job(feature::PAYLOAD_MAX)? else {
        return Ok(());
    };
    let Some((format, text)) = core::str::from_utf8(&job.data)
        .ok()
        .and_then(pass::parse_scan)
    else {
        return finish_job(false, None);
    };

    let (_, number) = scan_file(&fs::list(LIST_MAX).unwrap_or_default());
    let name = fill(tr_key("scan_name"), &[("n", &number.to_string())]);
    STATE.borrow_mut().scanned = Some((format, text.to_string(), name.clone()));
    ui::push_t9_input(
        tr_key("name_title"),
        Some(&name),
        NAME_CHARS,
        ACTION_ADD_NAME,
    )
}

/// Stores the waiting code as `name`, or as suggested without one. Drops it
/// when `confirmed` is not set.
fn finish_job(confirmed: bool, name: Option<String>) -> Result<()> {
    let scanned = STATE.borrow_mut().scanned.take();
    let stored = match scanned {
        Some((format, text, suggested)) if confirmed => {
            add(name.unwrap_or(suggested).trim(), format, &text).map(|_| ())
        }
        _ => Err(Error::NotFound),
    };
    if stored.is_ok() {
        STATE.borrow_mut().screen = Screen::Home;
        redraw();
    }
    let (status, key, icon) = match stored {
        Ok(()) => (feature::STATUS_DONE, "saved", ui::UI_ICON_SUCCESS),
        Err(Error::NoMemory) => (STATUS_NOT_STORED, "full", ui::UI_ICON_ERROR),
        Err(_) => (STATUS_NOT_STORED, "not_saved", ui::UI_ICON_INFO),
    };
    toast(key, icon);
    feature::report_result(status)
}

// --- Commands --------------------------------------------------------------------

fn run_command(line: &str) -> Result<()> {
    let Some(command) = cli::parse(line) else {
        cmd::reply_line(cli::HELP)?;
        return Err(Error::InvalidArg);
    };
    load_all();
    let known = |file: &str| STATE.borrow().position(file).ok_or(Error::NotFound);
    match command {
        Command::Help => return cmd::reply_line(cli::HELP),
        Command::List => {
            let st = STATE.borrow();
            for item in &st.items {
                let label = st.card(item, 0).symbol.label();
                cmd::reply_line(&format!("{}\t{}\t{}", item.file, label, st.name(item)))?;
            }
            return Ok(());
        }
        Command::Show(file) => {
            let index = known(file)?;
            let st = STATE.borrow();
            let item = &st.items[index];
            cmd::reply_line(st.name(item))?;
            for (label, value) in detail_fields(item, code_bitmap(item).is_some()) {
                cmd::reply_line(&format!("{label}: {value}"))?;
            }
            return Ok(());
        }
        Command::Add { name, text } => cmd::reply_line(&add(name, Format::Qr, text)?)?,
        Command::Rename { file, name } => {
            known(file)?;
            rename(file, name)?;
        }
        Command::Delete(file) => {
            known(file)?;
            delete(file)?;
        }
        Command::Reload => {
            start_loading();
            load_all();
            STATE.borrow_mut().screen = Screen::Home;
            let count = STATE.borrow().items.len();
            cmd::reply_line(&format!("{count}"))?;
        }
    }
    redraw();
    Ok(())
}

// --- Lifecycle --------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    log::if_err(TAG, feature::register_provider(FEATURE_ADD, ACTION_ADD));
    0
}

#[no_mangle]
pub extern "C" fn plugin_deinit() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    start_loading();
    match canvas::push("", ACTION_KEY, NO_ACTION) {
        Ok(()) => STATE.borrow_mut().entered = true,
        Err(e) => log::error(TAG, &format!("canvas: {e:?}")),
    }
    redraw();
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_tick(_uptime_ms: u64) -> i32 {
    if load_next() && STATE.borrow().to_load.is_empty() {
        redraw();
    }
    if STATE.borrow().drawing {
        finish_code();
    }
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_cmd(len: u32) -> i32 {
    cmd::handle(len, run_command)
}

#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, _idx: u32, user_data: u32) -> i32 {
    let confirmed = user_data == 1;
    match action_id {
        ACTION_KEY => on_key(user_data as u8),
        ACTION_MENU => log::if_err(TAG, on_menu(user_data)),
        ACTION_RENAME if confirmed => log::if_err(TAG, on_renamed()),
        ACTION_DELETE if confirmed => {
            let file = STATE.borrow().asked.clone();
            on_deleted(delete(&file));
        }
        ACTION_DELETE_ALL if confirmed => on_deleted(delete_all()),
        ACTION_ADD => log::if_err(TAG, on_job()),
        ACTION_ADD_NAME => {
            let name = if confirmed {
                ui::consume_input_text(NAME_CHARS.into())
            } else {
                Ok(None)
            };
            log::if_err(TAG, name.and_then(|n| finish_job(confirmed, n)));
        }
        _ => {}
    }
    0
}
