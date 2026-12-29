//! \file
//! \brief Badge side of the RFID reader: polling, reading and writing tags in
//!        short steps, views and storage. Built for the badge only.

use crate::classic::{self, Block, KEYS};
use crate::details::{self, hex, Facts};
use crate::history::{self, History};
use crate::image::{self, hex_line, user_writes, Page};
use crate::ndef::{self, Capability, Content, Record};
use crate::rc522::{self, Card, KeyKind, Reader, PAGE_LEN, READ_LEN};
use crate::tag::{manufacturer, Access, Answers, Family, Kind};
use crate::text::{date_time, literal, pages};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::i18n::{fill, tr_key, tr_meta};
use cdc_badge_plugin::{fs, i2c, log, plugin_main, time, ui, vcard, Error, PluginCell, Result};

plugin_main!();

const TAG: &str = "rfid";

/// Buses that may carry the reader: Grove port and expansion bus.
const BUSES: [u8; 2] = [i2c::GROVE, i2c::EXPANSION];
const FIND_MS: u64 = 2000;
const POLL_MS: u64 = 400;
/// Polls without an answer until a tag counts as taken away.
const GONE_POLLS: u8 = 2;
/// Work per tick; a step that began in time runs to its end.
const TICK_BUDGET_MS: u64 = 60;

/// Page with the capability container, and the first page of the data area.
const CC_PAGE: usize = 3;
const DATA_PAGE: usize = 4;
/// Pages of an unknown Type 2 tag that are read at most.
const PAGES_MAX: usize = 256;
const PAGES_PER_READ: usize = READ_LEN / PAGE_LEN;

const FILE_END: &str = ".rfid";
/// Largest dump, a MIFARE Classic 4K, also in a record of the history.
const FILE_MAX: usize = 8 * 1024;
const FILE_LIST_MAX: usize = 4096;
const NAME_MAX: u16 = 40;
const INPUT_MAX: u16 = 400;
const LINK_START: &str = "https://";
const VCARD_TYPES: [&str; 3] = ["text/vcard", "text/x-vcard", "text/directory"];

const ACTION_PICK: u32 = 1;
const ACTION_LIST_MENU: u32 = 2;
const ACTION_MENU: u32 = 3;
const ACTION_LIST_SHOWN: u32 = 4;
const ACTION_LIST_HIDDEN: u32 = 5;
const ACTION_NAME: u32 = 6;
const ACTION_LINK: u32 = 7;
const ACTION_TEXT: u32 = 8;
const ACTION_WRITE: u32 = 9;
const ACTION_DELETE: u32 = 10;

/// First row of the last tags and of the stored dumps, which follow them.
const ROW_HISTORY: u32 = 0;
const ROW_FILES: u32 = history::MAX_ENTRIES as u32;

const ITEM_RAW: u32 = 100;
const ITEM_SAVE: u32 = 101;
const ITEM_CONTACT: u32 = 102;
const ITEM_RESTORE: u32 = 103;
const ITEM_DELETE: u32 = 104;
const ITEM_WRITE_CONTACT: u32 = 105;
const ITEM_WRITE_LINK: u32 = 106;
const ITEM_WRITE_TEXT: u32 = 107;
const ITEM_WRITE_EMPTY: u32 = 108;
const ITEM_CANCEL: u32 = 109;
const ITEM_DETAILS: u32 = 110;
/// A page of the content is item `n`; the menu holds 8 items.
const PAGES_SHOWN: usize = 2;

const TOAST_MS: u16 = 2500;
const HINT_MS: u32 = 5000;

#[derive(Debug, Clone)]
enum Memory {
    None,
    Pages(Vec<Page>),
    Blocks(Vec<Option<Block>>),
}

/// A tag from the field or from a file.
#[derive(Debug, Clone)]
struct Tag {
    kind: Kind,
    uid: Vec<u8>,
    /// Empty for a tag from a file.
    facts: Facts,
    memory: Memory,
}

/// What the next tag in the field gets.
#[derive(Clone)]
enum Payload {
    Restore(Tag),
    /// An NDEF message.
    Message(Vec<u8>),
}

#[derive(Clone)]
enum Plan {
    Pages(Vec<image::PageWrite>),
    Blocks(Vec<(u8, Block)>),
}

enum Job {
    /// Looks for a tag.
    Poll,
    Pages(Tag),
    Blocks {
        card: Card,
        tag: Tag,
        sector: u16,
    },
    /// The user is asked whether this tag may be overwritten.
    Ask {
        card: Card,
        plan: Plan,
    },
    Write {
        card: Card,
        plan: Plan,
        next: usize,
    },
}

struct State {
    entered: bool,
    reader: Option<Reader>,
    /// Another plugin holds the port.
    held: bool,
    job: Job,
    next_poll_ms: u64,
    /// The tag in the field was handled, and the polls it missed since.
    present: bool,
    missed: u8,
    several: bool,
    payload: Option<Payload>,
    history: History,
    /// The tag at the front of the history once one was read.
    last: Option<Tag>,
    files: Vec<String>,
    /// Tag of the open menu and its file, `None` for one of the history.
    selected: Option<(Tag, Option<String>)>,
    shown_state: &'static str,
    list_pushed: bool,
    list_visible: bool,
    list_stale: bool,
}

