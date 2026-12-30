//! Service-owned notification feed. Drive tick on a background service timer.
//! Only the host supplies grants and visible windows, never the query body.
use crate::remote_continuity::{self, FILETIME_EPOCH};
use crate::remote_media_channel::window_id;
use nx_win::WindowId;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

const TTL: i64 = 300_000;
pub const MAX_FEEDS: usize = 64;
const HISTORY: usize = 256;
const BATCH: usize = 64;
const PAGE: usize = 16;

/// Trusted identity derived from the authenticated pairing/session.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Scope {
    pub host: String,
    pub device: String,
    pub pairing: u64,
    pub account: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Grant {
    pub generation: u64,
    pub apps: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub epoch: Option<String>,
    pub after: Option<String>,
    #[serde(default, deserialize_with = "page_limit")]
    pub limit: Option<usize>,
}

fn page_limit<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<usize>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Limit {
        Count(usize),
        Decimal(String),
    }
    match Option::<Limit>::deserialize(d)? {
        None => Ok(None),
        Some(Limit::Count(n)) => Ok(Some(n)),
        Some(Limit::Decimal(s)) if s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse().map(Some).map_err(serde::de::Error::custom)
        }
        _ => Err(serde::de::Error::custom("invalid page limit")),
    }
}

#[derive(Serialize)]
pub struct Page {
    pub epoch: String,
    pub next: String,
    pub more: bool,
    pub reset: bool,
    pub events: Vec<Event>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    Exact,
    App,
    None,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub id: String,
    pub kind: &'static str,
    pub app: String,
    pub title: String,
    pub body: &'static str,
    pub ts: i64,
    pub expires_at: i64,
    pub window_id: Option<String>,
    pub target_ref: Option<String>,
    pub target_confidence: Confidence,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolved {
    pub window_id: String,
    pub target_confidence: Confidence,
    pub target_ref: String,
    pub locked: bool,
}

/// Local metadata only. There is deliberately no payload, icon or title field.
pub struct Metadata {
    pub arrival: i64,
    pub id: i64,
    pub handler: String,
    pub display_name: Option<String>,
    /// Only for a trusted source proving the originating instance.
    pub origin: Option<WindowId>,
}

/// A current visible catalogue entry with verified ownership and process birth.
pub struct Visible {
    pub window: WindowId,
    pub app: String,
}
impl Visible {
    fn matches(&self, app: &str) -> bool {
        self.window.hwnd != 0
            && self.window.pid != 0
            && self.window.created_filetime != 0
            && self.app.eq_ignore_ascii_case(app)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Denied,
    InvalidCursor,
    Budget,
    Locked,
    Stale,
}

struct Stored {
    seq: u64,
    event: Event,
    window: Option<WindowId>,
}
struct Feed {
    grant: Grant,
    epoch: String,
    since: (i64, i64),
    floor_seq: Option<u64>,
    last_used: i64,
    high: u64,
    events: VecDeque<Stored>,
}
fn opaque() -> Option<String> {
    Some(u128::from_le_bytes(crate::relay_client::entropy().ok()?).to_string())
}
fn watermark(now: i64) -> (i64, i64) {
    (
        now.saturating_mul(10000).saturating_add(FILETIME_EPOCH),
        i64::MAX,
    )
}
impl Feed {
    fn new(grant: Grant, now: i64) -> Self {
        Self {
            grant,
            epoch: opaque().unwrap_or_default(),
            since: watermark(now),
            floor_seq: None,
            last_used: now,
            high: 0,
            events: VecDeque::new(),
        }
    }
    fn advance_floor(&mut self, now: i64) {
        self.floor_seq = Some(self.high);
        self.since = self.since.max(watermark(now));
        self.events.clear();
    }
    fn purge(&mut self, now: i64) {
        while self
            .events
            .front()
            .is_some_and(|s| s.event.expires_at <= now)
            || self.events.len() > HISTORY
        {
            self.events.pop_front();
        }
    }
    fn accept(
        &mut self,
        row: &Metadata,
        app: &str,
        visible: &[Visible],
        watched: Option<WindowId>,
        now: i64,
        key: &str,
    ) {
        if (row.arrival, row.id) <= self.since
            || !self.grant.apps.iter().any(|a| a.eq_ignore_ascii_case(app))
        {
            return;
        }
        let ts = row.arrival.saturating_sub(FILETIME_EPOCH) / 10000;
        if ts > now || ts.saturating_add(TTL) <= now {
            return;
        }
        let mut candidates = visible.iter().filter(|v| v.matches(app));
        let (window, confidence) = if let Some(origin) = row.origin {
            (candidates.find(|v| v.window == origin), Confidence::Exact)
        } else {
            let only = candidates.next();
            (
                only.filter(|_| candidates.next().is_none()),
                Confidence::App,
            )
        };
        if window.is_some_and(|v| Some(v.window) == watched) {
            return;
        }
        let target_ref = window.and_then(|_| opaque());
        let window = window.filter(|_| target_ref.is_some());
        let event = Event {
            id: key.to_owned(),
            kind: "nxDesktopNotice",
            app: app.into(),
            title: app.into(),
            body: "有一条新通知",
            ts,
            expires_at: ts + TTL,
            window_id: window.map(|v| window_id(v.window)),
            target_ref,
            target_confidence: if window.is_some() {
                confidence
            } else {
                Confidence::None
            },
        };
        self.high += 1;
        self.events.push_back(Stored {
            seq: self.high,
            event,
            window: window.map(|v| v.window),
        });
        self.purge(now);
    }
}

#[derive(Default)]
pub struct NoticeHub {
    enabled: bool,
    apps: Vec<String>,
    feeds: HashMap<Scope, Feed>,
    after: (i64, i64),
    seen: VecDeque<i64>,
    next_poll: i64,
    web: std::sync::Weak<remote_continuity::WebInbox>,
}
impl NoticeHub {
    pub(crate) fn subscribe_web(&mut self, inbox: &std::sync::Arc<remote_continuity::WebInbox>) {
        if !self.feeds.values().any(|feed| feed.floor_seq.is_some()) {
            self.restart(inbox.since_ms);
        }
        self.web = std::sync::Arc::downgrade(inbox);
    }
    pub(crate) fn web_active(&self) -> bool {
        self.web.strong_count() > 0
    }
    pub(crate) fn subscribed(&self, device: &str) -> bool {
        self.enabled
            && self
                .feeds
                .iter()
                .any(|(scope, feed)| scope.device == device && feed.floor_seq.is_some())
    }
    pub(crate) fn retain_devices(&mut self, live: impl Fn(&str) -> bool) {
        self.feeds.retain(|s, _| live(&s.device));
    }
    pub(crate) fn poll_request(&self, now: i64) -> Option<((i64, i64), Vec<String>)> {
        if !self.enabled || now < self.next_poll {
            return None;
        }
        let apps = if let Some(web) = self.web.upgrade() {
            web.settings.notification_apps.clone()
        } else if self.feeds.values().any(|f| f.floor_seq.is_some()) {
            self.apps.clone()
        } else {
            return None;
        };
        (!apps.is_empty()).then_some((self.after, apps))
    }
    pub(crate) fn grant(&self) -> Option<Grant> {
        (self.enabled && !self.apps.is_empty()).then(|| Grant {
            generation: 1,
            apps: self.apps.clone(),
        })
    }
    pub fn configure(&mut self, enabled: bool, mut apps: Vec<String>, now: i64) {
        // Never reflect arbitrary handler IDs, paths or free text as labels.
        apps.retain(|a| {
            !a.is_empty()
                && a.len() <= 96
                && a.trim() == a
                && a.chars()
                    .all(|c| c.is_alphanumeric() || " ._+-()".contains(c))
        });
        apps.truncate(16);
        if self.enabled == enabled && self.apps == apps {
            return;
        }
        // Rotate cursors and drop all events, retaining grants across a lock.
        // Account changes and revoked sessions remove their grants separately.
        for feed in self.feeds.values_mut() {
            *feed = Feed::new(feed.grant.clone(), now);
        }
        if let Some(web) = self.web.upgrade() {
            web.clear();
        }
        self.enabled = enabled;
        self.apps = apps;
        self.restart(now);
    }
    fn restart(&mut self, now: i64) {
        self.after = watermark(now);
        self.next_poll = now;
        self.seen.clear();
    }
    /// Upsert a host grant. Re-pairing invalidates previous generations.
    pub fn authorize(&mut self, scope: Scope, grant: Grant, now: i64) {
        self.feeds.retain(|k, _| {
            k.host != scope.host || k.device != scope.device || k.pairing == scope.pairing
        });
        if self.feeds.get(&scope).is_some_and(|f| f.grant == grant) {
            return;
        }
        if self.feeds.is_empty() && !self.web_active() {
            self.restart(now);
        }
        if self.feeds.len() >= MAX_FEEDS && !self.feeds.contains_key(&scope) {
            if let Some(oldest) = self
                .feeds
                .iter()
                .min_by_key(|(_, f)| f.last_used)
                .map(|(s, _)| s.clone())
            {
                self.feeds.remove(&oldest);
            }
        }
        self.feeds.insert(scope, Feed::new(grant, now));
    }
    pub fn revoke(&mut self, scope: &Scope) {
        self.feeds.remove(scope);
    }

