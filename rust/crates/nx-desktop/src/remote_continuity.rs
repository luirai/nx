use crate::remote_media_channel::{window_id, MediaBackend};
use nx_vault::{base64, json::Json};
use nx_win::{WindowEntry, WindowId};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{mpsc, Arc, Mutex, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    pub(crate) notifications: bool,
    pub(crate) notification_apps: Vec<String>,
    tray: bool,
    tray_apps: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            notifications: false,
            notification_apps: vec!["ChatGPT".into(), "Orca".into()],
            tray: true,
            tray_apps: vec![],
        }
    }
}

fn key(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()
        && name.chars().count() <= 96
        && name.len() <= 192
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        }))
    .then(|| name.to_lowercase())
}

impl Settings {
    pub(crate) fn parse(value: &Json) -> Option<Self> {
        fn names(value: &Json, field: &str) -> Option<Vec<String>> {
            let rows = value.get(field)?.as_array()?;
            if rows.len() > 16 {
                return None;
            }
            let mut seen = BTreeSet::new();
            let mut names = Vec::new();
            for row in rows {
                let name = row.as_str()?.trim();
                if seen.insert(key(name)?) {
                    names.push(name.to_owned());
                }
            }
            Some(names)
        }
        Some(Self {
            notifications: value.bool_at("notifications")?,
            notification_apps: names(value, "notificationApps")?,
            tray: value.bool_at("tray")?
                || (value.get("trayConfigured").is_none()
                    && value.get("trayApps")?.as_array()?.is_empty()),
            tray_apps: names(value, "trayApps")?,
        })
    }

    pub(crate) fn save(&self, store: &crate::vault_store::Store) -> bool {
        self.json().to_bytes().is_ok_and(|bytes| {
            store
                .write_raw_private(&store.data_dir().join("remote-continuity.json"), &bytes)
                .is_ok()
        })
    }

    pub(crate) fn json(&self) -> Json {
        Json::object([
            ("notifications", self.notifications.into()),
            (
                "notificationApps",
                Json::Array(
                    self.notification_apps
                        .iter()
                        .map(|s| s.as_str().into())
                        .collect(),
                ),
            ),
            ("tray", self.tray.into()),
            ("trayConfigured", true.into()),
            (
                "trayApps",
                Json::Array(self.tray_apps.iter().map(|s| s.as_str().into()).collect()),
            ),
        ])
    }
}

fn tray_id(name: &str) -> Option<String> {
    let name = key(name)?;
    let digest = nx_vault::sha256::sha256(name.as_bytes());
    Some(format!("tray:{}", nx_vault::sha256::hex(&digest[..16])))
}

fn unique_names(names: Vec<String>) -> Vec<String> {
    let mut entries = BTreeMap::new();
    for name in names {
        if let Some(key) = key(&name) {
            entries.entry(key).or_insert(name);
        }
    }
    entries.into_values().collect()
}

/// System tray slots include many headless Windows helpers (volume, network,
/// Bluetooth, drivers, input indicators). Only real applications belong in
/// the phone picker, so drop known shell/OS helpers by their accessible label.
fn system_tray_noise(name: &str) -> bool {
    let lowered = name.trim().to_lowercase();
    if lowered.is_empty() {
        return true;
    }
    const GENERIC: &[&str] = &[
        "nx",
        "chatgptnx",
        "华为控制中心",
        "华为电脑管家",
        "volume",
        "speaker",
        "sound",
        "network",
        "wifi",
        "wi-fi",
        "bluetooth",
        "battery",
        "power",
        "safely remove hardware",
        "windows security",
        "windows defender",
        "microphone",
        "camera",
        "location",
        "clock",
        "language",
        "language bar",
        "input indicator",
        "touch keyboard",
        "action center",
        "task view",
        "show desktop",
        "windows update",
    ];
    if GENERIC.contains(&lowered.as_str()) {
        return true;
    }
    const CONTAINS: &[&str] = &[
        "ids_main_page_title",
        "华为分享保活",
        "音量",
        "扬声器",
        "声音",
        "网络",
        "蓝牙",
        "电源",
        "电池",
        "安全删除硬件",
        "安全中心",
        "防火墙",
        "麦克风",
        "摄像头",
        "输入法",
        "语言栏",
        "触摸键盘",
        "任务视图",
        "显示桌面",
        "realtek",
        "nvidia",
        "geforce",
        "radeon",
        "intel(r)",
        "intel graphics",
        "sound blaster",
        "audio console",
        "synaptics",
        "conexant",
        "驱动",
        "windows defender",
    ];
    CONTAINS.iter().any(|token| lowered.contains(token))
}

fn interactive_tray_names(names: Vec<String>) -> Vec<String> {
    unique_names(names)
        .into_iter()
        .filter(|name| !system_tray_noise(name))
        .collect()
}

pub(crate) fn tray_names() -> Vec<String> {
    #[cfg(windows)]
    let names = nx_win::in_process::tray::names().unwrap_or_default();
    #[cfg(not(windows))]
    let names = Vec::new();
    #[cfg(windows)]
    let names = {
        use nx_win::WindowCatalog;
        let mut names = names;
        if let Ok(rows) = nx_win::Desktop.enumerate() {
            let ids = rows.into_iter().take(64).map(|row| row.id).collect();
            names.extend(
                nx_win::in_process::window_details(ids)
                    .into_iter()
                    .filter_map(|row| row.app),
            );
        }
        names
    };
    interactive_tray_names(names)
}