impl State {
    const fn new() -> Self {
        Self {
            entered: false,
            reader: None,
            held: false,
            job: Job::Poll,
            next_poll_ms: 0,
            present: false,
            missed: 0,
            several: false,
            payload: None,
            history: History::new(),
            last: None,
            files: Vec::new(),
            selected: None,
            shown_state: "",
            list_pushed: false,
            list_visible: false,
            list_stale: false,
        }
    }
}

static STATE: PluginCell<State> = PluginCell::new(State::new());

// --- Content ----------------------------------------------------------------

fn label(kind: Kind, uid: &[u8]) -> String {
    format!("{} {}", kind.name(), hex(uid))
}

impl Tag {
    fn label(&self) -> String {
        label(self.kind, &self.uid)
    }

    /// Records of the NDEF message, `None` for a tag without one.
    fn records(&self) -> Option<core::result::Result<Vec<Record>, ndef::Error>> {
        let Memory::Pages(pages) = &self.memory else {
            return None;
        };
        let capability = Capability::parse(*pages.get(CC_PAGE)?)?;
        let area = pages.get(DATA_PAGE..)?.as_flattened();
        let area = &area[..area.len().min(capability.capacity)];
        match ndef::find_message(area) {
            Ok(message) => message.map(ndef::decode),
            Err(e) => Some(Err(e)),
        }
    }

    fn contact(&self) -> Option<String> {
        self.records()?.ok()?.into_iter().find_map(|r| match r {
            Record::Mime { kind, data } if is_vcard(&kind) => String::from_utf8(data).ok(),
            _ => None,
        })
    }

    fn can_restore(&self) -> bool {
        match &self.memory {
            Memory::None => false,
            Memory::Pages(_) => self.kind.access() == Access::ReadWrite,
            Memory::Blocks(blocks) => blocks.iter().any(Option::is_some),
        }
    }

    fn details(&self) -> String {
        let mut out = format!("{}\nUID {}", self.kind.name(), hex(&self.uid));
        if let Some(name) = manufacturer(&self.uid) {
            out += &format!("\n{}", name);
        }
        out += &match &self.memory {
            Memory::None => format!("\n{}", tr_key("no_memory")),
            Memory::Pages(pages) => {
                let bytes = format!("{}", pages.len() * PAGE_LEN);
                format!("\n{}", fill(tr_key("bytes_read"), &[("n", &bytes)]))
            }
            Memory::Blocks(blocks) => {
                let read = format!("{}", blocks.iter().flatten().count());
                let all = format!("{}", blocks.len());
                let args = [("n", read.as_str()), ("all", all.as_str())];
                format!("\n{}", fill(tr_key("blocks_read"), &args))
            }
        };
        match self.records() {
            None if matches!(self.memory, Memory::Pages(_)) => {
                out += &format!("\n\n{}", tr_key("no_ndef"));
            }
            None => {}
            Some(Err(_)) => out += &format!("\n\n{}", tr_key("bad_ndef")),
            Some(Ok(records)) if records.is_empty() => {
                out += &format!("\n\n{}", tr_key("empty_ndef"));
            }
            Some(Ok(records)) => {
                for record in &records {
                    out += &format!("\n\n{}", record_text(record));
                }
            }
        }
        out
    }

    /// Technical details, cut into rows of a list.
    fn detail_lines(&self) -> Vec<String> {
        const COLUMNS: usize = 42;
        let mut lines = details::identity(self.kind, &self.uid, &self.facts);
        lines.extend(match &self.memory {
            Memory::None => Vec::new(),
            Memory::Pages(pages) => details::type2(self.kind, pages),
            Memory::Blocks(blocks) => details::sectors(self.kind, blocks),
        });
        lines
            .iter()
            .flat_map(|line| {
                let chars: Vec<char> = line.chars().collect();
                chars
                    .chunks(COLUMNS)
                    .map(|part| part.iter().collect())
                    .collect::<Vec<String>>()
            })
            .collect()
    }

    fn raw_lines(&self) -> Vec<String> {
        /// Bytes per row, half a block of a MIFARE Classic.
        const ROW: usize = 8;
        match &self.memory {
            Memory::None => Vec::new(),
            Memory::Pages(pages) => (0u8..=u8::MAX)
                .zip(pages)
                .map(|(n, page)| hex_line(n, page))
                .collect(),
            Memory::Blocks(blocks) => (0u8..=u8::MAX)
                .zip(blocks)
                .flat_map(|(n, block)| match block {
                    Some(block) => block
                        .chunks(ROW)
                        .map(|part| format!("{:02X}  {}", n, hex(part)))
                        .collect(),
                    None => alloc::vec![format!("{:02X}  {}", n, tr_key("locked"))],
                })
                .collect(),
        }
    }