    /// Called periodically on the service worker even with no media session.
    pub fn tick(&mut self, now: i64, visible: &[Visible]) {
        self.tick_with(now, visible, |after, apps| {
            remote_continuity::read_batch(after, apps, false)
                .into_iter()
                .map(|r| r.split().0)
                .collect()
        })
    }
    pub fn tick_with(
        &mut self,
        now: i64,
        visible: &[Visible],
        read: impl FnOnce((i64, i64), &[String]) -> Vec<Metadata>,
    ) {
        self.tick_watching(now, visible, |_| None, read)
    }

    /// Supply fresh host-verified, foreground viewing state per scope on each tick.
    pub fn tick_watching(
        &mut self,
        now: i64,
        visible: &[Visible],
        watched: impl Fn(&Scope) -> Option<WindowId>,
        read: impl FnOnce((i64, i64), &[String]) -> Vec<Metadata>,
    ) {
        self.ingest(now, visible, watched, |after, apps| {
            read(after, apps).into_iter().map(|m| (m, None)).collect()
        })
    }
    pub(crate) fn ingest_batch(
        &mut self,
        now: i64,
        visible: &[Visible],
        watched: impl Fn(&Scope) -> Option<WindowId>,
        rows: Vec<remote_continuity::Notice>,
    ) {
        self.ingest(now, visible, watched, |_, _| {
            rows.into_iter()
                .map(remote_continuity::Notice::split)
                .collect()
        })
    }
    fn ingest(
        &mut self,
        now: i64,
        visible: &[Visible],
        watched: impl Fn(&Scope) -> Option<WindowId>,
        read: impl FnOnce((i64, i64), &[String]) -> Vec<(Metadata, Option<String>)>,
    ) {
        if !self.enabled
            || now < self.next_poll
            || !self.web_active()
                && !self.feeds.values().any(|f| {
                    self.apps
                        .iter()
                        .any(|a| f.grant.apps.iter().any(|g| g.eq_ignore_ascii_case(a)))
                })
        {
            return;
        }
        self.next_poll = now.saturating_add(1000);
        let mut rows = read(self.after, &self.apps);
        rows.sort_by_key(|(row, _)| (row.arrival, row.id));
        for (row, icon) in rows.into_iter().take(BATCH) {
            let cursor = (row.arrival, row.id);
            if cursor <= self.after || row.arrival.saturating_sub(FILETIME_EPOCH) / 10000 > now {
                continue;
            }
            // One random event key across transports and devices. Never derive it from OS metadata.
            let Ok(random) = crate::relay_client::entropy::<16>() else {
                break;
            };
            let key = format!("{:032x}", u128::from_le_bytes(random));
            self.after = cursor;
            if self.seen.contains(&row.id) {
                continue;
            }
            self.seen.push_back(row.id);
            if self.seen.len() > HISTORY {
                self.seen.pop_front();
            }
            if let Some(web) = self.web.upgrade() {
                web.deliver(&row, icon);
            }
            let Some(app) = remote_continuity::allowed_app(
                &row.handler,
                row.display_name.as_deref(),
                &self.apps,
            ) else {
                continue;
            };
            for (scope, feed) in &mut self.feeds {
                feed.accept(&row, app, visible, watched(scope), now, &key);
            }
        }
    }

