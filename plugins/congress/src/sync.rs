//! \file
//! \brief Network sync of schedule and info: pure orchestration over a `Source`, plus the host entry point.

use crate::conference::{parse_list, Conference};
use crate::consts::{
    CONFERENCES_FILE_MAX, CONFERENCES_MAX_AGE_S, CONFERENCES_URL, DESC_MAX, EVENTS_MAX,
    FEED_OVERLAP, FEED_PART, FORECAST_SPAN_S, INFO_MAX_AGE_S, JSON_BODY_MAX, MASTO_ID_MAX,
    POSTS_MAX, SCHEDULE_MAX_AGE_S,
};
use crate::core::civil::{civil_from_days, Zone, SECS_PER_DAY, SECS_PER_HOUR, SECS_PER_MIN};
use crate::core::hash::{fnv1a64, FNV_SEED};
use crate::info::posts::{parse_statuses, split_account, Post};
use crate::info::weather::{merge_forecast, parse_current, Weather};
use crate::info::InfoCache;
use crate::net::{yield_now, Source, ERR_INCOMPLETE};
use crate::schedule::ical::{IcalEvent, IcalParser};
use crate::schedule::model::{event_key, Schedule, ScheduleBuilder, F_PERSONAL};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::Error;

const HTTP_REQUEST_TIMEOUT: u16 = 408;
const HTTP_TOO_MANY_REQUESTS: u16 = 429;
const HTTP_PARTIAL_CONTENT: u16 = 206;
const HTTP_RANGE_NOT_SATISFIABLE: u16 = 416;
const ICAL_ACCEPT: (&str, &str) = ("Accept", "text/calendar");
const JSON_HEADERS: [(&str, &str); 1] = [("Accept", "application/json")];
const BRIGHTSKY: &str = "https://api.brightsky.dev";

/// \brief Why a sync step failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncError {
    /// The server answered with a non-2xx status.
    Http(u16),
    /// Connection failure, unusable response or invalid configuration.
    Network,
    /// The body ended before the announced length or before the end of the feed, or the feed changed between two
    /// parts.
    Incomplete,
    /// The feed exceeds the host's limit and the server does not deliver it in parts.
    TooLarge,
    /// The address answers with something other than a calendar.
    NotCalendar,
    /// The calendar has no event with a time.
    NoEvents,
    /// No clock, which the info sync needs.
    NoClock,
    /// Writing a setting or the info cache failed.
    Storage,
    /// There is no room to store the schedule; it stays in memory only.
    NoRoom,
    /// There is no room to store the descriptions.
    NoRoomForDescriptions,
    /// The connection is too slow: a request ran out of time.
    Timeout,
    /// The schedule was saved without the events of a feed that failed.
    Partial,
}

/// \brief What a sync run has to refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncPlan {
    pub schedule: bool,
    pub info: bool,
    /// The list of known conferences.
    pub conferences: bool,
}

/// \brief Refresh what is missing or older than its maximum age; a manual sync refreshes everything.
pub fn plan(
    now: Option<i64>,
    schedule_at: Option<i64>,
    info_at: Option<i64>,
    manual: bool,
) -> SyncPlan {
    let stale = |at: Option<i64>, max_age: u64| match (now, at) {
        (Some(now), Some(at)) => !(0..=max_age as i64).contains(&(now - at)),
        _ => true,
    };
    SyncPlan {
        schedule: manual || stale(schedule_at, SCHEDULE_MAX_AGE_S),
        info: manual || stale(info_at, INFO_MAX_AGE_S),
        conferences: false,
    }
}

/// \brief Whether the conference list may be requested again; `asked_at` is the last answered request.
pub fn conferences_due(now: Option<i64>, asked_at: Option<i64>) -> bool {
    match (now, asked_at) {
        (Some(now), Some(at)) => !(0..CONFERENCES_MAX_AGE_S).contains(&(now - at)),
        _ => true,
    }
}

/// \brief Stream `url` into `on_chunk`; only a 2xx body is delivered, and its status returned.
async fn stream(
    src: &mut impl Source,
    url: &str,
    headers: &[(&str, &str)],
    on_chunk: &mut dyn FnMut(&[u8]),
) -> Result<u16, SyncError> {
    let status = src
        .stream(url, headers, &mut |c| {
            on_chunk(c);
            Ok(())
        })
        .await;
    match status {
        Ok(status) if (200..300).contains(&status) => Ok(status),
        Ok(status) => Err(SyncError::Http(status)),
        Err(Error::Other(ERR_INCOMPLETE)) => Err(SyncError::Incomplete),
        Err(Error::NoMemory) => Err(SyncError::TooLarge),
        Err(Error::Timeout) => Err(SyncError::Timeout),
        Err(_) => Err(SyncError::Network),
    }
}

/// \brief Everything `run_schedule` needs besides the source.
#[derive(Debug, Clone)]
pub struct ScheduleInput {
    /// `Conference::tag` of the conference.
    pub source: u64,
    pub zone: Zone,
    /// Feeds of the conference, the main programme first.
    pub feeds: Vec<String>,
    /// Flags every event of `feeds` gets.
    pub flags: u8,
    pub hub_fav_url: Option<String>,
    pub extra_url: Option<String>,
    pub prev: Previous,
}

/// \brief What the cache holds for the conference that is synced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Previous {
    /// Hash of a complete schedule, else 0.
    pub hash: u64,
    /// Events of a partial schedule, else 0.
    pub partial_events: usize,
}

impl Previous {
    pub fn of(cached: Option<&Schedule>) -> Self {
        match cached {
            Some(s) if s.partial => Self {
                hash: 0,
                partial_events: s.events.len(),
            },
            Some(s) => Self {
                hash: s.src_hash,
                partial_events: 0,
            },
            None => Self::default(),
        }
    }
}

/// \brief Result of a schedule sync.
#[derive(Debug)]
pub enum ScheduleOutcome {
    /// The schedule and its description buckets; `changed` tells whether the cache holds another one.
    Loaded {
        schedule: Schedule,
        buckets: Vec<Vec<u8>>,
        changed: bool,
    },
    Failed(SyncError),
}

/// \brief Checks that a part of a feed starts with the bytes the part before ended with.
#[derive(Default)]
struct Joint {
    /// Last bytes of the part before, at most `FEED_OVERLAP`.
    tail: Vec<u8>,
    checked: usize,
    changed: bool,
}

impl Joint {
    /// \brief The bytes of `chunk` that follow the repeated ones; none once a difference was seen.
    fn new_bytes<'a>(&mut self, chunk: &'a [u8]) -> &'a [u8] {
        let old = &self.tail[self.checked..];
        let n = old.len().min(chunk.len());
        self.changed |= old[..n] != chunk[..n];
        self.checked += n;
        if self.changed {
            &[]
        } else {
            &chunk[n..]
        }
    }

    /// \brief Remember the last bytes of what was read.
    fn keep(&mut self, chunk: &[u8]) {
        let from = chunk.len().saturating_sub(FEED_OVERLAP);
        self.tail.extend_from_slice(&chunk[from..]);
        let excess = self.tail.len().saturating_sub(FEED_OVERLAP);
        self.tail.drain(..excess);
    }
}

