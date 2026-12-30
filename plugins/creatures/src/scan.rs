//! \file
//! \brief Reads creature cards and writes copies of them in short steps.

use crate::app::{
    random_u64, redraw, save_failed, show, toast, unix_time, Flash, Screen, STATE, TAG,
};
use crate::card::{Card, Error, Id};
use crate::image::{self, user_writes, PageWrite};
use crate::ndef::Capability;
use crate::original::{Original, PAGES_MAX, USER_END};
use crate::rc522::{self, Reader, PAGE_LEN};
use crate::store::Found;
use crate::tag::Kind;
use crate::tagio;
use alloc::format;
use alloc::vec::Vec;
use cdc_badge_plugin::i18n::{fill, tr_key};
use cdc_badge_plugin::time::uptime_ms;
use cdc_badge_plugin::{log, ui};

/// Page with the capability container.
const CC_PAGE: usize = 3;
/// SAK of a Type 2 tag.
const SAK_TYPE2: u8 = 0;
/// Time a new find shows as a black shape.
const SHAPE_MS: u64 = 1200;

pub enum Job {
    /// Looks for a tag.
    Poll,
    /// Reads the tag from page `next` on.
    Read {
        tag: rc522::Card,
        original: Original,
        next: usize,
    },
    /// The user is asked whether this tag may be overwritten.
    Ask {
        tag: rc522::Card,
        writes: Vec<PageWrite>,
    },
    Write {
        tag: rc522::Card,
        writes: Vec<PageWrite>,
        next: usize,
    },
}

/// Does the next piece of work. `false` when there is nothing to do now.
pub fn step(now: u64) -> bool {
    let (reader, job) = {
        let mut st = STATE.borrow_mut();
        if matches!(st.job, Job::Ask { .. })
            || (matches!(st.job, Job::Poll) && !st.field.is_due(now))
        {
            return false;
        }
        let job = core::mem::replace(&mut st.job, Job::Poll);
        let Some(reader) = st.field.reader else {
            st.field.find(now);
            return false;
        };
        (reader, job)
    };
    let next = match job {
        Job::Poll => poll(&reader, now),
        Job::Read {
            tag,
            original,
            next,
        } => read_pages(&reader, tag, original, next),
        Job::Ask { .. } => return false,
        Job::Write { tag, writes, next } => write_next(&reader, tag, writes, next),
    };
    let next = next.unwrap_or_else(|(e, key)| {
        if matches!(e, rc522::Error::Bus | rc522::Error::Held) {
            STATE.borrow_mut().field.reader = None;
        } else {
            toast(key, ui::UI_ICON_ERROR);
        }
        redraw();
        Job::Poll
    });
    let idle = matches!(next, Job::Poll | Job::Ask { .. });
    if idle && reader.field(false).is_err() {
        STATE.borrow_mut().field.reader = None;
    }
    STATE.borrow_mut().job = next;
    !idle
}

/// Drops a card that is half read, because its page was left.
pub fn cancel_read() {
    let mut st = STATE.borrow_mut();
    if matches!(st.job, Job::Read { .. }) {
        st.job = Job::Poll;
        st.field.set_handled(false);
    }
}

