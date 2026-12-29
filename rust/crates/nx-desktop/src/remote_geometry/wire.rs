//! Per-service geometry owner. Only the input path supplies a mutation guard.
use super::{native::RemoteGeometry, *};
use nx_vault::{json::Json, sha256::sha256};
use nx_win::in_process::{
    application_identity,
    input::physical,
    placement::{self, WindowEvent},
};
use std::{
    sync::{mpsc, OnceLock},
    time::{Duration, Instant},
};

type Callback = dyn Fn(physical::Event, bool) + Send + Sync;
pub(crate) struct Wire {
    pub owner: Arc<RemoteGeometry>,
    store: Store,
    start: Instant,
    observer: OnceLock<(physical::Observer, Arc<Callback>)>,
    sample: Arc<Mutex<Option<Physical>>>,
}
fn stable(id: WindowId) -> Option<String> {
    let name = application_identity(id);
    (name != format!("{}-{}-{}", id.hwnd, id.pid, id.created_filetime))
        .then(|| crate::mobile_http::hex(&sha256(name.as_bytes())[..16]))
}
fn logical(p: &placement::OriginalWindowPlacement) -> Option<[u32; 2]> {
    let dpi = p.display.dpi.max(1) as u64;
    Some(
        p.visible
            .size()
            .ok()?
            .map(|v| ((v as u64 * 96 + dpi / 2) / dpi).max(1) as u32),
    )
}
fn body(message: &Json, negotiated: bool) -> Result<(Command, Option<[u32; 2]>)> {
    let mut fields = message.clone();
    for k in [
        "windowId",
        "claim_id",
        "epoch",
        "generation",
        "protection",
        "media_epoch",
        "frameId",
        "leaseId",
        "seq",
        "sceneRev",
        "moveId",
        "targetId",
        "targetRev",
        "followId",
    ] {
        fields.remove(k);
    }
    if fields.get("value") == Some(&Json::Null) {
        fields.remove("value");
    }
    let size = if fields.str_at("type") == Some("save_app_ratio")
        && (fields.contains_key("logicalWidth") || fields.contains_key("logicalHeight"))
    {
        let mut read = |key| {
            fields
                .remove(key)
                .and_then(|v| v.as_i64())
                .filter(|v| (1..=16384).contains(v))
                .map(|v| v as u32)
                .ok_or("invalid_size")
        };
        Some([read("logicalWidth")?, read("logicalHeight")?])
    } else {
        None
    };
    Ok((
        Command::decode(
            &fields.to_bytes().map_err(|_| "invalid_request")?,
            negotiated,
        )?,
        size,
    ))
}
impl Wire {
    pub fn new(store: &Store) -> Arc<Self> {
        let sample = Arc::new(Mutex::new(None));
        let read = sample.clone();
        let owner = Arc::new(RemoteGeometry::open(store, move || {
            if physical::available() {
                *read.lock().ok()?
            } else {
                None
            }
        }));
        Arc::new(Self {
            owner,
            store: store.clone(),
            sample,
            start: Instant::now(),
            observer: OnceLock::new(),
        })
    }
    pub fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    pub fn connect(self: &Arc<Self>, binding: Connection) -> bool {
        self.observer.get_or_init(|| {
            let obs = physical::Observer::start();
            let sample = self.sample.clone();
            let f: Arc<Callback> = Arc::new(move |e, held| {
                if let Ok(mut current) = sample.lock() {
                    current
                        .get_or_insert_with(|| Physical::initial(held))
                        .record(
                            match e {
                                physical::Event::Press => PhysicalEvent::Press,
                                physical::Event::Motion => PhysicalEvent::Motion,
                                physical::Event::Wheel => PhysicalEvent::Wheel,
                                physical::Event::Release => PhysicalEvent::Release,
                            },
                            held,
                        );
                }
            });
            if physical::observe(&f) {
                if let Ok(mut p) = self.sample.lock() {
                    p.get_or_insert_with(|| Physical::initial(physical::any_held()));
                }
            }
            self.monitor();
            (obs, f)
        });
        self.owner
            .clock
            .lock()
            .is_ok_and(|mut s| s.connect(binding))
    }
    pub fn disconnect(&self, binding: Connection) {
        if let Ok(mut s) = self.owner.clock.lock() {
            s.disconnect_at(binding, self.now(), (self.owner.sample)())
        }
    }
    fn monitor(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let (tx, rx) = mpsc::channel();
        // Coalesce location bursts. The WinEvent pump must stay free to
        // fence a destroy or manual drag while User32 reads are blocked.
        let (wake, changes) = mpsc::sync_channel(1);
        let _ = std::thread::Builder::new()
            .name("nx-placement-events".into())
            .spawn(move || {
                let _hooks = placement::Hooks::install(tx);
                while weak.strong_count() > 0 {
                    // Out-of-context WinEvents are dispatched by pumping this queue.
                    placement::pump_events();
                    let Some(wire) = weak.upgrade() else { break };
                    for event in rx.try_iter() {
                        if let WindowEvent::Location(h) = event {
                            if let Ok(dir) = wire.owner.windows.lock() {
                                if let Some(slot) = dir.slots.get(&h) {
                                    slot.locations.fetch_add(1, Ordering::AcqRel);
                                    let _ = wake.try_send(());
                                }
                            }
                        } else {
                            let _ = wire.owner.event(event);
                        }
                    }
                    drop(wire);
                    std::thread::sleep(Duration::from_millis(12));
                }
            });
        let weak = Arc::downgrade(self);
        let _ = std::thread::Builder::new()
            .name("nx-placement-poll".into())
            .spawn(move || loop {
                let interval = Duration::from_millis(250);
                if matches!(
                    changes.recv_timeout(interval),
                    Err(mpsc::RecvTimeoutError::Disconnected)
                ) {
                    std::thread::sleep(interval);
                }
                let Some(wire) = weak.upgrade() else { break };
                let owner = &wire.owner;
                let Ok(slots) = owner.windows.lock().map(|d| d.slots()) else {
                    break;
                };
                for slot in slots {
                    let _ = slot.poll(|| (owner.sample)());
                }
                if let Ok(Some(t)) = owner.due(wire.now()) {
                    let _ = owner.restore_due(
                        t,
                        || wire.now(),
                        |_| crate::mobile_ws::interactive_desktop(),
                    );
                }
            });
    }
    pub fn row(&self, id: WindowId, out: &mut Json) -> Option<String> {
        if id.is_display() {
            return None;
        }
        let slot = self.owner.windows.lock().ok()?.bind(id).ok()?;
        let key = stable(id);
        let p = placement::capture(id).ok().filter(|p| !p.iconic);
        let row = slot
            .run(|w| {
                Ok(w.row(
                    "generic",
                    key.is_some() && p.is_some(),
                    p.is_some(),
                    p.as_ref().and_then(|v| v.visible.size().ok()),
                ))
            })
            .ok()?;
        let data = Json::parse_bytes(&serde_json::to_vec(&row).ok()?).ok()?;
        for (k, v) in data.as_object()? {
            out.set(k, v.clone())
        }
        if let Some([x, y]) = p.as_ref().and_then(logical) {
            out.set("logicalWidth", Json::Int(x.into()));
            out.set("logicalHeight", Json::Int(y.into()));
        }
        if !row.ratio_savable {
            return None;
        }
        let key = key?;
        out.set("appKey", key.as_str().into());
        Some(key)
    }
    pub fn project(&self, out: &mut Json, keys: impl IntoIterator<Item = String>) {
        out.set("ratioV1", true.into());
        let Ok(guard) = self.owner.prefs.0.lock() else {
            return;
        };
        let Some(data) = guard.as_ref() else { return };
        let mut prefs = Json::Object(vec![]);
        for key in keys {
            if let Some(r) = data.apps.get(&key) {
                let mut item =
                    Json::object([("w", Json::Int(r.w.into())), ("h", Json::Int(r.h.into()))]);
                if let Some([w, h]) = data.sizes.get(&key) {
                    item.set("logicalWidth", Json::Int((*w).into()));
                    item.set("logicalHeight", Json::Int((*h).into()));
                }
                prefs.set(&key, item);
            }
        }
        out.set("ratioPrefs", prefs);
        out.set("ratioRevision", Json::Int(data.revision as i64));
    }
    pub fn active(&self, id: WindowId, out: &mut Json) {
        let key = self.row(id, out);
        self.project(out, key);
    }
    fn persist(
        &self,
        command: Command,
        size: Option<[u32; 2]>,
        identity: impl Fn() -> Option<String>,
    ) -> Result<u64> {
        let (key, revision, ratio) = match command {
            Command::SaveAppRatio {
                app_key,
                ratio_revision,
                w,
                h,
            } => (app_key, ratio_revision, Some(Ratio { w, h })),
            Command::DeleteAppRatio {
                app_key,
                ratio_revision,
            } => (app_key, ratio_revision, None),
            _ => return Err("invalid_request"),
        };
        self.owner
            .prefs
            .commit_size(revision, &key, ratio, size, identity, |bytes| {
                self.store
                    .write_raw_private(&self.store.data_dir().join(FILE), bytes)
                    .map_err(|_| UNAVAILABLE)
            })
    }