    fn to_bytes(&self) -> Option<Vec<u8>> {
        match &self.memory {
            Memory::None => None,
            Memory::Pages(pages) => image::Dump::new(self.kind, &self.uid, pages.clone())
                .ok()
                .map(|dump| dump.to_bytes()),
            Memory::Blocks(blocks) => Some(
                classic::Dump {
                    kind: self.kind,
                    uid: self.uid.clone(),
                    blocks: blocks.clone(),
                }
                .to_bytes(),
            ),
        }
    }

    /// Memory for the history: a dump, or the bare pages of an unknown model.
    fn memory_bytes(&self) -> Vec<u8> {
        match (&self.memory, self.to_bytes()) {
            (_, Some(dump)) => dump,
            (Memory::Pages(pages), None) => pages.as_flattened().to_vec(),
            _ => Vec::new(),
        }
    }

    fn from_history(entry: &history::Entry, memory: &[u8]) -> Self {
        Self::from_bytes(memory).unwrap_or_else(|| Self {
            kind: entry.kind,
            uid: entry.uid.clone(),
            facts: Facts::default(),
            memory: match entry.kind {
                Kind::Type2 => Memory::Pages(memory.as_chunks().0.to_vec()),
                _ => Memory::None,
            },
        })
    }

    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if let Some(dump) = classic::Dump::from_bytes(bytes) {
            return Some(Self {
                kind: dump.kind,
                uid: dump.uid,
                facts: Facts::default(),
                memory: Memory::Blocks(dump.blocks),
            });
        }
        let dump = image::Dump::from_bytes(bytes).ok()?;
        Some(Self {
            kind: dump.kind(),
            uid: dump.uid().to_vec(),
            facts: Facts::default(),
            memory: Memory::Pages(dump.pages().to_vec()),
        })
    }
}

fn is_vcard(kind: &str) -> bool {
    let kind = kind.split(';').next().unwrap_or("").trim();
    VCARD_TYPES.iter().any(|t| kind.eq_ignore_ascii_case(t))
}

fn record_text(record: &Record) -> String {
    match record {
        Record::Uri(uri) => format!("{}: {}", tr_key("r_link"), uri),
        Record::Text { text, .. } => format!("{}: {}", tr_key("r_text"), text),
        Record::Mime { kind, data } if is_vcard(kind) => {
            let card = String::from_utf8_lossy(data).replace('\r', "");
            format!("{}:\n{}", tr_key("r_contact"), card)
        }
        Record::Mime { kind, data } => format!("{}: {} B", kind, data.len()),
        Record::Other { tnf, kind, data } => {
            let kind = String::from_utf8_lossy(kind);
            format!("{} {} {}: {} B", tr_key("r_other"), tnf, kind, data.len())
        }
    }
}

// --- List -------------------------------------------------------------------

fn reader_state(st: &State) -> &'static str {
    match st.job {
        _ if st.reader.is_none() && st.held => "st_held",
        _ if st.reader.is_none() => "st_none",
        Job::Pages(_) | Job::Blocks { .. } => "st_reading",
        Job::Write { .. } | Job::Ask { .. } => "st_writing",
        Job::Poll if st.several => "st_several",
        Job::Poll if st.payload.is_some() => "st_target",
        Job::Poll => "st_ready",
    }
}

/// Shows the last tags and the stored dumps, or marks the list stale while another
/// view covers it.
fn render() {
    let mut st = STATE.borrow_mut();
    if st.list_pushed && !st.list_visible {
        st.list_stale = true;
        return;
    }
    let state = reader_state(&st);
    let title = format!("{}: {}", tr_meta("name"), tr_key(state));
    let mut list = ui::ListBuilder::new(title)
        .on_select(ACTION_PICK)
        .on_menu(ACTION_LIST_MENU);
    for (entry, row) in st.history.entries().iter().zip(ROW_HISTORY..) {
        list = list.item(label(entry.kind, &entry.uid), row, ui::UI_ICON_INFO);
    }
    for (file, row) in st.files.iter().zip(ROW_FILES..) {
        let name = file.strip_suffix(FILE_END).unwrap_or(file);
        list = list.item(name, row, ui::UI_ICON_BULLET);
    }
    let shown = if st.list_pushed {
        list.replace()
    } else {
        list.push()
            .and_then(|()| ui::set_view_lifecycle(ACTION_LIST_HIDDEN, ACTION_LIST_SHOWN))
    };
    let empty = match state {
        "st_none" => "wiring",
        "st_held" => "port_used",
        _ => "empty",
    };
    let shown = shown
        .and_then(|()| ui::set_list_empty(tr_key(empty)))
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
        st.shown_state != reader_state(&st)
    };
    if changed {
        render();
    }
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

/// Counts the list as covered from now on; the host reports it a tick later.
fn cover_list(pushed: Result<()>) -> Result<()> {
    if pushed.is_ok() {
        STATE.borrow_mut().list_visible = false;
    }
    pushed
}