/// An error and the key of its message.
type Step = Result<Job, (rc522::Error, &'static str)>;

fn unread(e: rc522::Error) -> (rc522::Error, &'static str) {
    match e {
        rc522::Error::Silent => (e, "tag_gone"),
        _ => (e, "read_failed"),
    }
}

fn poll(reader: &Reader, now: u64) -> Step {
    let found = STATE.borrow_mut().field.poll(reader, now);
    let Some(tag) = found.map_err(unread)? else {
        return Ok(Job::Poll);
    };
    // A tag at the edge of the field; the next poll tries again.
    let Ok((kind, facts)) = tagio::identify(reader, &tag) else {
        return Ok(Job::Poll);
    };
    STATE.borrow_mut().field.set_handled(true);
    let screen = STATE.borrow().screen;
    if let Screen::Write(id) = screen {
        return Ok(ask(reader, tag, kind, id));
    }
    let count = match kind.memory() {
        Some(memory) => usize::from(memory.units),
        None => PAGES_MAX,
    };
    if tag.sak != SAK_TYPE2 || count < USER_END {
        no_creature();
        return Ok(Job::Poll);
    }
    let original = Original::new(kind, tag.uid.clone(), facts, count);
    Ok(Job::Read {
        tag,
        original,
        next: 0,
    })
}

// --- Reading ----------------------------------------------------------------

fn read_pages(reader: &Reader, tag: rc522::Card, mut original: Original, mut next: usize) -> Step {
    // The pages end at PAGES_MAX.
    match reader.read(next as u8) {
        Ok(data) => {
            let pages = original.pages[next..].iter_mut();
            for (page, data) in pages.zip(data.as_chunks::<PAGE_LEN>().0) {
                *page = Some(*data);
            }
            next += data.len() / PAGE_LEN;
        }
        // Behind the memory of a tag of an unknown model.
        Err(rc522::Error::Refused) if original.kind == Kind::Type2 => {
            original.pages.truncate(next);
        }
        Err(rc522::Error::Refused) if next >= USER_END => {
            next += 1;
            // A refused command ends the session with the tag.
            if tagio::reselect(reader, &tag).is_err() {
                next = original.pages.len();
            }
        }
        // The card went away after its creature was read.
        Err(rc522::Error::Silent | rc522::Error::Garbled) if next >= USER_END => {
            next = original.pages.len();
        }
        Err(rc522::Error::Refused) => {
            no_creature();
            return Ok(Job::Poll);
        }
        Err(e) => return Err(unread(e)),
    }
    if let Some(Some(page)) = original.pages.get(CC_PAGE) {
        if Capability::parse(*page).is_none() {
            no_creature();
            return Ok(Job::Poll);
        }
    }
    if next < original.pages.len() {
        return Ok(Job::Read {
            tag,
            original,
            next,
        });
    }
    match original.area().map(|area| Card::from_tag(&area)) {
        Some(Ok(card)) => collect(card, original),
        Some(Err(Error::NotACreature)) | None => no_creature(),
        Some(Err(e)) => {
            log::error(TAG, &format!("card: {:?}", e));
            toast("broken_card", ui::UI_ICON_ERROR);
        }
    }
    Ok(Job::Poll)
}

fn no_creature() {
    toast("no_creature", ui::UI_ICON_INFO);
}

/// Adds the card to the journal, or counts one more scan.
fn collect(card: Card, original: Original) {
    let scanned = {
        let mut st = STATE.borrow_mut();
        st.journal
            .scan(&Flash, card, original, unix_time(), random_u64())
    };
    let (entry, found) = match scanned {
        Ok(scanned) => scanned,
        Err(e) => return save_failed(e),
    };
    let id = entry.id();
    {
        let mut st = STATE.borrow_mut();
        (st.found, st.found_ms) = (found, uptime_ms());
        let is_new = found == Found::New;
        st.reveal_ms = if is_new { uptime_ms() + SHAPE_MS } else { 0 };
        if is_new {
            st.search.clear();
        }
        st.current = Some(entry);
        st.sort_list();
    }
    show(Screen::Find(id));
}

// --- Writing ----------------------------------------------------------------

/// Asks before the tag gets the creature `id`. A tag that does not fit is
/// refused and the next one tried.
fn ask(reader: &Reader, tag: rc522::Card, kind: Kind, id: Id) -> Job {
    let (memory, is_original) = {
        let st = STATE.borrow();
        let Some(entry) = st.current.as_ref().filter(|e| e.id() == id) else {
            return Job::Poll;
        };
        let original = entry.original();
        let is_original = original.is_some_and(|o| o.uid == tag.uid);
        let Some(memory) = original.and_then(Original::area) else {
            return Job::Poll;
        };
        (memory, is_original)
    };
    let writes = match plan(reader, kind, &memory) {
        Ok(writes) => writes,
        Err(key) => {
            toast(key, ui::UI_ICON_ERROR);
            return Job::Poll;
        }
    };
    let key = if is_original {
        "ask_write_original"
    } else {
        "ask_write"
    };
    let ask = fill(tr_key(key), &[("tag", &Original::label(kind, &tag.uid))]);
    match ui::push_confirm(ask, ui::UI_ICON_ALERT, crate::app::ACTION_WRITE) {
        Ok(()) => Job::Ask { tag, writes },
        Err(e) => {
            log::error(TAG, &format!("confirm: {:?}", e));
            Job::Poll
        }
    }
}

/// The user pages to write, or the key of the reason why the tag does not fit.
fn plan(reader: &Reader, kind: Kind, memory: &[u8]) -> Result<Vec<PageWrite>, &'static str> {
    let writes = user_writes(kind, memory).map_err(|e| match e {
        image::Error::TooSmall { .. } => "too_small",
        _ => "wrong_kind",
    })?;
    let head = reader.read(CC_PAGE as u8).map_err(|e| unread(e).1)?;
    let page = head.first_chunk().ok_or("read_failed")?;
    match Capability::parse(*page) {
        None => Err("not_formatted"),
        Some(capability) if !capability.writable => Err("read_only"),
        Some(_) => Ok(writes),
    }
}

pub fn on_write_answer(confirmed: bool) {
    {
        let mut st = STATE.borrow_mut();
        st.job = match core::mem::replace(&mut st.job, Job::Poll) {
            Job::Ask { tag, writes } if confirmed => Job::Write {
                tag,
                writes,
                next: 0,
            },
            _ => Job::Poll,
        };
    }
    redraw();
}

fn write_next(reader: &Reader, tag: rc522::Card, writes: Vec<PageWrite>, next: usize) -> Step {
    let written = tagio::write_page(reader, &tag, &writes, next);
    if written.map_err(|e| (e, "write_failed"))? {
        return Ok(Job::Write {
            tag,
            writes,
            next: next + 1,
        });
    }
    let screen = STATE.borrow().screen;
    if let Screen::Write(id) = screen {
        show(Screen::Detail(id));
    }
    toast("written", ui::UI_ICON_SUCCESS);
    Ok(Job::Poll)
}