    pub fn execute(
        &self,
        id: WindowId,
        message: &Json,
        negotiated: bool,
        out: &mut Json,
        guard: impl Fn() -> bool,
    ) -> Result<bool> {
        let (command, size) = body(message, negotiated)?;
        let slot = self
            .owner
            .windows
            .lock()
            .map_err(|_| "window_busy")?
            .bind(id)?;
        let sample = || (self.owner.sample)();
        let allowed = || slot.live() && guard() && !physical::blocked();
        if !allowed() {
            return Err("window_busy");
        }
        let before = placement::capture(id)?;
        match command {
            Command::ApplyRatio { w, h, geometry_rev } => {
                let ratio = Ratio { w, h };
                let key = stable(id);
                let saved = key.and_then(|k| {
                    let lock = self.owner.prefs.0.lock().ok()?;
                    let data = lock.as_ref()?;
                    (data.apps.get(&k) == Some(&ratio))
                        .then(|| data.sizes.get(&k).copied())
                        .flatten()
                });
                slot.apply_sized(geometry_rev, ratio, saved, sample, allowed)?;
            }
            Command::RestoreWindow { geometry_rev } => {
                slot.restore_window(geometry_rev, sample, allowed)?
            }
            Command::ResizeWindow { width, height } => {
                slot.resize_outer(width, height, sample, allowed)?;
            }
            Command::SaveAppRatio { .. } | Command::DeleteAppRatio { .. } => {
                self.persist(command, size, || if allowed() { stable(id) } else { None })?;
                return Ok(false);
            }
        }
        let after = placement::capture(id)?;
        let [w, h] = after.outer.size()?;
        for (key, v) in [
            ("width", w),
            ("height", h),
            ("resizeWidth", w),
            ("resizeHeight", h),
        ] {
            out.set(key, Json::Int(v.into()));
        }
        Ok(before.outer != after.outer || before.was_maximized != after.was_maximized)
    }
}
#[test]
fn wire_save_size_is_optional_but_atomic() {
    let raw=br#"{"type":"save_app_ratio","appKey":"0123456789abcdef0123456789abcdef","ratioRevision":0,"w":9,"h":14}"#;
    let mut m = Json::parse_bytes(raw).unwrap();
    // The client envelopes geometry actions in the same frame and move
    // sequence as normal pointer input. These fields have already been checked.
    m.set("value", Json::Null);
    m.set("windowId", "fixture".into());
    m.set("leaseId", "current".into());
    for field in [
        "media_epoch",
        "generation",
        "frameId",
        "sceneRev",
        "moveId",
        "seq",
    ] {
        m.set(field, Json::Int(5));
    }
    assert!(body(&m, false).is_err());
    assert_eq!(body(&m, true).unwrap().1, None);
    m.set("logicalWidth", Json::Int(900));
    assert!(body(&m, true).is_err());
    m.set("logicalHeight", Json::Int(1400));
    assert_eq!(body(&m, true).unwrap().1, Some([900, 1400]));
    m.set("hwnd", Json::Int(12));
    assert!(body(&m, true).is_err());
}