#[derive(Default)]
pub(crate) struct Continuity {
    settings: Mutex<Settings>,
}

/// Local matching material for one ordinary row of the published catalogue.
/// Minimized windows count. Never serialize these fields into a tray row.
#[derive(Clone, Debug)]
pub(crate) struct CatalogueIdentity {
    pub(crate) app_key: String,
    pub(crate) aumid: Option<String>,
    pub(crate) exe: Option<String>,
}

impl CatalogueIdentity {
    fn new(aumid: Option<String>, exe: Option<String>) -> Option<Self> {
        let material = match (&aumid, &exe) {
            (Some(id), _) => format!(r"shell:appsfolder\{id}"),
            (_, Some(path)) => path.clone(),
            _ => return None,
        };
        let digest = nx_vault::sha256::sha256(material.as_bytes());
        Some(Self {
            app_key: nx_vault::sha256::hex(&digest[..16]),
            aumid,
            exe,
        })
    }

    #[cfg(windows)]
    pub(crate) fn window(id: WindowId) -> Option<Self> {
        let source = nx_win::in_process::RunningArtwork::window_source(id)?;
        Self::new(source.aumid(), source.exe())
    }
}

fn represented(tray: &CatalogueIdentity, shown: &[CatalogueIdentity]) -> bool {
    if let Some(id) = &tray.aumid {
        if !id.is_empty() && shown.iter().any(|row| row.aumid.as_ref() == Some(id)) {
            return true;
        }
    }
    let Some(path) = tray.exe.as_deref() else {
        return false;
    };
    if !path.ends_with(".exe") || path.as_bytes().get(1..3) != Some(b":\\") {
        return false;
    }
    #[cfg(windows)]
    if !nx_win::in_process::RunningArtwork::is_tray_executable(path) {
        return false;
    }
    let mut matches = shown.iter().filter(|row| row.exe.as_deref() == Some(path));
    let Some(first) = matches.next() else {
        return false;
    };
    // A path is evidence only for a single application. Never collapse two
    // explicitly different package entries, even if they launch the same PE.
    !first.app_key.is_empty()
        && !(tray.aumid.is_some() && first.aumid.is_some())
        && matches.all(|row| row.app_key == first.app_key && row.aumid == first.aumid)
}

fn filter_tray(
    names: Vec<String>,
    shown: &[CatalogueIdentity],
    identities: &BTreeMap<String, CatalogueIdentity>,
) -> Vec<String> {
    names
        .into_iter()
        .filter(|name| {
            !identities
                .get(name)
                .is_some_and(|tray| represented(tray, shown))
        })
        .collect()
}

