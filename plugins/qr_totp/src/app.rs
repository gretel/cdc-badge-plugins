//! \file
//! \brief Badge side of the QR reader: scanner, views, storage, settings and the
//!        key_access consent flow. Built for the badge only.

use crate::code::Code;
use crate::collect::{Collector, Event};
use crate::contact::Contact;
use crate::history::{Added, Body, Entry, History, OtpInfo, MAX_ENTRIES, RECORD_MAX};
use crate::kind::{self, stored_text, Kind, Wifi};
use crate::repeat::RepeatGuard;
use crate::scan::{self, wipe, wipe_string, Scan};
use crate::scanner;
use crate::session::{Op, Session, Step};
use crate::settings::{Duty, Effect, Item, Settings, BRIGHTNESSES, SPEEDS};
use crate::text::{date_time, literal, pages};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::i18n::{fill, tr_core, tr_key, tr_meta};
use cdc_badge_plugin::key_access::{self, Outcome, TotpAlgo, TotpEntry};
use cdc_badge_plugin::{
    canvas, describe, feature, gpio, log, nvs, plugin_main, qr, time, uart, ui, vcard, Error,
    PluginCell, Result,
};
use core::ops::RangeInclusive;

plugin_main!();

const TAG: &str = "qr_totp";

const TX_PIN: u8 = gpio::pins::GROVE_0; // GPIO 2 -> scanner RXD
const RX_PIN: u8 = gpio::pins::GROVE_1; // GPIO 3 <- scanner TXD
const BAUD: u32 = 9600;
/// Longest wait for the UART to take a command.
const WRITE_MS: u32 = 100;
/// Wait per read while the plugin closes and a reply is due.
const READ_MS: u32 = 20;
/// Longest time closing waits for the scanner.
const CLOSE_MAX_MS: u64 = 500;

/// Feature of this plugin: sends the next code to `FEATURE_WALLET`.
const FEATURE_SCAN: &str = "qr_scan";
/// Feature of the wallet: stores a code, sent as its type, a line feed and its
/// text.
const FEATURE_WALLET: &str = "wallet_add";

const ACTION_PICK: u32 = 1;
const ACTION_LIST_MENU: u32 = 13;
const ACTION_TOTP: u32 = 2;
const ACTION_MENU: u32 = 3;
const ACTION_SAVE_CONTACT: u32 = 4;
const ACTION_DELETE_ALL: u32 = 5;
const ACTION_LIST_SHOWN: u32 = 6;
const ACTION_LIST_HIDDEN: u32 = 7;
const ACTION_SETTING: u32 = 8;
const ACTION_SETTINGS_SHOWN: u32 = 9;
const ACTION_CHOICE: u32 = 10;
const ACTION_SPEED: u32 = 11;
const ACTION_BRIGHTNESS: u32 = 12;
const ACTION_SCAN_JOB: u32 = 14;
/// The host reads it as "no action".
const NO_ACTION: u32 = 0;

/// No scan; the ids of scans start at 1.
const NO_SCAN: u32 = 0;

/// Items of the menu of a scan. Page `n` of its text is item `n`.
const ITEM_QR: u32 = 100;
const ITEM_ADD_OTP: u32 = 101;
const ITEM_SAVE_CONTACT: u32 = 102;
const ITEM_DELETE: u32 = 103;
const ITEM_WALLET: u32 = 107;
/// Items of the menu of the list.
const ITEM_REST: u32 = 104;
const ITEM_SETTINGS: u32 = 105;
const ITEM_DELETE_ALL: u32 = 106;
/// The menu holds 8 items, up to 4 of them are no pages.
const MAX_PAGES: usize = 4;

/// Room for the names of all storage keys.
const KEY_LIST_MAX: usize = 1024;
/// Stored scans read per tick, and the size of most of them.
const LOADS_PER_TICK: usize = 5;
const USUAL_RECORD: usize = 1024;
const KEY_SETTINGS: &str = "scanner";
/// Settings with which the scanner's own flash was written last. The number
/// goes up with every change of the commands that the settings stand for.
const KEY_SAVED: &str = "saved_1";
const TOAST_MS: u16 = 2000;
const SAVED_MS: u16 = 600;
const HINT_MS: u32 = 6000;
const PERCENT_STEP: i32 = 5;
/// Blink of the screen for a scan.
const BLINK_COUNT: u8 = 1;
const BLINK_PERIOD_MS: u16 = 150;

/// Connection to the scanner.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Link {
    /// The port is not open.
    Closed,
    /// The first commands are on their way.
    Connecting,
    /// The scanner took the settings.
    Ready,
    /// The scanner does not answer; it may read codes all the same.
    Silent,
    /// Another plugin holds the pin for commands.
    ReceiveOnly,
}

struct State {
    entered: bool,
    link: Link,
    session: Session,
    /// Slots of stored scans that are still to be read, `None` once all are.
    to_load: Option<Vec<u8>>,
    rx: Collector,
    /// Bytes came from the scanner since the port opened.
    heard: bool,
    settings: Settings,
    /// Scanning, or what the user's pause makes of it.
    duty: Duty,
    /// Scans are thrown away: during a pause and until the line is quiet
    /// after it.
    discarding: bool,
    /// Setting whose list of values was opened last, until the settings page
    /// shows its new value.
    choosing: Option<Item>,
    /// The next scan goes to the wallet.
    for_wallet: bool,
    history: History,
    repeat: RepeatGuard,
    /// Scan whose menu or confirmation is open.
    selected: u32,
    /// Scan whose 2FA request runs in the firmware.
    pending: Option<u32>,
    /// State of the scanner that the title shows, a key of the i18n table.
    shown_state: &'static str,
    list_pushed: bool,
    list_visible: bool,
    /// The list changed while another view covered it.
    list_stale: bool,
}