fn toast(key: &str, icon: u8) {
    log::if_err(TAG, ui::push_toast(tr_key(key), icon, TOAST_MS));
}

fn load_files() {
    match fs::list(FILE_LIST_MAX) {
        Ok(mut files) => {
            files.retain(|f| f.ends_with(FILE_END));
            files.sort();
            STATE.borrow_mut().files = files;
        }
        Err(e) => log::error(TAG, &format!("list: {:?}", e)),
    }
}

// --- Menus ------------------------------------------------------------------

fn open_menu(row: u32) -> Result<()> {
    let picked = {
        let st = STATE.borrow();
        match row.checked_sub(ROW_FILES) {
            None => match st.history.entries().get((row - ROW_HISTORY) as usize) {
                Some(entry) if row == ROW_HISTORY && st.last.is_some() => {
                    st.last.clone().map(|tag| (tag, None, entry.at))
                }
                Some(entry) => {
                    let record = fs::read(&entry.file(), FILE_MAX)?.unwrap_or_default();
                    entry
                        .memory(&record)
                        .map(|memory| (Tag::from_history(entry, memory), None, entry.at))
                }
                None => None,
            },
            Some(index) => match st.files.get(index as usize) {
                Some(file) => {
                    let bytes = fs::read(file, FILE_MAX)?.unwrap_or_default();
                    Tag::from_bytes(&bytes).map(|tag| (tag, Some(file.clone()), 0))
                }
                None => None,
            },
        }
    };
    let Some((tag, file, at)) = picked else {
        toast("bad_file", ui::UI_ICON_ERROR);
        return Ok(());
    };
    let title = if at > 0 {
        let when = date_time(at, time::timezone_offset());
        format!("{} {}", when, tag.kind.name())
    } else {
        tag.label()
    };
    let mut menu = ui::ContextMenuBuilder::new(&title).on_select(ACTION_MENU);
    let count = pages(&tag.details()).len().min(PAGES_SHOWN);
    for page in 0..count {
        let label = match count {
            1 => String::from(tr_key("m_show")),
            _ => format!("{} {}/{}", tr_key("m_show"), page + 1, count),
        };
        menu = menu.item(label, page as u32, ui::UI_ICON_NONE);
    }
    if tag.can_restore() {
        menu = menu.item(tr_key("m_restore"), ITEM_RESTORE, ui::UI_ICON_NONE);
    }
    menu = menu.item(tr_key("m_details"), ITEM_DETAILS, ui::UI_ICON_NONE);
    if !matches!(tag.memory, Memory::None) {
        menu = menu.item(tr_key("m_raw"), ITEM_RAW, ui::UI_ICON_NONE);
    }
    if tag.contact().is_some() {
        menu = menu.item(tr_key("m_contact"), ITEM_CONTACT, ui::UI_ICON_NONE);
    }
    menu = match file {
        Some(_) => menu.item(tr_key("m_delete"), ITEM_DELETE, ui::UI_ICON_NONE),
        None if tag.to_bytes().is_some() => {
            menu.item(tr_key("m_save"), ITEM_SAVE, ui::UI_ICON_NONE)
        }
        None => menu,
    };
    STATE.borrow_mut().selected = Some((tag, file));
    menu.push()
}

/// Menu of the list, on key 3.
fn open_list_menu() -> Result<()> {
    let waiting = STATE.borrow().payload.is_some();
    let menu = ui::ContextMenuBuilder::new(tr_meta("name")).on_select(ACTION_MENU);
    let items: &[(&str, u32)] = if waiting {
        &[("m_cancel", ITEM_CANCEL)]
    } else {
        &[
            ("m_write_contact", ITEM_WRITE_CONTACT),
            ("m_write_link", ITEM_WRITE_LINK),
            ("m_write_text", ITEM_WRITE_TEXT),
            ("m_write_empty", ITEM_WRITE_EMPTY),
        ]
    };
    items
        .iter()
        .fold(menu, |menu, (key, item)| {
            menu.item(tr_key(key), *item, ui::UI_ICON_NONE)
        })
        .push()
}