/// \brief Parse the feed at `url` into `on_event`; the URL and the lines that are read go into `hash`. A server that
///        supports ranges delivers it in parts of `FEED_PART`, any other one whole.
/// \return The UTC offset of the time zone the calendar defines.
async fn read_feed(
    src: &mut impl Source,
    url: &str,
    zone: Zone,
    hash: &mut u64,
    on_event: &mut dyn FnMut(IcalEvent),
) -> Result<Option<i32>, SyncError> {
    let mut parser = IcalParser::new(DESC_MAX, zone, fnv1a64(*hash, url.as_bytes()));
    let mut tail = Vec::new();
    let mut from = 0;
    let read = loop {
        let mut joint = Joint {
            tail: core::mem::take(&mut tail),
            ..Joint::default()
        };
        let mut next = Joint::default();
        let mut got = 0;
        let range = format!("bytes={from}-{}", from + FEED_PART - 1);
        let headers = [ICAL_ACCEPT, ("Range", range.as_str())];
        let status = stream(src, url, &headers, &mut |c| {
            got += c.len();
            next.keep(c);
            parser.feed(joint.new_bytes(c), &mut *on_event);
        })
        .await;
        match status {
            Err(SyncError::Http(HTTP_RANGE_NOT_SATISFIABLE)) if from > 0 => break Ok(()),
            Err(e) => break Err(e),
            Ok(_) if joint.changed => break Err(SyncError::Incomplete),
            Ok(HTTP_PARTIAL_CONTENT) if got == FEED_PART => {
                from += FEED_PART - FEED_OVERLAP;
                tail = next.tail;
            }
            Ok(_) => break Ok(()),
        }
    };
    parser.finish(on_event);
    *hash = parser.hash();
    read?;
    if parser.complete() {
        Ok(parser.offset_s())
    } else if parser.calendar_seen() {
        Err(SyncError::Incomplete)
    } else {
        Err(SyncError::NotCalendar)
    }
}

/// \brief Statuses that signal a passing condition instead of a feed that is gone.
fn transient_status(status: u16) -> bool {
    status >= 500 || matches!(status, HTTP_REQUEST_TIMEOUT | HTTP_TOO_MANY_REQUESTS)
}

/// \brief Read an optional feed into `on_event`. A feed without URL, or one gone (4xx) or failing while there is no
/// complete cache, is skipped and hashes as an empty body; any other failure aborts the sync. With `strict` and a
/// complete cache, a 4xx aborts as well. `failed` takes the error of a skipped feed that is not gone.
/// \return `Ok(true)` when the feed was read, `Ok(false)` when it is skipped: the caller then drops what
///         `on_event` received.
async fn read_optional(
    src: &mut impl Source,
    url: Option<&str>,
    zone: Zone,
    hash: &mut u64,
    (has_cache, strict): (bool, bool),
    failed: &mut Option<SyncError>,
    on_event: &mut dyn FnMut(IcalEvent),
) -> Result<bool, SyncError> {
    let Some(url) = url else {
        return Ok(false);
    };
    let start = *hash;
    match read_feed(src, url, zone, hash, on_event).await {
        Ok(_) => Ok(true),
        Err(SyncError::Http(status)) if !transient_status(status) && !(strict && has_cache) => {
            *hash = fnv1a64(start, url.as_bytes());
            Ok(false)
        }
        Err(e) if has_cache => Err(e),
        Err(e) => {
            *failed = failed.or(Some(e));
            *hash = fnv1a64(start, url.as_bytes());
            Ok(false)
        }
    }
}

/// \brief Fetch the feeds of the conference, the hub favorites feed and the extra feed and build the schedule.
///
/// Every feed is parsed while it streams. The schedule counts as unchanged when the hash over conference, zone and
/// all feeds (each prefixed by its URL) equals the previous one. At most `EVENTS_MAX` hub favorites are kept. A
/// skipped extra feed whose events already displaced public events fails the sync with `Incomplete`.
///
/// Without a complete cache a failed feed leaves a partial schedule of everything received; feeds after a lost
/// connection are not requested. A partial schedule with fewer events than the cached one fails the sync.
pub async fn run_schedule(src: &mut impl Source, input: &ScheduleInput) -> ScheduleOutcome {
    let zone = input.zone;
    let mut hash = fnv1a64(FNV_SEED, &input.source.to_le_bytes());
    hash = fnv1a64(hash, &zone.offset_s.to_le_bytes());
    hash = fnv1a64(hash, &[zone.cutoff_h]);
    let mut builder = ScheduleBuilder::new(input.source);
    let mut count = 0usize;
    let has_cache = input.prev.hash != 0;
    let mut failed = None;
    let mut calendar_offset_s = None;
    for url in &input.feeds {
        let feed = read_feed(src, url, zone, &mut hash, &mut |e| {
            count += 1;
            builder.add(e, input.flags);
        })
        .await;
        match feed {
            Ok(offset_s) => calendar_offset_s = calendar_offset_s.or(offset_s),
            Err(e) if has_cache => return ScheduleOutcome::Failed(e),
            Err(e) => {
                failed = failed.or(Some(e));
                if e == SyncError::Network {
                    break;
                }
            }
        }
    }
    if count == 0 {
        return ScheduleOutcome::Failed(failed.unwrap_or(SyncError::NoEvents));
    }
    let mut fav_keys = Vec::new();
    let favs = input.hub_fav_url.as_deref();
    match read_optional(
        src,
        favs,
        zone,
        &mut hash,
        (has_cache, false),
        &mut failed,
        &mut |e| {
            if fav_keys.len() < EVENTS_MAX {
                fav_keys.push(event_key(&e.uid, &e.summary, e.start));
            }
        },
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => fav_keys.clear(),
        Err(e) => return ScheduleOutcome::Failed(e),
    }
    let extra = input.extra_url.as_deref();
    let public_dropped = builder.dropped_public();
    match read_optional(
        src,
        extra,
        zone,
        &mut hash,
        (has_cache, true),
        &mut failed,
        &mut |e| builder.add(e, F_PERSONAL),
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => {
            builder.discard_personal();
            if builder.dropped_public() > public_dropped {
                return ScheduleOutcome::Failed(SyncError::Incomplete);
            }
        }
        Err(e) => return ScheduleOutcome::Failed(e),
    }
    yield_now().await;
    builder.mark_hub_favorites(&fav_keys);
    builder.prune();
    yield_now().await;
    let (mut schedule, buckets) = builder.finish(hash);
    schedule.offset_s = calendar_offset_s;
    if let Some(e) = failed {
        if schedule.events.len() < input.prev.partial_events {
            return ScheduleOutcome::Failed(e);
        }
        schedule.partial = true;
    }
    ScheduleOutcome::Loaded {
        schedule,
        buckets,
        changed: hash != input.prev.hash,
    }
}