impl Continuity {
    pub(crate) fn settings(&self) -> Settings {
        self.settings
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    pub(crate) fn replace(&self, next: Settings) {
        let mut settings = self
            .settings
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *settings = next;
    }

    pub(crate) fn tray_catalogue(&self, backend: &dyn MediaBackend) -> Vec<Json> {
        self.tray_catalogue_for(backend, None)
    }

    pub(crate) fn tray_catalogue_for(
        &self,
        backend: &dyn MediaBackend,
        shown: Option<&[WindowId]>,
    ) -> Vec<Json> {
        if !self.settings().tray {
            return vec![];
        }
        #[cfg(windows)]
        let identities: Vec<_> = shown
            .unwrap_or_default()
            .iter()
            .copied()
            .filter_map(CatalogueIdentity::window)
            .collect();
        #[cfg(not(windows))]
        let identities = {
            let _ = shown;
            Vec::new()
        };
        self.tray_catalogue_with_identities(backend, &identities, &mut None)
    }

    pub(crate) fn tray_catalogue_with_identities(
        &self,
        backend: &dyn MediaBackend,
        shown: &[CatalogueIdentity],
        upgrades: &mut Option<std::sync::mpsc::Receiver<TrayImages>>,
    ) -> Vec<Json> {
        if !self.settings().tray {
            return vec![];
        }
        let names = interactive_tray_names(backend.tray_names());
        #[cfg(windows)]
        let ((mut icons, pending), sources) =
            nx_win::in_process::tray::with_sources(|| backend.tray_batch(names.clone()));
        #[cfg(not(windows))]
        let (mut icons, pending) = backend.tray_batch(names.clone());
        #[cfg(windows)]
        let identities = sources
            .into_iter()
            .filter_map(|(name, source)| {
                Some((name, CatalogueIdentity::new(source.aumid(), source.exe())?))
            })
            .collect();
        #[cfg(not(windows))]
        let identities = BTreeMap::new();
        let names = filter_tray(names, shown, &identities);
        icons.retain(|name, _| names.contains(name));
        *upgrades = pending;
        // Share the relay budget before encoding text so one complex icon
        // cannot exclude the other approved apps from the list.
        let per_app = 14 * 1024 / icons.len().max(1);
        names
            .into_iter()
            .filter_map(|name| {
                let icon = icons
                    .get(&name)
                    .and_then(|images| best_png_url(images, per_app));
                // Fingerprint the source before the inline byte budget chooses
                // a smaller PNG or omits it. Never expose paths or package IDs.
                let id = tray_id(&name)?;
                let source = identities
                    .get(&name)
                    .map_or(id.as_str(), |v| v.app_key.as_str());
                let bytes = icons
                    .get(&name)
                    .and_then(|images| images.first())
                    .map_or(source.as_bytes(), Vec::as_slice);
                let revision = nx_vault::sha256::hex(&nx_vault::sha256::sha256(bytes)[..12]);
                Some(Json::object([
                    ("id", id.as_str().into()),
                    (
                        "artSource",
                        identities
                            .get(&name)
                            .map_or(Json::Null, |v| v.app_key.as_str().into()),
                    ),
                    ("artRevision", revision.into()),
                    ("name", name.as_str().into()),
                    ("label", name.as_str().into()),
                    ("kind", "tray".into()),
                    ("iconDataUrl", icon.map_or(Json::Null, Json::from)),
                ]))
            })
            .collect()
    }

    pub(crate) fn wake_request(
        self: &Arc<Self>,
        backend: &dyn MediaBackend,
        id: &str,
        message: &Json,
        active: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<Json, ()> {
        let request = wake_request_id(message)?;
        let mut reply = self.wake(backend, id, active);
        if let Some(value) = request {
            reply.set("requestId", Json::from(value));
        }
        Ok(reply)
    }

    fn wake(
        self: &Arc<Self>,
        backend: &dyn MediaBackend,
        id: &str,
        active: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Json {
        let permitted = |settings: &Settings| settings.tray;
        let result = (|| {
            if !active() || !permitted(&self.settings()) {
                return Err("not_allowed");
            }
            let name = interactive_tray_names(backend.tray_names())
                .into_iter()
                .find(|name| tray_id(name).as_deref() == Some(id))
                .ok_or("tray_unavailable")?;
            let before = backend.windows().map_err(|_| "tray_unavailable")?;
            let known = details(backend, &before);
            if let Some(window) = locate(&name, &known) {
                if !active() || !permitted(&self.settings()) {
                    return Err("not_allowed");
                }
                match backend.target_visibility(window) {
                    "ready" => return Ok(window),
                    "minimized" => {
                        backend
                            .restore_window(window)
                            .map_err(|_| "tray_unavailable")?;
                        return Ok(window);
                    }
                    _ => return Err("tray_unavailable"),
                }
            }
            if known.iter().any(|(_, label)| key(label) == key(&name)) {
                return Err("tray_unavailable");
            }
            let continuity = self.clone();
            let active = Arc::new(active);
            let live = active.clone();
            backend
                .invoke_tray(
                    name.clone(),
                    Box::new(move || live() && continuity.settings().tray),
                )
                .map_err(|_| "tray_unavailable")?;
            let deadline = Instant::now() + Duration::from_millis(1400);
            while active() && permitted(&self.settings()) && Instant::now() < deadline {
                let after = backend.windows().unwrap_or_default();
                let fresh: Vec<_> = after
                    .into_iter()
                    .filter(|row| !before.iter().any(|old| old.id == row.id))
                    .collect();
                if let Some(window) = locate(&name, &details(backend, &fresh)) {
                    if backend.target_visibility(window) == "ready"
                        && backend.target_focus(window) != Some(false)
                    {
                        return Ok(window);
                    }
                }
                std::thread::sleep(Duration::from_millis(90));
            }
            Err("window_not_found")
        })();
        Json::object([
            ("type", "trayWakeResult".into()),
            ("id", id.into()),
            ("ok", result.is_ok().into()),
            (
                "windowId",
                result.map_or(Json::Null, |window| window_id(window).into()),
            ),
            ("reason", result.err().unwrap_or("").into()),
        ])
    }
}

type Details = Vec<(WindowId, String)>;

fn details(backend: &dyn MediaBackend, windows: &[WindowEntry]) -> Details {
    backend
        .app_details(windows)
        .into_iter()
        .map(|(id, name, _)| (id, name))
        .collect()
}

pub type TrayImages = BTreeMap<String, Vec<Vec<u8>>>;
/// Count missing inline icons whose pull is still pending or ready to serve.
/// Unavailable sources should not cause the client to keep refreshing.
pub(crate) fn tray_icons_pending(rows: &[Json], pending: impl Fn(&str, &str) -> bool) -> usize {
    rows.iter()
        .filter(|row| {
            let Some((id, rev)) = row.str_at("artId").zip(row.str_at("artRevision")) else {
                return false;
            };
            row.str_at("iconDataUrl").is_none_or(str::is_empty)
                && !id.is_empty()
                && !rev.is_empty()
                && pending(id, rev)
        })
        .count()
}
fn best_png_url(images: &[Vec<u8>], data_url_budget: usize) -> Option<String> {
    const PREFIX: &str = "data:image/png;base64,";
    let fit = images.iter().find(|bytes| {
        !bytes.is_empty() && PREFIX.len() + bytes.len().div_ceil(3) * 4 <= data_url_budget
    })?;
    Some(format!("{PREFIX}{}", base64::encode(fit)))
}

fn locate(name: &str, details: &Details) -> Option<WindowId> {
    let normalized = key(name);
    let mut matches = details.iter().filter(|(_, label)| key(label) == normalized);
    let (id, _) = matches.next()?;
    matches.next().is_none().then_some(*id)
}

pub(crate) const FILETIME_EPOCH: i64 = 116_444_736_000_000_000;

fn filetime() -> i64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    FILETIME_EPOCH + (now.as_nanos() / 100) as i64
}

fn notification_app<'a>(handler: &str, allowed: &'a [String]) -> Option<&'a str> {
    let identity = handler.to_lowercase();
    let basename = identity.rsplit(['\\', '/']).next().unwrap_or_default();
    let basename = basename.strip_suffix(".exe").unwrap_or(basename);
    allowed
        .iter()
        .find(|name| {
            key(name).is_some_and(|name| {
                name == identity
                    || name == basename
                    || match name.as_str() {
                        "chatgpt" => {
                            identity.starts_with("openai.chatgpt-desktop_")
                                && identity.contains('!')
                        }
                        "orca" => identity == "com.stablyai.orca",
                        _ => false,
                    }
            })
        })
        .map(String::as_str)
}