impl State {
    const fn new() -> Self {
        Self {
            entered: false,
            link: Link::Closed,
            session: Session::new(),
            to_load: None,
            rx: Collector::new(),
            heard: false,
            settings: Settings::DEFAULT,
            duty: Duty::Scanning,
            discarding: false,
            choosing: None,
            for_wallet: false,
            history: History::new(),
            repeat: RepeatGuard::new(),
            selected: NO_SCAN,
            pending: None,
            shown_state: "",
            list_pushed: false,
            list_visible: false,
            list_stale: false,
        }
    }
}

static STATE: PluginCell<State> = PluginCell::new(State::new());

// --- List -------------------------------------------------------------------

/// State of the scanner as a key of the i18n table.
fn scanner_state(st: &State) -> &'static str {
    match st.link {
        _ if st.to_load.is_some() => "st_connecting",
        Link::Closed => "st_closed",
        Link::Connecting => "st_connecting",
        Link::Silent if !st.heard => "st_silent",
        Link::Silent | Link::ReceiveOnly => "st_receive",
        Link::Ready if st.duty == Duty::Scanning => "st_ready",
        Link::Ready => "st_paused",
    }
}

/// What the page says while there are no scans; nothing while the stored ones
/// may still be on their way.
fn empty_text(state: &str) -> &'static str {
    tr_key(match state {
        "st_connecting" => return "",
        "st_closed" => "no_uart",
        "st_silent" => "wiring",
        _ => "empty",
    })
}

/// What a scan is: the kind of its content, and for plain text the type of the
/// code.
fn kind_name(code: Code, text: &str) -> &'static str {
    match (Kind::of(text), code.name(text)) {
        (Kind::Text, Some(name)) => name,
        (Kind::Text, None) if code == Code::Barcode => tr_key("k_barcode"),
        (kind, _) => tr_key(kind.key()),
    }
}

fn entry_label(entry: &Entry) -> String {
    match &entry.body {
        Body::Text { text, code, .. } => {
            format!(
                "{}: {}",
                kind_name(*code, text),
                literal(&kind::title(text))
            )
        }
        Body::Otp {
            info, uri, added, ..
        } => {
            // The state comes first, because a long account is cut on the row.
            let key = match (added, uri.is_empty()) {
                (true, _) => "otp_added",
                (false, true) => "otp_expired",
                (false, false) => "otp_for",
            };
            fill(tr_key(key), &[("account", &literal(&info.account()))])
        }
    }
}

/// Shows the scans, or marks the list stale while another view covers it.
fn render() {
    let mut st = STATE.borrow_mut();
    if st.list_pushed && !st.list_visible {
        st.list_stale = true;
        return;
    }
    let state = scanner_state(&st);
    let title = format!("{}: {}", tr_meta("name"), tr_key(state));
    let mut list = ui::ListBuilder::new(title)
        .on_select(ACTION_PICK)
        .on_menu(ACTION_LIST_MENU);
    for entry in st.history.entries() {
        list = list.item(entry_label(entry), entry.id, ui::UI_ICON_BULLET);
    }
    let shown = if st.list_pushed {
        list.replace()
    } else {
        list.push()
            .and_then(|()| ui::set_view_lifecycle(ACTION_LIST_HIDDEN, ACTION_LIST_SHOWN))
    };
    let shown = shown
        .and_then(|()| ui::set_list_empty(empty_text(state)))
        .and_then(|()| ui::set_footer(tr_key("list_keys")));
    if shown.is_ok() {
        st.list_pushed = true;
        st.list_visible = true;
        st.shown_state = state;
    }
    st.list_stale = shown.is_err();
    log::if_err(TAG, shown);
}

/// Shows the list again when the state in its title is out of date.
fn render_state() {
    let changed = {
        let st = STATE.borrow();
        st.shown_state != scanner_state(&st)
    };
    if changed {
        render();
    }
}

/// Counts the list as covered from now on; the host reports it a tick later.
fn cover_list(pushed: Result<()>) -> Result<()> {
    if pushed.is_ok() {
        STATE.borrow_mut().list_visible = false;
    }
    pushed
}

fn on_list_shown() {
    let stale = {
        let mut st = STATE.borrow_mut();
        st.list_visible = true;
        st.list_stale
    };
    if stale {
        render();
    }
}

fn toast(key: &str, icon: u8) {
    log::if_err(TAG, ui::push_toast(tr_key(key), icon, TOAST_MS));
}

/// A message about a scan that cannot be used.
fn reject(key: &str, detail: &str) {
    notice(key, detail, ui::UI_ICON_ERROR);
}

/// A toast with a second line.
fn notice(key: &str, detail: &str, icon: u8) {
    let text = format!("{}\n{}", tr_key(key), literal(detail));
    log::if_err(TAG, ui::push_toast(text.trim_end(), icon, TOAST_MS));
}