/// \brief Load the list of known conferences.
/// \return The file and its entries; `None` when the server has no usable list.
pub async fn fetch_conferences(
    src: &mut impl Source,
) -> Result<Option<(Vec<u8>, Vec<Conference>)>, SyncError> {
    let body = match fetch_body(src, CONFERENCES_URL, CONFERENCES_FILE_MAX + 1).await {
        Err(SyncError::Http(_)) => return Ok(None),
        body => body?,
    };
    Ok(parse_list(&body)
        .filter(|_| body.len() <= CONFERENCES_FILE_MAX)
        .map(|list| (body, list)))
}

/// \brief Everything `run_info` needs besides the source.
#[derive(Debug, Clone)]
pub struct InfoInput {
    pub lat: String,
    pub lon: String,
    pub account: String,
    pub masto_id: Option<String>,
    pub now: i64,
}

/// \brief `YYYY-MM-DDTHH:MM:SSZ` for a Unix time.
fn iso_utc(t: i64) -> String {
    let (y, m, d) = civil_from_days(t.div_euclid(SECS_PER_DAY));
    let sod = t.rem_euclid(SECS_PER_DAY);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        sod / SECS_PER_HOUR,
        sod % SECS_PER_HOUR / SECS_PER_MIN,
        sod % SECS_PER_MIN
    )
}

/// \brief Non-empty text of letters, digits, `.`, `-` and `_`, safe inside a URL component.
fn plain(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn valid_masto_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MASTO_ID_MAX && id.bytes().all(|b| b.is_ascii_digit())
}

/// \brief Body of a 2xx response, cut at `max` bytes.
async fn fetch_body(src: &mut impl Source, url: &str, max: usize) -> Result<Vec<u8>, SyncError> {
    let mut body = Vec::new();
    stream(src, url, &JSON_HEADERS, &mut |c| {
        let room = max.saturating_sub(body.len());
        body.extend_from_slice(&c[..c.len().min(room)]);
    })
    .await?;
    Ok(body)
}

async fn fetch_weather(src: &mut impl Source, i: &InfoInput) -> Result<Weather, SyncError> {
    if !plain(&i.lat) || !plain(&i.lon) {
        return Err(SyncError::Network);
    }
    let pos = format!("lat={}&lon={}", i.lat, i.lon);
    let body = fetch_body(
        src,
        &format!("{BRIGHTSKY}/current_weather?{pos}"),
        JSON_BODY_MAX,
    )
    .await?;
    let mut weather = parse_current(&body).ok_or(SyncError::Network)?;
    let url = format!(
        "{BRIGHTSKY}/weather?{pos}&date={}&last_date={}",
        iso_utc(i.now),
        iso_utc(i.now + FORECAST_SPAN_S)
    );
    if let Ok(body) = fetch_body(src, &url, JSON_BODY_MAX).await {
        merge_forecast(&mut weather, &body);
    }
    Ok(weather)
}

#[derive(serde::Deserialize)]
struct Account {
    id: String,
}

fn parse_account_id(json: &[u8]) -> Option<String> {
    let id = serde_json::from_slice::<Account>(json).ok()?.id;
    valid_masto_id(&id).then_some(id)
}

/// \brief Latest posts; resolves `id` with an account lookup when it is unknown.
async fn fetch_posts(
    src: &mut impl Source,
    i: &InfoInput,
    id: &mut Option<String>,
) -> Result<Vec<Post>, SyncError> {
    let (user, host) = split_account(&i.account)
        .filter(|(u, h)| plain(u) && plain(h))
        .ok_or(SyncError::Network)?;
    if id.is_none() {
        let body = fetch_body(
            src,
            &format!("https://{host}/api/v1/accounts/lookup?acct={user}"),
            JSON_BODY_MAX,
        )
        .await?;
        *id = Some(parse_account_id(&body).ok_or(SyncError::Network)?);
    }
    let Some(account_id) = id.as_deref() else {
        return Err(SyncError::Network);
    };
    let url = format!(
        "https://{host}/api/v1/accounts/{account_id}/statuses?limit={POSTS_MAX}&exclude_replies=true&exclude_reblogs=true"
    );
    match fetch_body(src, &url, JSON_BODY_MAX).await {
        Ok(body) => Ok(parse_statuses(&body)),
        Err(e) => {
            if e == SyncError::Http(404) {
                *id = None;
            }
            Err(e)
        }
    }
}

/// \brief Fetch weather and posts; fails only when both fail, a failed section stays empty.
pub async fn run_info(src: &mut impl Source, input: &InfoInput) -> Result<InfoCache, SyncError> {
    let mut masto_id = input.masto_id.clone().filter(|id| valid_masto_id(id));
    let weather = fetch_weather(src, input).await;
    let posts = fetch_posts(src, input, &mut masto_id).await;
    if let (Err(e), Err(_)) = (&weather, &posts) {
        return Err(*e);
    }
    Ok(InfoCache {
        fetched_at: input.now,
        weather: weather.ok(),
        posts: posts.unwrap_or_default(),
        masto_id,
        account: input.account.clone(),
    })
}

/// \brief The cached account id, only when it was resolved for `account`.
pub fn usable_masto_id(
    prev: Option<&InfoCache>,
    resolved_for: Option<&str>,
    account: &str,
) -> Option<String> {
    prev.and_then(|p| p.masto_id.clone())
        .filter(|_| resolved_for == Some(account))
}

/// \brief Fill sections that failed to refresh from the previous cache; posts only when it belongs to the same account.
pub fn carry_over(info: &mut InfoCache, prev: &InfoCache, same_account: bool) {
    if info.weather.is_none() {
        info.weather = prev.weather.clone();
    }
    if info.posts.is_empty() && same_account {
        info.posts = prev.posts.clone();
    }
}

/// \brief Schedule a sync leaves in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub schedule: Schedule,
    /// Description buckets the volume had no room for.
    pub buckets: Vec<Vec<u8>>,
}

/// \brief Outcome of `sync_now` and `adjust_alarms`; a section is `None` when the plan did not ask for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// `Ok(true)` when the schedule was replaced.
    pub schedule: Option<Result<bool, SyncError>>,
    /// The schedule of a successful sync.
    pub loaded: Option<Loaded>,
    /// The list of known conferences, when it was loaded.
    pub conferences: Option<Vec<Conference>>,
    /// The synced conference with its new address, when the list changed it.
    pub moved: Option<Conference>,
    pub info: Option<Result<(), SyncError>>,
    /// The schedule was replaced by a partial one.
    pub schedule_partial: bool,
    pub alarms_moved: u16,
    pub alarms_removed: u16,
    /// Failure to store the schedule, its timestamp or the alarm book.
    pub schedule_warning: Option<SyncError>,
}