fn on_menu(item: u32) -> Result<()> {
    match item {
        ITEM_WRITE_CONTACT => return write_contact(),
        ITEM_WRITE_LINK => {
            return ui::push_t9_input(
                tr_key("m_write_link"),
                Some(LINK_START),
                INPUT_MAX,
                ACTION_LINK,
            )
        }
        ITEM_WRITE_TEXT => {
            return ui::push_t9_input(tr_key("m_write_text"), None, INPUT_MAX, ACTION_TEXT)
        }
        ITEM_WRITE_EMPTY => return write_message(&[]),
        ITEM_CANCEL => {
            STATE.borrow_mut().payload = None;
            render_state();
            return Ok(());
        }
        _ => {}
    }
    let Some((tag, file)) = STATE.borrow().selected.clone() else {
        return Ok(());
    };
    match item {
        ITEM_DETAILS => show_lines(&tag, tr_key("m_details"), &tag.detail_lines()),
        ITEM_RAW => show_lines(&tag, tr_key("m_raw"), &tag.raw_lines()),
        ITEM_CONTACT => {
            save_contact(&tag);
            Ok(())
        }
        ITEM_RESTORE => arm(Payload::Restore(tag)),
        ITEM_SAVE => {
            let name = file_name(&tag.label());
            ui::push_t9_input(tr_key("m_save"), Some(&name), NAME_MAX, ACTION_NAME)
        }
        ITEM_DELETE => {
            let name = file.unwrap_or_default();
            let ask = fill(tr_key("ask_delete"), &[("name", &name)]);
            ui::push_confirm(ask, ui::UI_ICON_ALERT, ACTION_DELETE)
        }
        page => match pages(&tag.details()).into_iter().nth(page as usize) {
            Some(body) => cover_list(ui::push_info(tag.kind.name(), literal(&body))),
            None => Ok(()),
        },
    }
}

fn show_lines(tag: &Tag, title: &str, lines: &[String]) -> Result<()> {
    let list = ui::ListBuilder::new(format!("{}: {}", tag.kind.name(), title));
    let list = lines
        .iter()
        .fold(list, |l, line| l.item(literal(line), 0, ui::UI_ICON_NONE));
    cover_list(list.push())
}

/// The characters a file name may have.
fn file_name(text: &str) -> String {
    text.trim()
        .chars()
        .map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' => c,
            _ => '_',
        })
        .take(usize::from(NAME_MAX))
        .collect()
}

fn save_tag() -> Result<()> {
    let Some(name) = ui::consume_input_text(usize::from(NAME_MAX))? else {
        return Ok(());
    };
    let file = format!("{}{}", file_name(&name), FILE_END);
    let bytes = match &STATE.borrow().selected {
        Some((tag, _)) => tag.to_bytes(),
        None => None,
    };
    let Some(bytes) = bytes else {
        return Ok(());
    };
    if STATE.borrow().files.contains(&file) {
        toast("name_taken", ui::UI_ICON_ERROR);
        return Ok(());
    }
    match fs::write(&file, &bytes) {
        Ok(()) => toast("saved", ui::UI_ICON_SUCCESS),
        Err(e) => {
            log::error(TAG, &format!("write {}: {:?}", file, e));
            toast("not_saved", ui::UI_ICON_ERROR);
        }
    }
    load_files();
    render();
    Ok(())
}

fn delete_file() -> Result<()> {
    let file = match &STATE.borrow().selected {
        Some((_, Some(file))) => file.clone(),
        _ => return Ok(()),
    };
    fs::remove(&file)?;
    load_files();
    render();
    Ok(())
}

fn save_contact(tag: &Tag) {
    let Some(card) = tag.contact() else {
        return;
    };
    match vcard::received_add(&card) {
        Ok(()) => toast("contact_saved", ui::UI_ICON_SUCCESS),
        Err(Error::Busy) => toast("contact_exists", ui::UI_ICON_INFO),
        Err(Error::NoMemory) => toast("contacts_full", ui::UI_ICON_ERROR),
        Err(e) => {
            log::error(TAG, &format!("vcard add: {:?}", e));
            toast("contact_refused", ui::UI_ICON_ERROR);
        }
    }
}

// --- Writing ----------------------------------------------------------------

/// The next tag in the field gets `payload` once the user agrees.
fn arm(payload: Payload) -> Result<()> {
    {
        let mut st = STATE.borrow_mut();
        st.payload = Some(payload);
        st.present = false;
        st.job = Job::Poll;
    }
    render_state();
    ui::push_message(tr_key("hold_target"), ui::UI_ICON_INFO, HINT_MS)
}

fn write_message(contents: &[Content]) -> Result<()> {
    match ndef::encode(contents) {
        Ok(message) => arm(Payload::Message(message)),
        Err(e) => {
            log::error(TAG, &format!("encode: {:?}", e));
            toast("too_large", ui::UI_ICON_ERROR);
            Ok(())
        }
    }
}

/// The contact comes first, because Android looks at the first record only. A
/// link of the contact follows for the iPhone, which knows only links.
fn write_contact() -> Result<()> {
    let Some(card) = vcard::own()? else {
        toast("no_contact", ui::UI_ICON_ERROR);
        return Ok(());
    };
    let mut contents = alloc::vec![Content::Mime {
        kind: VCARD_TYPES[0],
        data: card.as_bytes(),
    }];
    contents.extend(card_link(&card).map(Content::Uri));
    write_message(&contents)
}

fn card_link(card: &str) -> Option<&str> {
    card.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        let name = name.split(';').next()?;
        let value = value.trim();
        (name.eq_ignore_ascii_case("URL") && value.starts_with("http")).then_some(value)
    })
}

fn on_link() -> Result<()> {
    match ui::consume_input_text(usize::from(INPUT_MAX))? {
        Some(link) if link.trim() != LINK_START => write_message(&[Content::Uri(link.trim())]),
        _ => Ok(()),
    }
}