// --- Storage ----------------------------------------------------------------

fn slot_key(slot: u8) -> String {
    format!("s{:02}", slot)
}

/// Slots that hold a stored scan.
fn stored_slots() -> Result<Vec<u8>> {
    let keys = nvs::list_keys(KEY_LIST_MAX)?;
    Ok((0..MAX_ENTRIES as u8)
        .filter(|slot| keys.contains(&slot_key(*slot)))
        .collect())
}

/// Reads some of the stored scans; `true` once all are there.
fn load_some() -> bool {
    let mut st = STATE.borrow_mut();
    let State {
        to_load, history, ..
    } = &mut *st;
    let Some(slots) = to_load else {
        return false;
    };
    if slots.is_empty() {
        return true;
    }
    for slot in slots.drain(..slots.len().min(LOADS_PER_TICK)) {
        let key = slot_key(slot);
        let record = match nvs::get_blob(&key, USUAL_RECORD) {
            Err(Error::NoMemory) => nvs::get_blob(&key, RECORD_MAX),
            other => other,
        };
        match record {
            Ok(record) => history.restore(slot, &record.unwrap_or_default()),
            Err(e) => log::error(TAG, &format!("{}: {:?}", key, e)),
        }
    }
    false
}

/// Writes the record of an added scan and erases those of the scans it
/// pushed out.
fn store(added: &Added) -> Result<()> {
    for slot in &added.freed {
        log::if_err(TAG, nvs::erase(&slot_key(*slot)));
    }
    let record = STATE.borrow().history.get(added.id).and_then(Entry::record);
    match record {
        Some((slot, bytes)) => nvs::set_blob(&slot_key(slot), &bytes),
        None => Ok(()),
    }
}

// --- Scans ------------------------------------------------------------------

/// Handles the bytes of one complete scan that arrived at Unix time `at` (0
/// without a clock). Knows nothing about where the scan comes from.
fn intake(raw: &[u8], at: i64) {
    let (code, data) = Code::split(raw);
    match scan::classify(data) {
        Scan::Uri(uri) => intake_otp(uri, at),
        Scan::Text(text) => intake_text(text, code, at),
        Scan::Migration => reject("migration", ""),
        Scan::Hotp => reject("hotp", ""),
        Scan::Encoding { len, at, hex } => {
            reject("encoding", &format!("{} B, byte {}: {}", len, at, hex));
        }
    }
}

fn intake_text(text: String, code: Code, at: i64) {
    if text.is_empty() {
        return;
    }
    blink();
    let to_wallet = stored_text(&text).is_some() && STATE.borrow().for_wallet;
    let added = STATE.borrow_mut().history.add_text(text, code, at);
    if let Err(e) = store(&added) {
        log::error(TAG, &format!("scan not stored: {:?}", e));
        toast("not_stored", ui::UI_ICON_ERROR);
    }
    render();
    if to_wallet {
        STATE.borrow_mut().for_wallet = false;
        log::if_err(TAG, send_to_wallet(added.id));
    }
}

/// Opens the wallet with scan `id`. Without the wallet the badge
/// says so.
fn send_to_wallet(id: u32) -> Result<()> {
    let mut job = match STATE.borrow().history.get(id).map(|e| &e.body) {
        Some(Body::Text { text, code, .. }) => format!("{}\n{}", code.pass_format(), text),
        _ => return Ok(()),
    };
    let sent = feature::use_ext_feature(FEATURE_WALLET, job.as_bytes(), NO_ACTION);
    wipe_string(&mut job);
    sent
}

/// The wallet opened the plugin to scan a code.
fn on_scan_job() -> Result<()> {
    STATE.borrow_mut().for_wallet = true;
    log::if_err(
        TAG,
        ui::push_message(tr_key("wallet_hint"), ui::UI_ICON_INFO, HINT_MS),
    );
    feature::report_result(feature::STATUS_DONE)
}

fn intake_otp(mut uri: String, at: i64) {
    let Ok(mut entry) = TotpEntry::from_otpauth(&uri) else {
        // Name the fields, never a value.
        let fields = scan::param_names(&uri);
        let detail = format!("{} B: {}", uri.len(), fields);
        wipe_string(&mut uri);
        return reject("invalid", &detail);
    };
    wipe_string(&mut entry.secret);
    let info = OtpInfo {
        issuer: entry.issuer,
        name: entry.name,
        digits: u32::from(entry.digits),
        period: entry.period,
        algorithm: match entry.algorithm {
            TotpAlgo::Sha1 => "SHA1",
            TotpAlgo::Sha256 => "SHA256",
            TotpAlgo::Sha512 => "SHA512",
        },
    };
    blink();
    let now = time::uptime_ms();
    let added = STATE.borrow_mut().history.add_otp(info, uri, at, now);
    log::if_err(TAG, store(&added));
    render();
}