#[cfg(target_arch = "wasm32")]
mod host {
    use super::*;
    use crate::cache;
    use crate::consts::{
        DEFAULT_LAT, DEFAULT_LON, DEFAULT_MASTO, NVS_CONF, NVS_CONF_AT, NVS_LAT, NVS_LON,
        NVS_MASTO, NVS_MASTO_FOR, NVS_NO_ROOM, NVS_SCHED_AT, RMEM_EXTRA, RMEM_HUBFAV,
    };
    use crate::i18n::Tr;
    use crate::mine::alarms::{after_sync, AlarmBook};
    use crate::mine::alarms_host::apply;
    use crate::net::fetch::HttpSource;
    use crate::prefs::{self, rmem_text, setting};
    use crate::schedule::model::F_OFFICIAL;
    use alloc::rc::Rc;
    use cdc_badge_plugin::{nvs, time, wifi};
    use core::cell::{Cell, RefCell};

    /// \brief What a sync works on.
    pub struct SyncJobInput {
        pub plan: SyncPlan,
        pub conference: Conference,
        pub main_only: bool,
        pub prev: Previous,
        pub wifi_timeout_ms: u32,
    }

    /// \brief Move or remove the alarms of `book` to match `schedule` after a schedule sync and store the book under
    ///        `key`. With `keep_missing` an alarm outlives an event that was not loaded.
    pub fn adjust_alarms(
        (key, book): (&str, &mut AlarmBook),
        schedule: &Schedule,
        keep_missing: bool,
        (tr, offset_s): (&dyn Tr, i32),
        report: &mut SyncReport,
    ) -> Result<(), SyncError> {
        let before = book.to_blob();
        let changes = after_sync(book, schedule, keep_missing, time::unix_time());
        let (moved, removed) = apply(book, &changes, schedule, tr, offset_s);
        report.alarms_moved = moved;
        report.alarms_removed = removed;
        let after = book.to_blob();
        if after == before {
            return Ok(());
        }
        nvs::set_blob(key, &after).map_err(|_| SyncError::Storage)
    }

    /// \brief Store a changed schedule; what finds no room stays in the returned buckets.
    async fn store(
        s: &Schedule,
        buckets: Vec<Vec<u8>>,
        report: &mut SyncReport,
    ) -> Result<Vec<Vec<u8>>, SyncError> {
        if s.partial {
            prefs::erase(NVS_SCHED_AT).map_err(|_| SyncError::Storage)?;
        }
        let kept = cache::save_schedule(s, &buckets).await;
        report.schedule_warning = match kept {
            cache::Kept::All => None,
            cache::Kept::WithoutDescriptions => Some(SyncError::NoRoomForDescriptions),
            cache::Kept::Nothing => Some(SyncError::NoRoom),
        };
        match kept {
            cache::Kept::Nothing => nvs::set_u32(NVS_NO_ROOM, 1),
            _ => prefs::erase(NVS_NO_ROOM),
        }
        .map_err(|_| SyncError::Storage)?;
        Ok(match kept {
            cache::Kept::All => Vec::new(),
            _ => buckets,
        })
    }

    async fn sync_schedule(
        src: &mut HttpSource,
        input: &SyncJobInput,
        report: &mut SyncReport,
    ) -> Result<bool, SyncError> {
        let conference = &input.conference;
        let congress = conference.is_congress();
        let schedule_input = ScheduleInput {
            source: conference.tag(),
            zone: conference.zone(None, time::timezone_offset()),
            feeds: conference.feeds(input.main_only),
            flags: if congress { 0 } else { F_OFFICIAL },
            hub_fav_url: rmem_text(RMEM_HUBFAV).filter(|_| congress),
            extra_url: rmem_text(RMEM_EXTRA).filter(|_| congress),
            prev: input.prev,
        };
        let (schedule, buckets, changed) = match run_schedule(src, &schedule_input).await {
            ScheduleOutcome::Failed(e) => return Err(e),
            ScheduleOutcome::Loaded {
                schedule,
                buckets,
                changed,
            } => (schedule, buckets, changed),
        };
        let buckets = if changed {
            store(&schedule, buckets, report).await?
        } else {
            Vec::new()
        };
        report.schedule_partial = schedule.partial;
        let stored = report.schedule_warning != Some(SyncError::NoRoom);
        if stored && !schedule.partial && time::is_time_set() {
            let warning = cache::set_schedule_at(time::unix_time())
                .err()
                .map(|_| SyncError::Storage);
            report.schedule_warning = report.schedule_warning.or(warning);
        }
        report.loaded = Some(Loaded { schedule, buckets });
        Ok(changed)
    }

    /// \brief Load and store the conference list and take over what it changes about `conference`. Without an
    ///        answer the stored list stays; that is no error.
    async fn sync_conferences(
        src: &mut HttpSource,
        conference: &Conference,
        report: &mut SyncReport,
    ) {
        let Ok(list) = fetch_conferences(src).await else {
            return;
        };
        if let Ok(now) = u32::try_from(time::unix_time()) {
            if time::is_time_set() {
                prefs::warn_err(NVS_CONF_AT, nvs::set_u32(NVS_CONF_AT, now));
            }
        }
        let Some((file, list)) = list else {
            return;
        };
        cache::save_conferences(&file);
        if let Some(new) = list.iter().find(|c| conference.same_as(c)) {
            if new != conference {
                prefs::warn_err(NVS_CONF, nvs::set_blob(NVS_CONF, &new.to_json()));
                if new.url() != conference.url() {
                    report.moved = Some(new.clone());
                }
            }
        }
        report.conferences = Some(list);
    }

    async fn sync_info(src: &mut HttpSource) -> Result<(), SyncError> {
        if !time::is_time_set() {
            return Err(SyncError::NoClock);
        }
        let prev = cache::load_info();
        let account = setting(NVS_MASTO, DEFAULT_MASTO);
        let resolved_for = prefs::get_str(NVS_MASTO_FOR);
        let input = InfoInput {
            lat: setting(NVS_LAT, DEFAULT_LAT),
            lon: setting(NVS_LON, DEFAULT_LON),
            masto_id: usable_masto_id(prev.as_ref(), resolved_for.as_deref(), &account),
            account,
            now: time::unix_time(),
        };
        let mut info = run_info(src, &input).await?;
        if let Some(prev) = &prev {
            carry_over(
                &mut info,
                prev,
                resolved_for.as_deref() == Some(&input.account),
            );
        }
        cache::save_info(&info).map_err(|_| SyncError::Storage)?;
        match &info.masto_id {
            Some(_) => nvs::set_str(NVS_MASTO_FOR, &input.account),
            None => prefs::erase(NVS_MASTO_FOR),
        }
        .map_err(|_| SyncError::Storage)
    }

    /// \brief Progress a running sync shares with its owner.
    #[derive(Default)]
    pub struct Progress {
        /// Response body bytes received so far.
        pub received: Rc<Cell<usize>>,
        /// Report of the schedule while the rest of the sync still runs.
        pub schedule: RefCell<Option<SyncReport>>,
    }