fn on_text() -> Result<()> {
    match ui::consume_input_text(usize::from(INPUT_MAX))? {
        Some(text) => write_message(&[Content::Text {
            language: "en",
            text: &text,
        }]),
        None => Ok(()),
    }
}

/// What has to be written to put `payload` on the selected tag, or the key of
/// the reason why it cannot.
fn plan(
    reader: &Reader,
    kind: Kind,
    payload: &Payload,
) -> core::result::Result<Plan, &'static str> {
    let too_large = |e| match e {
        image::Error::TooSmall { .. } => "too_large",
        _ => "wrong_kind",
    };
    match payload {
        Payload::Restore(tag) => match &tag.memory {
            Memory::None => Err("wrong_kind"),
            Memory::Pages(pages) => image::Dump::new(tag.kind, &tag.uid, pages.clone())
                .and_then(|dump| dump.restore(kind))
                .map(Plan::Pages)
                .map_err(too_large),
            Memory::Blocks(blocks) => classic::Dump {
                kind: tag.kind,
                uid: tag.uid.clone(),
                blocks: blocks.clone(),
            }
            .restore(kind)
            .map(Plan::Blocks)
            .ok_or("wrong_kind"),
        },
        Payload::Message(message) => {
            let (Access::ReadWrite, Some(memory)) = (kind.access(), kind.memory()) else {
                return Err("wrong_kind");
            };
            let head = reader.read(CC_PAGE as u8).map_err(failure)?;
            let page = head.first_chunk::<PAGE_LEN>().ok_or("st_failed")?;
            let capability = Capability::parse(*page).ok_or("not_formatted")?;
            if !capability.writable {
                return Err("read_only");
            }
            let room = memory.user().len() * PAGE_LEN;
            let area =
                ndef::wrap(message, capability.capacity.min(room)).map_err(|_| "too_large")?;
            user_writes(kind, &area).map(Plan::Pages).map_err(too_large)
        }
    }
}

fn failure(e: rc522::Error) -> &'static str {
    match e {
        rc522::Error::Refused => "read_only",
        rc522::Error::Silent => "tag_gone",
        _ => "st_failed",
    }
}

fn on_write_answer(confirmed: bool) {
    {
        let mut st = STATE.borrow_mut();
        st.payload = None;
        st.job = match core::mem::replace(&mut st.job, Job::Poll) {
            Job::Ask { card, plan } if confirmed => Job::Write {
                card,
                plan,
                next: 0,
            },
            _ => Job::Poll,
        };
    }
    render_state();
}

// --- Reader -----------------------------------------------------------------

fn find_reader(st: &mut State) {
    let found = Reader::find(&BUSES);
    st.held = matches!(found, Err(rc522::Error::Held));
    st.reader = found.ok();
}

/// Finds out what the selected tag is and selects it again.
fn identify(reader: &Reader, card: &Card) -> rc522::Result<Tag> {
    const SAK_ISO_DEP: u8 = 0x20;
    let mut facts = Facts {
        atqa: Some(card.atqa),
        sak: Some(card.sak),
        ..Facts::default()
    };
    let mut authenticates = false;
    let mut memory = Memory::None;
    if card.sak & SAK_ISO_DEP != 0 {
        facts.ats = reader.ats().unwrap_or_default();
    } else if card.sak == 0 {
        facts.version = reader.version().unwrap_or_default();
        if facts.version.is_empty() {
            reselect(reader, card)?;
            authenticates = reader.has_challenge();
        }
        reselect(reader, card)?;
        memory = Memory::Pages(Vec::new());
    }
    let known = |bytes: &[u8]| !bytes.is_empty();
    let kind = Kind::of(&Answers {
        sak: card.sak,
        uid: &card.uid,
        version: Some(&facts.version[..]).filter(|v| known(v)),
        authenticates,
        ats: Some(&facts.ats[..]).filter(|a| known(a)),
    });
    let counters = match kind.family() {
        Some(Family::Ntag21x) => 2..3,
        Some(Family::UltralightEv1) => 0..3,
        _ => 0..0,
    };
    if !counters.is_empty() {
        match reader.signature() {
            Ok(signature) => facts.signature = signature,
            // A refused command ends the session with the tag.
            Err(_) => reselect(reader, card)?,
        }
    }
    for number in counters {
        match reader.counter(number) {
            Ok(value) => facts.counters.push((number, value)),
            Err(_) => reselect(reader, card)?,
        }
    }
    if classic::block_count(kind).is_some() {
        memory = Memory::Blocks(Vec::new());
    }
    Ok(Tag {
        kind,
        uid: card.uid.clone(),
        facts,
        memory,
    })
}

/// Selects `card` again; another tag counts as none.
fn reselect(reader: &Reader, card: &Card) -> rc522::Result<()> {
    reader.field(false)?;
    reader.field(true)?;
    match reader.select()? {
        found if found.uid == card.uid => Ok(()),
        _ => Err(rc522::Error::Silent),
    }
}