/// Asks the firmware to add the 2FA code of scan `id`; the user confirms on
/// the firmware's screens.
fn request_otp(id: u32) {
    let found = match STATE.borrow().history.get(id).map(|e| &e.body) {
        Some(Body::Otp { info, uri, .. }) if !uri.is_empty() => {
            Some((TotpEntry::from_otpauth(uri), info.account()))
        }
        _ => None,
    };
    let Some((parsed, account)) = found else {
        return toast("wiped", ui::UI_ICON_INFO);
    };
    let requested = parsed.and_then(|mut entry| {
        let rc = key_access::totp_add(&entry, ACTION_TOTP);
        wipe_string(&mut entry.secret);
        rc
    });
    let problem = match requested {
        Ok(()) => {
            STATE.borrow_mut().pending = Some(id);
            return;
        }
        Err(Error::Busy) => "busy",
        Err(Error::Cooldown) => "cooldown",
        Err(e) => {
            log::error(TAG, &format!("totp_add: {:?}", e));
            "invalid"
        }
    };
    notice(problem, &account, ui::UI_ICON_INFO);
}

fn otp_done(user_data: u32) {
    let outcome = Outcome::from_status(user_data);
    let account = {
        let mut st = STATE.borrow_mut();
        let id = st.pending.take().unwrap_or(NO_SCAN);
        if matches!(outcome, Some(Outcome::Done)) {
            st.history.mark_added(id);
        }
        match st.history.get(id).map(|e| &e.body) {
            Some(Body::Otp { info, .. }) => info.account(),
            _ => String::new(),
        }
    };
    let (key, icon) = match outcome {
        Some(Outcome::Done) => ("added", ui::UI_ICON_SUCCESS),
        Some(Outcome::Declined | Outcome::Cancelled | Outcome::Timeout) => {
            ("declined", ui::UI_ICON_INFO)
        }
        Some(Outcome::PinBlocked) => ("pin_blocked", ui::UI_ICON_ERROR),
        Some(Outcome::Failed) | None => ("failed", ui::UI_ICON_ERROR),
    };
    render();
    notice(key, &account, icon);
}

// --- Views of one scan ------------------------------------------------------

/// The text of scan `id`, `None` for a 2FA code or a scan that is gone.
fn text_of(id: u32) -> Option<String> {
    match &STATE.borrow().history.get(id)?.body {
        Body::Text { text, .. } => Some(text.clone()),
        Body::Otp { .. } => None,
    }
}

/// Time and readable content of a scan, cut into pages.
fn content_pages(entry: &Entry) -> Vec<String> {
    let lines = |fields: Vec<(&str, String)>| {
        let line = |(key, value)| format!("{}: {}", tr_key(key), value);
        fields.into_iter().map(line).collect::<Vec<_>>().join("\n")
    };
    let (text, code) = match &entry.body {
        Body::Text { text, code, .. } => (text.as_str(), *code),
        Body::Otp { info, .. } => {
            return dated_pages(entry.at, None, &lines(info.lines()));
        }
    };
    let content = match Kind::of(text) {
        Kind::Wifi => Wifi::parse(text).map(|w| {
            let password = if w.lacks_password() {
                String::from(tr_key("password_gone"))
            } else {
                w.password
            };
            lines(alloc::vec![
                ("f_network", w.ssid),
                ("f_security", w.security),
                ("f_password", password),
            ])
        }),
        Kind::Contact => Contact::parse(text).map(|c| lines(c.lines())),
        _ => None,
    };
    dated_pages(
        entry.at,
        code.name(text),
        content.as_deref().unwrap_or(text),
    )
}

/// Pages of a content below the time of the scan and the type of the code.
fn dated_pages(at: i64, code: Option<&str>, content: &str) -> Vec<String> {
    let when = (at > 0).then(|| date_time(at, time::timezone_offset()));
    let head: Vec<&str> = when.as_deref().into_iter().chain(code).collect();
    if head.is_empty() {
        pages(content)
    } else {
        pages(&format!("{}\n{}", head.join("  "), content))
    }
}

fn open_menu(id: u32) -> Result<()> {
    let menu = {
        let mut st = STATE.borrow_mut();
        st.selected = id;
        let Some(entry) = st.history.get(id) else {
            return Ok(());
        };
        let mut menu = ui::ContextMenuBuilder::new(&entry_label(entry)).on_select(ACTION_MENU);
        if matches!(&entry.body, Body::Otp { uri, .. } if !uri.is_empty()) {
            menu = menu.item(tr_key("m_add_otp"), ITEM_ADD_OTP, ui::UI_ICON_NONE);
        }
        let count = content_pages(entry).len().min(MAX_PAGES);
        for page in 0..count {
            let label = match count {
                1 => String::from(tr_key("m_show")),
                _ => format!("{} {}/{}", tr_key("m_show"), page + 1, count),
            };
            menu = menu.item(label, page as u32, ui::UI_ICON_NONE);
        }
        if let Body::Text { text, .. } = &entry.body {
            if !Wifi::parse(text).is_some_and(|w| w.lacks_password()) {
                menu = menu.item(tr_key("m_qr"), ITEM_QR, ui::UI_ICON_NONE);
                if stored_text(text).is_some() {
                    menu = menu.item(tr_key("m_wallet"), ITEM_WALLET, ui::UI_ICON_NONE);
                }
            }
            if Contact::parse(text).is_some() {
                menu = menu.item(tr_key("m_contact"), ITEM_SAVE_CONTACT, ui::UI_ICON_NONE);
            }
        }
        menu.item(tr_key("m_delete"), ITEM_DELETE, ui::UI_ICON_NONE)
    };
    menu.push()
}

