//! Service-owned preferences and deterministic geometry state. Transport code
//! supplies verified stable keys, lease generations and monotonic milliseconds.
use crate::vault_store::Store;
#[cfg(windows)]
pub(crate) mod wire;
use nx_win::WindowId;
use serde::{
    de::{Error, MapAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::Read,
    sync::{Arc, Mutex},
};
type Result<T> = std::result::Result<T, &'static str>;
const MAX: u64 = 9_007_199_254_740_991;
const UNAVAILABLE: &str = "prefs_unavailable";
const FILE: &str = "remote-ratios.json";
const CAP: usize = 128 * 1024;
const CHANGED: &str = "geometry_changed";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ratio {
    pub w: u32,
    pub h: u32,
}
impl Ratio {
    pub fn new(w: u32, h: u32) -> Result<Self> {
        if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) {
            return Err("invalid_ratio");
        }
        let (mut a, mut b) = (w, h);
        while b != 0 {
            (a, b) = (b, a % b)
        }
        Ok(Self { w: w / a, h: h / a })
    }
    pub fn fit(w: u32, h: u32) -> Result<Self> {
        if w == 0 || h == 0 {
            return Err("invalid_ratio");
        }
        let scale = w.max(h).max(16384) as u64;
        let side = |v: u32| ((v as u64 * 16384 + scale / 2) / scale).max(1) as u32;
        Self::new(side(w), side(h))
    }
    pub fn label(self) -> String {
        if (self.w, self.h) == (8, 5) {
            "16:10".into()
        } else {
            format!("{}:{}", self.w, self.h)
        }
    }
    fn products(self, r: Self) -> (u64, u64) {
        (self.w as u64 * r.h as u64, self.h as u64 * r.w as u64)
    }
    pub fn near(self, r: Self) -> bool {
        let (a, b) = self.products(r);
        25 * a.abs_diff(b) <= a.max(b)
    }
    pub fn snap(self) -> Self {
        const COMMON: [(u32, u32); 13] = [
            (1, 1),
            (3, 4),
            (4, 3),
            (9, 14),
            (14, 9),
            (9, 16),
            (16, 9),
            (2, 3),
            (3, 2),
            (4, 5),
            (5, 4),
            (5, 8),
            (8, 5),
        ];
        let best = |list: Vec<Self>, factor: u64| {
            list.into_iter()
                .filter_map(|r| {
                    let (a, b) = self.products(r);
                    let diff = a.abs_diff(b);
                    (factor * diff <= b).then_some((r, diff, b))
                })
                .min_by(|(a, d, b), (x, e, y)| {
                    (d * y).cmp(&(e * b)).then_with(|| {
                        if factor == 25 {
                            std::cmp::Ordering::Equal
                        } else {
                            (a.w + a.h, a.h).cmp(&(x.w + x.h, x.h))
                        }
                    })
                })
                .map(|v| v.0)
        };
        best(COMMON.into_iter().map(|(w, h)| Self { w, h }).collect(), 25)
            .or_else(|| {
                best(
                    (1..=32)
                        .filter_map(|q| {
                            let p = (self.w * q + self.h / 2) / self.h;
                            (p <= 32).then(|| Self::new(p, q).ok()).flatten()
                        })
                        .collect(),
                    100,
                )
            })
            .unwrap_or(self)
    }
}
pub fn landscape(width: u32, height: u32, previous: Option<bool>) -> bool {
    width > height || width == height && previous.unwrap_or(false)
}
pub fn recommendations(
    kind: &str,
    wide: bool,
    fit: Ratio,
    saved: Option<Ratio>,
    narrow: bool,
) -> Vec<Ratio> {
    let choices = match (kind, wide) {
        ("chat", false) => [(9, 14), (3, 4), (9, 16)],
        ("chat", true) => [(4, 3), (3, 2), (16, 9)],
        ("document", false) => [(3, 4), (9, 14), (2, 3)],
        ("document", true) => [(4, 3), (8, 5), (16, 9)],
        ("editor", false) => [(3, 4), (4, 5), (1, 1)],
        ("editor", true) => [(8, 5), (4, 3), (16, 9)],
        ("sheet", false) => [(4, 3), (1, 1), (3, 4)],
        ("sheet", true) => [(16, 9), (4, 3), (3, 2)],
        ("media", false) => [(16, 9), (4, 3), (9, 16)],
        ("media", true) => [(16, 9), (8, 5), (4, 3)],
        (_, false) => [(3, 4), (9, 14), (1, 1)],
        (_, true) => [(4, 3), (16, 9), (3, 2)],
    };
    let mut out: Vec<_> = saved.into_iter().collect();
    if saved != Some(fit) {
        out.push(fit)
    }
    if !narrow || out.len() < 2 {
        for (w, h) in choices.into_iter().chain([(1, 1), (3, 4), (4, 3), (16, 9)]) {
            let r = Ratio { w, h };
            if out.iter().all(|a| !a.near(r)) {
                out.push(r);
                break;
            }
        }
    }
    out
}
struct ObjectRatio(Ratio);
impl<'de> Deserialize<'de> for ObjectRatio {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value = ObjectRatio;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("ratio object")
            }
            fn visit_map<M: MapAccess<'de>>(
                self,
                map: M,
            ) -> std::result::Result<ObjectRatio, M::Error> {
                Ratio::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                    .map(ObjectRatio)
            }
        }
        d.deserialize_map(Object)
    }
}
type Apps = BTreeMap<String, Ratio>;
fn valid(key: &str) -> bool {
    key.len() == 32
        && key
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}
fn apps<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Apps, D::Error> {
    struct Unique;
    impl<'de> Visitor<'de> for Unique {
        type Value = Apps;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("unique stable application keys")
        }
        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> std::result::Result<Apps, M::Error> {
            let mut out = Apps::new();
            while let Some(key) = map.next_key::<String>()? {
                let ObjectRatio(ratio) = map.next_value::<ObjectRatio>()?;
                if !valid(&key)
                    || out.len() >= 1024
                    || Ratio::new(ratio.w, ratio.h) != Ok(ratio)
                    || out.insert(key, ratio).is_some()
                {
                    return Err(M::Error::custom("invalid application"));
                }
            }
            Ok(out)
        }
    }
    d.deserialize_map(Unique)
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileData {
    schema: u8,
    revision: u64,
    #[serde(deserialize_with = "apps")]
    apps: Apps,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    sizes: BTreeMap<String, [u32; 2]>,
}
impl FileData {
    fn empty() -> Self {
        Self {
            schema: 1,
            revision: 0,
            apps: Apps::new(),
            sizes: BTreeMap::new(),
        }
    }
    fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > CAP || bytes.iter().find(|v| !v.is_ascii_whitespace()) != Some(&b'{') {
            return None;
        }
        let data: Self = serde_json::from_slice(bytes).ok()?;
        (data.schema == 1
            && data.revision <= MAX
            && data.sizes.iter().all(|(k, size)| {
                data.apps.contains_key(k) && size.iter().all(|n| (1..=16384).contains(n))
            }))
        .then_some(data)
    }
    fn load(store: &Store) -> Option<Self> {
        let file = match std::fs::File::open(store.data_dir().join(FILE)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Self::empty()),
            v => v.ok()?,
        };
        let mut bytes = Vec::new();
        file.take(CAP as u64 + 1).read_to_end(&mut bytes).ok()?;
        Self::parse(&bytes)
    }
}
/// Only the preference mutex spans disk IO. A poisoned or malformed file
/// remains unavailable until reloaded by a fresh service.
pub struct Preferences(Mutex<Option<FileData>>);
impl Preferences {
    pub fn open(store: &Store) -> Self {
        Self(Mutex::new(FileData::load(store)))
    }
    pub fn project<'a>(
        &self,
        authorized: impl IntoIterator<Item = &'a str>,
    ) -> Result<(u64, Apps)> {
        let lock = self.0.lock().map_err(|_| UNAVAILABLE)?;
        let data = lock.as_ref().ok_or(UNAVAILABLE)?;
        Ok((
            data.revision,
            authorized
                .into_iter()
                .filter_map(|k| Some((k.to_owned(), *data.apps.get(k)?)))
                .collect(),
        ))
    }
    pub fn update(
        &self,
        store: &Store,
        revision: u64,
        key: &str,
        ratio: Option<Ratio>,
        stable: impl Fn() -> Option<String>,
    ) -> Result<u64> {
        self.commit(revision, key, ratio, stable, |bytes| {
            store
                .write_raw_private(&store.data_dir().join(FILE), bytes)
                .map_err(|_| UNAVAILABLE)
        })
    }
    fn commit(
        &self,
        revision: u64,
        key: &str,
        ratio: Option<Ratio>,
        stable: impl Fn() -> Option<String>,
        write: impl FnOnce(&[u8]) -> Result<()>,
    ) -> Result<u64> {
        self.commit_size(revision, key, ratio, None, stable, write)
    }
    fn commit_size(
        &self,
        revision: u64,
        key: &str,
        ratio: Option<Ratio>,
        size: Option<[u32; 2]>,
        stable: impl Fn() -> Option<String>,
        write: impl FnOnce(&[u8]) -> Result<()>,
    ) -> Result<u64> {
        if size.is_some_and(|s| ratio.is_none() || s.iter().any(|n| !(1..=16384).contains(n))) {
            return Err("invalid_size");
        }
        if !valid(key) || stable().as_deref() != Some(key) {
            return Err("unstable_app");
        }
        let ratio = ratio.map(|r| Ratio::new(r.w, r.h)).transpose()?;
        let mut lock = self.0.lock().map_err(|_| UNAVAILABLE)?;
        let data = lock.as_mut().ok_or(UNAVAILABLE)?;
        if data.revision != revision {
            return Err("prefs_conflict");
        }
        if data.apps.get(key).copied() == ratio
            && (size.is_none() || data.sizes.get(key).copied() == size)
        {
            return Ok(revision);
        }
        if revision >= MAX {
            return Err(UNAVAILABLE);
        }
        let mut next = data.clone();
        next.sizes.remove(key);
        if let Some(size) = size {
            next.sizes.insert(key.into(), size);
        }
        if let Some(r) = ratio {
            next.apps.insert(key.into(), r);
            if next.apps.len() > 1024 {
                return Err("prefs_full");
            }
        } else {
            next.apps.remove(key);
        }
        next.revision += 1;
        let bytes = serde_json::to_vec(&next).map_err(|_| UNAVAILABLE)?;
        if bytes.len() > CAP {
            return Err(UNAVAILABLE);
        }
        if stable().as_deref() != Some(key) {
            return Err("unstable_app");
        }
        write(&bytes)?;
        *data = next;
        Ok(data.revision)
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct Connection {
    pub session: u64,
    pub generation: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Started,
    Deferred,
    Empty,
}
impl End {
    pub fn wire(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Deferred => "deferred",
            Self::Empty => "empty",
        }
    }
}
/// Coherent non-injected sample. Every event advances generation, but
/// activity is the generation of the last press, motion or wheel event.
/// A release preserves activity, even across multiple events between polls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Physical {
    generation: u64,
    activity: u64,
    held: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhysicalEvent {
    Press,
    Motion,
    Wheel,
    Release,
}
impl Physical {
    /// Initialize once per observer, then feed only non-injected events.
    /// held is the aggregate state after this event, including other keys.
    pub fn initial(held: bool) -> Self {
        Self {
            held,
            ..Self::default()
        }
    }
    pub fn record(&mut self, event: PhysicalEvent, held: bool) {
        self.generation = self.generation.wrapping_add(1);
        self.held = held;
        if event != PhysicalEvent::Release {
            self.activity = self.generation
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket(u64, Option<Physical>);
struct Offline {
    since: u64,
    baseline: Option<u64>,
    ready: bool,
    sample: Option<Physical>,
}
/// All instants in monotonic milliseconds. For an expired lease, pass
/// the expiry instant instead of the time at which it was discovered.
#[derive(Default)]
pub struct Scheduler {
    online: HashSet<Connection>,
    generation: u64,
    offline: Option<Offline>,
    ended: HashMap<Connection, (String, End)>,
    deadline: Option<u64>,
}
impl Scheduler {
    pub fn connect(&mut self, c: Connection) -> bool {
        if self.deadline.is_some() || self.ended.contains_key(&c) {
            return false;
        }
        if self.online.insert(c) {
            self.generation += 1;
            self.offline = None;
        }
        true
    }
    pub fn disconnect(&mut self, c: Connection, now: u64) {
        self.disconnect_at(c, now, None);
    }
    fn disconnect_at(&mut self, c: Connection, now: u64, sample: Option<Physical>) {
        if self.online.remove(&c) && self.online.is_empty() {
            self.generation += 1;
            self.offline = Some(Offline {
                since: now,
                baseline: sample.map(|p| p.activity),
                sample,
                ready: false,
            });
        }
    }
    /// Invoke after fencing input and releasing keys on this binding.
    pub fn end_remote(&mut self, c: Connection, id: &str, owned: bool, now: u64) -> Result<End> {
        if id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err("invalid_request");
        }
        if let Some((old, result)) = self.ended.get(&c) {
            return if old == id {
                Ok(*result)
            } else {
                Err("stale_connection")
            };
        }
        if !self.online.contains(&c) {
            return Err("stale_connection");
        }
        self.disconnect(c, now);
        let result = if let Some(o) = &mut self.offline {
            o.ready = true;
            if owned {
                End::Started
            } else {
                End::Empty
            }
        } else {
            End::Deferred
        };
        self.ended.insert(c, (id.to_owned(), result));
        Ok(result)
    }
    pub fn shutdown(&mut self, now: u64, deadline: u64) {
        if self.deadline.is_none() {
            self.generation += 1;
            self.deadline = Some(deadline);
            self.online.clear();
            self.offline = Some(Offline {
                since: now,
                baseline: None,
                sample: None,
                ready: true,
            });
        }
    }
    pub fn due(&mut self, now: u64, sample: Option<Physical>) -> Option<Ticket> {
        let o = self.offline.as_mut()?;
        let elapsed = now.saturating_sub(o.since);
        if o.sample != sample {
            self.generation += 1;
            o.sample = sample;
        }
        if !o.ready && elapsed < 300_000 {
            match sample {
                None => o.baseline = None,
                Some(p) => {
                    o.baseline.get_or_insert(p.activity);
                }
            }
        }
        let ticket = Ticket(self.generation, sample);
        self.valid(ticket, now).then_some(ticket)
    }
    /// Re-sample at commit, even when no timer tick occurred while queued.
    pub fn commit_allowed(&self, t: Ticket, now: u64, latest: Option<Physical>) -> bool {
        self.valid(t, now) && latest == t.1
    }
    /// Checks scheduler state only. Native writes must call commit_allowed.
    pub fn valid(&self, t: Ticket, now: u64) -> bool {
        self.generation == t.0
            && self.online.is_empty()
            && self.offline.as_ref().is_some_and(|o| {
                let elapsed = now.saturating_sub(o.since);
                t.1 == o.sample
                    && !t.1.is_some_and(|p| p.held)
                    && (o.ready
                        || elapsed >= 300_000
                        || (elapsed >= 30_000
                            && t.1.zip(o.baseline).is_some_and(|(p, b)| p.activity != b)))
            })
            && self.deadline.is_none_or(|end| now < end)
    }
}

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowKey {
    pub id: WindowId,
    pub incarnation: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Pending,
    PendingVerify,
    Owned,
    Restoring,
    Invalid,
}
#[derive(Clone, Debug)]
pub struct OriginalWindowSnapshot<T> {
    pub key: WindowKey,
    pub original: T,
    pub last: T,
    /// A request whose write may have succeeded. Never treated as actual.
    pub pending: Option<T>,
    pub requested: [i32; 4],
    pub snapshot_id: u64,
    pub mutation_id: u64,
}
/// Serialize only this HWND. Destroy and drag invalidate an atomic fence
/// independently of any pending cross-process message.
pub struct Window<T> {
    key: WindowKey,
    sequence: Arc<AtomicU64>,
    rev: u64,
    phase: Phase,
    snapshot: Option<OriginalWindowSnapshot<T>>,
    physical: Option<Physical>,
}
impl<T: Clone> Window<T> {
    pub fn key(&self) -> WindowKey {
        self.key
    }
    pub fn revision(&self) -> u64 {
        self.rev
    }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn owned(&self) -> Option<&OriginalWindowSnapshot<T>> {
        self.snapshot
            .as_ref()
            .filter(|_| self.phase == Phase::Owned)
    }
    fn check(&self, rev: u64) -> Result<()> {
        if rev != self.rev || rev >= MAX {
            return Err(CHANGED);
        }
        if matches!(
            self.phase,
            Phase::Restoring | Phase::Pending | Phase::PendingVerify
        ) {
            return Err("window_busy");
        }
        Ok(())
    }
    fn advance(&mut self) {
        self.rev = (self.sequence.fetch_add(1, Ordering::Relaxed) + 1).min(MAX)
    }
    pub fn invalidate(&mut self) {
        self.advance();
        self.phase = Phase::Invalid;
        self.snapshot = None;
    }
    pub fn observe(&mut self, moved: impl FnOnce(&T) -> bool) -> bool {
        if self.owned().is_some_and(|s| moved(&s.last)) {
            self.invalidate();
            true
        } else {
            false
        }
    }
    /// A failed rollback with a verified residual still publishes ownership.
    pub fn resize(
        &mut self,
        rev: u64,
        before: T,
        moved: impl FnOnce(&T, &T) -> bool,
        changed: impl Fn(&T, &T) -> bool,
        write: impl FnOnce(&T) -> Result<(T, [i32; 4], Option<&'static str>)>,
    ) -> Result<T> {
        self.transaction(rev, before, moved, changed, |s, _| write(s))
    }
    fn transaction(
        &mut self,
        rev: u64,
        before: T,
        moved: impl FnOnce(&T, &T) -> bool,
        changed: impl Fn(&T, &T) -> bool,
        write: impl FnOnce(&T, &mut Option<T>) -> Result<(T, [i32; 4], Option<&'static str>)>,
    ) -> Result<T> {
        self.check(rev)?;
        if self.observe(|last| moved(last, &before)) {
            return Err("window_moved");
        }
        let first = self.snapshot.is_none();
        let frozen = self.snapshot.get_or_insert_with(|| OriginalWindowSnapshot {
            key: self.key,
            original: before.clone(),
            last: before.clone(),
            pending: None,
            requested: [0; 4],
            snapshot_id: rev,
            mutation_id: rev,
        });
        self.phase = Phase::Pending;
        let result = write(&before, &mut frozen.pending);
        if frozen.pending.is_some() {
            self.phase = Phase::PendingVerify;
            self.advance();
            self.snapshot
                .as_mut()
                .expect("pending snapshot")
                .mutation_id = self.rev;
            return Err(result.err().unwrap_or("pending_verify"));
        }
        if first
            && !result
                .as_ref()
                .is_ok_and(|(actual, _, _)| changed(&before, actual))
        {
            self.snapshot = None;
        }
        self.phase = if self.snapshot.is_some() {
            Phase::Owned
        } else {
            Phase::Invalid
        };
        let (actual, requested, error) = match result {
            Err("window_moved") => {
                self.invalidate();
                return Err("window_moved");
            }
            other => other?,
        };
        if changed(&before, &actual) {
            self.advance();
            let rev = self.rev;
            let s = self.snapshot.as_mut().expect("frozen before native write");
            s.last = actual.clone();
            s.requested = requested;
            s.mutation_id = rev;
            if changed(&s.original, &actual) {
                self.phase = Phase::Owned
            } else {
                self.snapshot = None;
                self.phase = Phase::Invalid
            }
        }
        match error {
            Some(e) => Err(e),
            None => Ok(actual),
        }
    }
    /// Only a fresh, identity-checked read may promote an uncertain write.
    /// A read error leaves PendingVerify intact for a later poll.
    fn reconcile(&mut self, actual: T, same: impl Fn(&T, &T) -> bool) -> Result<()> {
        if self.phase != Phase::PendingVerify {
            return Ok(());
        }
        let frozen = self.snapshot.as_ref().ok_or("no_snapshot")?;
        if same(&actual, &frozen.original) {
            self.invalidate();
            return Ok(());
        }
        if !same(&actual, &frozen.last)
            && !frozen.pending.as_ref().is_some_and(|p| same(&actual, p))
        {
            self.invalidate();
            return Err("manual_override");
        }
        self.advance();
        let frozen = self.snapshot.as_mut().ok_or("no_snapshot")?;
        frozen.last = actual;
        frozen.pending = None;
        frozen.mutation_id = self.rev;
        self.phase = Phase::Owned;
        Ok(())
    }
    pub fn restore(
        &mut self,
        rev: u64,
        write: impl FnOnce(&OriginalWindowSnapshot<T>) -> Result<()>,
    ) -> Result<()> {
        self.check(rev)?;
        let s = self.snapshot.as_ref().ok_or("no_snapshot")?;
        self.phase = Phase::Restoring;
        let result = write(s);
        if result.is_ok() || matches!(result, Err("window_moved" | "manual_override")) {
            self.invalidate()
        } else {
            self.phase = Phase::Owned
        }
        result
    }
}
pub struct Slot<T> {
    key: WindowKey,
    live: AtomicBool,
    locations: AtomicU64,
    window: Mutex<Window<T>>,
}
impl<T: Clone> Slot<T> {
    pub fn live(&self) -> bool {
        self.live.load(Ordering::Acquire)
    }
    pub fn run<R>(&self, f: impl FnOnce(&mut Window<T>) -> Result<R>) -> Result<R> {
        let mut w = self.window.lock().map_err(|_| "window_busy")?;
        if !self.live() {
            return Err(CHANGED);
        }
        let result = f(&mut w);
        if !self.live() {
            w.invalidate();
            return Err(CHANGED);
        }
        result
    }
}
pub struct Directory<T> {
    slots: HashMap<isize, Arc<Slot<T>>>,
    sequence: Arc<AtomicU64>,
}
impl<T: Clone> Default for Directory<T> {
    fn default() -> Self {
        Self {
            slots: HashMap::new(),
            sequence: Arc::default(),
        }
    }
}
impl<T: Clone> Directory<T> {
    pub fn bind(&mut self, id: WindowId) -> Result<Arc<Slot<T>>> {
        if id.pid == 0 || id.hwnd == 0 || id.created_filetime == 0 {
            return Err("window_unavailable");
        }
        if let Some(old) = self.slots.get(&id.hwnd) {
            if old.key.id == id {
                return Ok(old.clone());
            }
            self.destroy(id.hwnd);
        }
        let rev = self.sequence.fetch_add(1, Ordering::Relaxed) + 1;
        if rev >= MAX {
            return Err(CHANGED);
        }
        let key = WindowKey {
            id,
            incarnation: rev,
        };
        let window = Window {
            key,
            sequence: self.sequence.clone(),
            rev,
            phase: Phase::Invalid,
            snapshot: None,
            physical: None,
        };
        let slot = Arc::new(Slot {
            key,
            live: AtomicBool::new(true),
            locations: AtomicU64::new(0),
            window: Mutex::new(window),
        });
        self.slots.insert(id.hwnd, slot.clone());
        Ok(slot)
    }
    pub fn destroy(&mut self, h: isize) {
        if let Some(old) = self.slots.remove(&h) {
            old.live.store(false, Ordering::Release);
        }
    }
    pub fn slots(&self) -> Vec<Arc<Slot<T>>> {
        self.slots.values().cloned().collect()
    }
}
/// Operation-specific fields after the existing input path has consumed
/// its authenticated scope, lease, frame and sequence. Do not create a
/// second sequence counter or accept raw HWNDs from a client.
#[derive(Deserialize, Debug)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Command {
    ApplyRatio {
        w: u32,
        h: u32,
        geometry_rev: u64,
    },
    RestoreWindow {
        geometry_rev: u64,
    },
    SaveAppRatio {
        app_key: String,
        ratio_revision: u64,
        w: u32,
        h: u32,
    },
    DeleteAppRatio {
        app_key: String,
        ratio_revision: u64,
    },
    ResizeWindow {
        width: u32,
        height: u32,
    },
}
impl Command {
    pub fn decode(body: &[u8], negotiated: bool) -> Result<Self> {
        let mut cmd: Self = serde_json::from_slice(body).map_err(|_| "invalid_request")?;
        if !negotiated && !matches!(cmd, Self::ResizeWindow { .. }) {
            return Err("unsupported");
        }
        match &mut cmd {
            Self::ApplyRatio { geometry_rev, .. } | Self::RestoreWindow { geometry_rev }
                if *geometry_rev > MAX =>
            {
                return Err(CHANGED)
            }
            Self::SaveAppRatio {
                app_key,
                ratio_revision,
                ..
            }
            | Self::DeleteAppRatio {
                app_key,
                ratio_revision,
            } => {
                if !valid(app_key) {
                    return Err("unstable_app");
                }
                if *ratio_revision > MAX {
                    return Err("prefs_conflict");
                }
            }
            Self::ResizeWindow { width, height } => {
                Ratio::new(*width, *height).map_err(|_| "invalid_size")?;
            }
            _ => {}
        }
        if let Self::ApplyRatio { w, h, .. } | Self::SaveAppRatio { w, h, .. } = &mut cmd {
            let r = Ratio::new(*w, *h)?;
            *w = r.w;
            *h = r.h;
        }
        Ok(cmd)
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub app_kind: &'static str,
    pub ratio_savable: bool,
    pub ratio_resizable: bool,
    pub resized_by_remote: bool,
    pub geometry_rev: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visible_width: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visible_height: Option<i32>,
}
impl<T: Clone> Window<T> {
    /// Only for authorized ordinary window rows on negotiated connections.
    pub fn row(&self, kind: &str, stable: bool, resizable: bool, visible: Option<[i32; 2]>) -> Row {
        let size = visible.filter(|[w, h]| *w > 0 && *h > 0);
        let app_kind = match kind {
            "editor" => "editor",
            "sheet" => "sheet",
            "chat" => "chat",
            "document" => "document",
            "media" => "media",
            _ => "generic",
        };
        Row {
            app_kind,
            ratio_savable: stable,
            ratio_resizable: resizable,
            resized_by_remote: self.owned().is_some(),
            geometry_rev: self.rev,
            visible_width: size.map(|s| s[0]),
            visible_height: size.map(|s| s[1]),
        }
    }
}
#[cfg(test)]
#[test]
fn negotiated_command_fields() {
    let body = br#"{"type":"apply_ratio","w":16,"h":10,"geometryRev":5}"#;
    assert!(matches!(
        Command::decode(body, true),
        Ok(Command::ApplyRatio {
            w: 8,
            h: 5,
            geometry_rev: 5
        })
    ));
    assert!(Command::decode(body, false).is_err());
    assert!(Command::decode(
        br#"{"type":"resize_window","width":900,"height":1400}"#,
        false
    )
    .is_ok());
    for bad in [
        r#"{"type":"apply_ratio","w":1.5,"h":1,"geometryRev":5}"#,
        r#"{"type":"restore_window","geometryRev":1,"hwnd":2}"#,
        r#"{"type":"save_app_ratio","appKey":"abc","ratioRevision":0,"w":1,"h":2}"#,
        r#"{"type":"restore_window","geometryRev":9007199254740992}"#,
    ] {
        assert!(Command::decode(bad.as_bytes(), true).is_err())
    }
}

#[cfg(windows)]
pub mod native {
    use super::*;
    use nx_win::in_process::placement::{self, OriginalWindowPlacement as State, WindowEvent};
    pub struct RemoteGeometry {
        pub prefs: Preferences,
        pub clock: Mutex<Scheduler>,
        pub windows: Mutex<Directory<State>>,
        pub(super) sample: Arc<dyn Fn() -> Option<Physical> + Send + Sync>,
    }
    impl RemoteGeometry {
        /// Read a coherent physical sample directly from the observer.
        /// None disables the early shortcut and uses strict pixel checks.
        pub fn open(
            store: &Store,
            sample: impl Fn() -> Option<Physical> + Send + Sync + 'static,
        ) -> Self {
            Self {
                sample: Arc::new(sample),
                prefs: Preferences::open(store),
                clock: Mutex::default(),
                windows: Mutex::default(),
            }
        }
        pub fn due(&self, now: u64) -> Result<Option<Ticket>> {
            let sample = (self.sample)();
            Ok(self
                .clock
                .lock()
                .map_err(|_| "window_busy")?
                .due(now, sample))
        }
        pub fn event(&self, event: WindowEvent) -> Result<()> {
            self.event_with(event, placement::capture, || (self.sample)())
        }
        fn event_with(
            &self,
            event: WindowEvent,
            read: impl Fn(WindowId) -> Result<State>,
            sample: impl Fn() -> Option<Physical>,
        ) -> Result<()> {
            let h = match event {
                WindowEvent::Location(h) => {
                    let slot = self
                        .windows
                        .lock()
                        .map_err(|_| "window_busy")?
                        .slots
                        .get(&h)
                        .cloned();
                    if let Some(slot) = slot {
                        slot.locations.fetch_add(1, Ordering::AcqRel);
                        slot.run(|w| w.refresh(read, sample))?;
                    }
                    return Ok(());
                }
                WindowEvent::Destroy(h) | WindowEvent::Drag(h) | WindowEvent::Minimize(h) => h,
            };
            let mut windows = self.windows.lock().map_err(|_| "window_busy")?;
            let takeover = matches!(event, WindowEvent::Drag(_) | WindowEvent::Minimize(_))
                && windows.slots.contains_key(&h);
            windows.destroy(h);
            if takeover {
                Err("manual_override")
            } else {
                Ok(())
            }
        }
        /// Close admission before releasing input. Bound the caller's wait
        /// even if another process blocks in synchronous User32 code.
        pub fn shutdown(
            self: &Arc<Self>,
            deadline: std::time::Instant,
            release: impl FnOnce() + Send + 'static,
            allowed: impl Fn(WindowKey) -> bool + Send + 'static,
        ) -> Result<Vec<(WindowKey, Result<()>)>> {
            let start = std::time::Instant::now();
            let limit = deadline.saturating_duration_since(start).as_millis() as u64;
            self.clock
                .lock()
                .map_err(|_| "window_busy")?
                .shutdown(0, limit);
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let owner = self.clone();
            std::thread::Builder::new()
                .name("nx-geometry-cleanup".into())
                .spawn(move || {
                    release();
                    let now = || start.elapsed().as_millis() as u64;
                    let ticket = owner
                        .clock
                        .lock()
                        .ok()
                        .and_then(|mut s| s.due(now(), (owner.sample)()));
                    let result = ticket
                        .ok_or("cleanup_timeout")
                        .and_then(|t| owner.restore_due(t, now, allowed));
                    let _ = tx.send(result);
                })
                .map_err(|_| "window_busy")?;
            rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .map_err(|_| "cleanup_timeout")?
        }
        /// Run on the cleanup worker after input release. Clock and event pumps
        /// remain independent of this worker even when a native window hangs.
        pub fn restore_due(
            &self,
            ticket: Ticket,
            now: impl Fn() -> u64,
            allowed: impl Fn(WindowKey) -> bool,
        ) -> Result<Vec<(WindowKey, Result<()>)>> {
            let valid = || {
                self.clock
                    .lock()
                    .is_ok_and(|clock| clock.commit_allowed(ticket, now(), (self.sample)()))
            };
            let slots = self.windows.lock().map_err(|_| "window_busy")?.slots();
            let mut report = vec![];
            for slot in slots {
                if !valid() {
                    break;
                }
                let result = slot.run(|w| {
                    let location = slot.locations.load(Ordering::Acquire);
                    w.refresh(placement::capture, || (self.sample)())?;
                    let rev = w.revision();
                    let baseline = w.physical;
                    w.restore(rev, |s| {
                        let guard = || {
                            slot.live()
                                && allowed(s.key)
                                && slot.locations.load(Ordering::Acquire) == location
                                && valid()
                        };
                        if !guard() {
                            return Err("window_busy");
                        }
                        placement::restore_window_placement(
                            &s.original,
                            &s.last,
                            || active(baseline, (self.sample)()),
                            guard,
                        )
                        .map(|_| ())
                    })
                });
                if result != Err("no_snapshot") {
                    report.push((slot.key, result))
                }
            }
            Ok(report)
        }
    }
    #[test]
    fn location_with_physical_one_pixel_yields() {
        let owner = RemoteGeometry {
            prefs: Preferences(Mutex::new(Some(FileData::empty()))),
            sample: Arc::new(|| {
                Some(Physical {
                    generation: 2,
                    activity: 2,
                    held: false,
                })
            }),
            clock: Mutex::default(),
            windows: Mutex::default(),
        };
        let id = WindowId {
            hwnd: 11,
            pid: 12,
            created_filetime: 13,
        };
        let slot = owner.windows.lock().unwrap().bind(id).unwrap();
        let r = placement::Bounds {
            left: 10,
            top: 10,
            right: 610,
            bottom: 410,
        };
        let state = State {
            id,
            placement: Default::default(),
            was_maximized: false,
            iconic: false,
            normal_screen: r,
            outer: r,
            visible: r,
            approximate: false,
            display: Default::default(),
            tool_window: false,
        };
        let mut last = state.clone();
        last.outer.right += 100;
        slot.run(|w| {
            w.resize(
                w.rev,
                state,
                |_, _| false,
                |a, b| a != b,
                |_| Ok((last.clone(), [0; 4], None)),
            )
        })
        .unwrap();
        let mut now = last.clone();
        now.outer.right += 1;
        assert!(placement::relinquish(&last, &now, true, false));
        let quiet = Some(Physical {
            generation: 1,
            activity: 1,
            held: false,
        });
        slot.run(|w| {
            w.physical = quiet;
            Ok(())
        })
        .unwrap();
        owner
            .event_with(
                WindowEvent::Location(id.hwnd),
                |_| Ok(now.clone()),
                || quiet,
            )
            .unwrap();
        assert!(slot.run(|w| Ok(w.owned().is_some())).unwrap());
        let result = owner.event_with(
            WindowEvent::Location(id.hwnd),
            |_| Ok(now.clone()),
            || (owner.sample)(),
        );
        assert_eq!(result, Err("manual_override"));
        assert!(slot.run(|w| Ok(w.owned().is_none())).unwrap());
        assert_eq!(
            owner.event(WindowEvent::Drag(id.hwnd)),
            Err("manual_override")
        );
        assert!(!slot.live());
        assert_eq!(owner.event(WindowEvent::Drag(id.hwnd)), Ok(()));
    }
    fn active(baseline: Option<Physical>, now: Option<Physical>) -> bool {
        now.is_none_or(|p| p.held || Some(p) != baseline)
    }
    impl Window<State> {
        fn refresh(
            &mut self,
            read: impl Fn(WindowId) -> Result<State>,
            sample: impl Fn() -> Option<Physical>,
        ) -> Result<()> {
            if self.snapshot.is_none() {
                return Ok(());
            }
            let actual = read(self.key.id)?;
            let physical = active(self.physical, sample());
            if self.phase == Phase::PendingVerify {
                return self.reconcile(actual, |a, b| {
                    a.tool_window == b.tool_window && !placement::relinquish(a, b, true, false)
                });
            }
            if self.observe(|last| placement::relinquish(last, &actual, physical, false)) {
                return Err("manual_override");
            }
            Ok(())
        }
    }
    impl Slot<State> {
        pub fn restore_window(
            &self,
            rev: u64,
            sample: impl Fn() -> Option<Physical>,
            allowed: impl Fn() -> bool,
        ) -> Result<()> {
            self.run(|w| {
                let location = self.locations.load(Ordering::Acquire);
                w.refresh(placement::capture, &sample)?;
                let baseline = w.physical;
                let input = sample();
                w.restore(rev, |s| {
                    placement::restore_window_placement(
                        &s.original,
                        &s.last,
                        || active(baseline, sample()),
                        || {
                            self.live()
                                && allowed()
                                && self.locations.load(Ordering::Acquire) == location
                                && input == sample()
                        },
                    )
                    .map(|_| ())
                })
            })
        }
        pub fn resize_outer(
            &self,
            width: u32,
            height: u32,
            sample: impl Fn() -> Option<Physical>,
            allowed: impl Fn() -> bool,
        ) -> Result<State> {
            self.run(|w| {
                w.refresh(placement::capture, &sample)?;
                let before = placement::capture(w.key.id)?;
                let input = sample();
                let rev = w.rev;
                let result = w.transaction(
                    rev,
                    before,
                    |_, _| false,
                    |a, b| a.outer != b.outer,
                    |s, pending| {
                        let mut wrote = false;
                        let outcome = nx_win::in_process::controls::resize_guarded(
                            s.id,
                            width.into(),
                            height.into(),
                            || self.live() && allowed() && sample() == input,
                        );
                        let mut expected = s.clone();
                        if let Ok([x, y]) = outcome {
                            expected.outer.right = expected.outer.left.saturating_add(x);
                            expected.outer.bottom = expected.outer.top.saturating_add(y);
                            wrote = true;
                        }
                        if !wrote && outcome != Err("resize_failed") {
                            return Err(outcome.unwrap_err());
                        }
                        *pending = Some(expected);
                        let actual = placement::capture(s.id)?;
                        *pending = None;
                        let r = actual.outer;
                        Ok((actual, [r.left, r.top, r.right, r.bottom], outcome.err()))
                    },
                );
                if w.rev != rev {
                    w.physical = input
                }
                result
            })
        }
        pub fn apply_ratio(
            &self,
            rev: u64,
            ratio: Ratio,
            sample: impl Fn() -> Option<Physical>,
            allowed: impl Fn() -> bool,
        ) -> Result<State> {
            self.apply_sized(rev, ratio, None, sample, allowed)
        }
        pub fn apply_sized(
            &self,
            rev: u64,
            ratio: Ratio,
            logical: Option<[u32; 2]>,
            sample: impl Fn() -> Option<Physical>,
            allowed: impl Fn() -> bool,
        ) -> Result<State> {
            self.run(|w| {
                if w.phase == Phase::PendingVerify {
                    w.refresh(placement::capture, &sample)?;
                }
                let before = placement::capture(w.key.id)?;
                let input = sample();
                let physical = active(w.physical, input);
                let prior = w.rev;
                let result = w.transaction(
                    rev,
                    before,
                    |last, now| placement::relinquish(last, now, physical, false),
                    |a, b| a.outer != b.outer || a.was_maximized != b.was_maximized,
                    |s, pending| {
                        let guard = || self.live() && allowed() && sample() == input;
                        let applied = match logical {
                            Some(size) => {
                                placement::apply_saved_ratio(s, [ratio.w, ratio.h], size, guard)
                            }
                            None => placement::apply_visible_ratio(s, [ratio.w, ratio.h], guard),
                        };
                        let (actual, r, error) = match applied {
                            Ok(a) => (a.actual, a.requested, None),
                            Err(e) => match e.residual {
                                Some(placement::Residual::PendingVerify(expected)) => {
                                    *pending = Some(*expected);
                                    return Err(e.code);
                                }
                                Some(placement::Residual::Verified(actual)) => {
                                    let r = actual.outer;
                                    (*actual, r, Some(e.code))
                                }
                                None => return Err(e.code),
                            },
                        };
                        Ok((actual, [r.left, r.top, r.right, r.bottom], error))
                    },
                );
                if w.rev != prior && w.snapshot.as_ref().is_some_and(|s| s.mutation_id == w.rev) {
                    w.physical = input
                }
                result
            })
        }
        pub fn poll(&self, sample: impl Fn() -> Option<Physical>) -> Result<()> {
            self.run(|w| w.refresh(placement::capture, sample))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: &str = "0123456789abcdef0123456789abcdef";
    const R: Ratio = Ratio { w: 9, h: 14 };
    fn stable() -> Option<String> {
        Some(KEY.into())
    }
    fn prefs() -> Preferences {
        Preferences(Mutex::new(Some(FileData::empty())))
    }
    #[test]
    fn saved_size_updates_even_at_identical_ratio() {
        let p = prefs();
        let mut encoded = vec![];
        for (rev, size) in [[900, 1400], [990, 1540]].into_iter().enumerate() {
            assert_eq!(
                p.commit_size(rev as u64, KEY, Some(R), Some(size), stable, |data| {
                    encoded = data.to_vec();
                    Ok(())
                }),
                Ok(rev as u64 + 1)
            );
            assert_eq!(
                FileData::parse(&encoded).unwrap().sizes.get(KEY),
                Some(&size)
            );
        }
        assert_eq!(
            p.commit(2, KEY, None, stable, |data| {
                encoded = data.to_vec();
                Ok(())
            }),
            Ok(3)
        );
        assert!(FileData::parse(&encoded).unwrap().sizes.is_empty());
    }
    #[test]
    fn strict_json() {
        for bytes in [&[][..], &[255], &vec![32; CAP + 1]] {
            assert!(FileData::parse(bytes).is_none())
        }
        for s in [
            r#"{"schema":1,"schema":1,"revision":0,"apps":{}}"#,
            r#"{"schema":2,"revision":0,"apps":{}}"#,
            r#"{"schema":1,"revision":9007199254740992,"apps":{}}"#,
            r#"{"schema":1,"revision":-1,"apps":{}}"#,
            r#"[1,0,{}]"#,
        ] {
            assert!(FileData::parse(s.as_bytes()).is_none())
        }
        for value in [
            r#"{"w":1,"w":1,"h":1}"#,
            r#"{"w":2,"h":2}"#,
            r#"{"w":1.0,"h":2}"#,
            r#"{"w":-1,"h":2}"#,
            r#"{"w":0,"h":2}"#,
            r#"{"w":16385,"h":2}"#,
            r#"[1,2]"#,
        ] {
            let s = format!(r#"{{"schema":1,"revision":0,"apps":{{"{KEY}":{value}}}}}"#);
            assert!(FileData::parse(s.as_bytes()).is_none(), "{value}")
        }
        let entry = format!(r#""{KEY}":{{"w":1,"h":2}}"#);
        for body in [
            format!("{entry},{entry}"),
            entry.replace(KEY, "xyz"),
            entry.to_uppercase(),
            entry.replace(KEY, &"g".repeat(32)),
        ] {
            assert!(FileData::parse(
                format!(r#"{{"schema":1,"revision":1,"apps":{{{body}}}}}"#).as_bytes()
            )
            .is_none())
        }
    }
    #[test]
    fn private_roundtrip_corruption_is_read_only() {
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("ratio-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let store = Store::new(&dir, dir.join("home")).unwrap();
        std::fs::create_dir(store.data_dir()).unwrap();
        let path = store.data_dir().join(FILE);
        let p = Preferences::open(&store);
        assert_eq!(p.update(&store, 0, KEY, Some(R), stable), Ok(1));
        assert_eq!(
            Preferences::open(&store).project([KEY]).unwrap(),
            (1, Apps::from([(KEY.to_string(), R)]))
        );
        std::fs::write(&path, b"{").unwrap();
        assert_eq!(
            Preferences::open(&store).update(&store, 1, KEY, None, stable),
            Err(UNAVAILABLE)
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(store.data_dir()).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn failure_and_idempotence() {
        let p = prefs();
        assert_eq!(p.commit(0, KEY, None, stable, |_| panic!()), Ok(0));
        assert_eq!(
            p.commit(0, KEY, Some(R), stable, |_| Err(UNAVAILABLE)),
            Err(UNAVAILABLE)
        );
        assert_eq!(p.project([KEY]).unwrap(), (0, Apps::new()));
        assert_eq!(p.commit(0, KEY, Some(R), stable, |_| Ok(())), Ok(1));
        assert_eq!(p.commit(1, KEY, Some(R), stable, |_| panic!()), Ok(1));
        assert!(p.project(["unrelated"]).unwrap().1.is_empty());
        let changed = std::cell::Cell::new(false);
        assert_eq!(
            p.commit(
                1,
                KEY,
                None,
                || if changed.replace(true) {
                    None
                } else {
                    stable()
                },
                |_| panic!()
            ),
            Err("unstable_app")
        );
        assert_eq!(
            p.commit(1, KEY, None, || None, |_| panic!()),
            Err("unstable_app")
        );
    }
    #[test]
    fn same_revision_concurrent() {
        let p = prefs();
        std::thread::scope(|scope| {
            let write = || p.commit(0, KEY, Some(R), stable, |_| Ok(()));
            let a = scope.spawn(write);
            let b = scope.spawn(write);
            let results = [a.join().unwrap(), b.join().unwrap()];
            assert!(results.contains(&Ok(1)) && results.contains(&Err("prefs_conflict")))
        })
    }
    #[test]
    fn full_table_and_revision_limit() {
        let mut data = FileData::empty();
        for n in 0..1024 {
            data.apps.insert(format!("{n:032x}"), R);
        }
        let p = Preferences(Mutex::new(Some(data)));
        assert_eq!(
            p.commit(0, KEY, Some(R), stable, |_| panic!()),
            Err("prefs_full")
        );
        let k = "0".repeat(32);
        assert_eq!(
            p.commit(
                0,
                &k,
                Some(Ratio { w: 1, h: 1 }),
                || Some(k.clone()),
                |_| Ok(())
            ),
            Ok(1)
        );
        assert_eq!(p.commit(1, &k, None, || Some(k.clone()), |_| Ok(())), Ok(2));
        p.0.lock().unwrap().as_mut().unwrap().revision = MAX;
        assert_eq!(
            p.commit(MAX, KEY, Some(R), stable, |_| panic!()),
            Err(UNAVAILABLE)
        )
    }
    fn id(hwnd: isize) -> WindowId {
        WindowId {
            hwnd,
            pid: 1,
            created_filetime: 2,
        }
    }
    fn resize(w: &mut Window<i32>, from: i32, to: i32) -> Result<i32> {
        w.resize(
            w.rev,
            from,
            |a, b| a != b,
            |a, b| a != b,
            |_| Ok((to, [0; 4], None)),
        )
    }
    #[test]
    fn frozen_original_distinct_windows_and_one_restore() {
        let mut dir = Directory::default();
        let a = dir.bind(id(1)).unwrap();
        let b = dir.bind(id(2)).unwrap();
        a.run(|w| {
            resize(w, 0, 0)?;
            assert!(w.owned().is_none());
            for n in 0..100 {
                resize(w, n, n + 1)?;
            }
            let s = w.owned().unwrap();
            assert_eq!((s.original, s.last), (0, 100));
            let rev = w.rev;
            assert_eq!(w.restore(rev, |_| Err("window_busy")), Err("window_busy"));
            w.restore(rev, |_| Ok(()))?;
            assert_eq!(w.restore(rev, |_| panic!()), Err(CHANGED));
            assert_eq!(w.restore(w.rev, |_| panic!()), Err("no_snapshot"));
            Ok(())
        })
        .unwrap();
        b.run(|w| {
            resize(w, 7, 8)?;
            assert_eq!(w.owned().unwrap().original, 7);
            Ok(())
        })
        .unwrap()
    }
    #[test]
    fn takeover_and_same_process_reuse() {
        let mut dir = Directory::default();
        let a = dir.bind(id(1)).unwrap();
        let rev = a
            .run(|w| {
                resize(w, 1, 2)?;
                let rev = w.rev;
                assert!(w.observe(|_| true));
                assert!(w.rev > rev);
                assert!(w.owned().is_none());
                resize(w, 4, 5)?;
                Ok(w.rev)
            })
            .unwrap();
        dir.destroy(1);
        let b = dir.bind(id(1)).unwrap();
        assert_eq!(a.run::<()>(|_| panic!()), Err(CHANGED));
        b.run(|w| {
            assert!(w.rev > rev && w.owned().is_none());
            assert_eq!(w.restore(rev, |_| panic!()), Err(CHANGED));
            Ok(())
        })
        .unwrap()
    }
    #[test]
    fn uncertain_write_freezes_before_and_promotes_only_on_readback() {
        let mut dir = Directory::default();
        dir.bind(id(1))
            .unwrap()
            .run(|w| {
                let same = |a: &i32, b: &i32| a == b;
                for before in [1, 2] {
                    let rev = w.rev;
                    assert_eq!(
                        w.transaction(
                            rev,
                            before,
                            |_, _| false,
                            |a, b| a != b,
                            |_, pending| {
                                *pending = Some(before + 1);
                                Err("monitor_unavailable")
                            }
                        ),
                        Err("monitor_unavailable")
                    );
                    assert_eq!(w.phase(), Phase::PendingVerify);
                    let s = w.snapshot.as_ref().unwrap();
                    assert_eq!(
                        (s.original, s.last, s.pending),
                        (1, before, Some(before + 1))
                    );
                    assert!(w.owned().is_none());
                    assert_eq!(w.restore(w.rev, |_| panic!()), Err("window_busy"));
                    w.reconcile(before + 1, same)?;
                }
                w.restore(w.rev, |s| {
                    assert_eq!((s.original, s.last), (1, 3));
                    Ok(())
                })
            })
            .unwrap()
    }
    #[test]
    fn failed_rollback_preserves_first() {
        let mut dir = Directory::default();
        dir.bind(id(1))
            .unwrap()
            .run(|w| {
                resize(w, 1, 2)?;
                assert_eq!(
                    w.resize(
                        w.rev,
                        2,
                        |_, _| false,
                        |a, b| a != b,
                        |_| Ok((3, [0; 4], Some("restore_failed")))
                    ),
                    Err("restore_failed")
                );
                let s = w.owned().unwrap();
                assert_eq!((s.original, s.last), (1, 3));
                Ok(())
            })
            .unwrap()
    }
    const A: Connection = Connection {
        session: 1,
        generation: 1,
    };
    const B: Connection = Connection {
        session: 2,
        generation: 1,
    };
    fn offline() -> Scheduler {
        let mut s = Scheduler::default();
        s.connect(A);
        s.disconnect(A, 0);
        s
    }
    #[test]
    fn r6_first_thirty_seconds_count_after_disconnect() {
        let mut s = Scheduler::default();
        let mut p = Physical::default();
        s.connect(A);
        s.disconnect_at(A, 0, Some(p));
        p.record(PhysicalEvent::Motion, false);
        assert!(s.due(5000, Some(p)).is_none());
        assert!(s.due(29999, Some(p)).is_none());
        assert!(s.due(30000, Some(p)).is_some());
    }
    #[test]
    fn old_release_is_not_activity() {
        let mut s = offline();
        let mut input = Physical::initial(true);
        for _ in 0..7 {
            input.record(PhysicalEvent::Press, true);
        }
        assert!(s.due(30000, Some(input)).is_none());
        input.record(PhysicalEvent::Release, false);
        assert_eq!((input.generation, input.activity), (8, 7));
        assert!(
            s.due(30001, Some(input)).is_none(),
            "old release issued a ticket"
        );
        assert!(s.due(30002, Some(input)).is_none());
        input.record(PhysicalEvent::Wheel, false);
        let ticket = s.due(30003, Some(input)).unwrap();
        input.record(PhysicalEvent::Motion, false);
        assert!(!s.commit_allowed(ticket, 30004, Some(input)));
    }
    #[test]
    fn new_press_revokes_issued_ticket() {
        let mut s = offline();
        s.due(
            30000,
            Some(Physical {
                generation: 7,
                activity: 7,
                held: false,
            }),
        );
        let ticket = s
            .due(
                30001,
                Some(Physical {
                    generation: 8,
                    activity: 8,
                    held: false,
                }),
            )
            .unwrap();
        s.due(
            30002,
            Some(Physical {
                generation: 9,
                activity: 9,
                held: true,
            }),
        );
        assert!(!s.valid(ticket, 30002), "old ticket survived a fresh press");
    }
    #[test]
    fn input_threshold_and_release() {
        let mut s = offline();
        let mut p = Physical::default();
        p.record(PhysicalEvent::Motion, false);
        assert!(s.due(29999, Some(p)).is_none());
        assert!(s.due(30000, Some(p)).is_none());
        p.record(PhysicalEvent::Press, true);
        assert!(s.due(30001, Some(p)).is_none());
        p.record(PhysicalEvent::Release, false);
        assert!(s.due(30002, Some(p)).is_some())
    }
    #[test]
    fn commit_fences_motion_without_a_timer_tick() {
        let mut s = offline();
        let sample = |generation, activity, held| {
            Some(Physical {
                generation,
                activity,
                held,
            })
        };
        s.due(30000, sample(7, 7, true));
        assert!(s.due(30001, sample(8, 7, false)).is_none());
        assert!(s.due(30002, sample(9, 9, true)).is_none());
        let t = s.due(30003, sample(10, 9, false)).unwrap();
        assert!(s.commit_allowed(t, 30004, sample(10, 9, false)));
        for changed in [
            sample(11, 11, true),
            sample(11, 11, false),
            sample(11, 9, false),
            None,
        ] {
            assert!(!s.commit_allowed(t, 30004, changed));
        }
        assert!(s.due(30005, None).is_none());
        assert!(s.due(300_000, None).is_some());
    }
    #[test]
    fn grace_and_reconnect() {
        let mut s = offline();
        s.disconnect(A, 10000);
        assert!(s.due(299999, None).is_none());
        let ticket = s.due(300000, None).unwrap();
        s.connect(B);
        assert!(!s.valid(ticket, 300001));
        s.disconnect(B, 400000);
        assert!(s.due(699999, None).is_none());
        s.connect(A);
        assert!(s.due(700000, None).is_none());
        s.disconnect(A, 700001);
        assert!(s.due(2000000, None).is_some())
    }
    #[test]
    fn two_phones_route_replacement_and_explicit_end() {
        let mut s = Scheduler::default();
        s.connect(A);
        s.connect(B);
        let c = Connection { generation: 2, ..A };
        s.connect(c);
        s.disconnect(A, 0);
        assert_eq!(s.end_remote(A, "a", true, 1), Err("stale_connection"));
        assert_eq!(s.end_remote(B, "b", true, 2), Ok(End::Deferred));
        s.disconnect(A, 3);
        assert!(s.due(500000, None).is_none());
        assert_eq!(s.end_remote(c, "c", true, 500001), Ok(End::Started));
        assert_eq!(s.end_remote(c, "c", true, 500002), Ok(End::Started));
        assert_eq!(s.end_remote(c, "?", true, 500002), Err("invalid_request"));
        assert!(s.due(500002, None).is_some())
    }
    #[test]
    fn last_loss_determines_grace_and_shutdown() {
        let mut s = Scheduler::default();
        s.connect(A);
        s.connect(B);
        s.end_remote(A, "a", true, 0).unwrap();
        s.disconnect(B, 1);
        assert!(s.due(300000, None).is_none());
        s.shutdown(300000, 300005);
        assert!(!s.connect(B));
        let t = s.due(300000, None).unwrap();
        assert!(!s.valid(t, 300005))
    }
    #[test]
    fn four_percent_candidate_boundary() {
        let target = Ratio::new(3, 4).unwrap();
        for w in [779, 780, 781] {
            let (a, b) = Ratio::new(w, 1000).unwrap().products(target);
            assert_eq!(25 * a.abs_diff(b) <= b, w <= 780);
        }
    }
    #[test]
    fn shared_vectors() {
        use serde_json::Value;
        let v: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/ratio_vectors.json"
        ))
        .unwrap();
        let pair = |v: &Value| -> [u32; 2] { serde_json::from_value(v.clone()).unwrap() };
        let r = |v: &Value| {
            let [w, h] = pair(v);
            Ratio::new(w, h).unwrap()
        };
        for row in v["fit"].as_array().unwrap() {
            let [w, h] = pair(&row[0]);
            assert_eq!(
                Ratio::fit(w, h).ok(),
                (!row[1].is_null()).then(|| r(&row[1]))
            )
        }
        for row in v["snap"].as_array().unwrap() {
            assert_eq!(r(&row[0]).snap(), r(&row[1]), "{row}")
        }
        for row in v["near"].as_array().unwrap() {
            assert_eq!(r(&row[0]).near(r(&row[1])), row[2].as_bool().unwrap())
        }
        for row in v["buttons"].as_array().unwrap() {
            let saved = (!row["saved"].is_null()).then(|| r(&row["saved"]));
            let out = recommendations(
                row["kind"].as_str().unwrap(),
                row["wide"].as_bool().unwrap(),
                r(&row["fit"]),
                saved,
                row["narrow"].as_bool().unwrap(),
            );
            assert_eq!(
                out,
                row["out"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(r)
                    .collect::<Vec<_>>()
            );
            assert!((2..=3).contains(&out.len()))
        }
        assert_eq!(Ratio::new(16, 10).unwrap().label(), "16:10");
        assert!(landscape(1, 1, Some(true)));
        assert!(!landscape(1, 1, None))
    }
}