/// Opens the sector of `block` with one of the documented keys. `false` when
/// none fits.
fn open_sector(reader: &Reader, card: &Card, block: u8) -> rc522::Result<bool> {
    for key in &KEYS {
        for kind in [KeyKind::A, KeyKind::B] {
            reselect(reader, card)?;
            match reader.authenticate(card, block, kind, key) {
                Ok(()) => return Ok(true),
                Err(rc522::Error::Bus) => return Err(rc522::Error::Bus),
                Err(_) => {}
            }
        }
    }
    Ok(false)
}

/// Does the next piece of work. `false` when there is nothing to do now.
fn step(now: u64) -> bool {
    let (reader, job, payload) = {
        let mut st = STATE.borrow_mut();
        if matches!(st.job, Job::Ask { .. })
            || (matches!(st.job, Job::Poll) && now < st.next_poll_ms)
        {
            return false;
        }
        let Some(reader) = st.reader else {
            st.next_poll_ms = now + FIND_MS;
            find_reader(&mut st);
            return false;
        };
        let job = core::mem::replace(&mut st.job, Job::Poll);
        (reader, job, st.payload.clone())
    };
    let next = match job {
        Job::Poll => poll(&reader, payload.as_ref(), now),
        Job::Pages(tag) => read_pages(&reader, tag),
        Job::Blocks { card, tag, sector } => read_sector(&reader, card, tag, sector),
        Job::Ask { .. } => return false,
        Job::Write { card, plan, next } => write_next(&reader, card, plan, next),
    };
    let next = next.unwrap_or_else(|e| {
        if matches!(e, rc522::Error::Bus | rc522::Error::Held) {
            STATE.borrow_mut().reader = None;
        } else {
            toast(failure(e), ui::UI_ICON_ERROR);
        }
        Job::Poll
    });
    let idle = matches!(next, Job::Poll | Job::Ask { .. });
    if idle && reader.field(false).is_err() {
        STATE.borrow_mut().reader = None;
    }
    STATE.borrow_mut().job = next;
    !idle
}

fn poll(reader: &Reader, payload: Option<&Payload>, now: u64) -> rc522::Result<Job> {
    reader.field(true)?;
    let found = reader.select();
    let card = {
        let mut st = STATE.borrow_mut();
        st.next_poll_ms = now + POLL_MS;
        st.several = matches!(found, Err(rc522::Error::Collision));
        match found {
            Err(e @ (rc522::Error::Bus | rc522::Error::Held)) => return Err(e),
            Err(rc522::Error::Silent) => {
                st.missed = st.missed.saturating_add(1);
                st.present &= st.missed < GONE_POLLS;
                return Ok(Job::Poll);
            }
            // A tag at the edge of the field; the next poll tries again.
            Err(_) => return Ok(Job::Poll),
            Ok(card) => {
                st.missed = 0;
                if st.present {
                    return Ok(Job::Poll);
                }
                card
            }
        }
    };
    let Ok(tag) = identify(reader, &card) else {
        return Ok(Job::Poll);
    };
    STATE.borrow_mut().present = true;
    if let Some(payload) = payload {
        return Ok(ask(reader, card, &tag, payload));
    }
    Ok(match tag.memory {
        Memory::None => {
            show(tag);
            Job::Poll
        }
        Memory::Pages(_) => Job::Pages(tag),
        Memory::Blocks(_) => Job::Blocks {
            card,
            tag,
            sector: 0,
        },
    })
}

/// Asks before the tag is overwritten. A tag that does not fit is refused and
/// the next one tried.
fn ask(reader: &Reader, card: Card, tag: &Tag, payload: &Payload) -> Job {
    match plan(reader, tag.kind, payload) {
        Ok(plan) => {
            let ask = fill(tr_key("ask_write"), &[("tag", &tag.label())]);
            match ui::push_confirm(ask, ui::UI_ICON_ALERT, ACTION_WRITE) {
                Ok(()) => return Job::Ask { card, plan },
                Err(e) => log::error(TAG, &format!("confirm: {:?}", e)),
            }
        }
        Err(key) => toast(key, ui::UI_ICON_ERROR),
    }
    Job::Poll
}

/// The tag was read: puts it in front of the history and stores it.
fn show(tag: Tag) {
    let at = if time::is_time_set() {
        time::unix_time()
    } else {
        0
    };
    let (file, record) = {
        let mut st = STATE.borrow_mut();
        let entry = st.history.add(tag.kind, &tag.uid, at);
        let written = (entry.file(), entry.record(&tag.memory_bytes()));
        st.last = Some(tag);
        written
    };
    match fs::write(&file, &record) {
        Ok(()) => toast("tag_read", ui::UI_ICON_SUCCESS),
        Err(e) => {
            log::error(TAG, &format!("write {}: {:?}", file, e));
            toast("not_saved", ui::UI_ICON_ERROR);
        }
    }
    render();
}