    fn feed(&mut self, scope: &Scope, now: i64) -> Result<&mut Feed, Error> {
        if !self.enabled {
            return Err(Error::Denied);
        }
        let feed = self.feeds.get_mut(scope).ok_or(Error::Denied)?;
        if feed.epoch.is_empty() {
            return Err(Error::Denied);
        }
        feed.last_used = now;
        feed.purge(now);
        Ok(feed)
    }

    /// budget is the available JSON byte count after reserving transport overhead.
    pub fn query(
        &mut self,
        scope: &Scope,
        q: &Query,
        now: i64,
        budget: usize,
    ) -> Result<Page, Error> {
        let feed = self.feed(scope, now)?;
        let mut page = Page {
            epoch: feed.epoch.clone(),
            next: feed.high.to_string(),
            more: false,
            reset: false,
            events: vec![],
        };
        let fits = |p: &Page| serde_json::to_vec(p).is_ok_and(|v| v.len() <= budget);
        if !fits(&page) {
            return Err(Error::Budget);
        }
        let after = match (&q.epoch, &q.after) {
            (None, None) => {
                // Rows still in the OS backlog predate this first subscription.
                // Later readers must not move an existing reader's source floor.
                if feed.floor_seq.is_none() {
                    feed.advance_floor(now);
                }
                return Ok(page);
            }
            (Some(epoch), Some(value)) => {
                if !epoch.bytes().all(|b| b.is_ascii_digit())
                    || epoch.parse::<u128>().is_err()
                    || !value.bytes().all(|b| b.is_ascii_digit())
                {
                    return Err(Error::InvalidCursor);
                }
                let after = value.parse::<u64>().map_err(|_| Error::InvalidCursor)?;
                let floor = feed.events.front().map_or(feed.high, |s| s.seq - 1);
                if *epoch != feed.epoch
                    || feed.floor_seq.is_none_or(|start| after < start)
                    || after < floor
                    || after > feed.high
                {
                    feed.advance_floor(now);
                    page.reset = true;
                    return Ok(page);
                }
                after
            }
            _ => return Err(Error::InvalidCursor),
        };
        let limit = q.limit.unwrap_or(PAGE).clamp(1, PAGE);
        for stored in feed.events.iter().filter(|s| s.seq > after).take(limit) {
            let previous = page.next.clone();
            page.next = stored.seq.to_string();
            page.more = stored.seq < feed.high;
            page.events.push(stored.event.clone());
            if !fits(&page) {
                page.events.pop();
                if page.events.is_empty() {
                    return Err(Error::Budget);
                }
                page.next = previous;
                page.more = true;
                break;
            }
        }
        Ok(page)
    }