    /// \brief Run the planned syncs over one WiFi session, the schedule first, and save what they fetched. When more
    ///        follows the schedule, its report goes to `progress` at once. The alarms are left to `adjust_alarms`. Every request runs in steps of its own:
    ///        drive the future with `net::step` and drop it to cancel the sync.
    pub async fn sync_now(input: SyncJobInput, progress: Rc<Progress>) -> SyncReport {
        let mut report = SyncReport::default();
        let plan = input.plan;
        if !plan.schedule && !plan.info && !plan.conferences {
            return report;
        }
        let Ok(_wifi) = wifi::Hold::request(input.wifi_timeout_ms) else {
            report.schedule = plan.schedule.then_some(Err(SyncError::Network));
            report.info = plan.info.then_some(Err(SyncError::Network));
            return report;
        };
        let mut src = HttpSource {
            received: progress.received.clone(),
        };
        if plan.schedule {
            report.schedule = Some(sync_schedule(&mut src, &input, &mut report).await);
            if plan.info || plan.conferences {
                *progress.schedule.borrow_mut() = Some(core::mem::take(&mut report));
                yield_now().await;
            }
        }
        if plan.conferences {
            sync_conferences(&mut src, &input.conference, &mut report).await;
        }
        if plan.info {
            report.info = Some(sync_info(&mut src).await);
        }
        report
    }
}