/// Menu of the list, on key 3.
fn open_list_menu() -> Result<()> {
    let (rest, empty) = {
        let st = STATE.borrow();
        let rest = match st.duty {
            Duty::Scanning => "rest",
            _ => "wake",
        };
        (rest, st.history.entries().is_empty())
    };
    let mut menu = ui::ContextMenuBuilder::new(tr_meta("name"))
        .on_select(ACTION_MENU)
        .item(tr_key(rest), ITEM_REST, ui::UI_ICON_NONE)
        .item(tr_key("settings"), ITEM_SETTINGS, ui::UI_ICON_NONE);
    if !empty {
        menu = menu.item(tr_key("m_delete_all"), ITEM_DELETE_ALL, ui::UI_ICON_NONE);
    }
    menu.push()
}

fn on_menu(item: u32) -> Result<()> {
    let id = STATE.borrow().selected;
    match item {
        ITEM_QR => show_qr(id),
        ITEM_WALLET => send_to_wallet(id),
        ITEM_ADD_OTP => {
            request_otp(id);
            Ok(())
        }
        ITEM_SAVE_CONTACT => confirm_contact(id),
        ITEM_REST => {
            toggle_rest();
            Ok(())
        }
        ITEM_SETTINGS => open_settings(),
        ITEM_DELETE => delete(id),
        ITEM_DELETE_ALL => ui::push_confirm(
            tr_key("ask_delete_all"),
            ui::UI_ICON_ALERT,
            ACTION_DELETE_ALL,
        ),
        page => show_page(id, page as usize),
    }
}

fn show_page(id: u32, page: usize) -> Result<()> {
    let (title, body) = {
        let st = STATE.borrow();
        let Some(entry) = st.history.get(id) else {
            return Ok(());
        };
        let title = match &entry.body {
            Body::Text { text, code, .. } => kind_name(*code, text),
            Body::Otp { .. } => tr_key("k_otp"),
        };
        (title, content_pages(entry).into_iter().nth(page))
    };
    match body {
        Some(body) => cover_list(ui::push_info(title, literal(&body))),
        None => Ok(()),
    }
}

fn show_qr(id: u32) -> Result<()> {
    /// White modules around the code that the body height has to hold.
    const MARGIN: u16 = 2;
    let Some(mut text) = text_of(id) else {
        return Ok(());
    };
    let Ok(modules) = qr::measure(&text, 0, qr::Ecc::Low) else {
        wipe_string(&mut text);
        toast("qr_too_long", ui::UI_ICON_ERROR);
        return Ok(());
    };
    cover_list(canvas::push("", NO_ACTION, NO_ACTION))?;
    let (width, height) = canvas::body_size()?;
    let scale = (height / (modules + MARGIN)).max(1) as u8;
    let code = qr::render_bitmap(&text, 0, qr::Ecc::Low, scale, 0);
    let title = kind::title(&text);
    wipe_string(&mut text);
    let code = code?;
    let side = code.side_px as i16;
    let (x, y) = ((width as i16 - side) / 2, (height as i16 - side) / 2);
    canvas::draw_bitmap(x, y.max(0), side, side, &code.data)?;
    canvas::commit(true)?;
    describe::set_alt(Some(&format!("{}: {}", tr_key("qr_alt"), title)))
}

fn delete(id: u32) -> Result<()> {
    let (row, slot, stale) = {
        let mut st = STATE.borrow_mut();
        let row = st.history.entries().iter().position(|e| e.id == id);
        (row, st.history.remove(id), st.list_stale)
    };
    if let Some(slot) = slot {
        nvs::erase(&slot_key(slot))?;
    }
    // Taking out one row keeps the position in the list.
    let removed = row.is_some_and(|r| ui::remove_list_item(r as u16).is_ok());
    if stale || !removed {
        render();
    }
    Ok(())
}

fn delete_all() -> Result<()> {
    let (old, unread) = {
        let mut st = STATE.borrow_mut();
        let unread = st.to_load.as_mut().map(core::mem::take);
        (core::mem::take(&mut st.history), unread)
    };
    render();
    let shown = old.entries().iter().filter_map(Entry::slot);
    for slot in shown.chain(unread.unwrap_or_default()) {
        nvs::erase(&slot_key(slot))?;
    }
    Ok(())
}

fn confirm_contact(id: u32) -> Result<()> {
    let Some(contact) = text_of(id).as_deref().and_then(Contact::parse) else {
        return Ok(());
    };
    let mut ask = fill(tr_key("ask_contact"), &[("name", &contact.name())]);
    let (_, left_out) = contact.to_vcard();
    if !left_out.is_empty() {
        ask = format!("{}\n{}: {}", ask, tr_key("left_out"), left_out.join(", "));
    }
    ui::push_confirm(literal(&ask), ui::UI_ICON_INFO, ACTION_SAVE_CONTACT)
}

fn save_contact() {
    let id = STATE.borrow().selected;
    let Some(contact) = text_of(id).as_deref().and_then(Contact::parse) else {
        return;
    };
    match vcard::received_add(&contact.to_vcard().0) {
        Ok(()) => toast("contact_saved", ui::UI_ICON_SUCCESS),
        Err(Error::Busy) => toast("contact_exists", ui::UI_ICON_INFO),
        Err(Error::NoMemory) => toast("contacts_full", ui::UI_ICON_ERROR),
        Err(e) => {
            log::error(TAG, &format!("vcard add: {:?}", e));
            toast("contact_refused", ui::UI_ICON_ERROR);
        }
    }
}