#[test]
fn renewed_save_roundtrips_once_through_private_store_and_windows_projection() {
    let dir = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .join(format!("ratio-renewal-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let store = Store::new(&dir, dir.join("home")).unwrap();
    std::fs::create_dir(store.data_dir()).unwrap();
    let key = "0123456789abcdef0123456789abcdef";
    let request = Json::parse_bytes(
        br#"{
        "type":"save_app_ratio","epoch":11,"generation":1,"protection":1,
        "media_epoch":1,"leaseId":"renewed","frameId":43,"seq":1,"windowId":"editor",
        "appKey":"0123456789abcdef0123456789abcdef","ratioRevision":0,
        "w":1215,"h":1890,"logicalWidth":810,"logicalHeight":1260
    }"#,
    )
    .unwrap();
    let wire = Wire::new(&store);
    let save = |identity: &str| {
        let (cmd, size) = body(&request, true).unwrap();
        wire.persist(cmd, size, || Some(identity.to_owned()))
    };
    assert_eq!(save("different-app"), Err("unstable_app"));
    assert_eq!(save(key), Ok(1));
    assert_eq!(save(key), Err("prefs_conflict"));
    drop(wire);
    let mut windows = Json::object([("type", "list".into())]);
    Wire::new(&store).project(&mut windows, [key.to_owned()]);
    assert_eq!(windows.int_at("ratioRevision"), Some(1));
    let pref = windows.get("ratioPrefs").unwrap().get(key).unwrap();
    assert_eq!((pref.int_at("w"), pref.int_at("h")), (Some(9), Some(14)));
    assert_eq!(pref.int_at("logicalWidth"), Some(810));
    assert_eq!(pref.int_at("logicalHeight"), Some(1260));
    std::fs::remove_file(store.data_dir().join(FILE)).unwrap();
    std::fs::remove_dir(store.data_dir()).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