fn read_pages(reader: &Reader, mut tag: Tag) -> rc522::Result<Job> {
    let Memory::Pages(pages) = &mut tag.memory else {
        return Ok(Job::Poll);
    };
    let count = match tag.kind.memory() {
        Some(memory) => usize::from(memory.units),
        None => pages
            .get(CC_PAGE)
            .and_then(|cc| Capability::parse(*cc))
            .map_or(PAGES_PER_READ, |c| DATA_PAGE + c.capacity / PAGE_LEN)
            .min(PAGES_MAX),
    };
    let missing = count.saturating_sub(pages.len());
    let more = match u8::try_from(pages.len()) {
        Ok(page) if missing > 0 => match reader.read(page) {
            Ok(data) => {
                pages.extend(data.as_chunks::<PAGE_LEN>().0.iter().take(missing));
                missing > PAGES_PER_READ || tag.kind.memory().is_none()
            }
            // Behind the readable part, for example the keys of an Ultralight C.
            Err(rc522::Error::Refused) => false,
            Err(e) => return Err(e),
        },
        _ => false,
    };
    if more {
        return Ok(Job::Pages(tag));
    }
    show(tag);
    Ok(Job::Poll)
}

fn read_sector(reader: &Reader, card: Card, mut tag: Tag, sector: u16) -> rc522::Result<Job> {
    let (Memory::Blocks(blocks), Some(range)) =
        (&mut tag.memory, classic::blocks(tag.kind, sector))
    else {
        show(tag);
        return Ok(Job::Poll);
    };
    let mut open = false;
    let mut locked = false;
    for block in range {
        if !open && !locked {
            open = open_sector(reader, &card, block)?;
            locked = !open;
        }
        let data = if open { reader.read(block).ok() } else { None };
        // A refused block ends the session with the tag.
        open &= data.is_some();
        blocks.push(data);
    }
    Ok(Job::Blocks {
        card,
        tag,
        sector: sector + 1,
    })
}

/// Writes one page, or the blocks of one sector, and reads them back.
fn write_next(reader: &Reader, card: Card, plan: Plan, next: usize) -> rc522::Result<Job> {
    let mut done = next;
    match &plan {
        Plan::Pages(writes) => {
            if next == 0 {
                reselect(reader, &card)?;
            }
            if let Some(write) = writes.get(next) {
                reader.write_page(write.page, write.data)?;
                if !reader.read(write.page)?.starts_with(&write.data) {
                    return Err(rc522::Error::Refused);
                }
                done += 1;
            }
        }
        Plan::Blocks(writes) => {
            if let Some((first, _)) = writes.get(next) {
                if !open_sector(reader, &card, *first)? {
                    return Err(rc522::Error::Refused);
                }
                let sector = classic::sector_of(*first);
                let same = |(block, _): &&(u8, Block)| classic::sector_of(*block) == sector;
                for (block, data) in writes[next..].iter().take_while(same) {
                    reader.write_block(*block, data)?;
                    if reader.read(*block)? != *data {
                        return Err(rc522::Error::Refused);
                    }
                    done += 1;
                }
            }
        }
    }
    if done == next {
        toast("written", ui::UI_ICON_SUCCESS);
        return Ok(Job::Poll);
    }
    Ok(Job::Write {
        card,
        plan,
        next: done,
    })
}

fn close() {
    let mut st = STATE.borrow_mut();
    if let Some(reader) = st.reader.take() {
        let _ = reader.field(false);
    }
    *st = State::new();
}

// --- Lifecycle --------------------------------------------------------------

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
        load_files();
        let read = |file: &str| fs::read(file, history::HEAD_MAX).ok().flatten();
        let history = History::load(read);
        let mut st = STATE.borrow_mut();
        st.history = history;
        st.entered = true;
        find_reader(&mut st);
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
    if !STATE.borrow().entered {
        return 0;
    }
    let start = time::uptime_ms();
    while step(uptime_ms) {
        render_state();
        if time::uptime_ms() - start >= TICK_BUDGET_MS {
            return 0;
        }
    }
    render_state();
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, _idx: u32, user_data: u32) -> i32 {
    let confirmed = user_data == 1;
    match action_id {
        ACTION_PICK => log::if_err(TAG, open_menu(user_data)),
        ACTION_LIST_MENU => log::if_err(TAG, open_list_menu()),
        ACTION_MENU => log::if_err(TAG, on_menu(user_data)),
        ACTION_LIST_SHOWN => on_list_shown(),
        ACTION_LIST_HIDDEN => STATE.borrow_mut().list_visible = false,
        ACTION_NAME if confirmed => log::if_err(TAG, save_tag()),
        ACTION_LINK if confirmed => log::if_err(TAG, on_link()),
        ACTION_TEXT if confirmed => log::if_err(TAG, on_text()),
        ACTION_DELETE if confirmed => log::if_err(TAG, delete_file()),
        ACTION_WRITE => on_write_answer(confirmed),
        _ => {}
    }
    0
}