// --- Scanner ----------------------------------------------------------------

fn open_scanner() {
    let config = uart::Config::n81(BAUD);
    let mut opened = uart::open(Some(TX_PIN), Some(RX_PIN), config, NO_ACTION);
    let can_send = opened.is_ok();
    if opened == Err(Error::Busy) {
        // Another plugin drives GPIO 2, for example an LED strip.
        opened = uart::open(None, Some(RX_PIN), config, NO_ACTION);
    }
    {
        let mut st = STATE.borrow_mut();
        st.link = match opened {
            Ok(()) if can_send => Link::Connecting,
            Ok(()) => Link::ReceiveOnly,
            Err(_) => Link::Closed,
        };
        if can_send {
            let ops = st.settings.commands(st.duty);
            st.session.start(ops);
        }
    }
    log::if_err(TAG, opened);
}

/// Has the scanner take the settings for the present duty over the next ticks.
/// `false` when no command can be sent.
fn configure() -> bool {
    let mut st = STATE.borrow_mut();
    if matches!(st.link, Link::Closed | Link::ReceiveOnly) {
        return false;
    }
    let ops = st.settings.commands(st.duty);
    st.session.start(ops);
    true
}

/// Sends the next command when it is time.
fn run_session(now_ms: u64) {
    let step = {
        let mut st = STATE.borrow_mut();
        let last_rx = st.rx.last_rx_ms();
        st.session.step(now_ms, last_rx)
    };
    let link = match step {
        Step::Wait => return,
        Step::Send(bytes) => {
            log::if_err(TAG, uart::write(&bytes, WRITE_MS));
            return;
        }
        Step::Done => Link::Ready,
        Step::Failed => {
            log::info(TAG, "scanner does not answer");
            Link::Silent
        }
    };
    let no_scanner = {
        let mut st = STATE.borrow_mut();
        let was = core::mem::replace(&mut st.link, link);
        link == Link::Silent && was != link && !st.heard
    };
    render_state();
    if no_scanner {
        toast("wiring", ui::UI_ICON_ERROR);
    }
}

/// Pauses reading or goes on with it.
fn toggle_rest() {
    {
        let mut st = STATE.borrow_mut();
        st.duty = match st.duty {
            Duty::Scanning => st.settings.paused_duty(),
            _ => Duty::Scanning,
        };
    }
    if !configure() {
        STATE.borrow_mut().duty = Duty::Scanning;
        return toast("not_set_up", ui::UI_ICON_ERROR);
    }
    STATE.borrow_mut().discarding = true;
    render_state();
}

/// Whether the scanner's flash lacks the present settings: they changed since
/// they were saved, or the scanner came back from a reset or is another one.
fn needs_saving(st: &State) -> bool {
    st.session.found_reset()
        || !matches!(nvs::get_u32(KEY_SAVED), Ok(Some(saved)) if saved == st.settings.to_u32())
}

/// Sends the last commands and waits for the replies, because no tick follows.
/// \return `true` when the scanner took them all.
fn configure_closed(ops: Vec<Op>) -> bool {
    let start = time::uptime_ms();
    let mut st = STATE.borrow_mut();
    st.session.start(ops);
    loop {
        let now = time::uptime_ms();
        let last_rx = st.rx.last_rx_ms();
        match st.session.step(now, last_rx) {
            Step::Done => return true,
            Step::Send(bytes) => log::if_err(TAG, uart::write(&bytes, WRITE_MS)),
            Step::Wait if now - start < CLOSE_MAX_MS => {}
            Step::Wait | Step::Failed => {
                log::error(TAG, "scanner did not take the settings for closing");
                return false;
            }
        }
        // No longer than one reply, so that the read ends with it.
        let mut chunk = [0u8; scanner::REPLY_LEN];
        let n = uart::read(&mut chunk, READ_MS).unwrap_or(0);
        st.rx.feed(&chunk[..n], time::uptime_ms());
        wipe(&mut chunk);
        while let Some(event) = st.rx.poll(now) {
            match event {
                Event::Reply(data) => st.session.reply(data),
                Event::Scan(mut bytes) => wipe(&mut bytes),
                Event::TooLong | Event::Incomplete => {}
            }
        }
    }
}

/// Leaves the scanner as set for the closed plugin, also after it loses power,
/// releases the port and wipes everything in RAM.
fn close() {
    let (link, ops, save, settings) = {
        let st = STATE.borrow();
        let mut ops = match (st.link, st.settings.closed_duty()) {
            (Link::Ready | Link::Connecting, Some(duty)) => st.settings.commands(duty),
            _ => Vec::new(),
        };
        // Only a scanner that has taken every setting may keep them.
        let save = st.link == Link::Ready && needs_saving(&st);
        if save {
            ops.push(Op::Save);
        }
        (st.link, ops, save, st.settings.to_u32())
    };
    if !ops.is_empty() && configure_closed(ops) && save {
        log::if_err(TAG, nvs::set_u32(KEY_SAVED, settings));
    }
    if link != Link::Closed {
        log::if_err(TAG, uart::close());
    }
    let mut st = STATE.borrow_mut();
    st.rx.reset();
    *st = State::new();
}