    /// The host refreshes the catalogue outside the feed lock, and only for
    /// nonempty target pages. Never rebind a queued event to another window.
    pub(crate) fn revalidate_targets(
        &mut self,
        scope: &Scope,
        page: &mut Page,
        now: i64,
        visible: &[Visible],
    ) -> Result<(), Error> {
        if self.feed(scope, now)?.epoch != page.epoch {
            return Err(Error::Denied);
        }
        for event in &mut page.events {
            let Some(reference) = &event.target_ref else {
                continue;
            };
            match self.resolve_target(scope, reference, now, false, visible) {
                Ok(_) => {}
                Err(Error::Stale) => {
                    event.window_id = None;
                    event.target_ref = None;
                    event.target_confidence = Confidence::App;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// scope, lock state and visible catalogue must be refreshed by the host.
    pub fn resolve_target(
        &mut self,
        scope: &Scope,
        target_ref: &str,
        now: i64,
        locked: bool,
        visible: &[Visible],
    ) -> Result<Resolved, Error> {
        let feed = self.feed(scope, now)?;
        if locked {
            return Err(Error::Locked);
        }
        let stored = feed
            .events
            .iter()
            .find(|s| s.event.target_ref.as_deref() == Some(target_ref))
            .ok_or(Error::Stale)?;
        let window = stored.window.ok_or(Error::Stale)?;
        let mut matches = visible.iter().filter(|v| v.matches(&stored.event.app));
        if !matches.clone().any(|v| v.window == window)
            || (stored.event.target_confidence == Confidence::App && matches.nth(1).is_some())
        {
            return Err(Error::Stale);
        }
        Ok(Resolved {
            window_id: window_id(window),
            target_confidence: stored.event.target_confidence,
            target_ref: target_ref.to_owned(),
            locked,
        })
    }
}

pub(crate) type SharedHub = std::sync::Arc<std::sync::Mutex<NoticeHub>>;
pub(crate) type PendingRead =
    std::thread::JoinHandle<(Vec<remote_continuity::Notice>, Vec<Visible>)>;