struct Notice {
    id: i64,
    arrival: i64,
    handler: String,
    display_name: Option<String>,
    icon: Option<String>,
}

impl Notice {
    fn app<'a>(&self, allowed: &'a [String]) -> Option<&'a str> {
        allowed_app(&self.handler, self.display_name.as_deref(), allowed)
    }
}
pub(crate) fn allowed_app<'a>(
    handler: &str,
    display: Option<&str>,
    allowed: &'a [String],
) -> Option<&'a str> {
    notification_app(handler, allowed).or_else(|| {
        let name = key(display?)?;
        allowed
            .iter()
            .find(|app| key(app).as_deref() == Some(name.as_str()))
            .map(String::as_str)
    })
}

fn notice_rows(after: (i64, i64)) -> Vec<Notice> {
    match read_notices(after) {
        Ok(rows) => rows,
        Err(error)
            if error.is_unknown()
                && !matches!(error, crate::sqlite_ro::SqliteError::WalUnavailable(_)) =>
        {
            vec![]
        }
        Err(_) => compatibility_notices(after),
    }
}

pub(crate) fn notice_metadata(
    after: (i64, i64),
    allowed: &[String],
) -> Vec<crate::remote_notices::Metadata> {
    notice_rows(after)
        .into_iter()
        .map(|row| {
            #[cfg(windows)]
            let display_name = if row.app(allowed).is_none() {
                row.display_name
                    .or_else(|| nx_win::in_process::notification_app_name(&row.handler))
            } else {
                row.display_name
            };
            #[cfg(not(windows))]
            let display_name = {
                let _ = allowed;
                row.display_name
            };
            crate::remote_notices::Metadata {
                arrival: row.arrival,
                id: row.id,
                handler: row.handler,
                display_name,
                origin: None,
            }
        })
        .collect()
}

struct NoticeJob {
    after: (i64, i64),
    allowed: Vec<String>,
    reply: mpsc::Sender<Vec<Notice>>,
}

fn schedule_notices(job: NoticeJob) -> bool {
    static WORKER: OnceLock<Option<mpsc::SyncSender<NoticeJob>>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<NoticeJob>(1);
            std::thread::Builder::new()
                .name("nx-notices".into())
                .spawn(move || {
                    #[cfg(windows)]
                    let mut names = BTreeMap::new();
                    #[cfg(windows)]
                    let mut icons = BTreeMap::new();
                    #[cfg(windows)]
                    let mut artwork = nx_win::in_process::RunningArtwork::default();
                    #[cfg(windows)]
                    let mut refreshed = Instant::now();
                    for job in rx {
                        let mut rows = notice_rows(job.after);
                        #[cfg(windows)]
                        if refreshed.elapsed() >= Duration::from_secs(120)
                            || names.len() >= 128
                            || icons.len() >= 128
                        {
                            names.clear();
                            icons.clear();
                            refreshed = Instant::now();
                        }
                        for row in &mut rows {
                            #[cfg(windows)]
                            {
                                if row.display_name.is_none() && row.app(&job.allowed).is_none() {
                                    row.display_name = names
                                        .entry(row.handler.clone())
                                        .or_insert_with(|| {
                                            nx_win::in_process::notification_app_name(&row.handler)
                                        })
                                        .clone();
                                }
                                if row.app(&job.allowed).is_some() {
                                    row.icon = icons
                                        .entry(row.handler.clone())
                                        .or_insert_with(|| {
                                            let images = artwork.notification(&row.handler);
                                            best_png_url(&images, 16 * 1024)
                                        })
                                        .clone();
                                }
                            }
                            #[cfg(not(windows))]
                            let _ = (&row, &job.allowed);
                        }
                        let _ = job.reply.send(rows);
                    }
                })
                .ok()?;
            Some(tx)
        })
        .as_ref()
        .is_some_and(|worker| worker.try_send(job).is_ok())
}