/// Reads everything that waits and handles each complete scan.
fn poll_scanner(now_ms: u64) {
    let mut chunk = [0u8; 128];
    while let Ok(n @ 1..) = uart::read(&mut chunk, 0) {
        let mut st = STATE.borrow_mut();
        st.heard = true;
        st.rx.feed(&chunk[..n], now_ms);
    }
    wipe(&mut chunk);
    render_state();
    loop {
        let event = STATE.borrow_mut().rx.poll(now_ms);
        match event {
            Some(event) => handle(event),
            None => break,
        }
    }
    let mut st = STATE.borrow_mut();
    if st.duty == Duty::Scanning && st.rx.is_quiet(now_ms) {
        st.discarding = false;
    }
}

fn handle(event: Event) {
    if let Event::Reply(data) = event {
        return STATE.borrow_mut().session.reply(data);
    }
    if STATE.borrow().discarding {
        if let Event::Scan(mut bytes) = event {
            wipe(&mut bytes);
        }
        return;
    }
    let now = time::uptime_ms();
    if !STATE.borrow_mut().repeat.admits(&event, now) {
        // The code is still in front of the scanner.
        if let Event::Scan(mut bytes) = event {
            wipe(&mut bytes);
        }
        return;
    }
    match event {
        Event::Scan(mut bytes) => {
            intake(&bytes, time::unix_time());
            wipe(&mut bytes);
        }
        Event::Reply(_) => {}
        Event::TooLong => reject("too_long", ""),
        Event::Incomplete => reject("incomplete", ""),
    }
}

/// Blinks the screen once for an accepted scan, when the user wants it.
fn blink() {
    if STATE.borrow().settings.blink {
        log::if_err(TAG, ui::wink(BLINK_COUNT, BLINK_PERIOD_MS));
    }
}

// --- Settings ---------------------------------------------------------------

fn setting_label(settings: &Settings, item: Item) -> String {
    let value = match item {
        Item::Speed => format!("{}%", settings.speed),
        Item::Brightness => format!("{}%", settings.brightness),
        _ => String::from(tr_key(settings.value_key(item))),
    };
    format!("{}: {}", tr_key(item.key()), value)
}

fn setting_icon(item: Item) -> u8 {
    match item {
        Item::Ring | Item::RingInPause | Item::WhenClosed => ui::UI_ICON_SWITCH,
        Item::AutoSleep => ui::UI_ICON_CIRCLE,
        Item::Effect => ui::UI_ICON_NOTES,
        Item::Color => ui::UI_ICON_DIAMOND,
        Item::Speed => ui::UI_ICON_LEFTRIGHT,
        Item::Brightness => ui::UI_ICON_SUN,
        Item::SuccessLight | Item::ReadingLight => ui::UI_ICON_LIGHT,
        Item::Blink => ui::UI_ICON_ALERT,
    }
}

/// Icon of a row on the settings page; an on/off row shows its state.
fn row_icon(settings: &Settings, item: Item) -> u8 {
    match settings.value_key(item) {
        "v_on" => ui::UI_ICON_SUCCESS,
        "v_off" => ui::UI_ICON_CIRCLE,
        _ => setting_icon(item),
    }
}

fn settings_list() -> ui::ListBuilder {
    let settings = STATE.borrow().settings;
    let list = ui::ListBuilder::new(tr_key("settings")).on_select(ACTION_SETTING);
    let rows = settings.items().into_iter().zip(0..);
    rows.fold(list, |list, (item, row)| {
        list.item(
            setting_label(&settings, item),
            row,
            row_icon(&settings, item),
        )
    })
}

fn open_settings() -> Result<()> {
    cover_list(settings_list().push())?;
    ui::set_view_lifecycle(NO_ACTION, ACTION_SETTINGS_SHOWN)
}

/// The settings page is on top again; after a list of values its rows are out
/// of date.
fn on_settings_shown() -> Result<()> {
    let changed = STATE.borrow_mut().choosing.take();
    match changed {
        Some(_) => settings_list().replace(),
        None => Ok(()),
    }
}

/// Opens the values of a setting, or flips an on/off one.
fn on_setting(row: u32) -> Result<()> {
    let mut settings = STATE.borrow().settings;
    let Some(item) = settings.items().get(row as usize).copied() else {
        return Ok(());
    };
    match item {
        Item::Speed => return show_slider(item, SPEEDS, settings.speed, ACTION_SPEED),
        Item::Brightness => {
            return show_slider(item, BRIGHTNESSES, settings.brightness, ACTION_BRIGHTNESS)
        }
        _ => {}
    }
    if settings.toggle(item) {
        let label = setting_label(&settings, item);
        ui::update_list_item(row as u16, label, row, row_icon(&settings, item))?;
        apply_settings(settings)?;
        if item == Item::RingInPause && settings.ring_in_pause {
            ui::push_message(tr_key("light_hint"), ui::UI_ICON_INFO, HINT_MS)?;
        }
        return Ok(());
    }
    STATE.borrow_mut().choosing = Some(item);
    let list = ui::ListBuilder::new(tr_key(item.key())).on_select(ACTION_CHOICE);
    let rows = item.choices().into_iter().zip(0..);
    rows.fold(list, |list, (key, index)| {
        list.item(tr_key(key), index, setting_icon(item))
    })
    .push()
}