#[cfg(target_arch = "wasm32")]
pub use host::{adjust_alarms, sync_now, Progress, SyncJobInput};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conference::Conference;
    use crate::consts::{INFO_MAX_AGE_S, SCHEDULE_MAX_AGE_S};
    use crate::net::{step, yield_now, Source};
    use crate::schedule::model::{F_HUB_FAV, F_PERSONAL};
    use alloc::string::{String, ToString};
    use alloc::vec::Vec;
    use cdc_badge_plugin::http::BODY_MAX;
    use cdc_badge_plugin::{Error, Result};

    const CHUNK: usize = 700;
    const ZONE: Zone = Zone {
        offset_s: 3600,
        cutoff_h: 6,
    };
    const NOW: i64 = 1_798_466_280;

    fn feed(n: usize, uid_prefix: &str) -> String {
        let mut s = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n");
        for i in 0..n {
            s += &format!(
                "BEGIN:VEVENT\r\nUID:{uid_prefix}{i}\r\nSUMMARY:Talk {i}\r\nDTSTART:20261227T{:02}0000Z\r\nDTEND:20261227T{:02}3000Z\r\nLOCATION:Saal 1\r\nCATEGORIES:official\r\nDESCRIPTION:Some description of talk {i}\r\nEND:VEVENT\r\n",
                10 + i % 10,
                10 + i % 10
            );
        }
        s + "END:VCALENDAR\r\n"
    }

    enum Reply {
        Body(String),
        /// Served in the requested ranges; a later part comes from the second body.
        Ranged(String, String),
        Status(u16),
        Fail,
        DropAfter(String, usize),
        Truncated(String, usize),
        Incomplete,
    }

    struct Fake {
        routes: Vec<(String, Reply)>,
        requested: Vec<String>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                routes: Vec::new(),
                requested: Vec::new(),
            }
        }
        fn with(mut self, part: &str, r: Reply) -> Self {
            self.routes.insert(0, (part.to_string(), r));
            self
        }
        fn ok(body: String) -> Self {
            Self::new().with("pub", Reply::Body(body))
        }
        fn status(code: u16) -> Self {
            Self::new().with("pub", Reply::Status(code))
        }
        fn drop_after(body: String, n: usize) -> Self {
            Self::new().with("pub", Reply::DropAfter(body, n))
        }
        fn info() -> Self {
            Self::new()
                .with("current_weather", Reply::Body(CURRENT.into()))
                .with("brightsky.dev/weather", Reply::Body(HOURLY.into()))
                .with(
                    "accounts/lookup",
                    Reply::Body(r#"{"id":"111932","username":"c3infodesk"}"#.into()),
                )
                .with("/statuses", Reply::Body(STATUSES.into()))
        }
        fn requested(&self, part: &str) -> bool {
            self.requested.iter().any(|u| u.contains(part))
        }
    }

    /// \brief Deliver `body` up to `limit` in `CHUNK` pieces, one step each.
    async fn pieces(
        body: &str,
        limit: usize,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        for c in body.as_bytes()[..limit.min(body.len())].chunks(CHUNK) {
            yield_now().await;
            on_chunk(c)?;
        }
        Ok(())
    }

    /// \brief Step `job` to its end.
    fn block_on<F: core::future::Future>(job: F) -> F::Output {
        let mut job = core::pin::pin!(job);
        loop {
            if let core::task::Poll::Ready(out) = step(job.as_mut()) {
                return out;
            }
        }
    }

    fn run_schedule(src: &mut Fake, input: &ScheduleInput) -> ScheduleOutcome {
        block_on(super::run_schedule(src, input))
    }

    fn unchanged(o: &ScheduleOutcome) -> bool {
        matches!(o, ScheduleOutcome::Loaded { changed: false, .. })
    }

    fn run_info(src: &mut Fake, input: &InfoInput) -> core::result::Result<InfoCache, SyncError> {
        block_on(super::run_info(src, input))
    }

    impl Source for Fake {
        async fn stream(
            &mut self,
            url: &str,
            headers: &[(&str, &str)],
            on_chunk: &mut dyn FnMut(&[u8]) -> Result<()>,
        ) -> Result<u16> {
            self.requested.push(url.to_string());
            let Some((_, r)) = self.routes.iter().find(|(p, _)| url.contains(p.as_str())) else {
                return Ok(404);
            };
            match r {
                Reply::Ranged(first, later) => {
                    let range = headers.iter().find(|(k, _)| *k == "Range").unwrap().1;
                    let (from, to) = range["bytes=".len()..].split_once('-').unwrap();
                    let (from, to): (usize, usize) = (from.parse().unwrap(), to.parse().unwrap());
                    let body = if from == 0 { first } else { later };
                    if from >= body.len() {
                        return Ok(416);
                    }
                    let part = &body[from..body.len().min(to + 1)];
                    pieces(part, usize::MAX, on_chunk).await.map(|()| 206)
                }
                Reply::Body(b) if b.len() > BODY_MAX => {
                    pieces(b, BODY_MAX, on_chunk).await?;
                    Err(Error::NoMemory)
                }
                Reply::Body(b) => pieces(b, usize::MAX, on_chunk).await.map(|()| 200),
                Reply::Status(s) => Ok(*s),
                Reply::Fail => Err(Error::Generic),
                Reply::Incomplete => Err(Error::Other(crate::net::ERR_INCOMPLETE)),
                Reply::Truncated(b, n) => pieces(b, *n, on_chunk).await.map(|()| 200),
                Reply::DropAfter(b, n) => {
                    pieces(b, *n, on_chunk).await?;
                    Err(Error::Timeout)
                }
            }
        }
    }

    const CURRENT: &str = r#"{"weather":{"temperature":3.1,"icon":"rain","wind_speed_10":22.3}}"#;
    const HOURLY: &str = r#"{"weather":[{"temperature":2.4},{"temperature":4.96}]}"#;
    const STATUSES: &str = r#"[{"id":"1","created_at":"2026-12-28T13:58:00.000Z","content":"<p>Hi</p>","media_attachments":[]}]"#;

    fn input(prev_hash: u64) -> ScheduleInput {
        ScheduleInput {
            source: 7,
            zone: ZONE,
            feeds: vec!["https://x/pub".into()],
            flags: 0,
            hub_fav_url: None,
            extra_url: None,
            prev: Previous {
                hash: prev_hash,
                partial_events: 0,
            },
        }
    }

    fn input_fav(prev_hash: u64) -> ScheduleInput {
        ScheduleInput {
            hub_fav_url: Some("https://x/fav".into()),
            ..input(prev_hash)
        }
    }

    fn info_input(id: Option<String>) -> InfoInput {
        InfoInput {
            lat: "53.5634".into(),
            lon: "9.9846".into(),
            account: "c3infodesk@chaos.social".into(),
            masto_id: id,
            now: NOW,
        }
    }

    #[test]
    fn updated_then_unchanged() {
        let mut f = Fake::ok(feed(40, "a"));
        let h = match run_schedule(&mut f, &input(0)) {
            ScheduleOutcome::Loaded { schedule: s, .. } => {
                assert_eq!(s.events.len(), 40);
                s.src_hash
            }
            _ => panic!(),
        };
        assert!(unchanged(&run_schedule(&mut f, &input(h))));
    }

    /// \brief The hub: the whole feed exceeds the host's body limit, every kind on its own fits.
    fn large_hub() -> Fake {
        let whole = feed(8000, "a");
        assert!(whole.len() > BODY_MAX);
        Fake::new()
            .with("/ical/events/", Reply::Body(whole))
            .with("kind=official", Reply::Body(feed(3, "o")))
            .with("kind=assembly", Reply::Body(feed(4, "s")))
            .with("kind=sos", Reply::Body(feed(5, "w")))
            .with("kind=lightning", Reply::Body(feed(0, "l")))
    }

    fn default_input() -> ScheduleInput {
        ScheduleInput {
            feeds: Conference::default().feeds(false),
            ..input(0)
        }
    }

    #[test]
    fn default_source_loads_a_hub_feed_above_the_body_limit() {
        match run_schedule(&mut large_hub(), &default_input()) {
            ScheduleOutcome::Loaded { schedule: s, .. } => assert_eq!(s.events.len(), 12),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn one_failed_kind_keeps_a_complete_cache() {
        let mut hub = large_hub().with("kind=sos", Reply::Status(503));
        assert!(matches!(
            run_schedule(&mut hub, &cached_input(1)),
            ScheduleOutcome::Failed(SyncError::Http(503))
        ));
        assert!(!hub.requested("kind=lightning"));
    }

    fn cached_input(prev_hash: u64) -> ScheduleInput {
        ScheduleInput {
            prev: Previous {
                hash: prev_hash,
                partial_events: 0,
            },
            ..default_input()
        }
    }

    /// \brief The hub over a slow link: `assembly` is cut by the request deadline.
    fn slow_hub() -> Fake {
        let body = feed(4, "s");
        let cut = body.find("UID:s2").unwrap();
        large_hub().with("kind=assembly", Reply::DropAfter(body, cut))
    }

    fn updated(hub: &mut Fake, input: &ScheduleInput) -> Schedule {
        match run_schedule(hub, input) {
            ScheduleOutcome::Loaded { schedule: s, .. } => s,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn slow_kind_leaves_a_partial_schedule() {
        let s = updated(&mut slow_hub(), &default_input());
        assert!(s.partial);
        assert_eq!(s.events.len(), 3 + 2 + 5);
        assert!(!updated(&mut large_hub(), &default_input()).partial);
    }

    #[test]
    fn partial_schedule_never_replaces_a_complete_one() {
        assert!(matches!(
            run_schedule(&mut slow_hub(), &cached_input(1)),
            ScheduleOutcome::Failed(SyncError::Timeout)
        ));
    }

    #[test]
    fn partial_schedule_is_replaced_by_a_complete_or_larger_one() {
        let first = updated(&mut slow_hub(), &default_input());
        let after = |events: usize| ScheduleInput {
            prev: Previous {
                hash: 0,
                partial_events: events,
            },
            ..default_input()
        };
        assert_eq!(
            Previous::of(Some(&first)),
            Previous {
                hash: 0,
                partial_events: 10
            }
        );
        assert!(updated(&mut slow_hub(), &after(10)).partial);
        assert!(matches!(
            run_schedule(&mut slow_hub(), &after(11)),
            ScheduleOutcome::Failed(SyncError::Timeout)
        ));
        let full = updated(&mut large_hub(), &after(10));
        assert!(!full.partial);
        assert_eq!(Previous::of(Some(&full)).hash, full.src_hash);
        assert!(unchanged(&run_schedule(
            &mut large_hub(),
            &cached_input(full.src_hash)
        )));
    }

    #[test]
    fn lost_connection_ends_the_public_feeds() {
        let mut hub = large_hub().with("kind=assembly", Reply::Fail);
        assert!(updated(&mut hub, &default_input()).partial);
        assert!(!hub.requested("kind=sos"));
        let mut offline = large_hub().with("kind=official", Reply::Fail);
        assert!(matches!(
            run_schedule(&mut offline, &default_input()),
            ScheduleOutcome::Failed(SyncError::Network)
        ));
    }

    #[test]
    fn failed_optional_feed_without_cache_leaves_a_partial_schedule() {
        let with = |reply: Reply, extra: bool| {
            let part = if extra { "extra" } else { "fav" };
            let url = Some(format!("https://x/{part}"));
            let i = if extra {
                ScheduleInput {
                    extra_url: url,
                    ..input(0)
                }
            } else {
                input_fav(0)
            };
            updated(&mut Fake::ok(feed(5, "a")).with(part, reply), &i).partial
        };
        for extra in [false, true] {
            assert!(with(Reply::DropAfter(feed(3, "e"), 100), extra));
            assert!(with(Reply::Status(503), extra));
            assert!(!with(Reply::Status(404), extra));
            assert!(!with(Reply::Body(feed(3, "e")), extra));
        }
    }

    #[test]
    fn body_above_the_limit_without_ranges_is_too_large() {
        let mut f = Fake::ok(feed(8000, "a"));
        assert!(matches!(
            run_schedule(&mut f, &input(1)),
            ScheduleOutcome::Failed(SyncError::TooLarge)
        ));
        assert!(updated(&mut f, &input(0)).partial);
    }

    /// \brief A feed of `n` bytes.
    fn sized(n: usize) -> String {
        let end = "END:VCALENDAR\r\n";
        let mut s = feed(8000, "a");
        s.truncate(s.len() - end.len());
        s += "X-FILL:";
        s += &"x".repeat(n - s.len() - 2 - end.len());
        s + "\r\n" + end
    }

    #[test]
    fn ranged_feed_is_read_in_parts() {
        let step = FEED_PART - FEED_OVERLAP;
        for n in [
            FEED_PART + step / 2,
            FEED_PART + step - 1,
            FEED_PART + step,
            FEED_PART + step + 1,
        ] {
            let body = sized(n);
            assert_eq!(body.len(), n);
            let mut f = Fake::new().with("pub", Reply::Ranged(body.clone(), body));
            let s = updated(&mut f, &input(0));
            assert!(!s.partial, "{n}");
            assert_eq!(usize::from(s.dropped) + s.events.len(), 8000, "{n}");
        }
        let small = feed(3, "a");
        let mut f = Fake::new().with("pub", Reply::Ranged(small.clone(), small));
        assert_eq!(updated(&mut f, &input(0)).events.len(), 3);
        assert_eq!(f.requested.len(), 1);
    }

    #[test]
    fn feed_that_changes_between_parts_is_incomplete() {
        let first = sized(2 * FEED_PART - FEED_OVERLAP);
        let later = first.replacen("Talk 1\r", "Talk one\r", 1);
        let mut f = Fake::new().with("pub", Reply::Ranged(first, later));
        assert!(matches!(
            run_schedule(&mut f, &input(1)),
            ScheduleOutcome::Failed(SyncError::Incomplete)
        ));
    }

    #[test]
    fn conference_list_is_optional() {
        let fetch = |r: Reply| {
            block_on(fetch_conferences(
                &mut Fake::new().with("conferences.json", r),
            ))
        };
        assert_eq!(fetch(Reply::Status(404)), Ok(None));
        assert_eq!(fetch(Reply::Body("<html></html>".into())), Ok(None));
        assert_eq!(fetch(Reply::Fail), Err(SyncError::Network));
        let file = include_str!("../../../conferences.json");
        let (stored, list) = fetch(Reply::Body(file.into())).unwrap().unwrap();
        assert_eq!((stored.as_slice(), list.len()), (file.as_bytes(), 2));
        let large = file.to_string() + &" ".repeat(CONFERENCES_FILE_MAX);
        assert_eq!(fetch(Reply::Body(large)), Ok(None));
    }

    #[test]
    fn conference_list_once_a_day() {
        let day = CONFERENCES_MAX_AGE_S;
        assert!(conferences_due(Some(NOW), None));
        assert!(conferences_due(None, Some(NOW)));
        assert!(!conferences_due(Some(NOW), Some(NOW - day + 1)));
        assert!(conferences_due(Some(NOW), Some(NOW - day)));
        assert!(conferences_due(Some(NOW), Some(NOW + 1)));
    }

    /// \brief Feeds as the servers send them, cut to a few events.
    #[test]
    fn real_feeds() {
        let load = |body: &str| updated(&mut Fake::ok(body.into()), &input(0));
        let c3 = load(include_str!("../tests/feeds/40c3.ics"));
        assert_eq!((c3.events.len(), c3.offset_s), (3, None));
        assert_eq!(c3.events[0].title, "40C3: Opening Ceremony");
        let fosdem = load(include_str!("../tests/feeds/fosdem.ics"));
        assert_eq!(fosdem.events.len(), 3);
        assert!(fosdem.rooms.iter().any(|r| r.starts_with("AW1.126")));
        let pretalx = load(include_str!("../tests/feeds/europython.ics"));
        assert_eq!((pretalx.events.len(), pretalx.offset_s), (2, Some(7200)));
        assert_eq!(pretalx.events[0].start, 1_783_924_200);
        let debconf = load(include_str!("../tests/feeds/debconf.ics"));
        assert!(debconf.events.iter().any(|e| e.end - e.start == 7200));
    }

    #[test]
    fn failed_sync_keeps_cache() {
        assert!(matches!(
            run_schedule(&mut Fake::status(500), &input(1)),
            ScheduleOutcome::Failed(SyncError::Http(500))
        ));
        assert!(matches!(
            run_schedule(&mut Fake::drop_after(feed(40, "a"), 3000), &input(1)),
            ScheduleOutcome::Failed(SyncError::Timeout)
        ));
        assert!(matches!(
            run_schedule(
                &mut Fake::new().with("pub", Reply::Truncated(feed(40, "a"), 3000)),
                &input(1)
            ),
            ScheduleOutcome::Failed(SyncError::Incomplete)
        ));
        assert!(matches!(
            run_schedule(&mut Fake::new().with("pub", Reply::Incomplete), &input(1)),
            ScheduleOutcome::Failed(SyncError::Incomplete)
        ));
        assert!(matches!(
            run_schedule(&mut Fake::new().with("pub", Reply::Fail), &input(1)),
            ScheduleOutcome::Failed(SyncError::Network)
        ));
        assert!(matches!(
            run_schedule(&mut Fake::ok("<html>not a feed</html>".into()), &input(1)),
            ScheduleOutcome::Failed(SyncError::NotCalendar)
        ));
        assert!(matches!(
            run_schedule(
                &mut Fake::ok("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\n".into()),
                &input(1)
            ),
            ScheduleOutcome::Failed(SyncError::Incomplete)
        ));
    }

    #[test]
    fn optional_feed_failure_tolerated() {
        let hash = |f: Fake| match run_schedule(&mut { f }, &input_fav(0)) {
            ScheduleOutcome::Loaded { schedule: s, .. } => s.src_hash,
            _ => panic!(),
        };
        let a = hash(Fake::ok(feed(5, "a")).with("fav", Reply::Fail));
        let b = hash(Fake::ok(feed(5, "a")).with("fav", Reply::DropAfter(feed(3, "a"), 100)));
        assert_eq!(a, b);
    }

    #[test]
    fn hub_favs_flagged() {
        let f = Fake::ok(feed(5, "a")).with("fav", Reply::Body(feed(2, "a")));
        match run_schedule(&mut { f }, &input_fav(0)) {
            ScheduleOutcome::Loaded { schedule: s, .. } => {
                let n = s.events.iter().filter(|e| e.flags & F_HUB_FAV != 0).count();
                assert_eq!(n, 2);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn extra_feed_is_personal_and_changes_hash() {
        let with = ScheduleInput {
            extra_url: Some("https://x/extra".into()),
            ..input(0)
        };
        let mut f = Fake::ok(feed(5, "a")).with("extra", Reply::Body(feed(2, "e")));
        let ScheduleOutcome::Loaded { schedule: s, .. } = run_schedule(&mut f, &with) else {
            panic!()
        };
        assert_eq!(
            s.events
                .iter()
                .filter(|e| e.flags & F_PERSONAL != 0)
                .count(),
            2
        );
        let ScheduleOutcome::Loaded {
            schedule: plain, ..
        } = run_schedule(&mut Fake::ok(feed(5, "a")), &input(0))
        else {
            panic!()
        };
        assert_ne!(s.src_hash, plain.src_hash);
    }

    #[test]
    fn skipped_extra_feed_leaves_no_personal_events() {
        let with = ScheduleInput {
            extra_url: Some("https://x/extra".into()),
            ..input(0)
        };
        let cut = Reply::DropAfter(feed(20, "e"), 2000);
        let mut f = Fake::ok(feed(5, "a")).with("extra", cut);
        let ScheduleOutcome::Loaded { schedule: s, .. } = run_schedule(&mut f, &with) else {
            panic!()
        };
        assert_eq!(s.events.len(), 5);
        assert!(s.events.iter().all(|e| e.flags & F_PERSONAL == 0));
        let crowded = Fake::ok(feed(EVENTS_MAX, "a"))
            .with("extra", Reply::DropAfter(feed(EVENTS_MAX, "e"), 200_000));
        assert!(matches!(
            run_schedule(&mut { crowded }, &with),
            ScheduleOutcome::Failed(SyncError::Incomplete)
        ));
    }

    #[test]
    fn transient_optional_failure_keeps_cache() {
        let failed = |reply: Reply, extra: bool| {
            let mut i = input_fav(1);
            if extra {
                i.hub_fav_url = None;
                i.extra_url = Some("https://x/extra".into());
            }
            let part = if extra { "extra" } else { "fav" };
            run_schedule(&mut Fake::ok(feed(5, "a")).with(part, reply), &i)
        };
        for extra in [false, true] {
            assert!(matches!(
                failed(Reply::Fail, extra),
                ScheduleOutcome::Failed(SyncError::Network)
            ));
            assert!(matches!(
                failed(Reply::Status(503), extra),
                ScheduleOutcome::Failed(SyncError::Http(503))
            ));
            assert!(matches!(
                failed(Reply::Truncated(feed(3, "a"), 100), extra),
                ScheduleOutcome::Failed(SyncError::Incomplete)
            ));
            assert!(matches!(
                failed(Reply::Incomplete, extra),
                ScheduleOutcome::Failed(SyncError::Incomplete)
            ));
            for code in [408, 429] {
                assert!(matches!(
                    failed(Reply::Status(code), extra),
                    ScheduleOutcome::Failed(SyncError::Http(c)) if c == code
                ));
            }
        }
        assert!(matches!(
            failed(Reply::Status(404), false),
            ScheduleOutcome::Loaded { .. }
        ));
        assert!(matches!(
            failed(Reply::Status(404), true),
            ScheduleOutcome::Failed(SyncError::Http(404))
        ));
    }

    #[test]
    fn permanent_optional_failure_without_cache_is_skipped() {
        let mut i = input_fav(0);
        i.extra_url = Some("https://x/extra".into());
        let mut f = Fake::ok(feed(5, "a"))
            .with("fav", Reply::Status(404))
            .with("extra", Reply::Status(404));
        assert!(matches!(
            run_schedule(&mut f, &i),
            ScheduleOutcome::Loaded { .. }
        ));
    }

    #[test]
    fn plan_staleness() {
        let p = plan(
            Some(10_000),
            Some(10_000 - SCHEDULE_MAX_AGE_S as i64 + 1),
            Some(0),
            false,
        );
        assert!(!p.schedule && p.info);
        assert!(plan(None, Some(1), Some(1), true).schedule);
        assert!(
            plan(
                Some(10_000),
                None,
                Some(10_000 - INFO_MAX_AGE_S as i64),
                false
            )
            .schedule
        );
        let fresh = plan(Some(10_000), Some(10_000), Some(10_000), false);
        assert!(!fresh.schedule && !fresh.info);
    }

    #[test]
    fn info_lookup_once() {
        let mut f = Fake::info();
        let c = run_info(&mut f, &info_input(Some("111932".into()))).unwrap();
        assert!(!f.requested("accounts/lookup"));
        assert!(f.requested(
            "accounts/111932/statuses?limit=5&exclude_replies=true&exclude_reblogs=true"
        ));
        assert_eq!(c.masto_id.as_deref(), Some("111932"));
        assert_eq!(c.account, "c3infodesk@chaos.social");
        assert_eq!(c.posts.len(), 1);
        let w = c.weather.unwrap();
        assert_eq!((w.temp_dc, w.later_max_dc), (Some(31), Some(50)));

        let mut f = Fake::info();
        let c = run_info(&mut f, &info_input(None)).unwrap();
        assert!(f.requested("accounts/lookup?acct=c3infodesk"));
        assert_eq!(c.masto_id.as_deref(), Some("111932"));
    }

    #[test]
    fn info_urls() {
        let mut f = Fake::info();
        run_info(&mut f, &info_input(None)).unwrap();
        assert!(f.requested("https://api.brightsky.dev/current_weather?lat=53.5634&lon=9.9846"));
        assert!(f.requested("https://api.brightsky.dev/weather?lat=53.5634&lon=9.9846&date=2026-12-28T13:58:00Z&last_date=2026-12-29T01:58:00Z"));
        assert!(f.requested("https://chaos.social/api/v1/accounts/lookup"));
    }

    #[test]
    fn info_partial_and_total_failure() {
        let weather_down = Fake::info().with("current_weather", Reply::Fail);
        let c = run_info(&mut { weather_down }, &info_input(None)).unwrap();
        assert!(c.weather.is_none() && c.posts.len() == 1);
        let all_down = Fake::new();
        assert_eq!(
            run_info(&mut { all_down }, &info_input(None)),
            Err(SyncError::Http(404))
        );
    }

    #[test]
    fn info_rejects_unsafe_config() {
        let mut f = Fake::info();
        let bad = InfoInput {
            account: "a/../b@evil.example/x".into(),
            masto_id: Some("1/../x".into()),
            ..info_input(None)
        };
        let c = run_info(&mut f, &bad).unwrap();
        assert!(c.posts.is_empty() && c.masto_id.is_none());
        assert!(!f.requested("evil"));
    }

    #[test]
    fn stale_statuses_id_is_dropped() {
        let mut f = Fake::info().with("/statuses", Reply::Status(404));
        let c = run_info(&mut f, &info_input(Some("1".into()))).unwrap();
        assert!(c.masto_id.is_none());
    }

    #[test]
    fn cached_id_bound_to_account() {
        let prev = InfoCache {
            masto_id: Some("5".into()),
            ..InfoCache::default()
        };
        assert_eq!(
            usable_masto_id(Some(&prev), Some("a@b.c"), "a@b.c").as_deref(),
            Some("5")
        );
        assert_eq!(usable_masto_id(Some(&prev), Some("a@b.c"), "x@b.c"), None);
        assert_eq!(usable_masto_id(Some(&prev), None, "a@b.c"), None);
        assert_eq!(usable_masto_id(None, Some("a@b.c"), "a@b.c"), None);
    }

    #[test]
    fn carry_over_fills_failed_sections() {
        let old = run_info(&mut Fake::info(), &info_input(None)).unwrap();
        let mut fresh = InfoCache::default();
        carry_over(&mut fresh, &old, true);
        assert_eq!(fresh.weather, old.weather);
        assert_eq!(fresh.posts, old.posts);
        let mut other = InfoCache::default();
        carry_over(&mut other, &old, false);
        assert!(other.posts.is_empty() && other.weather.is_some());
    }

    #[test]
    fn iso_format() {
        assert_eq!(iso_utc(NOW), "2026-12-28T13:58:00Z");
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
    }
}