fn compatibility_notices(after: (i64, i64)) -> Vec<Notice> {
    #[cfg(windows)]
    return nx_win::in_process::notifications::recent(after)
        .unwrap_or_default()
        .into_iter()
        .map(|row| Notice {
            id: row.id,
            arrival: row.filetime,
            handler: row.app_id,
            display_name: row.display_name,
            icon: None,
        })
        .collect();
    #[cfg(not(windows))]
    {
        let _ = after;
        Vec::new()
    }
}

fn read_notices(after: (i64, i64)) -> Result<Vec<Notice>, crate::sqlite_ro::SqliteError> {
    use crate::sqlite_ro::{ReadOnlyConnection, SqlValue, SqliteError};
    let local = std::env::var_os("LOCALAPPDATA").ok_or_else(|| {
        SqliteError::Unavailable("Windows notification directory unavailable".into())
    })?;
    let path =
        std::path::PathBuf::from(local).join("Microsoft/Windows/Notifications/wpndatabase.db");
    // A missing sidecar means the live database is unavailable for this poll.
    let connection = ReadOnlyConnection::open_live_wal(&path)?;
    let rows = connection.query(
        "SELECT n.Id, n.ArrivalTime, h.PrimaryId
           FROM Notification AS n JOIN NotificationHandler AS h ON h.RecordId = n.HandlerId
          WHERE (n.ArrivalTime, n.Id) > (?1, ?2)
            AND n.Type IN ('toast', 'toastCondensed')
            AND h.HandlerType IN ('app:desktop', 'app:immersive')
          ORDER BY n.ArrivalTime, n.Id LIMIT 64",
        &[SqlValue::Integer(after.0), SqlValue::Integer(after.1)],
    )?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            Some(Notice {
                id: row.int("Id")?,
                arrival: row.int("ArrivalTime")?,
                handler: row
                    .str("PrimaryId")
                    .filter(|name| name.len() <= 512)
                    .unwrap_or_default()
                    .to_owned(),
                display_name: None,
                icon: None,
            })
        })
        .collect())
}

fn notification(
    row: Notice,
    settings: &Settings,
    details: &Details,
    tray: &[Json],
) -> Option<Json> {
    let app = row.app(&settings.notification_apps)?;
    let window = locate(app, details);
    let tray_item = window
        .is_none()
        .then(|| {
            tray.iter()
                .find(|row| row.str_at("name").and_then(key) == key(app))
        })
        .flatten();
    Some(Json::object([
        ("type", "hostNotification".into()),
        ("id", format!("notif-{}-{}", row.arrival, row.id).into()),
        ("app", app.into()),
        ("title", app.into()),
        ("body", "有一条新通知".into()),
        ("iconDataUrl", row.icon.map_or(Json::Null, Json::from)),
        (
            "windowId",
            window.map_or(Json::Null, |id| window_id(id).into()),
        ),
        (
            "trayAppId",
            tray_item
                .and_then(|item| item.get("id"))
                .cloned()
                .unwrap_or(Json::Null),
        ),
        (
            "ts",
            Json::Int(row.arrival.saturating_sub(FILETIME_EPOCH) / 10_000),
        ),
    ]))
}

pub(crate) struct NoticePoll {
    settings: Option<Settings>,
    after: (i64, i64),
    worker: Option<mpsc::Receiver<Vec<Notice>>>,
    ready: VecDeque<Notice>,
    seen: VecDeque<i64>,
    next: Instant,
}

impl Default for NoticePoll {
    fn default() -> Self {
        Self {
            settings: None,
            after: (filetime(), i64::MAX),
            worker: None,
            ready: VecDeque::new(),
            seen: VecDeque::new(),
            next: Instant::now(),
        }
    }
}

impl NoticePoll {
    fn ingest(&mut self, rows: Vec<Notice>) {
        for row in rows {
            let cursor = (row.arrival, row.id);
            if cursor <= self.after {
                continue;
            }
            self.after = cursor;
            if !self.seen.contains(&row.id) {
                self.seen.push_back(row.id);
                if self.seen.len() > 256 {
                    self.seen.pop_front();
                }
                self.ready.push_back(row);
            }
        }
    }