fn show_slider(item: Item, range: RangeInclusive<u8>, value: u8, action: u32) -> Result<()> {
    ui::SliderBuilder::new(tr_key(item.key()))
        .range(i32::from(*range.start()), i32::from(*range.end()))
        .initial(i32::from(value))
        .step(PERCENT_STEP)
        .unit("%")
        .on_save(action)
        .push()
}

/// Takes the value picked in the open list, which stays open.
fn on_choice(index: u32) -> Result<()> {
    let (mut settings, item) = {
        let st = STATE.borrow();
        (st.settings, st.choosing)
    };
    let Some(item) = item else {
        return Ok(());
    };
    settings.choose(item, index);
    apply_settings(settings)?;
    let hint = match item {
        Item::Effect if settings.effect == Effect::Dark => "dark_hint",
        Item::WhenClosed if settings.closed_duty() == Some(Duty::Ready) => "ready_hint",
        Item::WhenClosed if settings.closed_duty() == Some(Duty::Lit) => "light_hint",
        Item::AutoSleep if settings.sleep_after != 0 => "sleep_hint",
        _ => return Ok(()),
    };
    ui::push_message(tr_key(hint), ui::UI_ICON_INFO, HINT_MS)
}

/// Takes the value of a closed slider with `set`.
fn on_slider(range: RangeInclusive<u8>, set: impl FnOnce(&mut Settings, u8)) -> Result<()> {
    let Some(value) = ui::consume_input_int()? else {
        return Ok(());
    };
    let value = value.clamp(i32::from(*range.start()), i32::from(*range.end())) as u8;
    let mut settings = STATE.borrow().settings;
    set(&mut settings, value);
    let applied = apply_settings(settings);
    settings_list().replace()?;
    applied
}

/// Stores the settings and has the scanner take them.
fn apply_settings(settings: Settings) -> Result<()> {
    {
        let mut st = STATE.borrow_mut();
        st.settings = settings;
        if st.duty != Duty::Scanning {
            st.duty = settings.paused_duty();
        }
    }
    nvs::set_u32(KEY_SETTINGS, settings.to_u32())?;
    if configure() {
        ui::push_toast(tr_core("core.saved"), ui::UI_ICON_SUCCESS, SAVED_MS)
    } else {
        ui::push_toast(tr_key("not_set_up"), ui::UI_ICON_ERROR, TOAST_MS)
    }
}

// --- Lifecycle --------------------------------------------------------------

#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    log::if_err(
        TAG,
        feature::register_provider(FEATURE_SCAN, ACTION_SCAN_JOB),
    );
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
        let to_load = match stored_slots() {
            Ok(slots) => slots,
            Err(e) => {
                // Going on with an empty list would overwrite the stored scans.
                log::error(TAG, &format!("scans not loaded: {:?}", e));
                log::if_err(TAG, ui::push_info(tr_meta("name"), tr_key("load_failed")));
                return 0;
            }
        };
        let settings = match nvs::get_u32(KEY_SETTINGS) {
            Ok(raw) => raw.map_or(Settings::DEFAULT, Settings::from_u32),
            Err(e) => {
                log::error(TAG, &format!("settings not loaded: {:?}", e));
                Settings::DEFAULT
            }
        };
        {
            let mut st = STATE.borrow_mut();
            st.entered = true;
            st.to_load = Some(to_load);
            st.settings = settings;
        }
    }
    render();
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    close();
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_tick(uptime_ms: u64) -> i32 {
    let (entered, loaded, link, expired) = {
        let mut st = STATE.borrow_mut();
        let expired = st.history.expire(uptime_ms);
        (st.entered, st.to_load.is_none(), st.link, expired)
    };
    if !entered {
        return 0;
    }
    if expired {
        render();
    }
    // The stored scans come first, because a new one takes a free slot.
    if !loaded {
        if load_some() {
            STATE.borrow_mut().to_load = None;
            open_scanner();
            render();
        }
        return 0;
    }
    if link != Link::Closed {
        poll_scanner(uptime_ms);
        run_session(uptime_ms);
    }
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, _idx: u32, user_data: u32) -> i32 {
    let confirmed = user_data == 1;
    match action_id {
        ACTION_LIST_MENU => log::if_err(TAG, open_list_menu()),
        ACTION_PICK => log::if_err(TAG, open_menu(user_data)),
        ACTION_SETTING => log::if_err(TAG, on_setting(user_data)),
        ACTION_SETTINGS_SHOWN => log::if_err(TAG, on_settings_shown()),
        ACTION_CHOICE => log::if_err(TAG, on_choice(user_data)),
        ACTION_SPEED if confirmed => {
            log::if_err(TAG, on_slider(SPEEDS, |s, v| s.speed = v));
        }
        ACTION_BRIGHTNESS if confirmed => {
            log::if_err(TAG, on_slider(BRIGHTNESSES, |s, v| s.brightness = v));
        }
        ACTION_MENU => log::if_err(TAG, on_menu(user_data)),
        ACTION_SAVE_CONTACT if confirmed => save_contact(),
        ACTION_DELETE_ALL if confirmed => log::if_err(TAG, delete_all()),
        ACTION_TOTP => otp_done(user_data),
        ACTION_SCAN_JOB => log::if_err(TAG, on_scan_job()),
        ACTION_LIST_SHOWN => on_list_shown(),
        ACTION_LIST_HIDDEN => STATE.borrow_mut().list_visible = false,
        _ => {}
    }
    0
}
