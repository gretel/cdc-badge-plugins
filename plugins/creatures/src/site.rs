//! \file
//! \brief Loads opponents from https://creaturecards.de, one page at a time. Nothing
//!        about the badge or the journal is sent.

use crate::app::{random_number, toast, today, Flash, STATE, TAG};
use crate::card::Card;
use crate::stock::{Load, Next, Stock};
use alloc::format;
use alloc::string::String;
use cdc_badge_plugin::i18n::{fill, tr_key};
use cdc_badge_plugin::time::uptime_ms;
use cdc_badge_plugin::{http, log, nvs, ui, wifi};

/// Day of the last load.
const NVS_DAY: &str = "stock_day";
const AGENT: &str = "cdc-badge-plugin";
const WIFI_MS: u32 = 15_000;
const TIMEOUT_MS: u32 = 5000;
const HTTP_OK: i32 = 200;
/// Time between two pages, and between a key and the next page: a request holds up
/// the keys.
const PAUSE_MS: u64 = 1500;
const KEY_PAUSE_MS: u64 = 2500;
/// Time between two looks for a WiFi connection.
const LOOK_MS: u64 = 10_000;
const TOAST_MS: u16 = 2500;

pub struct Site {
    pub stock: Stock,
    load: Option<Load>,
    wifi: Option<wifi::Hold>,
    /// The user asked for the load.
    is_asked: bool,
    /// The plugin tried to load by itself.
    has_tried: bool,
    due_ms: u64,
}

impl Site {
    pub const fn new() -> Self {
        Self {
            stock: Stock::new(),
            load: None,
            wifi: None,
            is_asked: false,
            has_tried: false,
            due_ms: 0,
        }
    }

    pub fn random_card(&self) -> Option<Card> {
        let place = random_number() as usize % self.stock.len().max(1);
        self.stock.card(&Flash, place)
    }
}

/// Whether the opponents were loaded on the day `today`.
fn is_fresh(today: u16) -> bool {
    nvs::get_u32(NVS_DAY).ok().flatten() == Some(today.into())
}

/// The user wants new opponents.
pub fn ask() {
    let Some(today) = today() else {
        return toast("clock_unset", ui::UI_ICON_ERROR);
    };
    if is_fresh(today) {
        return toast("s_fresh", ui::UI_ICON_INFO);
    }
    {
        let site = &mut STATE.borrow_mut().site;
        if site.load.is_none() {
            site.load = Some(Load::new(today));
        }
        site.is_asked = true;
        site.due_ms = 0;
    }
    toast("s_loading", ui::UI_ICON_INFO);
}

/// Starts a load by itself when the badge is online and the stock is of another day.
fn look(now: u64) {
    let is_due = {
        let site = &mut STATE.borrow_mut().site;
        let is_due = !site.has_tried && now >= site.due_ms;
        if is_due {
            site.due_ms = now + LOOK_MS;
        }
        is_due
    };
    if !is_due || !wifi::is_connected() {
        return;
    }
    let today = today().filter(|today| !is_fresh(*today));
    let site = &mut STATE.borrow_mut().site;
    site.has_tried = true;
    site.load = today.map(Load::new);
}

/// Does the next step of a load. `key_ms` is the time of the last key.
pub fn tick(now: u64, key_ms: u64) {
    let next = {
        let st = STATE.borrow();
        let is_calm = now >= st.site.due_ms && now >= key_ms + KEY_PAUSE_MS;
        match &st.site.load {
            Some(load) if is_calm => load.next(),
            Some(_) => return,
            None => {
                drop(st);
                return look(now);
            }
        }
    };
    let (url, max) = match next {
        Next::Page(url, max) => (url, max),
        Next::Done(count) => return finish(count),
    };
    if STATE.borrow().site.wifi.is_none() {
        match wifi::Hold::request(WIFI_MS) {
            Ok(hold) => STATE.borrow_mut().site.wifi = Some(hold),
            Err(e) => {
                log::error(TAG, &format!("wifi: {:?}", e));
                return finish(0);
            }
        }
    }
    let page = get(&url, max);
    let st = &mut *STATE.borrow_mut();
    let site = &mut st.site;
    let Some(load) = &mut site.load else {
        return;
    };
    let was_counted = load.is_counted();
    load.on_page(&Flash, &mut site.stock, page.as_deref());
    if load.is_counted() && !was_counted {
        log::if_err(TAG, nvs::set_u32(NVS_DAY, load.day().into()));
    }
    site.due_ms = uptime_ms() + PAUSE_MS;
}

fn get(url: &str, max: usize) -> Option<String> {
    let page = (|| {
        let request = http::Request::open(http::GET, url, TIMEOUT_MS)?;
        request.header("User-Agent", AGENT)?;
        match request.perform()? {
            HTTP_OK => request.read_to_string_max(max),
            _ => Err(cdc_badge_plugin::Error::Generic),
        }
    })();
    page.map_err(|e| log::error(TAG, &format!("{}: {:?}", url, e)))
        .ok()
}

fn finish(count: usize) {
    let is_asked = {
        let site = &mut STATE.borrow_mut().site;
        (site.load, site.wifi) = (None, None);
        core::mem::take(&mut site.is_asked)
    };
    if !is_asked {
        return;
    }
    if count == 0 {
        return toast("s_failed", ui::UI_ICON_ERROR);
    }
    let count = format!("{}", count);
    let text = fill(tr_key("s_loaded"), &[("n", &count)]);
    log::if_err(TAG, ui::push_toast(&text, ui::UI_ICON_SUCCESS, TOAST_MS));
}