    pub(crate) fn take(
        &mut self,
        runtime: &Continuity,
        backend: &dyn MediaBackend,
    ) -> Option<Json> {
        let settings = runtime.settings();
        if !settings.notifications {
            if self.settings.is_some() {
                *self = Self::default();
            }
            return None;
        }
        if self.settings.as_ref() != Some(&settings) {
            *self = Self::default();
            self.settings = Some(settings.clone());
        }
        if let Some(worker) = &self.worker {
            match worker.try_recv() {
                Ok(rows) => {
                    self.worker = None;
                    self.ingest(rows);
                }
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => self.worker = None,
            }
        }
        while let Some(row) = self.ready.pop_front() {
            if let Some(app) = row.app(&settings.notification_apps) {
                let details = details(backend, &backend.windows().unwrap_or_default());
                let tray = if settings.tray && locate(app, &details).is_none() {
                    runtime.tray_catalogue(backend)
                } else {
                    vec![]
                };
                if runtime.settings() != settings {
                    return None;
                }
                return notification(row, &settings, &details, &tray);
            }
        }
        let now = Instant::now();
        if now >= self.next {
            self.next = now + Duration::from_secs(2);
            let after = self.after;
            let (send, recv) = mpsc::channel();
            if schedule_notices(NoticeJob {
                after,
                allowed: settings.notification_apps,
                reply: send,
            }) {
                self.worker = Some(recv);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io,
        sync::atomic::{AtomicBool, Ordering},
    };

    const WINDOW: WindowId = WindowId {
        hwnd: 17,
        pid: 6,
        created_filetime: 10,
    };

    #[derive(Default)]
    struct Tray {
        invoked: AtomicBool,
        ambiguous: bool,
    }

    impl MediaBackend for Tray {
        fn windows(&self) -> io::Result<Vec<WindowEntry>> {
            Ok(if self.invoked.load(Ordering::Acquire) {
                vec![WindowEntry {
                    id: WINDOW,
                    title: "A private window title".into(),
                }]
            } else {
                vec![]
            })
        }

        fn open(
            &self,
            _: WindowId,
        ) -> io::Result<Box<dyn crate::remote_media_channel::CapturePipeline>> {
            Err(io::ErrorKind::Unsupported.into())
        }

        fn app_details(&self, windows: &[WindowEntry]) -> Vec<(WindowId, String, Option<Vec<u8>>)> {
            windows
                .iter()
                .map(|row| (row.id, "FlClash".into(), Some(vec![1, 2, 3])))
                .collect()
        }

        fn tray_names(&self) -> Vec<String> {
            let mut names = vec!["FlClash".into(), "华为云盘".into()];
            if self.ambiguous {
                names.push("flclash".into());
            }
            names
        }

        fn tray_icons(&self, _: Vec<String>) -> BTreeMap<String, Vec<Vec<u8>>> {
            BTreeMap::from([("FlClash".into(), vec![vec![1, 2, 3]])])
        }

        fn invoke_tray(&self, _: String, allowed: Box<dyn Fn() -> bool + Send>) -> io::Result<()> {
            if !allowed() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            self.invoked.store(true, Ordering::Release);
            Ok(())
        }
    }

    #[test]
    fn whitelist_round_trips_and_rejects_bad_names() {
        let mut settings = Settings::default().json();
        let loaded = Settings::parse(&settings).unwrap();
        assert!(!loaded.notifications && loaded.tray);
        assert_eq!(loaded.notification_apps, ["ChatGPT", "Orca"]);
        for enabled in [false, true] {
            settings.set("elevated", enabled.into());
            settings.set("elevationConfirmed", enabled.into());
            assert_eq!(Settings::parse(&settings).unwrap().json(), loaded.json());
        }
        settings.set(
            "trayApps",
            Json::Array(vec![" FlClash ".into(), "flclash".into()]),
        );
        assert_eq!(Settings::parse(&settings).unwrap().tray_apps, ["FlClash"]);
        settings.set("trayApps", Json::Array(vec!["bad\nname".into()]));
        assert!(Settings::parse(&settings).is_none());
    }

    #[test]
    fn audit_pure_tray_budget_and_pending_are_independent_of_windows() {
        let images = vec![vec![1; 2671], vec![2; 2670]];
        assert_eq!(best_png_url(&images, 3584).unwrap().len(), 3582);
        assert!(best_png_url(&images, 3581).is_none());
        let row = |id: &str, rev: &str, icon: Json| {
            Json::object([
                ("artId", id.into()),
                ("artRevision", rev.into()),
                ("iconDataUrl", icon),
            ])
        };
        let rows = [
            Json::object([("iconDataUrl", Json::Null)]),
            row("waiting", "v2", Json::Null),
            row("waiting", "v1", Json::Null),
            row("done", "v2", Json::Null),
            row("inline", "v2", "image".into()),
            row("", "v2", Json::Null),
            row("waiting", "", Json::Null),
        ];
        assert_eq!(
            tray_icons_pending(&rows, |id, rev| id != "done" && rev == "v2"),
            1
        );
        assert_eq!(tray_icons_pending(&rows, |_, _| false), 0);
    }

    #[test]
    fn tray_merges_sources_and_respects_explicit_disable() {
        let runtime = Arc::new(Continuity::default());
        let mut legacy = Settings::default().json();
        legacy.set("tray", false.into());
        assert!(!Settings::parse(&legacy).unwrap().tray);
        legacy.remove("trayConfigured");
        assert!(Settings::parse(&legacy).unwrap().tray);
        runtime.replace(Settings {
            tray: false,
            ..Settings::default()
        });
        let tray = Tray::default();
        assert!(runtime.tray_catalogue(&tray).is_empty());
        let id = tray_id("FlClash").unwrap();
        let msg = Json::object([("requestId", "hm:9".into())]);
        let denied = runtime.wake_request(&tray, &id, &msg, || true).unwrap();
        assert_eq!(denied.str_at("requestId"), Some("hm:9"));
        assert!(runtime
            .wake_request(&tray, &id, &Json::Null, || true)
            .unwrap()
            .get("requestId")
            .is_none());
        assert_eq!(denied.str_at("type"), Some("trayWakeResult"));
        assert_eq!(denied.str_at("reason"), Some("not_allowed"));
        runtime.replace(Settings {
            tray: true,
            tray_apps: vec!["flclash".into()],
            ..Settings::default()
        });
        let list = runtime.tray_catalogue(&tray);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].str_at("id"), Some(id.as_str()));
        assert_eq!(list[0].str_at("kind"), Some("tray"));
        let revision = nx_vault::sha256::hex(&nx_vault::sha256::sha256(&[1, 2, 3])[..12]);
        assert_eq!(list[0].str_at("artRevision"), Some(revision.as_str()));
        assert_eq!(list[1].str_at("iconDataUrl"), None);
        assert_eq!(
            list[1].str_at("artRevision"),
            runtime.tray_catalogue(&tray)[1].str_at("artRevision")
        );
        assert_eq!(
            list[0].str_at("iconDataUrl"),
            Some("data:image/png;base64,AQID")
        );
        assert_eq!(
            runtime.wake(&tray, &id, || false).bool_at("ok"),
            Some(false)
        );
        let ambiguous = Tray {
            ambiguous: true,
            ..Tray::default()
        };
        assert_eq!(runtime.tray_catalogue(&ambiguous).len(), 2);
        assert!(!ambiguous.invoked.load(Ordering::Acquire));
        let shown = runtime.wake_request(&tray, &id, &msg, || true).unwrap();
        assert_eq!(shown.str_at("requestId"), Some("hm:9"));
        assert_eq!(shown.bool_at("ok"), Some(true));
        assert_eq!(shown.str_at("windowId"), Some(window_id(WINDOW).as_str()));
        // Without published identities, an equal display label proves nothing.
        assert_eq!(runtime.tray_catalogue(&tray).len(), 2);
        assert_eq!(runtime.tray_catalogue_for(&tray, Some(&[])).len(), 2);
    }

    fn identity(id: Option<&str>, path: &str) -> CatalogueIdentity {
        CatalogueIdentity::new(id.map(str::to_owned), Some(path.to_owned())).unwrap()
    }

    #[test]
    fn shared_host_or_conflicting_package_does_not_remove_an_independent_tray() {
        let host = identity(None, r"c:\appa\electron.exe");
        let other = identity(None, r"d:\appb\electron.exe");
        assert!(!represented(&other, &[host.clone()]));
        #[cfg(windows)]
        assert!(!represented(&host, &[host.clone()]));
        let a = identity(Some("appa_123456789abcd!app"), r"c:\appa\app.exe");
        let b = identity(Some("appb_123456789abcd!app"), r"c:\appa\app.exe");
        assert!(!represented(&b, &[a.clone()]));
        assert!(represented(&a, &[a.clone()]));
        let plain = identity(None, r"d:\appb\app.exe");
        assert!(represented(&plain, &[plain.clone()]));
    }

    #[test]
    fn unresolved_product_conflict_keeps_tray_when_running_window_is_shown() {
        let shown = [identity(None, r"c:\appa\agent.exe")];
        // Widget has no source after the registered widget.exe conflicted
        // with agent.exe. Another proven label for A must not hide Widget.
        let sources = BTreeMap::from([("Agent".into(), shown[0].clone())]);
        let names = vec!["Widget".into(), "Agent".into()];
        assert_eq!(filter_tray(names, &shown, &sources), ["Widget"]);
    }

    #[test]
    fn only_published_windows_hide_tray_including_minimized_and_multiple_windows() {
        let app = identity(None, r"d:\bin\example.exe");
        let tray = BTreeMap::from([("Registered alias".into(), app.clone())]);
        let refresh = |batch: &[CatalogueIdentity]| {
            filter_tray(
                vec!["Registered alias".into(), "Unknown".into()],
                batch,
                &tray,
            )
        };
        let minimized = app.clone();
        assert_eq!(refresh(&[app.clone(), minimized.clone()]), ["Unknown"]);
        assert_eq!(refresh(&[minimized]), ["Unknown"]);
        assert_eq!(refresh(&[]), ["Registered alias", "Unknown"]);
        assert_eq!(refresh(&[app]), ["Unknown"]);
    }

    #[test]
    fn package_entry_beats_path_and_ambiguous_paths_keep_tray() {
        let path = r"d:\apps\shared.exe";
        let a = identity(Some("example_123456789abcd!app"), path);
        let b = identity(Some("example_123456789abcd!other"), path);
        let plain = identity(None, path);
        let other = identity(None, r"d:\other\shared.exe");
        assert!(!represented(&plain, &[other]));
        assert!(!represented(&a, &[b.clone()]));
        assert!(!represented(&plain, &[a.clone(), b.clone()]));
        assert!(represented(&a, &[a.clone(), b]));
        assert!(represented(&plain, &[a.clone()]));
        assert!(represented(&a, &[plain.clone()]));
        assert!(represented(
            &a,
            &[identity(a.aumid.as_deref(), r"d:\new\other.exe")]
        ));
        let mut ambiguous = plain.clone();
        ambiguous.app_key = "another".into();
        assert!(!represented(&plain, &[plain.clone(), ambiguous]));
        assert!(CatalogueIdentity::new(None, None).is_none());
    }

    #[test]
    fn tray_filter_keeps_interactive_apps_and_drops_system_helpers() {
        let names: Vec<String> = [
            "微信",
            "QQ",
            "FlClash",
            "华为云盘",
            "ids_main_page_title",
            "华为分享保活",
            "音量",
            "网络",
            "蓝牙",
            "Realtek Audio Console",
            "NVIDIA GeForce Experience",
            "安全删除硬件并弹出媒体",
            "Windows Defender",
            "Volume",
            "Wi-Fi",
            "Bluetooth",
            "Intel(R) Graphics Command Center",
            "实时保护",
            "  ",
            "WeChat",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        assert_eq!(
            interactive_tray_names(names),
            ["FlClash", "QQ", "WeChat", "华为云盘", "实时保护", "微信"]
        );
    }

    #[test]
    fn notices_are_incremental_deduplicated_and_serialized_without_raw_content() {
        let mut state = NoticePoll {
            after: (FILETIME_EPOCH, 0),
            ..NoticePoll::default()
        };
        let row = |id, timestamp: i64, handler: &str| Notice {
            id,
            arrival: FILETIME_EPOCH + timestamp * 10_000,
            handler: handler.into(),
            display_name: None,
            icon: None,
        };
        state.ingest(vec![
            row(1, 123, "C:\\Private\\Orca.exe"),
            row(1, 125, "Orca"),
            row(2, 130, "ImpersonatorOrca.exe"),
        ]);
        state.ingest(vec![
            row(1, 125, "Orca"),
            row(2, 130, "ImpersonatorOrca.exe"),
        ]);
        let options = Settings::default();
        let details = vec![(WINDOW, "Orca".into())];
        let messages: Vec<_> = state
            .ready
            .drain(..)
            .filter_map(|notice| notification(notice, &options, &details, &[]))
            .collect();
        assert_eq!(messages.len(), 1);
        let bytes = messages[0].to_bytes().unwrap();
        let parsed = Json::parse_bytes(&bytes).unwrap();
        assert_eq!(parsed.str_at("type"), Some("hostNotification"));
        assert_eq!(parsed.int_at("ts"), Some(123));
        assert_eq!(parsed.str_at("app"), Some("Orca"));
        assert_eq!(parsed.str_at("body"), Some("有一条新通知"));
        assert_eq!(parsed.str_at("windowId"), Some(window_id(WINDOW).as_str()));
        assert!(parsed.get("trayAppId").unwrap().is_null());
        assert!(!String::from_utf8(bytes).unwrap().contains("Private"));
    }

    #[test]
    fn compatibility_metadata_uses_the_same_allowlist_and_redacted_message() {
        let new = || Notice {
            id: 8,
            arrival: FILETIME_EPOCH + 888_000,
            handler: "OpenAI.Codex_2p2nqsd0c76g0!App".into(),
            display_name: Some("ChatGPT".into()),
            icon: None,
        };
        let settings = Settings::default();
        let fallback = notification(new(), &settings, &vec![], &[]).unwrap();
        assert_eq!(fallback.str_at("app"), Some("ChatGPT"));
        assert_eq!(fallback.str_at("body"), Some("有一条新通知"));
        let blocked = Settings {
            notification_apps: vec!["Orca".into()],
            ..settings
        };
        assert!(notification(new(), &blocked, &vec![], &[]).is_none());
    }

    #[test]
    fn sender_icon_takes_precedence_and_an_unresolved_sender_gets_no_tray_icon() {
        let new = |icon| Notice {
            id: 8,
            arrival: FILETIME_EPOCH + 888_000,
            handler: "com.stablyai.orca".into(),
            display_name: None,
            icon,
        };
        let tray = [Json::object([
            ("name", "Orca".into()),
            ("id", "tray:orca".into()),
            ("iconDataUrl", "data:image/png;base64,dHJheQ==".into()),
        ])];
        let settings = Settings::default();
        let icon = "data:image/png;base64,c2VuZGVy";
        let actual = notification(new(Some(icon.into())), &settings, &vec![], &tray).unwrap();
        assert_eq!(actual.str_at("iconDataUrl"), Some(icon));
        let unresolved = notification(new(None), &settings, &vec![], &tray).unwrap();
        assert!(unresolved.get("iconDataUrl").unwrap().is_null());
        assert_eq!(unresolved.str_at("trayAppId"), Some("tray:orca"));
    }
}

fn wake_request_id(message: &Json) -> Result<Option<&str>, ()> {
    let Some(value) = message.get("requestId") else {
        return Ok(None);
    };
    value
        .as_str()
        .filter(|v| {
            (1..=64).contains(&v.len())
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
        })
        .map(Some)
        .ok_or(())
}

#[test]
fn wake_request_id_is_optional_and_bounded() {
    assert_eq!(wake_request_id(&Json::Null), Ok(None));
    for id in ["", "bad\n", "a@b", &"x".repeat(65)] {
        assert!(wake_request_id(&Json::object([("requestId", id.into())])).is_err());
    }
    let msg = Json::object([("requestId", "hm:1-A_b.4".into())]);
    assert_eq!(wake_request_id(&msg), Ok(Some("hm:1-A_b.4")));
}
