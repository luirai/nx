use crate::remote_media_channel::{window_id, ChannelLease, MediaChannels};
use crate::service::mobile_ledger as ledger;
use crate::service::views::{view, AccountView, Audience, StatusView};
use nx_vault::{base64, json::Json, sha256::sha256};
use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
mod paired;
pub(crate) mod upload;
const LIMIT: usize = 8192;
const MAX_AGE: u64 = 400 * 86400;
const IDLE: u64 = 30 * 86400;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Wifi,
    Private,
    Proxy,
    Relay,
}
impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Wifi => "wifi",
            Self::Private | Self::Proxy => "tailscale",
            Self::Relay => "relay",
        }
    }
    fn route(self) -> &'static str {
        match self {
            Self::Wifi => "lan",
            Self::Private | Self::Proxy => "private",
            Self::Relay => "cloud",
        }
    }
    fn cookie(self) -> &'static str {
        match self {
            Self::Wifi => "nx_lan",
            Self::Private => "nx_private",
            Self::Proxy => "__Secure-nx_tail",
            Self::Relay => "",
        }
    }
}

pub(crate) fn hmac(key: &[u8; 32], message: &[u8]) -> [u8; 32] {
    let mut inner = vec![0x36; 64];
    let mut outer = vec![0x5c; 64];
    for (i, byte) in key.iter().enumerate() {
        inner[i] ^= byte;
        outer[i] ^= byte;
    }
    inner.extend_from_slice(message);
    outer.extend_from_slice(&sha256(&inner));
    sha256(&outer)
}
fn token<const N: usize>() -> Option<String> {
    Some(crate::relay_client::encode(
        &crate::relay_client::entropy::<N>().ok()?,
    ))
}
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
pub(crate) fn equal(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
}
fn object() -> Json {
    Json::object(std::iter::empty::<(&str, Json)>())
}

pub struct Request {
    method: String,
    target: String,
    headers: BTreeMap<String, String>,
    data: Json,
}
impl Request {
    pub fn read(input: &mut impl Read) -> Result<Self, u16> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() >= 16384 || std::time::Instant::now() >= deadline {
                return Err(400);
            }
            let mut byte = [0];
            input.read_exact(&mut byte).map_err(|_| 400u16)?;
            head.push(byte[0]);
        }
        let text = std::str::from_utf8(&head[..head.len() - 4]).map_err(|_| 400u16)?;
        let mut lines = text.split("\r\n");
        let mut start = lines.next().ok_or(400u16)?.split(' ');
        let (Some(method), Some(target), Some("HTTP/1.1"), None) =
            (start.next(), start.next(), start.next(), start.next())
        else {
            return Err(400);
        };
        if !target.starts_with('/')
            || target.starts_with("//")
            || target.contains('#')
            || !target.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
        {
            return Err(400);
        }
        let mut headers = BTreeMap::new();
        for line in lines {
            let (name, value) = line.split_once(':').ok_or(400u16)?;
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_|~".contains(&b) || b == 96)
                || value.bytes().any(|b| b.is_ascii_control() && b != b'\t')
                || headers
                    .insert(
                        name.to_ascii_lowercase(),
                        value.trim_matches([' ', '\t']).to_owned(),
                    )
                    .is_some()
            {
                return Err(400);
            }
        }
        if headers.contains_key("transfer-encoding") {
            return Err(400);
        }
        let length = headers.get("content-length").map(String::as_str);
        let data = match method {
            "GET" if length.is_none_or(|s| !s.is_empty() && s.bytes().all(|b| b == b'0')) => {
                object()
            }
            "GET" => return Err(400),
            "POST" => {
                let length = length
                    .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                    .ok_or(400u16)?;
                let length = length.parse::<usize>().unwrap_or(usize::MAX);
                let limit = if target == upload::PATH {
                    upload::BODY_LIMIT
                } else {
                    LIMIT
                };
                if length > limit {
                    return Err(413);
                }
                if !headers.get("content-type").is_some_and(|v| {
                    v.split(';')
                        .next()
                        .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
                }) {
                    return Err(415);
                }
                let mut bytes = vec![0; length];
                for byte in &mut bytes {
                    if std::time::Instant::now() >= deadline {
                        return Err(400);
                    }
                    input
                        .read_exact(std::slice::from_mut(byte))
                        .map_err(|_| 400u16)?;
                }
                let data = Json::parse_bytes(&bytes).map_err(|_| 400u16)?;
                if data.as_object().is_none() {
                    return Err(400);
                }
                data
            }
            _ => return Err(405),
        };
        Ok(Self {
            method: method.into(),
            target: target.into(),
            headers,
            data,
        })
    }
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}
pub struct Response {
    pub code: u16,
    pub body: Vec<u8>,
    pub(crate) secret: Option<String>,
    pub(crate) clear_cookie: bool,
    mime: &'static str,
    immutable: bool,
    pub(crate) upgrade: Option<Channel>,
}
impl Response {
    pub(crate) fn json(code: u16, data: Json) -> Self {
        Self::json_bytes(code, data.to_bytes().unwrap_or_else(|_| b"{}".to_vec()))
    }
    fn json_bytes(code: u16, body: Vec<u8>) -> Self {
        Self {
            code,
            body,
            secret: None,
            clear_cookie: false,
            upgrade: None,
            mime: "application/json",
            immutable: false,
        }
    }
    pub(crate) fn locked() -> Self {
        Self::json(503, Json::object([("reason", "screen_locked".into())]))
    }
    pub fn error(code: u16) -> Self {
        Self::json(code, object())
    }
    pub fn serve(mut self, mut stream: std::net::TcpStream, mode: Mode) -> io::Result<()> {
        if let Some(channel) = self.upgrade.take() {
            return channel.run(&mut stream);
        }
        self.write(&mut stream, mode)
    }

    pub fn write(&self, output: &mut impl Write, mode: Mode) -> std::io::Result<()> {
        let reason = match self.code {
            200 => "OK",
            202 => "Accepted",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            409 => "Conflict",
            413 => "Payload Too Large",
            415 => "Unsupported Media Type",
            _ => "Service Unavailable",
        };
        let scripts = if self.mime == "text/html" {
            std::str::from_utf8(&self.body)
                .ok()
                .and_then(|html| html.split_once("<script id=\"nx-bootstrap\">"))
                .and_then(|(_, tail)| tail.split_once("</script>"))
                .map(|(script, _)| {
                    format!(
                        "script-src 'self' 'sha256-{}'; ",
                        base64::encode(&sha256(script.replace("\r\n", "\n").as_bytes()))
                    )
                })
                .unwrap_or_default()
        } else {
            String::new()
        };
        let cache = if self.immutable {
            "public, max-age=31536000, immutable"
        } else {
            "no-store"
        };
        let charset = if self.mime == "image/png" {
            ""
        } else {
            "; charset=utf-8"
        };
        write!(
            output,
            "HTTP/1.1 {} {}\r\nContent-Type: {}{charset}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: {cache}\r\nReferrer-Policy: no-referrer\r\nX-NX: 2\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'self'; {scripts}style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'\r\n",
            self.code,
            reason,
            self.mime,
            self.body.len()
        )?;
        if mode == Mode::Proxy {
            output.write_all(b"Accept-CH: Sec-CH-UA, Sec-CH-UA-Model\r\n")?;
        }
        if self.secret.is_some() || self.clear_cookie {
            let secret = self.secret.as_deref().unwrap_or("");
            let max_age = if self.clear_cookie { 0 } else { MAX_AGE };
            let secure = if mode == Mode::Proxy { "; Secure" } else { "" };
            write!(
                output,
                "Set-Cookie: {}={secret}; Path=/v2; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}\r\n",
                mode.cookie()
            )?;
        }
        output.write_all(b"\r\n")?;
        output.write_all(&self.body)
    }
}
// Untrusted display metadata only. Neither hints nor UA are identity evidence.
fn client_label(ua: &str) -> (String, &'static str) {
    let (agent, model) = ua.split_once('\n').unwrap_or((ua, ""));
    let agent = agent.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| agent.contains(word));
    let device = if has(&["ipad"]) || has(&["macintosh"]) && has(&["mobile/"]) {
        "iPad"
    } else if has(&["iphone"]) {
        "iPhone"
    } else if has(&["harmony", "arkweb", "huawei"]) {
        "鸿蒙手机"
    } else if has(&["android"]) {
        "Android"
    } else if has(&["windows"]) {
        "Windows"
    } else if has(&["macintosh", "mac os"]) {
        "Mac"
    } else {
        "手机"
    };
    let browser = if has(&["micromessenger", "wechat"]) {
        "微信"
    } else if has(&["huaweibrowser", "huawei browser", "arkweb"]) {
        "华为浏览器"
    } else if has(&["edg/", "edge/", "edga/", "edgios/", "microsoft edge"]) {
        "Edge"
    } else if has(&["firefox", "fxios"]) {
        "Firefox"
    } else if has(&["chrome", "crios", "chromium"]) {
        "Chrome"
    } else if has(&["safari"]) {
        "Safari"
    } else {
        ""
    };
    let model = model.trim().trim_matches('"').trim();
    let safe = !model.is_empty()
        && model.chars().count() <= 32
        && model
            .chars()
            .all(|c| c.is_alphanumeric() || " ._+-()".contains(c));
    (if safe { model } else { device }.to_owned(), browser)
}

struct Ticket {
    target: Option<String>,
    mode: Mode,
    origin: String,
    slot: Option<String>,
    end: u64,
    digest: [u8; 32],
}
struct Pending {
    browser: String,
    peer: String,
    scope: String,
    name: String,
    proof: [u8; 32],
    approved: Option<bool>,
}
struct PairReceipt {
    id: String,
    ticket: String,
    proof: String,
    secret: String,
    until: u64,
}
struct Session {
    // Only id owns grants, leases, uploads and subscriptions. device_id groups the UI.
    device_id: String,
    browser: String,
    relay: Option<Json>,
    saved_seen: u64,
    id: String,
    name: String,
    mode: Mode,
    scope: String,
    csrf: String,
    write: bool,
    ledger: bool,
    end: u64,
    seen: u64,
    results: VecDeque<(String, Json)>,
    channels: BTreeMap<&'static str, Weak<ChannelLease>>,
    competing_control: Weak<ChannelLease>,
    competing_frames: Weak<ChannelLease>,
    receipt: Option<PairReceipt>,
}
impl Session {
    fn connected(&self) -> bool {
        self.channels
            .values()
            .chain([&self.competing_control, &self.competing_frames])
            .filter_map(Weak::upgrade)
            .any(|lease| lease.live())
    }

    fn owns_control(&self, lease: &Arc<ChannelLease>) -> bool {
        self.channels
            .get("control")
            .into_iter()
            .chain([&self.competing_control])
            .filter_map(Weak::upgrade)
            .any(|control| Arc::ptr_eq(&control, lease) && control.live())
    }

    fn revoke_channels(&mut self) {
        for lease in std::mem::take(&mut self.channels)
            .into_values()
            .chain([
                std::mem::take(&mut self.competing_control),
                std::mem::take(&mut self.competing_frames),
            ])
            .filter_map(|lease| lease.upgrade())
        {
            lease.revoke();
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.revoke_channels();
    }
}

pub(crate) struct Channel {
    auth: ChannelAuth,
    accept: String,
    screen_gate: bool,
    initial: Option<Json>,
    media: Option<MediaChannels>,
}

pub(crate) struct ChannelAuth {
    lease: Arc<ChannelLease>,
    csrf: String,
    owner: String,
    write: bool,
}

impl ChannelAuth {
    #[cfg(windows)]
    pub(crate) fn on_ready(&self, wake: impl Fn() + Send + Sync + 'static) {
        self.lease.on_ready(wake);
    }

    pub(crate) fn unavailable(&self, message: &Json) -> Json {
        crate::remote_media_channel::rejected(
            message,
            if self.write {
                "disconnected"
            } else {
                "read_only"
            },
        )
    }

    pub(crate) fn trace_close(&self, code: u16, side: &'static str) {
        crate::remote_media_channel::trace_event(format_args!(
            "ws_close route={} side={side} code={code}",
            self.lease.route()
        ));
    }

    pub(crate) fn direct_lane(&self, private: bool) {
        self.lease.direct_private.store(
            if private { 2 } else { 1 },
            std::sync::atomic::Ordering::Release,
        );
    }
    pub fn live(&self) -> bool {
        self.lease.live()
    }

    pub(crate) fn revoke(&self) {
        self.lease.revoke();
    }

    pub(crate) fn taken_over(&self) -> bool {
        self.lease.taken_over()
    }

    pub(crate) fn close_status(&self) -> Option<&Json> {
        self.lease.close_status()
    }

    pub(crate) fn connect(
        &self,
        media: Option<&MediaChannels>,
        control: bool,
        takeover: bool,
    ) -> io::Result<Option<crate::remote_media_channel::Connection>> {
        media
            .filter(|_| self.write)
            .map(|media| {
                media.connect_with_takeover(&self.owner, self.lease.clone(), control, takeover)
            })
            .transpose()
    }

    pub fn verify(&self, hello: &Json) -> bool {
        self.live()
            && hello
                .str_at("csrf")
                .is_some_and(|csrf| equal(csrf.as_bytes(), self.csrf.as_bytes()))
    }
}

fn visible_status(mobile: &mut Mobile, desktop: &mut impl Desktop, now: u64, write: bool) -> Json {
    // A read-only pairing grants quota access without free-form nicknames.
    // Its projection still uses a readable, domain-free email prefix so the
    // phone can tell accounts apart without exposing a mailbox or alias.
    snapshot_with(mobile, &desktop.snapshot(), now, write)
}

pub(crate) fn control_list(
    mobile: &mut Mobile,
    desktop: &mut impl Desktop,
    now: u64,
    auth: &ChannelAuth,
) -> Json {
    let mut status = visible_status(mobile, desktop, now, auth.write);
    // The account sheet fetches /v2/status when opened. Reserve enough room
    // here for the actual window titles, tray and initial low-res icons.
    compact_list_status(&mut status);
    Json::object([
        ("type", Json::from("list")),
        ("windows", Json::Array(Vec::new())),
        ("trayAllowed", Json::Bool(auth.write)),
        ("noticeFeedV1", auth.write.into()),
        ("supported", Json::Bool(false)),
        ("controlled", Json::Bool(false)),
        ("autoEnter", Json::Bool(false)),
        ("stopped", Json::Bool(false)),
        ("note", Json::from("unavailable")),
        ("status", status),
    ])
}

type Identity = crate::remote_continuity::CatalogueIdentity;

pub(crate) fn catalog_rows(items: Vec<nx_win::WindowEntry>) -> (Vec<nx_win::WindowId>, Vec<Json>) {
    let (ids, rows, _) = catalogue(items, window_identity);
    (ids, rows)
}

fn window_identity(id: nx_win::WindowId) -> Option<Identity> {
    #[cfg(windows)]
    {
        Identity::window(id)
    }
    #[cfg(not(windows))]
    {
        let _ = id;
        None
    }
}

// Resolve stable identity once, before either cutoff. Keep display order,
// and carry the same identity through publication and tray deduplication.
fn catalogue(
    items: Vec<nx_win::WindowEntry>,
    identity: impl Fn(nx_win::WindowId) -> Option<Identity>,
) -> (Vec<nx_win::WindowId>, Vec<Json>, Vec<Identity>) {
    let (displays, windows): (Vec<_>, Vec<_>) =
        items.into_iter().partition(|item| item.id.is_display());
    let mut windows: Vec<_> = windows
        .into_iter()
        .map(|entry| {
            let app = identity(entry.id);
            (entry, app)
        })
        .collect();
    windows.sort_unstable_by(|(a, left), (b, right)| {
        let key = |id: nx_win::WindowId| (id.hwnd, id.pid, id.created_filetime);
        left.as_ref()
            .map(|v| &v.app_key)
            .cmp(&right.as_ref().map(|v| &v.app_key))
            .then_with(|| key(a.id).cmp(&key(b.id)))
    });
    let mut shown = Vec::new();
    let mut ids = Vec::new();
    let mut rows = Vec::new();
    // Reserve room for status, displays and tray metadata. Artwork has its
    // own budget and must not determine which applications can be searched.
    let mut room = 14 * 1024usize;
    for (entry, app) in windows.into_iter().take(48) {
        let title: String = entry.title.chars().take(96).collect();
        let row = Json::object([
            ("id", Json::from(window_id(entry.id))),
            ("label", Json::from(title.as_str())),
            ("kind", Json::from("window")),
            ("title", Json::from(title)),
        ]);
        let cost = row.to_bytes().map_or(usize::MAX, |b| b.len() + 48);
        if cost > room {
            continue;
        }
        room -= cost;
        let mut row = row;
        if let Some(app) = app {
            row.set("appKey", app.app_key.as_str().into());
            shown.push(app);
        } else {
            row.set(
                "appKey",
                hex(&sha256(window_id(entry.id).as_bytes())[..16]).into(),
            );
        }
        ids.push(entry.id);
        rows.push(row);
    }
    for entry in displays.into_iter().take(8) {
        let title: String = entry.title.chars().take(64).collect();
        rows.push(Json::object([
            ("id", Json::from(window_id(entry.id))),
            ("kind", Json::from("display")),
            ("primary", Json::Bool(title.starts_with("主屏"))),
            ("label", Json::from(format!("整个桌面 · {title}"))),
            ("title", Json::from(title)),
        ]));
    }
    (ids, rows, shown)
}

#[test]
fn display_catalog_keeps_monitors_out_of_window_icons_and_preserves_window_slots() {
    let mut entries = Vec::new();
    for i in 1..=15 {
        entries.push(nx_win::WindowEntry {
            id: nx_win::WindowId {
                hwnd: i,
                pid: if i > 13 { 0 } else { 9 },
                created_filetime: 17,
            },
            title: if i == 14 {
                "主屏 · 2880 × 1920".into()
            } else {
                format!("test {i}")
            },
        });
    }
    entries[12].title = "ChatGPT".into();
    let (icons, rows) = catalog_rows(entries);
    assert_eq!(rows[12].str_at("title"), Some("ChatGPT"));
    assert_eq!(icons.len(), 13);
    assert!(!icons.iter().any(|id| id.is_display()));
    assert_eq!(rows.len(), 15);
    assert_eq!(rows[13].str_at("kind"), Some("display"));
    assert_eq!(rows[13].get("primary"), Some(&Json::Bool(true)));
    assert_eq!(rows[14].get("primary"), Some(&Json::Bool(false)));
    assert_ne!(rows[13].str_at("id"), rows[14].str_at("id"));
}

fn png_edge(png: &[u8]) -> Option<u32> {
    if png.len() < 33 || !png.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return None;
    }
    let width = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(png[20..24].try_into().ok()?);
    (width == height && (24..=256).contains(&width)).then_some(width)
}

// Only the current authenticated control channel's last approved catalogue.
// A pull returns exactly one chunk, so input never queues behind an image.
#[derive(Default)]
pub(crate) struct ArtCache {
    images: Vec<(String, String, Vec<u8>)>,
    upgrades: Option<std::sync::mpsc::Receiver<crate::remote_continuity::TrayImages>>,
    tray_keys: Vec<(String, String, String)>,
    window_pending: bool,
}

impl ArtCache {
    #[cfg(any(windows, test))]
    fn publish(&mut self, list: &mut Json, large: &[Vec<Vec<u8>>], small: &[Option<Vec<u8>>]) {
        let Some(rows) = list.get_mut("windows").and_then(Json::as_array_mut) else {
            return;
        };
        // Reserve the entire version directory before budgeting optional
        // labels and pixels. Even a late window must be able to reuse its PNG.
        for (index, (row, icons)) in rows.iter_mut().zip(large).enumerate() {
            let Some(id) = row.str_at("id") else { continue };
            let Some(png) = icons
                .iter()
                .filter(|v| {
                    v.len() <= 320 * 1024
                        && matches!(png_edge(v), Some(32 | 48 | 64 | 96 | 128 | 192 | 256))
                })
                .max_by_key(|v| (png_edge(v), v.len()))
                .or_else(|| {
                    small
                        .get(index)?
                        .as_ref()
                        .filter(|v| png_edge(v) == Some(24))
                })
            else {
                row.set("artRevision", "missing".into());
                continue;
            };
            let key = hex(&sha256(id.as_bytes())[..12]);
            let revision = hex(&sha256(png)[..12]);
            row.set("artId", key.as_str().into());
            row.set("artRevision", revision.as_str().into());
            self.images.push((key, revision, png.clone()));
        }
    }

    #[cfg(any(windows, test))]
    fn omit_inline_pulls(&mut self, list: &mut Json) {
        let Some(rows) = list.get_mut("windows").and_then(Json::as_array_mut) else {
            return;
        };
        // Do not ask for a second copy of an exact final PNG. A grouped
        // preview from a sibling window must never become the content key.
        self.images.retain(|(id, _, png)| {
            let Some(row) = rows.iter_mut().find(|r| r.str_at("artId") == Some(id)) else {
                return true; // Tray rows have separate, rotating pull handles.
            };
            let inline = row.str_at("iconPngHd").or_else(|| row.str_at("iconPng"));
            if inline
                .is_some_and(|s| s.len() == png.len().div_ceil(3) * 4 && s == base64::encode(png))
            {
                row.remove("artId");
                return false;
            }
            true
        });
    }

    fn drain_tray(&mut self) {
        if let Some(rx) = self.upgrades.take() {
            match rx.try_recv() {
                Ok(images) => {
                    for (id, _, name) in &self.tray_keys {
                        if let Some(png) = images
                            .get(name)
                            .into_iter()
                            .flatten()
                            .filter(|p| {
                                p.len() <= 320 * 1024
                                    && matches!(png_edge(p), Some(32 | 64 | 96 | 128))
                            })
                            .max_by_key(|p| png_edge(p))
                        {
                            let content = hex(&sha256(png)[..12]);
                            self.images.push((id.clone(), content, png.clone()));
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => self.upgrades = Some(rx),
                Err(_) => {}
            }
        }
    }

    fn tray(&mut self, list: &mut Json, mut rows: Vec<Json>) {
        // Only the pull handle rotates. Presentation uses the stable source
        // and content revision, independently of this receiver's lifetime.
        if self.upgrades.is_some() {
            if let Ok(nonce) = crate::relay_client::entropy::<12>() {
                for row in &mut rows {
                    let Some(name) = row.str_at("name").map(str::to_owned) else {
                        continue;
                    };
                    let id = hex(&sha256(&[nonce.as_slice(), name.as_bytes()].concat())[..12]);
                    let rev = row
                        .str_at("artRevision")
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            let source = row.str_at("iconDataUrl").unwrap_or(&name);
                            hex(&sha256(source.as_bytes())[..12])
                        });
                    // A preview is never a final content key, even when the same
                    // first PNG is followed by a different high resolution image.
                    let rev = format!("p{}", rev.chars().take(23).collect::<String>());
                    row.set("artId", id.as_str().into());
                    row.set("artRevision", rev.as_str().into());
                    self.tray_keys.push((id, rev.clone(), name));
                }
            }
        }
        // The raw key is local to the batch and the invocation hash.
        for row in &mut rows {
            if let Some(label) = row.str_at("label").map(str::to_owned) {
                row.set("name", label.into());
            }
        }
        // Resolve a ready/disconnected batch before deciding which rows
        // can still be pulled. Never bind a late reply by name across batches.
        self.window_pending = list.bool_at("iconsPending") == Some(true);
        list.set("iconsPending", self.window_pending.into());
        self.drain_tray();
        self.resolve_tray(&mut rows);
        self.inline_first(&mut rows);
        add_tray_details(list, rows);
        self.finish_tray(list);
    }

    fn resolve_tray(&mut self, rows: &mut [Json]) {
        for (id, version, _) in &mut self.tray_keys {
            if let Some((_, content, _)) = self.images.iter().find(|(key, _, _)| key == id) {
                if let Some(row) = rows
                    .iter_mut()
                    .find(|r| r.str_at("artId") == Some(id.as_str()))
                {
                    version.clone_from(content);
                    row.set("artRevision", content.as_str().into());
                }
            }
        }
    }

    fn inline_first(&self, rows: &mut [Json]) {
        for row in rows {
            if row.str_at("iconDataUrl").is_some_and(|url| !url.is_empty()) {
                continue;
            }
            if let Some((_, _, png)) = self
                .images
                .iter()
                .find(|(id, _, _)| row.str_at("artId") == Some(id.as_str()))
            {
                if png.len() <= 2400 {
                    row.set(
                        "iconDataUrl",
                        format!("data:image/png;base64,{}", base64::encode(png)).into(),
                    );
                }
            }
        }
    }

    fn finish_tray(&mut self, list: &mut Json) {
        let Some(rows) = list.get("trayApps").and_then(Json::as_array) else {
            return;
        };
        self.tray_keys.retain(|(id, rev, _)| {
            rows.iter().any(|r| {
                r.str_at("artId") == Some(id.as_str())
                    && r.str_at("artRevision") == Some(rev.as_str())
            })
        });
        let count = crate::remote_continuity::tray_icons_pending(rows, |id, rev| {
            // A ready image that did not fit inline still needs a client pull.
            self.tray_keys.iter().any(|(k, r, _)| k == id && r == rev)
                && (self.upgrades.is_some() || self.images.iter().any(|(k, _, _)| k == id))
        });
        list.set("iconsPending", (self.window_pending || count > 0).into());
    }

    pub(crate) fn chunk(&mut self, msg: &Json) -> Option<Json> {
        if msg.str_at("type") == Some("artVersions") {
            let batch = msg.str_at("batch")?;
            if !self.tray_keys.iter().any(|(id, _, _)| id == batch) {
                return None;
            }
            self.drain_tray();
            let mut versions = object();
            for (id, _, _) in &self.tray_keys {
                if let Some((_, rev, _)) = self.images.iter().find(|(key, _, _)| key == id) {
                    versions.set(id, rev.as_str().into());
                }
            }
            return Some(Json::object([
                ("type", "artVersions".into()),
                ("versions", versions),
                ("batch", batch.into()),
                ("pending", self.upgrades.is_some().into()),
            ]));
        }
        let key = msg.str_at("artId")?;
        let rev = msg.str_at("revision")?;
        // Legacy clients echo the provisional version for the whole transfer.
        let preview = self
            .tray_keys
            .iter()
            .any(|(id, r, _)| id == key && r == rev);
        if preview {
            self.drain_tray();
            if !self.images.iter().any(|(k, _, _)| k == key) {
                return Some(Json::object([
                    ("type", "art".into()),
                    ("artId", key.into()),
                    ("revision", rev.into()),
                    ("offset", 0.into()),
                    ("pending", self.upgrades.is_some().into()),
                ]));
            }
        }
        let (_, content, data) = self
            .images
            .iter()
            .find(|(k, r, _)| k == key && (preview || r == rev))?;
        let offset = usize::try_from(msg.int_at("offset")?).ok()?;
        const CHUNK: usize = 12 * 1024;
        if offset >= data.len() || offset % CHUNK != 0 {
            return None;
        }
        Some(Json::object([
            ("type", "art".into()),
            ("artId", key.into()),
            ("revision", rev.into()),
            ("offset", Json::Int(offset as i64)),
            ("contentRevision", content.as_str().into()),
            ("total", Json::Int(data.len() as i64)),
            (
                "data",
                base64::encode(&data[offset..data.len().min(offset + CHUNK)]).into(),
            ),
        ]))
    }
}

fn ratios(list: &mut Json, media: &MediaChannels, ids: &[nx_win::WindowId], extended: bool) {
    #[cfg(windows)]
    if let Some(wire) = media.geometry() {
        list.set("ratioV1", true.into());
        if extended {
            let mut keys = Vec::new();
            if let Some(rows) = list.get_mut("windows").and_then(Json::as_array_mut) {
                for (row, id) in rows.iter_mut().zip(ids) {
                    if let Some(k) = wire.row(*id, row) {
                        keys.push(k)
                    }
                }
            }
            wire.project(list, keys);
        }
    }
    let _ = (list, media, ids, extended);
}

pub(crate) fn add_windows(
    list: &mut Json,
    media: Option<&MediaChannels>,
    art: &mut ArtCache,
    extended: bool,
) {
    *art = ArtCache::default();
    #[cfg(windows)]
    let first_revision = nx_win::in_process::tray::artwork_revision();
    for key in [
        "ratioV1",
        "ratioRevision",
        "ratioPrefs",
        "trayApps",
        "iconsPending",
        "windowIconsPending",
    ] {
        list.remove(key);
    }
    list.set("windows", Json::Array(vec![]));
    list.set("supported", false.into());
    list.set("mediaSessions", Json::Bool(media.is_some()));
    list.set("activateSelection", Json::Bool(media.is_some()));
    if media.is_some() {
        list.set("continuity", Json::from("v1"));
        list.set("authority", "scene-v1".into());
    }
    if let Some(windows) = media.and_then(|media| media.windows().ok()) {
        let (_ids, windows, _shown) = catalogue(windows, window_identity);
        list.set("windows", Json::Array(windows));
        if let Some(media) = media {
            ratios(list, media, &_ids, extended)
        }
        list.set("supported", Json::Bool(true));
        list.set("note", Json::from(""));
        #[cfg(windows)]
        {
            let mut icons = Vec::new();
            let mut names = Vec::new();
            let mut large = Vec::new();
            let mut names_pending = false;
            for details in nx_win::in_process::window_details(_ids.clone()) {
                icons.push(details.png);
                names.push(details.app);
                names_pending |= details.label_pending;
                large.push(details.large);
            }
            let pending = names_pending
                || icons.iter().any(Option::is_none)
                || large.iter().any(|pictures| {
                    !pictures
                        .iter()
                        .any(|png| png_edge(png).is_some_and(|edge| edge >= 64))
                });
            art.publish(list, &large, &icons);
            art.window_pending = pending;
            list.set("windowIconsPending", Json::Bool(pending));
            list.set("iconsPending", Json::Bool(pending));
            if let Some(media) = media.filter(|_| list.bool_at("trayAllowed") == Some(true)) {
                let tray = media.tray_catalogue(&_shown, &mut art.upgrades);
                art.tray(list, tray);
            } else {
                trim_catalogue(list);
            }
            add_window_details(list, icons, names, large);
            art.omit_inline_pulls(list);
        }
    } else if let Some(media) = media.filter(|_| list.bool_at("trayAllowed") == Some(true)) {
        let tray = media.tray_catalogue(&[], &mut art.upgrades);
        if !tray.is_empty() {
            list.set("supported", true.into());
            art.tray(list, tray);
        }
    }
    #[cfg(windows)]
    if first_revision != nx_win::in_process::tray::artwork_revision() {
        // The first image may have landed while window labels were encoded.
        // Pull only from the receiver belonging to this catalogue.
        art.drain_tray();
        if let Some(rows) = list.get_mut("trayApps").and_then(Json::as_array_mut) {
            art.resolve_tray(rows);
        }
    }
    // Recheck availability after draining any late tray images.
    art.finish_tray(list);
}

fn trim_catalogue(list: &mut Json) {
    // Preserve every window and display ID, logical dimensions and preferences.
    // Spend optional window details before dropping any tray entries.
    let mut excess = list
        .to_bytes()
        .map_or(usize::MAX, |b| b.len())
        .saturating_sub(32580);
    if excess == 0 {
        return;
    }
    if let Some(rows) = list.get_mut("windows").and_then(Json::as_array_mut) {
        for row in rows.iter_mut().rev() {
            if row.str_at("title") == row.str_at("label") {
                if let Some(title) = row.remove("title") {
                    excess = excess.saturating_sub(title.to_bytes().map_or(0, |s| s.len() + 9))
                }
                if excess == 0 {
                    return;
                }
            }
        }
        for row in rows.iter_mut().rev() {
            for field in ["title", "appKind", "visibleWidth", "visibleHeight"] {
                if let Some(v) = row.remove(field) {
                    excess =
                        excess.saturating_sub(v.to_bytes().map_or(0, |s| s.len() + field.len() + 4))
                }
            }
            if excess == 0 {
                return;
            }
        }
    }
    if let Some(rows) = list.get_mut("trayApps").and_then(Json::as_array_mut) {
        for row in rows.iter_mut().rev() {
            if row.str_at("name") == row.str_at("label") {
                if let Some(name) = row.remove("name") {
                    excess = excess.saturating_sub(name.to_bytes().map_or(0, |v| v.len() + 8));
                    if excess == 0 {
                        return;
                    }
                }
            }
        }
        // A pull token is an indivisible pair. Drop a whole row as a last resort.
        while let Some(row) = rows.pop() {
            excess = excess.saturating_sub(
                row.to_bytes()
                    .map_or(0, |s| s.len() + usize::from(!rows.is_empty())),
            );
            if excess == 0 {
                return;
            }
        }
    }
}

fn add_tray_details(list: &mut Json, mut tray: Vec<Json>) {
    // Reserve identity and action rows first. Missing or oversized artwork
    // must never change membership or push other applications out.
    let mut icons = Vec::with_capacity(tray.len());
    for entry in &mut tray {
        icons.push(entry.remove("iconDataUrl"));
        entry.set("iconDataUrl", Json::Null);
    }
    list.set("trayApps", Json::Array(tray));
    trim_catalogue(list);
    // Leave space for the encrypted record overhead and transport fields.
    let mut budget =
        (32_768usize - 128).saturating_sub(list.to_bytes().map_or(32_768, |bytes| bytes.len()));
    if let Some(entries) = list.get_mut("trayApps").and_then(Json::as_array_mut) {
        for (entry, icon) in entries.iter_mut().zip(icons) {
            if let Some(icon) = icon {
                if let Some(url) = icon.as_str() {
                    let cost = url.len() + 2;
                    if cost <= budget {
                        budget -= cost;
                        entry.set("iconDataUrl", icon);
                    }
                }
            }
        }
    }
}

#[test]
fn full_ratio_catalogue_preserves_windows_and_preferences_within_record_limit() {
    let entries = (1..=56)
        .map(|i| nx_win::WindowEntry {
            id: nx_win::WindowId {
                hwnd: i,
                pid: if i > 48 { 0 } else { 1234 },
                created_filetime: 123456789012345678,
            },
            title: "界".repeat(if i > 48 { 64 } else { 19 }),
        })
        .collect();
    let (ids, mut rows) = catalog_rows(entries);
    assert_eq!(ids.len(), 48);
    let mut prefs = Json::Object(vec![]);
    for (i, row) in rows.iter_mut().take(ids.len()).enumerate() {
        let key = format!("{i:032x}");
        row.set("appKey", key.as_str().into());
        row.set("appKind", "generic".into());
        row.set("ratioSavable", true.into());
        row.set("ratioResizable", true.into());
        row.set("resizedByRemote", false.into());
        row.set("geometryRev", Json::Int(99999));
        for field in [
            "logicalWidth",
            "logicalHeight",
            "visibleWidth",
            "visibleHeight",
        ] {
            row.set(field, Json::Int(10000));
        }
        prefs.set(
            &key,
            Json::object([
                ("w", Json::Int(10000)),
                ("h", Json::Int(10001)),
                ("logicalWidth", Json::Int(10000)),
                ("logicalHeight", Json::Int(10001)),
            ]),
        );
    }
    let mut list = Json::object([
        ("windows", Json::Array(rows)),
        ("ratioPrefs", prefs.clone()),
        (
            "trayApps",
            Json::Array(
                (0..24)
                    .map(|n| {
                        Json::object([
                            ("id", format!("{n:032x}").into()),
                            ("label", format!("Tray item {n}").into()),
                            ("artRevision", "a".repeat(24).into()),
                            ("artId", format!("{n:024x}").into()),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("reserved", "x".repeat(1024).into()),
    ]);
    assert!(list.to_bytes().unwrap().len() > 32720);
    let mut art = ArtCache::default();
    art.publish(&mut list, &vec![vec![sample_png(192, 80)]; 48], &[]);
    trim_catalogue(&mut list);
    let rows = list.get("windows").unwrap().as_array().unwrap();
    assert_eq!(rows.len(), 56);
    for (id, row) in ids.iter().zip(rows) {
        assert_eq!(row.str_at("id"), Some(window_id(*id).as_str()));
        assert_eq!(row.int_at("logicalWidth"), Some(10000));
        assert!(row.str_at("artRevision").is_some());
    }
    assert_eq!(list.get("ratioPrefs"), Some(&prefs));
    assert!(list.to_bytes().unwrap().len() <= 32720);
}

#[test]
fn tight_catalogue_trims_window_details_before_tray_pulls() {
    let mut list = Json::object([
        ("trayAllowed", true.into()),
        (
            "windows",
            Json::Array(vec![Json::object([
                ("id", "window".into()),
                ("label", "app".into()),
                ("title", "distinct".repeat(100).into()),
                ("appKind", "generic".into()),
                ("visibleWidth", 800.into()),
                ("visibleHeight", 600.into()),
            ])]),
        ),
        ("reserved", "x".repeat(31_700).into()),
    ]);
    let (_tx, rx) = std::sync::mpsc::channel();
    let mut art = ArtCache {
        upgrades: Some(rx),
        ..Default::default()
    };
    let icon = format!(
        "data:image/png;base64,{}",
        base64::encode(&sample_png(32, 600))
    );
    let tray = (0..4)
        .map(|i| {
            Json::object([
                ("id", format!("{i:032x}").into()),
                ("name", format!("tray{i}").into()),
                ("label", format!("tray{i}").into()),
                ("iconDataUrl", icon.clone().into()),
            ])
        })
        .collect();
    art.tray(&mut list, tray);
    let window = &list.get("windows").unwrap().as_array().unwrap()[0];
    assert_eq!(window.str_at("id"), Some("window"));
    assert!(window.get("appKind").is_none());
    let rows = list.get("trayApps").unwrap().as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|row| {
        row.str_at("iconDataUrl").is_none()
            && row.str_at("artId").is_some_and(|id| id.len() == 24)
            && row.str_at("artRevision").is_some_and(|rev| rev.len() == 24)
    }));
    assert_eq!(art.tray_keys.len(), rows.len());
    assert_eq!(list.bool_at("iconsPending"), Some(true));
    assert!(list.to_bytes().unwrap().len() <= 32_720);
}

#[test]
fn tray_images_never_displace_window_rows_or_overflow_the_relay_record() {
    let mut list = Json::object([
        (
            "windows",
            Json::Array(vec![Json::object([("id", "original-window".into())])]),
        ),
        ("reserved", "x".repeat(30_000).into()),
    ]);
    let tray = ["small", "too-large"]
        .into_iter()
        .zip([1_000, 4_000])
        .map(|(id, size)| {
            Json::object([("id", id.into()), ("iconDataUrl", "a".repeat(size).into())])
        })
        .collect();
    add_tray_details(&mut list, tray);
    let rows = list.get("trayApps").unwrap().as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].str_at("id"), Some("too-large"));
    assert!(rows[1].str_at("iconDataUrl").is_none());
    assert_eq!(rows[0].str_at("id"), Some("small"));
    assert!(rows[0].str_at("iconDataUrl").is_some());
    assert_eq!(
        list.get("windows").unwrap().as_array().unwrap()[0].str_at("id"),
        Some("original-window")
    );
    assert!(list.to_bytes().unwrap().len() <= 32_768 - 128);
}

// Keep all titles and IDs even when artwork would exceed the relay record.
// directControl is appended by the relay client *after* the list is assembled.
#[cfg(any(windows, test))]
fn add_window_details(
    list: &mut Json,
    icons: Vec<Option<Vec<u8>>>,
    names: Vec<Option<String>>,
    large: Vec<Vec<Vec<u8>>>,
) {
    const LIST_BYTES: usize = 32_768 - 16 - br#","directControl":false"#.len();
    let Ok(bytes) = list.to_bytes() else { return };
    let mut remaining = LIST_BYTES.saturating_sub(bytes.len());
    let Some(rows) = list.get_mut("windows").and_then(Json::as_array_mut) else {
        return;
    };
    for (row, app) in rows.iter_mut().take(names.len()).zip(names) {
        let value = Json::from(app.as_deref().unwrap_or("应用窗口"));
        let Ok(encoded) = value.to_bytes() else {
            continue;
        };
        let size = br#","appLabel":"#.len()
            + encoded.len()
            + app
                .as_ref()
                .map_or(0, |_| br#","app":"#.len() + encoded.len());
        if size <= remaining {
            if app.is_some() {
                row.set("app", value.clone());
            }
            row.set("appLabel", value);
            remaining -= size;
        }
    }
    for (row, icon) in rows.iter_mut().zip(icons) {
        if let Some(raw) = icon.filter(|image| !image.is_empty() && image.len() <= 2400) {
            let data = base64::encode(&raw);
            let size = br#","iconPng":"""#.len() + data.len();
            if size <= remaining {
                row.set("iconPng", data.into());
                remaining -= size;
            }
        }
    }
    add_large_icons(rows, &large, remaining);
}

// Each application gets at most one extra PNG. Upgrade across the catalogue
// in rounds, so one large resource cannot starve all subsequent applications.
// Previous clients still receive their original 24px image on each row.
#[cfg(any(windows, test))]
fn add_large_icons(rows: &mut [Json], large: &[Vec<Vec<u8>>], mut remaining: usize) {
    let mut groups = std::collections::HashMap::new();
    let mut candidates = Vec::new();
    for (index, (row, images)) in rows.iter().zip(large).enumerate() {
        let Some(key) = row
            .str_at("appKey")
            .map(|s| ("key", s))
            .or_else(|| row.str_at("app").map(|s| ("app", s)))
            .or_else(|| row.str_at("iconPng").map(|s| ("icon", s)))
        else {
            continue;
        };
        let first = *groups.entry(key).or_insert(index);
        for png in images {
            // These PNGs come only from the native encoder. Read the width
            // from IHDR; exact base64 expansion includes final padding.
            if let Some(edge) = png_edge(png).filter(|n| *n <= 128 && png.len() <= 12 * 1024) {
                let size = br#","iconPngHd":"""#.len() + png.len().div_ceil(3) * 4;
                candidates.push((size, first, edge, png));
            }
        }
    }
    candidates.sort_by_key(|&(size, ..)| size);
    let mut chosen = vec![None; rows.len()];
    for target in [32, 48, 64, 96, 128] {
        for &(size, index, edge, png) in &candidates {
            let (used, current, _) = chosen[index].unwrap_or((0, 0, png));
            if current < target && edge >= target && size <= remaining + used {
                remaining = remaining + used - size;
                chosen[index] = Some((size, edge, png));
            }
        }
    }
    // Spend any remaining bytes on the full-colour image at the chosen size.
    for &(size, index, edge, png) in &candidates {
        if let Some((used, current, _)) = chosen[index] {
            if edge == current && size > used && size - used <= remaining {
                remaining -= size - used;
                chosen[index] = Some((size, edge, png));
            }
        }
    }
    for (row, image) in rows.iter_mut().zip(chosen) {
        if let Some((_, _, png)) = image {
            row.set("iconPngHd", base64::encode(png).into());
        }
    }
}

#[test]
fn icons_never_displace_window_metadata_or_overflow_relay() {
    let rows = (0..12)
        .map(|n| {
            Json::object([
                ("id", Json::Int(n)),
                ("title", Json::from("测试窗口".repeat(24))),
            ])
        })
        .collect();
    let mut list = Json::object([("windows", Json::Array(rows))]);
    let mut packed = list.clone();
    let names = vec![Some("示例 \"App\"".to_owned()); 12];
    add_window_details(
        &mut packed,
        vec![Some(vec![42; 1400]); 12],
        names.clone(),
        vec![],
    );
    assert!(packed
        .get("windows")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .all(|w| w.contains_key("iconPng") && w.str_at("app") == Some("示例 \"App\"")));
    let mut icons = vec![Some(vec![42; 2400]); 12];
    icons[0] = Some(vec![42; 2401]);
    add_window_details(&mut list, icons, names, vec![]);
    list.set("directControl", Json::Bool(false));
    assert!(list.to_bytes().unwrap().len() + 16 <= 32_768);
    let rows = list.get("windows").unwrap().as_array().unwrap();
    assert_eq!(rows.len(), 12);
    assert!(!rows[0].contains_key("iconPng"));
    assert_eq!(rows[1].str_at("iconPng").unwrap().len(), 3200);
    assert!(!rows[11].contains_key("iconPng"));
    assert_eq!(rows[11].int_at("id"), Some(11));
    assert_eq!(rows[11].str_at("title").unwrap().chars().count(), 96);
}

#[test]
fn asynchronously_revised_app_labels_and_icons_keep_catalog_keys_and_order() {
    let windows = ["first", "second", "third"]
        .into_iter()
        .map(|key| Json::object([("id", key.into()), ("appKey", key.into())]))
        .collect();
    let mut listing = Json::object([("windows", Json::Array(windows))]);
    add_window_details(
        &mut listing,
        vec![None; 3],
        vec![Some("Codex".into()), None, None],
        Vec::new(),
    );
    add_window_details(
        &mut listing,
        vec![Some(vec![1]); 3],
        vec![Some("ChatGPT".into()), None, Some("ChatGPT".into())],
        Vec::new(),
    );
    let rows = listing.get("windows").unwrap().as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row.str_at("appKey").unwrap())
            .collect::<Vec<_>>(),
        ["first", "second", "third"]
    );
    assert_eq!(rows[0].str_at("appLabel"), Some("ChatGPT"));
    assert_eq!(rows[0].str_at("app"), Some("ChatGPT"));
    assert_eq!(
        rows[1].str_at("appLabel"),
        Some("\u{5e94}\u{7528}\u{7a97}\u{53e3}")
    );
    assert!(!rows[1].contains_key("app"));
}

#[cfg(test)]
fn sample_png(edge: u32, size: usize) -> Vec<u8> {
    let mut png = vec![0; size];
    png[..16].copy_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
    png[16..20].copy_from_slice(&edge.to_be_bytes());
    png[20..24].copy_from_slice(&edge.to_be_bytes());
    png
}

#[test]
fn tray_content_survives_batch_rotation_and_missing_art() {
    let mut list = object();
    let mut art = ArtCache::default();
    let row = |url: &str| Json::object([("name", "widget".into()), ("iconDataUrl", url.into())]);
    let mut publish = |url: &str| {
        let (tx, rx) = std::sync::mpsc::channel();
        art = ArtCache {
            upgrades: Some(rx),
            ..Default::default()
        };
        art.tray(&mut list, vec![row(url)]);
        drop(tx);
        list.get("trayApps").unwrap().as_array().unwrap()[0].clone()
    };
    let first = publish("same");
    let second = publish("same");
    assert_ne!(first.str_at("artId"), second.str_at("artId"));
    assert_eq!(first.str_at("artRevision"), second.str_at("artRevision"));
    assert_ne!(
        first.str_at("artRevision"),
        publish("new").str_at("artRevision")
    );
    assert!(art
        .chunk(&Json::object([
            ("artId", first.get("artId").unwrap().clone()),
            ("revision", first.get("artRevision").unwrap().clone()),
            ("offset", 0.into())
        ]))
        .is_none());
    add_tray_details(&mut list, vec![Json::object([("id", "widget".into())])]);
    assert_eq!(
        list.get("trayApps").unwrap().as_array().unwrap()[0].str_at("id"),
        Some("widget")
    );
}

#[test]
fn tray_upgrade_is_scoped_to_one_catalogue_and_does_not_replace_missing_images() {
    let mut cache = ArtCache::default();
    let (tx, rx) = std::sync::mpsc::channel();
    cache.upgrades = Some(rx);
    let mut list = object();
    cache.tray(
        &mut list,
        ["one", "two"]
            .map(|name| Json::object([("name", name.into()), ("iconDataUrl", "first".into())]))
            .to_vec(),
    );
    let request = |row: &Json| {
        Json::object([
            ("artId", row.get("artId").unwrap().clone()),
            ("revision", row.get("artRevision").unwrap().clone()),
            ("offset", 0.into()),
        ])
    };
    let rows = list.get("trayApps").unwrap().as_array().unwrap();
    let first = request(&rows[0]);
    assert_eq!(cache.chunk(&first).unwrap().bool_at("pending"), Some(true));
    tx.send(BTreeMap::from([(
        "one".to_owned(),
        vec![sample_png(64, 120), sample_png(128, 215)],
    )]))
    .unwrap();
    let versions = cache
        .chunk(&Json::object([
            ("type", "artVersions".into()),
            ("batch", first.get("artId").unwrap().clone()),
        ]))
        .unwrap();
    let content = hex(&sha256(&sample_png(128, 215))[..12]);
    assert_eq!(
        versions
            .get("versions")
            .unwrap()
            .str_at(first.str_at("artId").unwrap()),
        Some(content.as_str())
    );
    assert_ne!(first.str_at("revision"), Some(content.as_str()));
    let mut by_content = first.clone();
    by_content.set("revision", content.as_str().into());
    assert!(cache.chunk(&by_content).is_some());
    let chunk = cache.chunk(&first).unwrap();
    assert_eq!(chunk.str_at("contentRevision"), Some(content.as_str()));
    assert_eq!(
        png_edge(&base64::decode(chunk.str_at("data").unwrap()).unwrap()),
        Some(128)
    );
    assert_eq!(
        cache.chunk(&request(&rows[1])).unwrap().bool_at("pending"),
        Some(false)
    );
    assert_eq!(rows[1].str_at("iconDataUrl"), Some("first"));
    add_windows(&mut list, None, &mut cache, false);
    assert!(cache.chunk(&first).is_none());
    assert!(!list.contains_key("trayApps"));
}

#[test]
fn window_art_versions_cover_the_entire_catalogue_and_follow_bytes() {
    let mut cache = ArtCache::default();
    let mut list = Json::object([(
        "windows",
        Json::Array(
            (0..20)
                .map(|i| Json::object([("id", i.to_string().into())]))
                .collect(),
        ),
    )]);
    let mut pictures = vec![vec![sample_png(192, 128)]; 20];
    pictures[18][0][90] ^= 1;
    pictures[19].clear();
    cache.publish(&mut list, &pictures, &vec![Some(sample_png(24, 80)); 20]);
    let rows = list.get("windows").unwrap().as_array().unwrap();
    assert_eq!(cache.images.len(), 20);
    assert_eq!(rows[0].get("artRevision"), rows[17].get("artRevision"));
    assert_ne!(rows[0].get("artRevision"), rows[18].get("artRevision"));
    assert_ne!(rows[0].get("artRevision"), rows[19].get("artRevision"));
    let small = vec![Some(sample_png(24, 80)); 20];
    add_window_details(&mut list, small, vec![], pictures);
    cache.omit_inline_pulls(&mut list);
    let rows = list.get("windows").unwrap().as_array().unwrap();
    assert_eq!(cache.images.len(), 19);
    assert!(rows[18].get("artId").is_some());
    assert!(rows[19].get("artId").is_none());
    assert!(rows[19].get("artRevision").is_some());
}

#[test]
fn native_art_is_scoped_chunked_and_not_inline() {
    let mut png = sample_png(256, 20000);
    assert_eq!(png_edge(&png), Some(256));
    let mut cache = ArtCache::default();
    let mut list = Json::object([(
        "windows",
        Json::Array(vec![Json::object([("id", "app".into())])]),
    )]);
    cache.publish(&mut list, &[vec![png.clone()]], &[]);
    assert!(list.to_bytes().unwrap().len() < 200);
    let (key, revision, _) = &cache.images[0];
    let mut req = Json::object([
        ("artId", key.as_str().into()),
        ("revision", revision.as_str().into()),
        ("offset", Json::Int(0)),
    ]);
    let mut bytes = vec![];
    for offset in [0, 12288] {
        req.set("offset", Json::Int(offset));
        let chunk = cache.chunk(&req).unwrap();
        bytes.extend(base64::decode(chunk.str_at("data").unwrap()).unwrap());
    }
    assert!(bytes == png);
    req.set("revision", "old".into());
    assert!(cache.chunk(&req).is_none());
    png[23] = 1;
    assert_eq!(png_edge(&png), None);
    png[0] = 0;
    assert_eq!(png_edge(&png), None);
}

#[test]
fn icons_keep_intermediate_detail_under_a_tight_budget() {
    let large = vec![vec![
        sample_png(128, 6000),
        sample_png(96, 3000),
        sample_png(64, 1500),
        sample_png(48, 900),
        sample_png(32, 600),
    ]];
    for (budget, expected) in [(1220, 48), (4020, 96)] {
        let mut rows = [Json::object([("app", Json::from("A"))])];
        add_large_icons(&mut rows, &large, budget);
        let png = base64::decode(rows[0].str_at("iconPngHd").unwrap()).unwrap();
        assert_eq!(png_edge(&png), Some(expected));
    }
}

#[test]
fn icons_upgrade_each_application_once_within_relay_budget() {
    let mut rows = vec![Json::object([("id", Json::Int(0))]); 6];
    for (index, row) in rows.iter_mut().enumerate() {
        row.set("id", Json::Int(index as i64));
    }
    let mut list = Json::object([("windows", Json::Array(rows))]);
    let names = ["A", "A", "B", "C", "D", "E"]
        .map(|s| Some(s.to_owned()))
        .to_vec();
    let mut large = vec![
        vec![
            sample_png(128, 9001),
            sample_png(64, 2101),
            sample_png(32, 800)
        ];
        6
    ];
    large[0].clear();
    add_window_details(&mut list, vec![Some(vec![42; 1400]); 6], names, large);
    list.set("directControl", Json::Bool(false));
    assert!(list.to_bytes().unwrap().len() + 16 <= 32_768);
    let rows = list.get("windows").unwrap().as_array().unwrap();
    assert!(rows.iter().all(|row| row.contains_key("iconPng")));
    assert!(!rows[1].contains_key("iconPngHd"));
    for index in [0, 2, 3, 4, 5] {
        let png = base64::decode(rows[index].str_at("iconPngHd").unwrap()).unwrap();
        assert_eq!(png_edge(&png), Some(64));
    }
}

fn upgrade(
    mobile: &mut Mobile,
    desktop: &mut impl Desktop,
    request: &Request,
    route: Direct<'_>,
    secret: Option<&str>,
    now: u64,
) -> Response {
    let valid_upgrade = request
        .header("upgrade")
        .is_some_and(|text| text.eq_ignore_ascii_case("websocket"))
        && request.header("connection").is_some_and(|list| {
            list.split(',')
                .any(|text| text.trim().eq_ignore_ascii_case("upgrade"))
        })
        && request.header("sec-websocket-version") == Some("13");
    let Some(ws_key) = request.header("sec-websocket-key").filter(|key| {
        base64::decode(key).is_ok_and(|raw| raw.len() == 16 && base64::encode(&raw) == *key)
    }) else {
        return Response::error(400);
    };
    if !valid_upgrade {
        return Response::error(400);
    }
    let Some(secret) = secret else {
        return Response::error(403);
    };
    let name = if request.target == "/v2/control" {
        "control"
    } else {
        "frames"
    };
    let scope = if route.mode == Mode::Proxy {
        route.peer
    } else {
        route.origin
    };
    let Some(auth) = mobile.reserve_channel(route.mode, scope, secret, name, now) else {
        mobile.expire(now);
        if !mobile.available()
            && mobile
                .sessions
                .get(&sha256(secret.as_bytes()))
                .is_some_and(|row| row.mode == route.mode && row.scope == scope)
        {
            return Response::locked();
        }
        return Response::error(403);
    };
    let initial = (name == "control").then(|| control_list(mobile, desktop, now, &auth));
    let mut response = Response::error(101);
    response.upgrade = Some(Channel {
        auth,
        accept: crate::mobile_ws::accept_key(ws_key),
        screen_gate: mobile.screen_gate,
        initial,
        media: mobile.media.clone(),
    });
    response
}

// Paint receipts for fragmented frames travel on the separate control socket.
// Drain up to eight chunks before polling this socket for ping/close traffic.
fn continue_frame_burst(skipped_reads: &mut u8, pending: bool) -> bool {
    if pending && *skipped_reads < 7 {
        *skipped_reads += 1;
        return true;
    }
    *skipped_reads = 0;
    false
}

#[test]
fn direct_frame_bursts_yield_and_reset_at_frame_boundaries() {
    let mut skipped = 0;
    for _ in 0..2 {
        for _ in 0..7 {
            assert!(continue_frame_burst(&mut skipped, true));
        }
        assert!(!continue_frame_burst(&mut skipped, true));
    }
    assert!(continue_frame_burst(&mut skipped, true));
    assert!(!continue_frame_burst(&mut skipped, false));
    assert_eq!(skipped, 0);
}

// Control packets, revocations and foreground completion share one bounded
// queue. Only the control owner handles messages or writes to the socket.
// Closing the read half and receiver unblocks either wait before joining.
type ControlEvent = io::Result<Option<crate::mobile_ws::Frame>>;
struct ControlInbox {
    socket: std::net::TcpStream,
    receiver: Option<std::sync::mpsc::Receiver<ControlEvent>>,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl ControlInbox {
    fn start(
        stream: &std::net::TcpStream,
        mut frames: crate::mobile_ws::Frames,
        lease: &ChannelLease,
    ) -> io::Result<Self> {
        let socket = stream.try_clone()?;
        let mut input = socket.try_clone()?;
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        let wake = tx.clone();
        lease.on_ready(move || {
            let _ = wake.try_send(Ok(None));
        });
        let reader = std::thread::Builder::new()
            .name("nx-control-read".into())
            .spawn(move || loop {
                let packet = frames.recv(&mut input, Instant::now() + Duration::from_secs(10));
                if matches!(&packet, Err(e) if e.kind() == io::ErrorKind::TimedOut) {
                    continue;
                }
                let closed = packet.is_err();
                if tx.send(packet.map(Some)).is_err() || closed {
                    break;
                }
            })?;
        Ok(Self {
            socket,
            receiver: Some(rx),
            reader: Some(reader),
        })
    }

    fn receive(&self) -> io::Result<Option<crate::mobile_ws::Frame>> {
        // A quiet session still needs desktop lock and visibility checks.
        match self
            .receiver
            .as_ref()
            .unwrap()
            .recv_timeout(Duration::from_millis(100))
        {
            Ok(result) => result,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(_) => Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }
}
impl Drop for ControlInbox {
    fn drop(&mut self) {
        self.receiver.take();
        let _ = self.socket.shutdown(std::net::Shutdown::Read);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

#[test]
fn control_inbox_delivers_packet_and_wakes_for_revocation_without_traffic() {
    use std::net::{TcpListener, TcpStream};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (stream, _) = listener.accept().unwrap();
    let lease = ChannelLease::new();
    let inbox =
        ControlInbox::start(&stream, crate::mobile_ws::Frames::new(false, LIMIT), &lease).unwrap();
    crate::mobile_ws::send(&mut peer, 1, b"select", false).unwrap();
    let rx = inbox.receiver.as_ref().unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap()
            .unwrap()
            .body,
        b"select"
    );
    lease.revoke();
    assert!(rx.try_recv().unwrap().unwrap().is_none());
    drop(inbox);
}

impl Channel {
    fn run(self, stream: &mut std::net::TcpStream) -> io::Result<()> {
        use crate::mobile_ws::{send, Frames};
        if !self.auth.live() {
            return Ok(());
        }
        write!(
            stream,
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\nCache-Control: no-store\r\n\r\n",
            self.accept
        )?;
        let mut frames = Frames::new(true, LIMIT);
        let deadline = Instant::now() + Duration::from_secs(4);
        let hello = loop {
            let packet = frames.recv(stream, deadline)?;
            match packet.opcode {
                9 => send(stream, 10, &packet.body, false)?,
                10 => (),
                1 => break Json::parse_bytes(&packet.body).ok(),
                _ => break None,
            }
        };
        if !hello.as_ref().is_some_and(|body| self.auth.verify(body)) {
            return send(stream, 8, &1008u16.to_be_bytes(), false);
        }
        stream.set_nodelay(true)?;
        let control = self.initial.is_some();
        let takeover = control
            && hello
                .as_ref()
                .and_then(|message| message.bool_at("takeover"))
                == Some(true);
        let connection = match self.auth.connect(self.media.as_ref(), control, takeover) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                send(stream, 1, br#"{"type":"busy","reason":"busy"}"#, false)?;
                return send(stream, 8, b"\x0f\xa9busy", false);
            }
            result => result?,
        };
        if let (Some(channel), Some(hello)) = (&connection, &hello) {
            channel.viewer_hello(hello);
        }
        if let Some(channel) = connection.as_ref().filter(|_| !control) {
            let hello = hello.as_ref().ok_or(io::ErrorKind::InvalidData)?;
            if hello.str_at("video") == Some("nx-proto") {
                channel.attach(
                    hello.str_at("windowId").ok_or(io::ErrorKind::InvalidData)?,
                    false,
                    None,
                )?;
            } else {
                channel.attach_phone(
                    hello,
                    crate::remote_media_channel::annex_offered(hello),
                    hello.get("media_epoch").is_some()
                        && hello.str_at("paintOrder") == Some("control-v1"),
                )?;
            }
            stream.set_write_timeout(Some(Duration::from_millis(50)))?;
        }
        let mut art = ArtCache::default();
        let mut initial = self.initial;
        if let Some(initial) = initial.as_mut() {
            add_windows(
                initial,
                self.media.as_ref().filter(|_| self.auth.write),
                &mut art,
                false,
            );
            send(
                stream,
                1,
                &initial.to_bytes().map_err(io::Error::other)?,
                false,
            )?;
        }
        let inbox = if control {
            Some(ControlInbox::start(
                stream,
                std::mem::replace(&mut frames, Frames::new(true, LIMIT)),
                &self.auth.lease,
            )?)
        } else {
            None
        };
        let mut ping_at = Instant::now() + Duration::from_secs(2);
        let mut expired = None;
        let mut counter = 0u64;
        let mut skipped_reads = 0;
        while self.auth.live() {
            if self.screen_gate && !crate::mobile_ws::interactive_desktop() {
                if let Some(media) = &self.media {
                    media.protect();
                }
                break;
            }
            let now = Instant::now();
            if expired.is_some_and(|end| end <= now) {
                break;
            }
            if expired.is_none() && now >= ping_at {
                counter = counter.wrapping_add(1);
                send(stream, 9, &counter.to_be_bytes(), false)?;
                expired = Some(now + Duration::from_secs(10));
            }
            if let Some(channel) = &connection {
                if let Some(status) = channel
                    .pending_status()
                    .or_else(|| channel.pending_notification())
                {
                    send(
                        stream,
                        1,
                        &status.to_bytes().map_err(io::Error::other)?,
                        false,
                    )?;
                }
                if !control && !self.auth.live() {
                    break;
                }
                if let Err(error) = channel.send_frame(stream) {
                    // Release the input lease before notifying the peer, even if
                    // the failed write discovered a desktop lock or pause.
                    drop(connection);
                    let code = if error.kind() == io::ErrorKind::PermissionDenied {
                        1008u16
                    } else {
                        1011
                    };
                    self.auth.trace_close(code, "desktop");
                    let _ = send(stream, 8, &code.to_be_bytes(), false);
                    return Err(error);
                }
                if !control
                    && continue_frame_burst(&mut skipped_reads, channel.has_pending_fragments())
                {
                    continue;
                }
            }
            let packet = if let Some(inbox) = &inbox {
                let Some(packet) = inbox.receive()? else {
                    continue;
                };
                Ok(packet)
            } else {
                let interval = if connection.as_ref().is_some_and(|c| c.scrolling()) {
                    4
                } else {
                    16
                };
                frames.recv(stream, now + Duration::from_millis(interval))
            };
            match packet {
                Ok(packet) => match packet.opcode {
                    8 => {
                        let code = packet
                            .body
                            .get(..2)
                            .and_then(|bytes| bytes.try_into().ok())
                            .map(u16::from_be_bytes)
                            .unwrap_or(1005);
                        self.auth.trace_close(code, "phone");
                        drop(connection);
                        return send(stream, 8, &packet.body, false);
                    }
                    9 => send(stream, 10, &packet.body, false)?,
                    10 if packet.body == counter.to_be_bytes() => {
                        expired = None;
                        ping_at = now + Duration::from_secs(2);
                    }
                    1 => {
                        let message = Json::parse_bytes(&packet.body).ok();
                        let reply = match (message.as_ref(), connection.as_ref()) {
                            (Some(message), _)
                                if control
                                    && self.auth.write
                                    && matches!(
                                        message.str_at("type"),
                                        Some("art" | "artVersions")
                                    ) =>
                            {
                                art.chunk(message)
                            }
                            (Some(message), _) if message.str_at("type") == Some("windows") => {
                                if let Some(list) = initial.as_mut() {
                                    let grant =
                                        connection.as_ref().and_then(|c| c.catalogue(message));
                                    add_windows(
                                        list,
                                        self.media
                                            .as_ref()
                                            .filter(|_| self.auth.write && grant.is_some()),
                                        &mut art,
                                        grant.unwrap_or(false),
                                    );
                                }
                                initial.clone()
                            }
                            (Some(message), Some(channel)) => match channel.reply(message) {
                                Ok(reply) => reply,
                                Err(error) if !control => return Err(error),
                                Err(error) => Some(channel.rejection(message, error)),
                            },
                            (Some(message), _) if message.str_at("type") == Some("ping") => {
                                Some(Json::object([("type", Json::from("pong"))]))
                            }
                            (Some(message), _) => Some(self.auth.unavailable(message)),
                            _ => Some(crate::remote_media_channel::rejected(
                                &Json::Null,
                                "invalid_request",
                            )),
                        };
                        if let Some(reply) = reply {
                            send(
                                stream,
                                1,
                                &reply.to_bytes().map_err(io::Error::other)?,
                                false,
                            )?;
                        }
                    }
                    _ => (),
                },
                Err(error) if error.kind() == io::ErrorKind::TimedOut => (),
                Err(error) => {
                    self.auth.trace_close(1006, "transport");
                    return Err(error);
                }
            }
        }
        drop(connection);
        if let Some(status) = self.auth.close_status() {
            send(
                stream,
                1,
                &status.to_bytes().map_err(io::Error::other)?,
                false,
            )?;
        }
        if self.auth.taken_over() {
            self.auth.trace_close(4009, "desktop");
            return send(stream, 8, b"\x0f\xa9taken_over", false);
        }
        self.auth.trace_close(1008, "desktop");
        send(stream, 8, &1008u16.to_be_bytes(), false)
    }
}

pub trait Desktop {
    fn ledger(&mut self) -> Option<Arc<ledger::Usage>> {
        None
    }
    fn snapshot(&mut self) -> Json;
    fn file_inbox(&self) -> Option<std::path::PathBuf> {
        None
    }
    fn refresh_provider(&mut self, _id: &str) -> Json {
        Json::object([("ok", false.into())])
    }
    fn switch(&mut self, email: &str) -> Json;
    fn set_resume(&mut self, enabled: bool) -> Option<bool>;
    fn set_auto_relay(&mut self, _enabled: bool) -> Option<bool> {
        None
    }
    fn set_notifications(&mut self, _enabled: bool) -> Option<bool> {
        None
    }
}
pub struct Mobile {
    ledger: ledger::History,
    paired: Option<paired::Store>,
    pending_removals: BTreeMap<String, Json>,
    key: [u8; 32],
    ticket: Option<Ticket>,
    pending: BTreeMap<String, Pending>,
    attempts: BTreeMap<String, VecDeque<u64>>,
    sessions: BTreeMap<[u8; 32], Session>,
    uploads: upload::Uploads,
    pub enabled: bool,
    epoch: u64,
    current: Option<String>,
    status_digest: Option<[u8; 32]>,
    status_revision: i64,
    host_instance_id: String,
    pub(crate) notice_hub: crate::remote_notices::SharedHub,
    media: Option<MediaChannels>,
    screen_gate: bool,
    #[cfg(test)]
    test_locked: bool,
}
impl Drop for Mobile {
    fn drop(&mut self) {
        self.revoke_control();
    }
}
impl Mobile {
    pub(crate) fn connected(&self, now: u64) -> bool {
        self.enabled
            && self
                .sessions
                .values()
                .any(|row| row.end > now && now.saturating_sub(row.seen) < IDLE && row.connected())
    }

    pub(crate) fn media(&self) -> Option<MediaChannels> {
        self.media.clone()
    }
    pub fn new(key: [u8; 32]) -> Self {
        Self {
            key,
            ledger: Default::default(),
            paired: None,
            pending_removals: BTreeMap::new(),
            ticket: None,
            pending: BTreeMap::new(),
            attempts: BTreeMap::new(),
            sessions: BTreeMap::new(),
            uploads: upload::Uploads::default(),
            enabled: false,
            epoch: 0,
            current: None,
            status_digest: None,
            status_revision: 0,
            host_instance_id: nx_vault::random_hex(16),
            notice_hub: Default::default(),
            media: None,
            screen_gate: false,
            #[cfg(test)]
            test_locked: false,
        }
    }
    pub fn set_media(&mut self, media: MediaChannels) {
        media.bind_host(&self.host_instance_id, self.notice_hub.clone());
        if let Some(current) = self.media.replace(media) {
            current.revoke();
        }
    }

    #[cfg(windows)]
    pub(crate) fn awaiting_relay(&self, slot: &str, now: u64) -> bool {
        self.ticket.as_ref().is_some_and(|t| {
            t.mode == Mode::Relay && t.slot.as_deref() == Some(slot) && t.end > now
        })
    }

    pub fn pairing(&self) -> bool {
        self.ticket.is_some()
    }

    pub(crate) fn cancel_mode(&mut self, mode: Mode) {
        if self
            .ticket
            .as_ref()
            .is_some_and(|ticket| ticket.mode == mode)
        {
            self.cancel();
        }
    }

    #[cfg(windows)]
    pub(crate) fn relay_deadline(&self, slot: &str) -> Option<u64> {
        let pending = self
            .ticket
            .as_ref()
            .filter(|ticket| ticket.slot.as_deref() == Some(slot))
            .map(|ticket| ticket.end);
        let paired = self
            .sessions
            .values()
            .find(|session| session.mode == Mode::Relay && session.scope == slot)
            .map(|session| session.end.min(session.seen.saturating_add(IDLE)));
        pending.or(paired)
    }

    pub(crate) fn reserve_channel(
        &mut self,
        mode: Mode,
        scope: &str,
        secret: &str,
        name: &'static str,
        now: u64,
    ) -> Option<ChannelAuth> {
        if !self.available() {
            return None;
        }
        self.expire(now);
        let session = self.sessions.get_mut(&sha256(secret.as_bytes()))?;
        if session.mode != mode || session.scope != scope {
            return None;
        }
        let lease = Arc::new(ChannelLease::new());
        lease.set_route(mode.name());
        if session
            .channels
            .get(name)
            .and_then(Weak::upgrade)
            .is_some_and(|lease| lease.live())
        {
            let sibling = match name {
                "control" => &mut session.competing_control,
                "frames" => &mut session.competing_frames,
                _ => return None,
            };
            if !session.write
                || self.media.is_none()
                || sibling.upgrade().is_some_and(|lease| lease.live())
            {
                return None;
            }
            // A bounded second handshake must prove CSRF before replacement.
            // The active channel is still the authority until the media hub commits.
            *sibling = Arc::downgrade(&lease);
        } else {
            session.channels.insert(name, Arc::downgrade(&lease));
        }
        session.seen = now;
        Some(ChannelAuth {
            lease,
            csrf: session.csrf.clone(),
            owner: session.id.clone(),
            write: session.write,
        })
    }
    // The encrypted relay handshake authenticated the SDP fingerprint. Only
    // its still-live control lease may acquire a sibling frame lease.
    pub(crate) fn direct_frames(
        &mut self,
        control: &ChannelAuth,
        slot: &str,
        now: u64,
    ) -> Option<ChannelAuth> {
        if !self.available() || !control.live() || !control.write {
            return None;
        }
        self.expire(now);
        let session = self.sessions.values_mut().find(|s| {
            s.mode == Mode::Relay
                && s.scope == slot
                && s.write
                && s.id == control.owner
                && s.owns_control(&control.lease)
        })?;
        let primary_live = session
            .channels
            .get("frames")
            .and_then(Weak::upgrade)
            .is_some_and(|f| f.live());
        if primary_live
            && (self.media.is_none()
                || session
                    .competing_frames
                    .upgrade()
                    .is_some_and(|lease| lease.live()))
        {
            return None;
        }
        let lease = Arc::new(ChannelLease::new());
        lease.set_route("direct");
        if primary_live {
            session.competing_frames = Arc::downgrade(&lease);
        } else {
            session.channels.insert("frames", Arc::downgrade(&lease));
        }
        session.seen = now;
        Some(ChannelAuth {
            lease,
            owner: session.id.clone(),
            csrf: session.csrf.clone(),
            write: true,
        })
    }
    pub fn cancel(&mut self) {
        self.ticket = None;
        self.pending.clear();
    }
    pub(crate) fn shutdown_input(&self, deadline: Instant) -> io::Result<()> {
        self.media
            .as_ref()
            .map_or(Ok(()), |media| media.shutdown_input(deadline))
    }

    pub(crate) fn revoke_route(&mut self, mode: Mode) {
        self.uploads.revoke_route(mode);
        for session in self.sessions.values_mut().filter(|s| s.mode == mode) {
            session.revoke_channels();
        }
        if let Some(media) = &self.media {
            media.revoke_expired()
        }
    }
    // Explicit stop and identity changes are terminal. Route refreshes and
    // transport loss must still permit the phone to revalidate its session.
    pub(crate) fn stop_control(&mut self) {
        for session in self.sessions.values() {
            for lease in session
                .channels
                .get("control")
                .into_iter()
                .chain([&session.competing_control])
                .filter_map(Weak::upgrade)
            {
                lease.mark_stopped();
            }
        }
        self.revoke_control();
    }

    pub fn revoke_control(&mut self) {
        if let Ok(mut hub) = self.notice_hub.lock() {
            hub.retain_devices(|_| false);
        }
        self.uploads.clear();
        self.interrupt_channels();
    }

    pub(crate) fn protect_control(&mut self) {
        self.uploads.clear();
        if let Some(media) = &self.media {
            media.protect();
        }
        self.invalidate_channels();
    }

    // A carrier failure revokes every live input and media lease immediately.
    // Retain only session-bound upload state until its normal short expiry.
    pub(crate) fn interrupt_channels(&mut self) {
        if let Some(media) = &self.media {
            media.revoke();
        }
        self.invalidate_channels();
    }

    fn invalidate_channels(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        for session in self.sessions.values_mut() {
            session.revoke_channels();
        }
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub(crate) fn enforce_screen_gate(&mut self) {
        self.screen_gate = true;
    }

    pub(crate) fn available(&self) -> bool {
        #[cfg(test)]
        if self.test_locked {
            return false;
        }
        self.enabled && (!self.screen_gate || crate::mobile_ws::interactive_desktop())
    }

    pub fn observe(&mut self, identity: &str, now: u64) {
        self.expire(now);
        let identity = self.id(identity);
        if self
            .current
            .as_ref()
            .is_some_and(|previous| previous != &identity)
        {
            self.stop_control();
        }
        self.current = Some(identity);
    }
    pub fn issue(
        &mut self,
        mode: Mode,
        origin: &str,
        slot: Option<String>,
        now: u64,
    ) -> Option<String> {
        if !self.enabled || (mode == Mode::Relay) != slot.is_some() {
            return None;
        }
        self.cancel();
        let secret = token::<32>()?;
        self.ticket = Some(Ticket {
            target: None,
            mode,
            origin: origin.into(),
            slot,
            end: now.saturating_add(120),
            digest: sha256(secret.as_bytes()),
        });
        Some(secret)
    }
    pub(crate) fn target_ticket(&mut self, target: &str) -> bool {
        if !self.sessions.values().any(|r| r.device_id == target) || !self.pending.is_empty() {
            return false;
        }
        let Some(ticket) = self.ticket.as_mut() else {
            return false;
        };
        if ticket.target.is_some() {
            return false;
        }
        ticket.target = Some(target.into());
        true
    }
    pub fn decide(&mut self, id: &str, allow: bool, write: bool, now: u64) -> bool {
        self.decide_for(id, allow, write, "", now)
    }
    pub(crate) fn decide_for(
        &mut self,
        id: &str,
        allow: bool,
        write: bool,
        target: &str,
        now: u64,
    ) -> bool {
        self.expire(now);
        let Some(ticket) = self.ticket.as_mut() else {
            return false;
        };
        if !self.pending.get(id).is_some_and(|r| r.approved.is_none()) {
            return false;
        }
        if !allow {
            self.pending.remove(id);
            return true;
        }
        if !target.is_empty() {
            if ticket.target.as_deref().is_some_and(|t| t != target)
                || !self.sessions.values().any(|r| r.device_id == target)
            {
                return false;
            }
            ticket.target = Some(target.into());
        }
        self.pending.retain(|key, _| key == id);
        self.pending.get_mut(id).unwrap().approved = Some(write);
        true
    }
    pub fn pending(&mut self, now: u64) -> Json {
        self.expire(now);
        let Some(ticket) = &self.ticket else {
            return Json::Array(Vec::new());
        };
        Json::Array(
            self.pending
                .iter()
                .map(|(id, row)| {
                    Json::object([
                        ("id", Json::from(id.as_str())),
                        ("ip", Json::from(row.peer.as_str())),
                        ("ua", Json::from(row.name.as_str())),
                        ("browser", row.browser.as_str().into()),
                        (
                            "device_id",
                            ticket.target.as_deref().map_or(Json::Null, Json::from),
                        ),
                        ("approved", row.approved.is_some().into()),
                        ("mode", Json::from(ticket.mode.name())),
                    ])
                })
                .collect(),
        )
    }
    pub(crate) fn expire(&mut self, now: u64) {
        if self.ticket.as_ref().is_some_and(|ticket| ticket.end <= now) {
            self.cancel();
        }
        let before = self.sessions.len();
        self.sessions
            .retain(|_, row| row.end > now && now.saturating_sub(row.seen) < IDLE);
        self.uploads
            .expire(now, |key| self.sessions.contains_key(key));
        let mut cleaned = before != self.sessions.len();
        if cleaned {
            self.cancel_missing_target();
            if let Ok(mut hub) = self.notice_hub.lock() {
                hub.retain_devices(|id| self.sessions.values().any(|s| s.id == id && s.write));
            }
        }
        for row in self.sessions.values_mut() {
            if row
                .receipt
                .as_ref()
                .is_some_and(|receipt| receipt.until <= now)
            {
                row.receipt = None;
                cleaned = true;
            }
        }
        if cleaned {
            self.save_devices();
        }
        self.checkpoint(now);
        if let Some(media) = &self.media {
            media.revoke_expired();
        }
    }
    fn pair(
        &mut self,
        input: &Dispatch<'_>,
        now: u64,
        slot: Option<&crate::relay_client::Slot>,
    ) -> Response {
        let data = input.data;
        let valid_scope = |row: &Session| row.mode == input.mode && row.scope == input.scope();
        if input.secret.is_some_and(|secret| {
            self.sessions
                .get(&sha256(secret.as_bytes()))
                .is_some_and(valid_scope)
        }) {
            return paired_response(None);
        }
        let polling = data.str_at("id").filter(|_| fields(data, 2));
        let scanning = data
            .str_at("ticket")
            .filter(|_| fields(data, 1) || fields(data, 2));
        let proof_hash = data
            .str_at("proof")
            .map(|proof| hex(&sha256(proof.as_bytes())));
        if let Some(proof) = &proof_hash {
            for receipt in self
                .sessions
                .values()
                .filter(|row| valid_scope(row))
                .filter_map(|row| row.receipt.as_ref())
            {
                if equal(receipt.proof.as_bytes(), proof.as_bytes())
                    && (polling == Some(receipt.id.as_str())
                        || scanning.is_some_and(|secret| {
                            equal(
                                receipt.ticket.as_bytes(),
                                hex(&sha256(secret.as_bytes())).as_bytes(),
                            )
                        }))
                {
                    return paired_response(Some(receipt.secret.clone()));
                }
            }
        }
        let Some(ticket) = &self.ticket else {
            return authorization("ended");
        };
        if ticket.mode != input.mode
            || ticket.origin != input.origin
            || ticket
                .slot
                .as_deref()
                .is_some_and(|slot| slot != input.peer)
        {
            return authorization("ended");
        }
        if let Some(secret) = scanning {
            if !equal(&ticket.digest, &sha256(secret.as_bytes())) {
                return authorization("ended");
            }
            let proof = match data.str_at("proof") {
                Some(proof)
                    if proof.len() == 64 && proof.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
                {
                    proof.to_owned()
                }
                None if fields(data, 1) => match token::<32>() {
                    Some(proof) => proof,
                    None => return Response::error(503),
                },
                _ => return authorization("ended"),
            };
            let digest = sha256(proof.as_bytes());
            if let Some((id, _)) = self
                .pending
                .iter()
                .find(|(_, row)| row.scope == input.scope() && equal(&row.proof, &digest))
            {
                return pair_pending(id, proof);
            }
            self.attempts.retain(|_, times| {
                times.retain(|at| now.saturating_sub(*at) < 60);
                !times.is_empty()
            });
            if self.attempts.len() >= 4096 && !self.attempts.contains_key(input.peer) {
                return Response::error(403);
            }
            let attempts = self.attempts.entry(input.peer.into()).or_default();
            if attempts.len() >= 10 {
                return Response::error(403);
            }
            attempts.push_back(now);
            if self.pending.len() >= 6 || self.pending.values().any(|row| row.approved.is_some()) {
                return Response::error(403);
            }
            let Some(id) = token::<8>() else {
                return Response::error(503);
            };
            let (name, browser) = client_label(input.ua);
            self.pending.insert(
                id.clone(),
                Pending {
                    peer: input.peer.into(),
                    scope: input.scope().into(),
                    name,
                    browser: browser.into(),
                    proof: digest,
                    approved: None,
                },
            );
            return pair_pending(&id, proof);
        }
        let (Some(transaction), Some(proof)) = (polling, data.str_at("proof")) else {
            return authorization("ended");
        };
        let Some(row) = self.pending.get(transaction).filter(|row| {
            row.scope == input.scope() && equal(&row.proof, &sha256(proof.as_bytes()))
        }) else {
            return authorization("ended");
        };
        let Some(write) = row.approved else {
            return Response::json(202, Json::object([("id", Json::from(transaction))]));
        };
        let (Some(secret), Some(id), Some(csrf)) = (token::<32>(), token::<32>(), token::<32>())
        else {
            return Response::error(503);
        };
        if self.sessions.len() >= 64
            || (input.mode == Mode::Relay && self.sessions.values().any(valid_scope))
            || (self.paired.is_some()
                && input.mode == Mode::Relay
                && !slot.is_some_and(|s| s.name() == input.scope()))
        {
            return Response::error(503);
        }
        let (device_id, name) = if let Some(target) = &ticket.target {
            let Some(existing) = self.sessions.values().find(|r| &r.device_id == target) else {
                return authorization("ended");
            };
            (target.clone(), existing.name.clone())
        } else {
            (id.clone(), row.name.clone())
        };
        let digest = sha256(secret.as_bytes());
        self.sessions.insert(
            digest,
            Session {
                relay: slot.map(|s| s.pairing_data()),
                saved_seen: now,
                id,
                device_id,
                browser: row.browser.clone(),
                name,
                mode: input.mode,
                csrf,
                write,
                ledger: true,
                scope: input.scope().into(),
                end: now.saturating_add(MAX_AGE),
                seen: now,
                results: VecDeque::new(),
                channels: BTreeMap::new(),
                competing_control: Weak::new(),
                competing_frames: Weak::new(),
                receipt: Some(PairReceipt {
                    id: transaction.to_owned(),
                    ticket: hex(&ticket.digest),
                    proof: proof_hash.unwrap(),
                    secret: secret.clone(),
                    until: now.saturating_add(180),
                }),
            },
        );
        if !self.save_devices() {
            self.sessions.remove(&digest);
            return Response::error(503);
        }
        self.cancel();
        paired_response(Some(secret))
    }
    fn id(&self, email: &str) -> String {
        if email.is_empty() {
            String::new()
        } else {
            hex(&hmac(&self.key, email.as_bytes())[..8])
        }
    }
}
fn authorization(state: &str) -> Response {
    Response::json(403, Json::object([("authorization", Json::from(state))]))
}
fn paired_response(secret: Option<String>) -> Response {
    let mut response = Response::json(200, Json::object([("ok", Json::Bool(true))]));
    response.secret = secret;
    response
}
fn pair_pending(id: &str, proof: String) -> Response {
    Response::json(
        202,
        Json::object([("id", Json::from(id)), ("proof", Json::from(proof))]),
    )
}
fn fields(data: &Json, count: usize) -> bool {
    data.as_object().is_some_and(|value| value.len() == count)
}
pub struct Dispatch<'a> {
    pub mode: Mode,
    pub origin: &'a str,
    pub path: &'a str,
    pub post: bool,
    pub data: &'a Json,
    pub secret: Option<&'a str>,
    pub csrf: Option<&'a str>,
    pub peer: &'a str,
    pub ua: &'a str,
}
impl Dispatch<'_> {
    fn scope(&self) -> &str {
        match self.mode {
            Mode::Relay | Mode::Proxy => self.peer,
            _ => self.origin,
        }
    }
}
pub(crate) struct HttpRoute {
    path: &'static str,
    pub(crate) post: bool,
    direct: Option<&'static str>,
    pub(crate) challenge: bool,
}

const HTTP_ROUTES: &[HttpRoute] = &[
    route("/v2/pair", true, None, false),
    route("/v2/session", false, None, false),
    route("/v2/status", false, Some("status"), false),
    route("/v2/windows", false, Some("windows"), false),
    route(ledger::PATH, true, None, false),
    route("/v2/accounts/switch", true, None, true),
    route("/v2/resume/toggle", true, Some("resume/toggle"), true),
    route(
        "/v2/auto-relay/toggle",
        true,
        Some("auto-relay/toggle"),
        true,
    ),
    route(
        "/v2/notifications/toggle",
        true,
        Some("notifications/toggle"),
        true,
    ),
    // Accepted by the host even though clients do not advertise these direct routes.
    route(
        "/v2/notifications/query",
        true,
        Some("notifications/query"),
        false,
    ),
    route(
        "/v2/notifications/resolve",
        true,
        Some("notifications/resolve"),
        false,
    ),
    route(
        "/v2/providers/refresh",
        true,
        Some("providers/refresh"),
        true,
    ),
    route(upload::PATH, true, None, true),
];

const fn route(
    path: &'static str,
    post: bool,
    direct: Option<&'static str>,
    challenge: bool,
) -> HttpRoute {
    HttpRoute {
        path,
        post,
        direct,
        challenge,
    }
}

pub(crate) fn http_route(path: &str) -> Option<&'static HttpRoute> {
    HTTP_ROUTES.iter().find(|route| route.path == path)
}

fn endpoint(path: &str) -> Option<bool> {
    match path {
        "/v2/control" | "/v2/frames" => Some(false),
        _ => http_route(path).map(|route| route.post),
    }
}

#[test]
fn http_routes_match_contract() {
    let contract: serde_json::Value =
        serde_json::from_str(include_str!("../../../../contracts/routes.json")).unwrap();
    let http = contract["http"].as_array().unwrap();
    assert_eq!(http.len(), HTTP_ROUTES.len());
    let mut paths = std::collections::HashSet::new();
    for entry in http {
        let path = entry["path"].as_str().unwrap();
        assert!(paths.insert(path));
        let route = http_route(&format!("/{path}")).unwrap();
        assert_eq!(
            entry["method"],
            if route.post { "POST" } else { "GET" },
            "{path}"
        );
        assert_eq!(entry["challenge"], route.challenge, "{path}");
        let direct = entry["directPath"].as_str();
        assert_eq!(
            direct.is_some(),
            entry["carriers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c == "direct")
        );
        let accepted = match path {
            "v2/notifications/query" | "v2/notifications/resolve" => path.strip_prefix("v2/"),
            _ => direct,
        };
        assert_eq!(route.direct, accepted, "{path}");
    }
    assert!(http_route("/v2/control").is_none());
    assert_eq!(endpoint("/v2/control"), Some(false));
    assert_eq!(endpoint("/v2/unknown"), None);
}

fn compact_revision(value: &mut Json) {
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|(key, _)| !["readAt", "resetIn"].contains(&key.as_str()));
        for (_, item) in fields {
            compact_revision(item);
        }
    }
    if let Some(items) = value.as_array_mut() {
        for item in items {
            compact_revision(item);
        }
    }
}
// A readable, domain-free account label. Custom aliases win when they are
// safe; otherwise the email local part is shortened to a readable prefix and
// never includes the domain or a reversible hash.
fn masked_email_name(email: &str) -> String {
    let local = email.split('@').next().unwrap_or_default().trim();
    let mut prefix: String = local
        .chars()
        .filter(|c| c.is_alphanumeric() || "._-+".contains(*c))
        .take(12)
        .collect();
    while prefix.ends_with(['.', '_', '-', '+']) {
        prefix.pop();
    }
    if prefix.is_empty() {
        return "账号".into();
    }
    format!("{prefix}...")
}

// Never derive the display label from the action id, a path or an unsafe
// free-form alias. Read-only channels skip aliases altogether.
fn display_name(account: &Json, allow_alias: bool) -> String {
    let alias = account.str_at("alias").unwrap_or_default().trim();
    if allow_alias
        && !alias.is_empty()
        && alias
            .chars()
            .all(|c| c.is_alphanumeric() || " ._-·()（）".contains(c))
        && !alias.to_ascii_lowercase().starts_with("bearer ")
        && alias.chars().count() <= 24
    {
        alias.to_owned()
    } else {
        masked_email_name(account.str_at("email").unwrap_or_default())
    }
}

fn mobile_resume(source: &Json) -> Json {
    let Some(row) = source.get("resume") else {
        return Json::Null;
    };
    // The presenter folds skipped, superseded and delegated rows into the
    // settled "done" phase. Only the counters describe what actually happened.
    let outcomes = [
        ("done", "已完成"),
        ("waiting", "等待"),
        ("blocked", "未发送"),
        ("failed", "接续失败"),
        ("unresolved", "待核实"),
        ("skipped", "已跳过"),
        ("superseded", "已被新输入取代"),
        ("delegated", "已交由 Orca 接力"),
    ];
    let mut latest = Json::object([(
        "updatedAt",
        Json::Int(row.number_at("updated_at").unwrap_or_default() as i64),
    )]);
    let mut result_label = None;
    for (key, label) in outcomes {
        let count = row.int_at(key).unwrap_or_default().max(0);
        latest.set(key, Json::Int(count));
        if count > 0 {
            result_label = Some(if result_label.is_some() {
                "多种状态"
            } else {
                label
            });
        }
    }
    let label = match row.str_at("phase") {
        Some("queued") => "排队中",
        Some("waiting_account") => "等待账号",
        Some("resuming") => "正在接续",
        Some("done" | "failed" | "blocked" | "unresolved") => {
            let Some(label) = result_label else {
                return Json::Null;
            };
            label
        }
        _ => return Json::Null,
    };
    latest.set("label", label.into());
    latest
}

// M2 derives the key and kind from durationMins and inherits capturedAt
// from account.updatedAt. Both clients use remaining and resetsAt directly.
// Keep the expanded fields for small pools and reserve room for capabilities.
fn compact_list_status(status: &mut Json) {
    if status
        .to_bytes()
        .is_ok_and(|bytes| bytes.len() <= 16 * 1024)
    {
        return;
    }
    let next = status.str_at("nextId").map(str::to_owned);
    if let Some(rows) = status.get_mut("accounts").and_then(Json::as_array_mut) {
        rows.retain(|row| {
            row.bool_at("current") == Some(true) || row.str_at("id") == next.as_deref()
        });
    }
    status.set("accountsDeferred", true.into());
}

// Slot::answer adds a 12-byte nonce and a 16-byte GCM tag.
const RELAY_STATUS_LIMIT: usize = 32720 - 12 - 16;
#[derive(Clone, Copy)]
enum Trim {
    Defaults,
    Sample(Option<i64>),
    Labels,
    Unavailable,
    ShortNames,
    Resets,
    WebNames,
}

fn short_label(name: &str) -> String {
    let short = name.strip_suffix("...").unwrap_or(name);
    if short.len() <= 8 {
        return short.into();
    }
    let head: String = short.chars().take(2).collect();
    let tail: String = short.chars().rev().take(3).collect();
    if tail.bytes().all(|b| b.is_ascii_digit()) {
        format!("{head}…{}", tail.chars().rev().collect::<String>())
    } else if short.is_ascii() {
        short[..8].into()
    } else {
        head
    }
}

fn trim_account(row: &mut Json, step: Trim, web: bool, card: bool) {
    let current = row.bool_at("current") == Some(true);
    let remove = |r: &mut Json, names: &str| {
        for k in names.split_ascii_whitespace() {
            r.remove(k);
        }
    };
    match step {
        Trim::Defaults => {
            if row.bool_at("current") == Some(false) {
                row.remove("current");
            }
            if row.get("collectedAt") == row.get("updatedAt") {
                row.remove("collectedAt");
            }
            if row.bool_at("stale") == Some(false) {
                row.remove("stale");
            }
            if row.bool_at("available") == Some(true) {
                row.remove("available");
            }
        }
        Trim::Sample(captured) => {
            row.remove("plan");
            if row.int_at("updatedAt") == captured {
                row.remove("updatedAt");
            }
            if card {
                remove(row, "accountRef current available");
            }
        }
        Trim::Resets => {
            if web {
                remove(row, "accountRef available");
            }
            if current {
                return;
            }
        }
        _ if current => return,
        Trim::Labels => {
            if !web {
                if let Some(name) = row.str_at("name") {
                    row.set("name", name[..name.floor_char_boundary(12)].into());
                }
            }
        }
        Trim::Unavailable => {
            if row.bool_at("available") == Some(false) {
                row.remove("windows");
            }
        }
        Trim::ShortNames => {
            if let Some(name) = row.str_at("name") {
                row.set("name", short_label(name).into());
            }
        }
        Trim::WebNames => {
            if let Some(name) = row.str_at("name").filter(|n| n.len() > 32) {
                let suffix = &name[name.ceil_char_boundary(name.len() - 12)..];
                let head = &name[..name.floor_char_boundary(32 - "…".len() - suffix.len())];
                row.set("name", format!("{head}…{suffix}").into());
            }
        }
    }
    let Some(windows) = row.get_mut("windows").and_then(Json::as_array_mut) else {
        return;
    };
    for w in windows {
        match step {
            Trim::Defaults => remove(w, "windowKind windowKey capturedAt used resetIn"),
            Trim::Sample(_) => {
                if let Some(n) = w.number_at("remaining").filter(|n| n.fract() == 0.0) {
                    w.set("remaining", (n as i64).into());
                }
            }
            Trim::Labels if !web => {
                w.remove("label");
            }
            Trim::Labels if matches!(w.int_at("durationMins"), Some(300 | 10080)) => {
                w.remove("durationMins");
            }
            Trim::Resets => {
                w.remove("resetsAt");
            }
            _ => {}
        }
    }
}

fn trim_status(status: &mut Json, step: Trim, web: bool) {
    if matches!(step, Trim::Sample(_) | Trim::Defaults) {
        if let Some(card) = status.get_mut("current") {
            trim_account(card, step, web, true);
        }
    }
    if matches!(step, Trim::Labels) {
        for k in ["usage", "lastSwitch", "provider_savings"] {
            if status.get(k) == Some(&Json::Null) {
                status.remove(k);
            }
        }
    }
    if let Some(rows) = status.get_mut("accounts").and_then(Json::as_array_mut) {
        for row in rows {
            trim_account(row, step, web, false);
        }
    }
}

fn status_response(input: &Dispatch<'_>, mut status: Json) -> Response {
    // The Web card needs labels, the native ledger derives them from duration.
    // Test the complete envelope after each lossless or optional reduction.
    let web = input.csrf.is_some();
    let steps = [
        Trim::Sample(status.int_at("capturedAt")),
        Trim::Labels,
        Trim::Unavailable,
        Trim::ShortNames,
        Trim::Resets,
        Trim::WebNames,
    ];
    for step in steps {
        if web && matches!(step, Trim::Unavailable | Trim::ShortNames)
            || !web && matches!(step, Trim::WebNames)
        {
            continue;
        }
        let Ok(body) = status.to_bytes() else {
            return Response::error(500);
        };
        if input.mode != Mode::Relay || body.len() < RELAY_STATUS_LIMIT {
            return Response::json_bytes(200, body);
        }
        trim_status(&mut status, step, web);
    }
    if web
        && status
            .to_bytes()
            .is_ok_and(|b| b.len() >= RELAY_STATUS_LIMIT)
    {
        compact_list_status(&mut status);
    }
    let response = Response::json(200, status);
    if response.body.len() >= RELAY_STATUS_LIMIT {
        return Response::json(413, view! {ok: false, error: "status_too_large"});
    }
    response
}

fn plan_label(plan: &str) -> &'static str {
    match plan {
        "plus" => "Plus",
        "pro" | "prolite" => "Pro",
        "free" => "Free",
        "go" => "Go",
        "team" => "Team",
        "business" => "Business",
        "enterprise" => "Enterprise",
        "edu" => "Edu",
        "" | "unknown" => "待查询",
        _ => "其他",
    }
}

impl AccountView<'_> {
    fn mobile(&self, mobile: &Mobile, status: &StatusView, now: u64) -> Json {
        let project = |w: nx_vault::quota::QuotaWindow| {
            if !(now as f64..253402300800.0).contains(&w.resets_at) || !w.used.is_finite() {
                return None;
            }
            let reset = w.resets_at as i64;
            let used = (w.used.clamp(0.0, 100.0) * 10.0).round() / 10.0;
            let duration = w.duration().unwrap_or_default() as i64;
            let label = match duration {
                300 => "5h",
                10080 => "周",
                _ => "额度",
            };
            Some(view! {
                durationMins: duration, windowKind: ledger::window_kind(duration),
                windowKey: format!("duration-{duration}"), capturedAt: self.collected, label: label,
                remaining: (1000.0 - used * 10.0).round() / 10.0, used: used,
                resetsAt: reset, resetIn: reset.saturating_sub(now as i64).max(0)
            })
        };
        let windows: Vec<_> = self.windows().filter_map(project).collect();
        let stale = self.stale(now);
        view! {
            id: mobile.id(self.email), accountRef: ledger::account_ref(&mobile.key, self.row, self.email),
            name: display_name(self.row, matches!(status.audience, Audience::Controller)),
            plan: plan_label(self.plan), current: self.email == status.current.unwrap_or(""),
            available: !stale && !windows.is_empty(), stale: stale, collectedAt: self.collected,
            windows: windows, updatedAt: self.collected
        }
    }
}

pub(crate) fn snapshot(mobile: &mut Mobile, source: &Json, now: u64) -> Json {
    snapshot_with(mobile, source, now, true)
}

fn snapshot_with(mobile: &mut Mobile, source: &Json, now: u64, allow_alias: bool) -> Json {
    let audience = if allow_alias {
        Audience::Controller
    } else {
        Audience::Viewer
    };
    let status = StatusView::read(source, audience);
    let current_email = status.current.unwrap_or("");
    let accounts: Vec<_> = status
        .rows()
        .map(|account| account.mobile(mobile, &status, now))
        .collect();
    let current = accounts
        .iter()
        .find(|r| r.bool_at("current") == Some(true))
        .cloned()
        .unwrap_or(Json::Null);
    let quota = accounts
        .iter()
        .filter_map(|r| r.int_at("updatedAt"))
        .max()
        .unwrap_or_default();
    let switching = status.switching;
    let setting = |name| status.setting(name);

    let mut result = view! {
        ok: true, readAt: now as i64, usage: Json::Null, lastSwitch: Json::Null, quotaUpdatedAt: quota,
        nextId: "", autoNextId: "", currentId: mobile.id(current_email), accounts: accounts, current: current,
        switching: view! {active: switching, phase: if switching { "正在切号" } else { "" }, target: Json::Null},
        wifiListening: source.bool_at("wifiListening").unwrap_or_default(),
        resume: view! {
            enabled: setting("task_continuation"), autoRelay: setting("auto_relay"),
            latest: mobile_resume(source), active: Json::Null,
            unavailable: source.bool_at("resumeUnavailable").unwrap_or(false)
        }
    };
    let mut controls = Json::object([("autoRelay", setting("auto_relay").into())]);
    if let Some(enabled) = source.bool_at("syncNotifications") {
        controls.set("notifications", enabled.into());
    }
    result.set("desktopControls", controls);
    ledger::preview(&mut result, source, now, |email| mobile.id(email));
    result.set("sourceRef", ledger::source(&mobile.key).into());
    result.set("hostInstanceId", mobile.host_instance_id.as_str().into());
    result.set("dataset", ledger::DATASET.into());
    result.set("capturedAt", quota.into());
    let mut stable = result.clone();
    compact_revision(&mut stable);
    let digest = sha256(&stable.to_bytes().unwrap_or_default());
    if mobile.status_digest != Some(digest) {
        mobile.status_digest = Some(digest);
        mobile.status_revision += 1;
    }
    result.set("revision", Json::Int(mobile.status_revision));
    // Billing updates do not invalidate a pending account-switch confirmation.
    result.set("provider_accounts", ledger::providers(&mobile.key, source));
    result.set("provider_savings", ledger::savings(source));
    if !result.to_bytes().is_ok_and(|b| b.len() <= 30 * 1024) {
        trim_status(&mut result, Trim::Defaults, false);
    }
    result
}
// Session metadata only. Do not put the machine name in the public relay URL.
fn host_label(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return "我的电脑".into();
    }
    let upper = name.to_ascii_uppercase();
    if let Some(model) = upper.strip_prefix("MATEBOOK") {
        let model = model.trim_start_matches(['-', ' ']);
        if !model.is_empty()
            && model.len() <= 6
            && model.bytes().any(|c| c.is_ascii_digit())
            && model.bytes().all(|c| c.is_ascii_alphanumeric())
        {
            return format!("MateBook {model}");
        }
    }
    name.chars().take(63).collect()
}
#[test]
fn authenticated_host_label() {
    assert_eq!(host_label("MATEBOOKGT14"), "MateBook GT14");
    assert_eq!(host_label("Studio-04"), "Studio-04");
    assert_eq!(host_label(""), "我的电脑");
}

pub fn dispatch(
    mobile: &mut Mobile,
    desktop: &mut impl Desktop,
    input: Dispatch<'_>,
    now: u64,
) -> Response {
    dispatch_with_slot(mobile, desktop, input, now, None)
}
pub(crate) fn dispatch_with_slot(
    mobile: &mut Mobile,
    desktop: &mut impl Desktop,
    input: Dispatch<'_>,
    now: u64,
    slot: Option<&crate::relay_client::Slot>,
) -> Response {
    dispatch_on_carrier(mobile, desktop, input, now, slot, true)
}

pub(crate) fn dispatch_on_carrier(
    mobile: &mut Mobile,
    desktop: &mut impl Desktop,
    input: Dispatch<'_>,
    now: u64,
    slot: Option<&crate::relay_client::Slot>,
    carrier_available: bool,
) -> Response {
    let Some(post) = endpoint(input.path) else {
        return Response::error(404);
    };
    if post != input.post {
        return Response::error(405);
    }
    let available = carrier_available && mobile.available();
    if !available && (input.path == "/v2/pair" || (!mobile.enabled && input.path == "/v2/session"))
    {
        return Response::locked();
    }
    mobile.expire(now);
    if input.path == "/v2/pair" {
        return mobile.pair(&input, now, slot);
    }
    let Some(key) = input.secret.map(|secret| sha256(secret.as_bytes())) else {
        if input.path == "/v2/windows" {
            return Response::error(401);
        }
        if input.path == "/v2/session" {
            return if available {
                authorization("missing")
            } else {
                Response::error(503)
            };
        }
        return Response::error(403);
    };
    if available && input.path == "/v2/session" && matches!(input.mode, Mode::Wifi | Mode::Private)
    {
        if let Some(row) = mobile.sessions.get_mut(&key).filter(|row| {
            row.mode == input.mode
                && row.scope != input.scope()
                && row
                    .scope
                    .rsplit_once(':')
                    .zip(input.scope().rsplit_once(':'))
                    .is_some_and(|((old_host, _), (new_host, _))| old_host == new_host)
        }) {
            // Cookies already follow this host across listener ports. Keep the
            // proven device and commit its new binding before accepting input.
            let old = std::mem::replace(&mut row.scope, input.scope().into());
            if !mobile.save_devices() {
                mobile.sessions.get_mut(&key).unwrap().scope = old;
                return Response::error(503);
            }
            mobile.sessions.get_mut(&key).unwrap().revoke_channels();
        }
    }
    dispatch_authenticated(mobile, desktop, input, now, key, available)
}

// Direct calls cannot introduce a cookie, choose another slot or create a
// pairing. Resolve the live channel lease back to the original session.
pub(crate) fn direct_request(
    mobile: &mut Mobile,
    desktop: &mut impl Desktop,
    auth: &ChannelAuth,
    slot: &str,
    msg: &Json,
    now: u64,
) -> Response {
    mobile.expire(now);
    if !auth.live() || !auth.write || !auth.verify(msg) {
        return Response::error(403);
    }
    let Some(key) = mobile.sessions.iter().find_map(|(key, s)| {
        (s.mode == Mode::Relay
            && s.write
            && s.scope == slot
            && s.id == auth.owner
            && s.owns_control(&auth.lease))
        .then_some(*key)
    }) else {
        return Response::error(403);
    };
    let Some(route) = msg
        .str_at("path")
        .and_then(|alias| HTTP_ROUTES.iter().find(|route| route.direct == Some(alias)))
    else {
        return Response::error(404);
    };
    let input = Dispatch {
        mode: Mode::Relay,
        origin: "",
        peer: slot,
        path: route.path,
        post: route.post,
        secret: None,
        csrf: msg.str_at("csrf"),
        ua: "",
        data: msg.get("body").unwrap_or(&Json::Null),
    };
    dispatch_authenticated(mobile, desktop, input, now, key, mobile.available())
}

pub(crate) fn notice_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn notice_request(
    mobile: &Mobile,
    scope: crate::remote_notices::Scope,
    path: &str,
    data: &Json,
) -> Response {
    use crate::remote_notices::{Error, Query};
    // A missing feed is recoverable. Only the session checks may reject authorization.
    let disabled = || {
        Response::json(
            409,
            Json::object([
                ("reason", "notifications_disabled".into()),
                ("enabled", false.into()),
            ]),
        )
    };
    let now = notice_now();
    let Ok(mut hub) = mobile.notice_hub.lock() else {
        return Response::error(503);
    };
    let Some(grant) = hub.grant() else {
        return disabled();
    };
    if path == "/v2/notifications/query" {
        if !matches!(data, Json::Object(_)) {
            return Response::error(400);
        }
        let Some(q) = data
            .to_bytes()
            .ok()
            .and_then(|raw| serde_json::from_slice::<Query>(&raw).ok())
        else {
            return Response::error(400);
        };
        hub.authorize(scope.clone(), grant, now);
        let mut page = match hub.query(&scope, &q, now, 24 * 1024) {
            Ok(page) => page,
            Err(Error::InvalidCursor) => return Response::error(400),
            Err(Error::Denied) => return disabled(),
            Err(Error::Locked) => return Response::locked(),
            Err(_) => return Response::error(409),
        };
        drop(hub);
        if page.events.iter().any(|event| event.target_ref.is_some()) {
            let visible = mobile
                .media
                .as_ref()
                .map(MediaChannels::notice_windows)
                .unwrap_or_default();
            if !mobile.available() {
                return Response::locked();
            }
            let Ok(mut hub) = mobile.notice_hub.lock() else {
                return Response::error(503);
            };
            if hub
                .revalidate_targets(&scope, &mut page, notice_now(), &visible)
                .is_err()
            {
                return disabled();
            }
        }
        return match serde_json::to_vec(&page) {
            Ok(bytes) => Response::json_bytes(200, bytes),
            Err(_) => Response::error(503),
        };
    }
    let Some(reference) = data
        .str_at("targetRef")
        .or_else(|| data.str_at("nxNoticeKey"))
        .filter(|v| {
            fields(data, 1)
                && !v.is_empty()
                && v.len() <= 39
                && v.bytes().all(|c| c.is_ascii_digit())
        })
    else {
        return Response::error(400);
    };
    if !hub.subscribed(&scope.device) {
        return disabled();
    }
    drop(hub);
    let Some(media) = mobile.media.as_ref() else {
        return Response::error(409);
    };
    let visible = media.notice_windows();
    if !mobile.available() {
        return Response::locked();
    }
    let Ok(mut hub) = mobile.notice_hub.lock() else {
        return Response::error(503);
    };
    match hub.resolve_target(&scope, reference, notice_now(), false, &visible) {
        Ok(target) => match serde_json::to_vec(&target) {
            Ok(bytes) => Response::json_bytes(200, bytes),
            Err(_) => Response::error(503),
        },
        Err(Error::Denied) => disabled(),
        Err(Error::Locked) => Response::locked(),
        Err(_) => Response::error(409),
    }
}

fn dispatch_authenticated(
    mobile: &mut Mobile,
    desktop: &mut impl Desktop,
    input: Dispatch<'_>,
    now: u64,
    key: [u8; 32],
    available: bool,
) -> Response {
    let post = input.post;
    let Some(session) = mobile
        .sessions
        .get_mut(&key)
        .filter(|row| row.mode == input.mode && row.scope == input.scope())
    else {
        if input.path == "/v2/windows" {
            return Response::error(401);
        }
        if input.path == "/v2/session" {
            let mut response = authorization("ended");
            response.clear_cookie = true;
            return response;
        }
        return Response::error(403);
    };
    let permitted = if input.path == ledger::PATH {
        session.ledger
    } else {
        session.write
    };
    if post
        && (!permitted
            || !input
                .csrf
                .is_some_and(|csrf| equal(csrf.as_bytes(), session.csrf.as_bytes())))
    {
        return Response::error(403);
    }
    // A valid paired request remains authorized while the desktop is locked.
    // Never execute writes, renew the session, or issue a challenge here.
    if !available {
        return Response::locked();
    }
    if input.path == "/v2/windows" {
        if !session.write {
            return Response::error(403);
        }
        if input.data != &Json::Null && !fields(input.data, 0) {
            return Response::error(400);
        }
        let Some(media) = mobile.media.as_ref() else {
            return Response::error(503);
        };
        let Ok(entries) = media.windows() else {
            return Response::error(503);
        };
        let (ids, rows) = catalog_rows(entries);
        let mut list = Json::object([
            ("type", "list".into()),
            ("supported", true.into()),
            ("windows", Json::Array(rows)),
        ]);
        ratios(&mut list, media, &ids, true);
        trim_catalogue(&mut list);
        return Response::json(200, list);
    }
    if session.browser.is_empty() && !input.ua.is_empty() {
        session.browser = client_label(input.ua).1.into();
    }
    session.seen = now;
    if matches!(
        input.path,
        "/v2/notifications/query" | "/v2/notifications/resolve"
    ) {
        let Some(account) = mobile.current.clone() else {
            return Response::error(403);
        };
        let scope = crate::remote_notices::Scope {
            host: mobile.host_instance_id.clone(),
            device: session.id.clone(),
            pairing: u64::from_le_bytes(key[..8].try_into().unwrap()),
            account,
        };
        return notice_request(mobile, scope, input.path, input.data);
    }
    match input.path {
        ledger::PATH => mobile
            .ledger
            .query(&mobile.key, &session.id, input.data, now, || {
                desktop.ledger()
            }),
        upload::PATH => mobile.uploads.dispatch(desktop, input, key, now),
        "/v2/session" => Response::json(
            200,
            Json::object([
                ("csrf", Json::from(session.csrf.as_str())),
                ("hostInstanceId", mobile.host_instance_id.as_str().into()),
                // Namespace tab-local drafts without exposing a credential to storage.
                (
                    "draftScope",
                    Json::from(hex(&sha256(session.id.as_bytes())[..16])),
                ),
                ("write", Json::Bool(session.write)),
                ("sourceRef", ledger::source(&mobile.key).into()),
                ("dataset", ledger::DATASET.into()),
                ("autoEnter", Json::Bool(false)),
                ("route", Json::from(input.mode.name())),
                (
                    "hostName",
                    Json::from(host_label(
                        &std::env::var("COMPUTERNAME").unwrap_or_default(),
                    )),
                ),
                (
                    "capabilities",
                    Json::object(
                        [
                            "sustainedMouse",
                            "extendedKeys",
                            "customKeys",
                            "middleButton",
                            "xButtons",
                            "horizontalWheel",
                            "fineWheel",
                            "cumulativeWheel",
                            "dragWheel",
                            "multiClick",
                        ]
                        .into_iter()
                        .map(|name| (name, Json::Bool(session.write && mobile.media.is_some())))
                        .chain({
                            let upload = session.write && desktop.file_inbox().is_some();
                            [
                                ("ledgerV1", session.ledger.into()),
                                ("noticeFeedV1", session.write.into()),
                                ("relayPreviewV1", true.into()),
                                ("fileUpload", Json::Bool(upload)),
                                ("uploadResume", Json::Bool(upload)),
                            ]
                        }),
                    ),
                ),
            ]),
        ),
        "/v2/status" => {
            let granted = session.ledger;
            let write = session.write;
            let mut status = visible_status(mobile, desktop, now, write);
            status.set(
                "capabilities",
                Json::object([
                    ("ledgerV1", granted.into()),
                    ("noticeFeedV1", write.into()),
                    ("relayPreviewV1", true.into()),
                ]),
            );
            status_response(&input, status)
        }
        "/v2/providers/refresh" => {
            let Some(id) = input.data.str_at("providerId").filter(|id| {
                fields(input.data, 1)
                    && id.len() == 32
                    && id.bytes().all(|byte| byte.is_ascii_hexdigit())
            }) else {
                return Response::error(400);
            };
            Response::json(200, desktop.refresh_provider(id))
        }
        "/v2/resume/toggle" | "/v2/auto-relay/toggle" | "/v2/notifications/toggle" => {
            let Some(enabled) = input
                .data
                .bool_at("enabled")
                .filter(|_| fields(input.data, 1))
            else {
                return Response::error(400);
            };
            let (saved, error) = match input.path {
                "/v2/auto-relay/toggle" => (
                    desktop.set_auto_relay(enabled),
                    "auto_relay_readback_mismatch",
                ),
                "/v2/notifications/toggle" => (
                    desktop.set_notifications(enabled),
                    "notifications_readback_mismatch",
                ),
                _ => (desktop.set_resume(enabled), "resume_readback_mismatch"),
            };
            if saved != Some(enabled) {
                return Response::json(
                    409,
                    Json::object([("ok", Json::Bool(false)), ("error", Json::from(error))]),
                );
            }
            Response::json(
                200,
                Json::object([("ok", Json::Bool(true)), ("enabled", Json::Bool(enabled))]),
            )
        }
        "/v2/accounts/switch" => {
            let (Some(id), Some(revision), Some(request_id)) = (
                input.data.str_at("id"),
                input.data.int_at("revision"),
                input.data.str_at("requestId"),
            ) else {
                return Response::error(400);
            };
            if !fields(input.data, 3) || !(8..=96).contains(&request_id.chars().count()) {
                return Response::error(400);
            }
            if let Some((_, result)) = session
                .results
                .iter()
                .find(|(saved, _)| saved == request_id)
            {
                return Response::json(200, result.clone());
            }
            let source = desktop.snapshot();
            if snapshot(mobile, &source, now).int_at("revision") != Some(revision) {
                return Response::error(409);
            }
            let Some((_index, row)) = source
                .get("accounts")
                .and_then(Json::as_array)
                .unwrap_or_default()
                .iter()
                .enumerate()
                .find(|(_, row)| {
                    row.str_at("email")
                        .is_some_and(|email| mobile.id(email) == id)
                })
            else {
                return Response::error(403);
            };
            let email = row.str_at("email").unwrap();
            mobile.stop_control();
            let outcome = desktop.switch(email);
            let accepted = outcome.bool_at("accepted") == Some(true);
            let body = if outcome.bool_at("ok") == Some(true) {
                Json::object([
                    ("ok", Json::Bool(true)),
                    ("accepted", Json::Bool(accepted)),
                    (
                        "alreadyCurrent",
                        Json::Bool(outcome.bool_at("already_current") == Some(true)),
                    ),
                    ("target", Json::from(display_name(row, true))),
                    (
                        "switching",
                        Json::object([
                            ("active", Json::Bool(accepted)),
                            ("phase", Json::from(if accepted { "正在切号" } else { "" })),
                            (
                                "target",
                                if accepted {
                                    Json::from(display_name(row, true))
                                } else {
                                    Json::Null
                                },
                            ),
                        ]),
                    ),
                ])
            } else {
                Json::object([
                    ("ok", Json::Bool(false)),
                    ("error", Json::from("switch_rejected")),
                ])
            };
            let results = &mut mobile.sessions.get_mut(&key).unwrap().results;
            if results.len() == 128 {
                results.pop_front();
            }
            results.push_back((request_id.into(), body.clone()));
            Response::json(200, body)
        }
        _ => Response::error(503),
    }
}
pub fn asset_version() -> String {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION
        .get_or_init(|| {
            let mut assets = crate::assets::mobile_assets().iter().collect::<Vec<_>>();
            assets.sort_unstable_by_key(|asset| asset.name);
            let raw: Vec<_> = assets
                .into_iter()
                .flat_map(|asset| asset.bytes.iter().copied())
                .collect();
            hex(&sha256(&raw)[..6])
        })
        .clone()
}
fn asset(name: &str, query: Option<&str>) -> Option<Response> {
    let file = crate::assets::mobile_asset(name)?;
    let version = asset_version();
    if (query.is_some() || !matches!(name, "index.html" | "manifest.webmanifest"))
        && query != Some(&format!("v={version}"))
    {
        return Some(Response::error(409));
    }
    let mut data = String::new();
    if !name.ends_with(".png") {
        let Ok(text) = std::str::from_utf8(file.bytes) else {
            return Some(Response::error(503));
        };
        data = text.replace("__NXV__", &version);
    }
    if name == "manifest.webmanifest" {
        data = data.replace("__NX_ENTRY__", "/");
    }
    if name == "index.html" {
        for name in ["app.js", "tokens.css", "mobile.css"] {
            let Some(asset) = crate::assets::mobile_asset(name) else {
                return Some(Response::error(503));
            };
            let Ok(text) = std::str::from_utf8(asset.bytes) else {
                return Some(Response::error(503));
            };
            let digest = base64::encode(&sha256(text.replace("__NXV__", &version).as_bytes()));
            data = data.replace(&format!("__SRI_{name}__"), &digest);
            data = data.replace(
                &format!("\"./{name}?"),
                &format!("\"/assets/{version}/{name}?"),
            );
        }
    }
    let mime = if name.ends_with(".html") {
        "text/html"
    } else if name.ends_with(".css") {
        "text/css"
    } else if name.ends_with(".webmanifest") {
        "application/manifest+json"
    } else if name.ends_with(".png") {
        "image/png"
    } else {
        "text/javascript"
    };
    Some(Response {
        code: 200,
        body: if mime == "image/png" {
            file.bytes.to_vec()
        } else {
            data.into_bytes()
        },
        secret: None,
        clear_cookie: false,
        upgrade: None,
        mime,
        immutable: false,
    })
}
pub struct Direct<'a> {
    pub mode: Mode,
    pub origin: &'a str,
    pub peer: &'a str,
}
pub fn handle(
    mobile: &mut Mobile,
    desktop: &mut impl Desktop,
    request: &Request,
    route: Direct<'_>,
    now: u64,
) -> Response {
    let Direct { mode, origin, peer } = route;
    let (path, query) = request
        .target
        .split_once('?')
        .map_or((request.target.as_str(), None), |(p, q)| (p, Some(q)));
    let post = request.method == "POST";
    let channel = matches!(path, "/v2/control" | "/v2/frames");
    if mode == Mode::Relay
        || !mobile.enabled
        || request.header("host") != origin.split_once("://").map(|(_, authority)| authority)
        || request
            .header("origin")
            .map_or(post || channel, |value| value != origin)
        || !matches!(
            request.header("sec-fetch-site"),
            None | Some("none" | "same-origin")
        )
        || channel != request.header("upgrade").is_some()
        || (mode == Mode::Proxy
            && request
                .header("tailscale-user-login")
                .is_none_or(str::is_empty))
        || (mode != Mode::Proxy
            && request.headers.keys().any(|name| {
                name != "x-nx-csrf"
                    && [
                        "forwarded",
                        "x-forwarded",
                        "tailscale-",
                        "x-real-ip",
                        "x-nx-",
                    ]
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
            }))
    {
        return Response::error(403);
    }
    if query.is_some() && (post || path.starts_with("/v2/")) {
        return Response::error(400);
    }
    if !post {
        if let Some((version, name)) = path
            .strip_prefix("/assets/")
            .and_then(|p| p.split_once('/'))
        {
            if name != "index.html" && crate::assets::mobile_asset(name).is_some() {
                if version != asset_version() || query.is_some_and(|q| q != format!("v={version}"))
                {
                    return Response::error(409);
                }
                let mut response = asset(name, Some(&format!("v={version}"))).unwrap();
                response.immutable = response.code == 200;
                return response;
            }
        }
    }
    let name = if path == "/" {
        "index.html"
    } else {
        &path[1..]
    };
    if let Some(response) = asset(name, query) {
        return if post { Response::error(405) } else { response };
    }
    let cookie = request.header("cookie").unwrap_or("");
    let mut values = cookie
        .split(';')
        .filter_map(|value| value.trim().split_once('='))
        .filter_map(|(name, secret)| (name == mode.cookie()).then_some(secret));
    let secret = values.next();
    if values.next().is_some() {
        return Response::error(403);
    }
    let proxy_identity;
    let peer = if mode == Mode::Proxy {
        let login = request.header("tailscale-user-login").unwrap_or_default();
        let ip = request.header("x-forwarded-for").unwrap_or(peer);
        proxy_identity = format!("{login}|{ip}");
        proxy_identity.as_str()
    } else {
        peer
    };
    if channel && !post {
        return upgrade(
            mobile,
            desktop,
            request,
            Direct { mode, origin, peer },
            secret,
            now,
        );
    }
    dispatch(
        mobile,
        desktop,
        Dispatch {
            mode,
            origin,
            path,
            post,
            data: &request.data,
            secret,
            csrf: request.header("x-nx-csrf"),
            peer,
            ua: &format!(
                "{} {}\n{}",
                request.header("user-agent").unwrap_or(""),
                request.header("sec-ch-ua").unwrap_or(""),
                request.header("sec-ch-ua-model").unwrap_or("")
            ),
        },
        now,
    )
}

#[test]
fn r3_remote_notices_query_redacts_window_hidden_after_enqueue() {
    use crate::remote_notices::{Metadata, Scope, Visible};
    let mut mobile = Mobile::new([2; 32]);
    mobile.enabled = true;
    let media = crate::remote_media_channel::tests::notice_fixture();
    mobile.set_media(media.clone());
    let scope = Scope {
        host: "host".into(),
        device: "phone".into(),
        pairing: 1,
        account: "fixture".into(),
    };
    mobile
        .notice_hub
        .lock()
        .unwrap()
        .configure(true, vec!["Widget".into()], notice_now());
    let query = |data: &Json| {
        let reply = notice_request(&mobile, scope.clone(), "/v2/notifications/query", data);
        assert_eq!(reply.code, 200);
        Json::parse_bytes(&reply.body).unwrap()
    };
    let first = query(&object());
    let mut visible = media.notice_windows();
    // Only the first window will still be visible in the host catalogue at query time.
    visible.push(Visible {
        window: nx_win::WindowId {
            hwnd: 99,
            ..visible[0].window
        },
        app: "Widget".into(),
    });
    let ts = notice_now() + 5;
    mobile
        .notice_hub
        .lock()
        .unwrap()
        .tick_with(ts, &visible, |_, _| {
            visible
                .iter()
                .enumerate()
                .map(|(i, entry)| Metadata {
                    arrival: crate::remote_continuity::FILETIME_EPOCH + ts * 10000,
                    id: 82 + i as i64,
                    handler: "widget.exe".into(),
                    display_name: None,
                    origin: Some(entry.window),
                })
                .collect()
        });
    let page = query(&Json::object([
        ("epoch", first.get("epoch").unwrap().clone()),
        ("after", first.get("next").unwrap().clone()),
    ]));
    let events = page.get("events").unwrap().as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].str_at("windowId"), Some("1-2-3"));
    assert!(events[0].str_at("targetRef").is_some());
    assert_eq!(events[1].get("windowId"), Some(&Json::Null));
    assert_eq!(events[1].get("targetRef"), Some(&Json::Null));
    assert_eq!(events[1].str_at("targetConfidence"), Some("app"));
}

#[test]
fn unified_notice_http_and_host_instance() {
    struct Stub;
    impl Desktop for Stub {
        fn snapshot(&mut self) -> Json {
            object()
        }
        fn switch(&mut self, _: &str) -> Json {
            unreachable!()
        }
        fn set_resume(&mut self, _: bool) -> Option<bool> {
            unreachable!()
        }
    }
    let mut mobile = Mobile::new([2; 32]);
    mobile.enabled = true;
    mobile.observe("fixture-account", 100);
    let media = crate::remote_media_channel::tests::notice_fixture();
    mobile.set_media(media.clone());
    let key = sha256(b"test");
    mobile.sessions.insert(
        sha256(b"test"),
        Session {
            relay: None,
            saved_seen: 100,
            id: "phone".into(),
            device_id: "phone".into(),
            browser: String::new(),
            name: "fixture".into(),
            mode: Mode::Relay,
            csrf: "fixture".into(),
            write: true,
            ledger: false,
            scope: "slot".into(),
            end: 200,
            seen: 100,
            results: VecDeque::new(),
            channels: BTreeMap::new(),
            competing_control: Weak::new(),
            competing_frames: Weak::new(),
            receipt: None,
        },
    );

    let call = |m: &mut Mobile, path: &str, post: bool, data: &Json, csrf: &str| {
        dispatch(
            m,
            &mut Stub,
            Dispatch {
                mode: Mode::Relay,
                origin: "",
                peer: "slot",
                path,
                post,
                data,
                secret: Some("test"),
                csrf: Some(csrf),
                ua: "",
            },
            100,
        )
    };
    let body = |reply: Response| {
        assert_eq!(reply.code, 200);
        Json::parse_bytes(&reply.body).unwrap()
    };
    let session = body(call(&mut mobile, "/v2/session", false, &object(), ""));
    let status = body(call(&mut mobile, "/v2/status", false, &object(), ""));
    let instance = session.str_at("hostInstanceId").unwrap();
    assert!(
        instance.len() == 32
            && instance
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert_eq!(status.str_at("hostInstanceId"), Some(instance));
    assert_eq!(
        crate::remote_media_channel::tests::fixture_status(&media).str_at("hostInstanceId"),
        Some(instance)
    );
    assert_eq!(
        session.get("capabilities").unwrap().bool_at("noticeFeedV1"),
        Some(true)
    );
    let q = "/v2/notifications/query";
    let r = "/v2/notifications/resolve";
    let post = |m: &mut Mobile, path: &str, data: &Json| call(m, path, true, data, "fixture");
    let missing = Json::object([("targetRef", "0".into())]);
    let assert_disabled = |reply: Response| {
        assert_eq!(reply.code, 409);
        let data = Json::parse_bytes(&reply.body).unwrap();
        assert_eq!(data.str_at("reason"), Some("notifications_disabled"));
        assert_eq!(data.bool_at("enabled"), Some(false));
        assert!(fields(&data, 2));
    };
    for (enabled, apps) in [(true, vec![]), (false, vec!["Widget".into()])] {
        mobile
            .notice_hub
            .lock()
            .unwrap()
            .configure(enabled, apps, notice_now());
        assert_disabled(post(&mut mobile, q, &object()));
        assert_disabled(post(&mut mobile, r, &missing));
        assert!(mobile
            .notice_hub
            .lock()
            .unwrap()
            .poll_request(notice_now())
            .is_none());
    }
    for path in [q, r] {
        assert_eq!(
            call(&mut mobile, path, false, &object(), "fixture").code,
            405
        );
        assert_eq!(call(&mut mobile, path, true, &object(), "bad").code, 403);
        mobile.test_locked = true;
        let locked = post(&mut mobile, path, &object());
        assert_eq!(locked.code, 503);
        assert_eq!(
            Json::parse_bytes(&locked.body).unwrap().str_at("reason"),
            Some("screen_locked")
        );
        mobile.test_locked = false;
        mobile.sessions.get_mut(&key).unwrap().write = false;
        assert_eq!(
            call(&mut mobile, path, true, &object(), "fixture").code,
            403
        );
        mobile.sessions.get_mut(&key).unwrap().write = true;
    }
    mobile
        .notice_hub
        .lock()
        .unwrap()
        .configure(true, vec!["Widget".into()], notice_now());
    assert_disabled(post(&mut mobile, r, &missing));
    assert_eq!(
        post(&mut mobile, q, &Json::object([("device", "other".into())])).code,
        400
    );
    let first = body(post(&mut mobile, q, &object()));
    let cursor = Json::object([
        ("epoch", first.get("epoch").unwrap().clone()),
        ("after", first.get("next").unwrap().clone()),
    ]);
    let ts = notice_now() + 5;
    let visible = media.notice_windows();
    mobile
        .notice_hub
        .lock()
        .unwrap()
        .tick_with(ts, &visible, |_, _| {
            vec![crate::remote_notices::Metadata {
                arrival: crate::remote_continuity::FILETIME_EPOCH + ts * 10000,
                id: 82,
                handler: r"C:\private\widget.exe".into(),
                display_name: None,
                origin: Some(visible[0].window),
            }]
        });
    let page = body(post(&mut mobile, q, &cursor));
    let encoded = page.to_compact().unwrap();
    assert!(!encoded.contains("private"));
    let event = &page.get("events").unwrap().as_array().unwrap()[0];
    assert_eq!(event.str_at("windowId"), Some("1-2-3"));
    assert_eq!(event.str_at("targetConfidence"), Some("exact"));
    let key = event.get("targetRef").unwrap().clone();
    for name in ["targetRef", "nxNoticeKey"] {
        let target = body(post(&mut mobile, r, &Json::object([(name, key.clone())])));
        assert_eq!(target.str_at("windowId"), Some("1-2-3"));
        assert_eq!(target.str_at("targetConfidence"), Some("exact"));
        assert_eq!(target.get("targetRef"), Some(&key));
        assert_eq!(target.bool_at("locked"), Some(false));
        assert!(fields(&target, 4));
    }
    let stale = post(&mut mobile, r, &missing);
    assert_eq!(stale.code, 409);
    assert!(fields(&Json::parse_bytes(&stale.body).unwrap(), 0));
    let target = Json::object([("targetRef", key)]);
    mobile.observe("other", 101);
    assert_disabled(post(&mut mobile, r, &target));
    assert_eq!(
        body(post(&mut mobile, q, &cursor)).bool_at("reset"),
        Some(true)
    );
    mobile.revoke("phone");
    assert_eq!(post(&mut mobile, q, &cursor).code, 403);
    assert_eq!(post(&mut mobile, r, &target).code, 403);
}

#[cfg(test)]
pub(crate) fn phone_fixture(now: u64) -> Mobile {
    let mut mobile = Mobile::new([1; 32]);
    mobile.enabled = true;
    mobile.sessions.insert(
        sha256(b"test"),
        Session {
            relay: None,
            saved_seen: now,
            id: "phone".into(),
            device_id: "phone".into(),
            browser: String::new(),
            name: "fixture".into(),
            mode: Mode::Relay,
            csrf: "fixture".into(),
            write: true,
            ledger: false,
            scope: "slot".into(),
            end: now + 100,
            seen: now,
            results: VecDeque::new(),
            channels: BTreeMap::new(),
            competing_control: Weak::new(),
            competing_frames: Weak::new(),
            receipt: None,
        },
    );
    mobile
}

#[test]
fn direct_calls_require_the_original_live_write_lease() {
    struct Stub;
    impl Desktop for Stub {
        fn snapshot(&mut self) -> Json {
            Json::Null
        }
        fn switch(&mut self, _: &str) -> Json {
            panic!("unexpected switch")
        }
        fn set_resume(&mut self, _: bool) -> Option<bool> {
            panic!("unexpected mutation")
        }
    }
    let mut mobile = phone_fixture(100);
    assert!(!mobile.connected(100));
    let control = mobile
        .reserve_channel(Mode::Relay, "slot", "test", "control", 100)
        .unwrap();
    assert!(mobile.connected(100));
    assert!(!mobile.connected(200));
    let request = |m: &mut Mobile, slot: &str, csrf: &str, path: &str| {
        direct_request(
            m,
            &mut Stub,
            &control,
            slot,
            &Json::object([("csrf", Json::from(csrf)), ("path", Json::from(path))]),
            100,
        )
        .code
    };
    assert_eq!(request(&mut mobile, "slot", "fixture", "status"), 200);
    assert_eq!(request(&mut mobile, "other", "fixture", "status"), 403);
    for path in ["resume/toggle", "auto-relay/toggle", "notifications/toggle"] {
        assert_eq!(request(&mut mobile, "slot", "bad", path), 403);
        assert_eq!(request(&mut mobile, "slot", "fixture", path), 400);
    }
    assert_eq!(request(&mut mobile, "slot", "fixture", "pair"), 404);
    assert!(mobile.direct_frames(&control, "other", 100).is_none());
    let frame = mobile.direct_frames(&control, "slot", 100).unwrap();
    assert!(mobile.direct_frames(&control, "slot", 100).is_none());
    mobile.revoke_route(Mode::Wifi);
    assert!(control.live() && frame.live());
    mobile.revoke_control();
    assert!(!frame.live());
    assert!(!mobile.connected(100));
    assert_eq!(request(&mut mobile, "slot", "fixture", "status"), 403);
    assert!(mobile.direct_frames(&control, "slot", 100).is_none());
    mobile.sessions.get_mut(&sha256(b"test")).unwrap().write = false;
    let read = mobile
        .reserve_channel(Mode::Relay, "slot", "test", "control", 100)
        .unwrap();
    assert!(mobile.direct_frames(&read, "slot", 100).is_none());
    assert!(mobile.connected(100));
    drop(read);
    assert!(!mobile.connected(100));
}

#[test]
fn mobile_resume_projects_presenter_outcomes_without_misreporting_completion() {
    use nx_continuation::presenter::{build_groups, build_summary, PresenterOptions};
    let states = [
        ("unresolved", "待核实"),
        ("skipped", "已跳过"),
        ("superseded", "已被新输入取代"),
        ("delegated", "已交由 Orca 接力"),
        ("done", "已完成"),
        ("failed", "接续失败"),
        ("blocked", "未发送"),
        ("waiting", "等待账号"),
    ];
    let project = |keys: &[&str]| {
        let rows: Vec<_> = keys
            .iter()
            .map(|&key| {
                Json::object([
                    (
                        "state",
                        Json::from(if key == "waiting" { "queued" } else { key }),
                    ),
                    ("operation_id", "private-id".into()),
                    ("origin", "private@example.org".into()),
                    ("note", "private-message".into()),
                    ("updated_at", Json::Int(123)),
                ])
            })
            .collect();
        let groups = build_groups(&rows, &[], 130.0, &PresenterOptions::default());
        let summary = build_summary(&groups, None, 130.0).unwrap();
        let source = Json::object([("resume", summary)]);
        let result = snapshot(&mut Mobile::new([12; 32]), &source, 130);
        let latest = result.get_path(&["resume", "latest"]).unwrap();
        assert!(!latest.to_compact().unwrap().contains("private"));
        assert_eq!(latest.int_at("updatedAt"), Some(123), "{keys:?}");
        for (key, _) in states {
            let expected = keys.iter().filter(|&&k| k == key).count() as i64;
            assert_eq!(latest.int_at(key), Some(expected), "{keys:?} / {key}");
        }
        latest.str_at("label").unwrap().to_owned()
    };
    for (key, label) in states {
        assert_eq!(project(&[key]), label, "{key}");
    }
    let mut mixed = states.map(|(key, _)| key).to_vec();
    mixed.push("unresolved");
    assert_eq!(project(&mixed), "等待账号");
    assert_eq!(project(&mixed[..7]), "多种状态");
    assert_eq!(project(&["skipped", "delegated"]), "多种状态");
}

#[test]
fn mobile_alias_and_resume_are_projected() {
    let source = Json::parse_bytes(br#"{"accounts":[{"email":"one@host","alias":"Main"},{"email":"two@host","alias":"Cookie=secret"}],"current":"one@host","resume":{"phase":"resuming","done":2,"total":3,"updated_at":123,"title":"secret"}}"#).unwrap();
    let result = snapshot(&mut Mobile::new([12; 32]), &source, 250);
    assert_eq!(
        result.get_path(&["current", "name"]).and_then(Json::as_str),
        Some("Main")
    );
    let latest = result.get_path(&["resume", "latest"]).unwrap();
    assert_eq!(latest.int_at("done"), Some(2));
    assert_eq!(latest.int_at("updatedAt"), Some(123));
    assert!(!result.to_compact().unwrap().contains("secret"));
}

#[test]
fn r6_retained_usage_is_historical() {
    let source=Json::parse(r#"{"current":"a","accounts":[{"email":"a","quota_retained":true,"fetched_at":210,"windows":[{"used":90,"duration_mins":300,"resets_at":800}]}]}"#).unwrap();
    let status = snapshot(&mut Mobile::new([12; 32]), &source, 250);
    let row = status.get("current").unwrap();
    assert_eq!(row.bool_at("stale"), Some(true));
    assert_eq!(row.bool_at("available"), Some(false));
    assert_eq!(row.int_at("collectedAt"), Some(210));
    assert_eq!(row.get("windows").unwrap().as_array().unwrap().len(), 1);
}

#[test]
fn r6_host_instance_separates_same_revision_after_restart() {
    let source = Json::parse(r#"{"accounts":[]}"#).unwrap();
    let mut host = Mobile::new([7; 32]);
    let first = snapshot(&mut host, &source, 250);
    let next = snapshot(&mut host, &source, 251);
    let restart = snapshot(&mut Mobile::new([7; 32]), &source, 250);
    assert_eq!(first.int_at("revision"), restart.int_at("revision"));
    assert_eq!(
        first.str_at("hostInstanceId"),
        next.str_at("hostInstanceId")
    );
    assert_ne!(
        first.str_at("hostInstanceId"),
        restart.str_at("hostInstanceId")
    );
}

#[test]
fn account_names_use_readable_masked_email_prefixes() {
    let source = Json::parse_bytes(
        br#"{"accounts":[{"email":"burners.put@example.invalid"},{"email":"amazlulu@example.invalid","alias":"amazlulu"},{"email":"alpha@example.invalid","alias":"private@example.invalid"}],"current":"burners.put@example.invalid"}"#,
    )
    .unwrap();
    let result = snapshot(&mut Mobile::new([12; 32]), &source, 250);
    let names: Vec<_> = result
        .get("accounts")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row.str_at("name").unwrap())
        .collect();
    assert_eq!(names, ["burners.put...", "amazlulu", "alpha..."]);
    let text = result.to_compact().unwrap();
    assert!(!text.contains("example.invalid"));
    assert!(!text.contains(" 号"));

    let read_only = snapshot_with(&mut Mobile::new([12; 32]), &source, 250, false);
    let readonly_names: Vec<_> = read_only
        .get("accounts")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row.str_at("name").unwrap())
        .collect();
    assert_eq!(
        readonly_names,
        ["burners.put...", "amazlulu...", "alpha..."]
    );
    let text = read_only.to_compact().unwrap();
    assert!(!text.contains("example.invalid"));
    assert!(!text.contains("private"));
}

#[test]
fn r3_web_status_defers_only_after_compacting_candidates() {
    let accounts = (0..256)
        .map(|i| {
            Json::object([
                ("email", format!("person{i}@example.invalid").into()),
                ("alias", format!("{}{:03}", "𠀀".repeat(21), i).into()),
                ("fetched_at", Json::Int(1_798_042_200)),
                ("quota_retained", true.into()),
                (
                    "windows",
                    Json::Array(
                        [300, 10080]
                            .map(|duration| {
                                Json::object([
                                    ("duration_mins", Json::Int(duration)),
                                    ("used", Json::Float(12.3)),
                                    ("resets_at", Json::Int(1_798_046_200)),
                                ])
                            })
                            .into(),
                    ),
                ),
            ])
        })
        .collect();
    let source = Json::object([
        ("current", "person0@example.invalid".into()),
        ("next", "person1@example.invalid".into()),
        ("accounts", Json::Array(accounts)),
    ]);
    let status = snapshot(&mut Mobile::new([7; 32]), &source, 1_798_042_200);
    let reply = status_response(
        &Dispatch {
            mode: Mode::Relay,
            origin: "",
            path: "/v2/status",
            post: false,
            data: &Json::Null,
            secret: None,
            csrf: Some("fixture"),
            peer: "",
            ua: "",
        },
        status,
    );
    assert_eq!(reply.code, 200);
    assert!(reply.body.len() < RELAY_STATUS_LIMIT);
    let page = Json::parse_bytes(&reply.body).unwrap();
    assert_eq!(page.bool_at("accountsDeferred"), Some(true));
    let rows = page.get("accounts").unwrap().as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].str_at("id"), page.str_at("currentId"));
    assert_eq!(rows[1].str_at("id"), page.str_at("nextId"));
    assert!(rows[1].str_at("name").unwrap().ends_with("001"));
}

#[test]
fn web_aliases_fit_large_pools_without_changing_switch_ids() {
    for count in [109, 128] {
        let accounts = (0..count)
            .map(|index| {
                Json::object([
                    ("email", format!("u{index}@test.invalid").into()),
                    (
                        "alias",
                        format!("手机工作账号第{index}组日常科研与论文校阅").into(),
                    ),
                    ("plan", "pro".into()),
                    ("fetched_at", Json::Int(1_798_042_200 - index)),
                    (
                        "windows",
                        Json::Array(
                            [300, 10080]
                                .map(|minutes| {
                                    Json::object([
                                        ("duration_mins", Json::Int(minutes)),
                                        ("used", Json::Float(12.3)),
                                        ("resets_at", Json::Int(1_798_042_200 + minutes * 60)),
                                    ])
                                })
                                .into(),
                        ),
                    ),
                ])
            })
            .collect();
        let source = Json::object([
            ("current", "u0@test.invalid".into()),
            ("accounts", Json::Array(accounts)),
        ]);
        let mut mobile = Mobile::new([7; 32]);
        let status = snapshot(&mut mobile, &source, 1_798_042_200);
        let input = Dispatch {
            mode: Mode::Relay,
            origin: "",
            path: "/v2/status",
            post: false,
            data: &Json::Null,
            secret: None,
            csrf: Some("fixture"),
            peer: "",
            ua: "",
        };
        let mut inline = status.clone();
        compact_list_status(&mut inline);
        assert!(inline.to_bytes().unwrap().len() < 16 * 1024);
        assert_eq!(inline.bool_at("accountsDeferred"), Some(true));
        let native = status_response(
            &Dispatch {
                csrf: None,
                ..input
            },
            status.clone(),
        );
        assert_eq!(native.code, 200);
        assert!(native.body.len() < RELAY_STATUS_LIMIT);
        let native = Json::parse_bytes(&native.body).unwrap();
        for row in native.get("accounts").unwrap().as_array().unwrap() {
            assert!(row.str_at("name").unwrap().starts_with("手机工作"));
        }
        let result = status_response(&input, status.clone());
        assert_eq!(result.code, 200);
        let body = Json::parse_bytes(&result.body).unwrap();
        assert_eq!(body.int_at("revision"), status.int_at("revision"));
        let rows = body.get("accounts").unwrap().as_array().unwrap();
        assert_eq!(rows.len(), count as usize);
        for (index, row) in rows.iter().enumerate() {
            assert_eq!(
                row.str_at("id"),
                Some(mobile.id(&format!("u{index}@test.invalid")).as_str())
            );
            assert_eq!(
                row.str_at("name"),
                Some(format!("手机工作账号第{index}组日常科研与论文校阅").as_str())
            );
            assert_eq!(row.get("windows").unwrap().as_array().unwrap().len(), 2);
        }
    }
}

#[test]
fn unified_catalogue_order_precedes_both_budgets() {
    for long in [false, true] {
        let run = |order: &[isize], variant: bool| {
            let entries = order
                .iter()
                .map(|&n| nx_win::WindowEntry {
                    id: nx_win::WindowId {
                        hwnd: n % 20 + 1000,
                        pid: (n % 10 + 9000) as u32,
                        created_filetime: n as u64 + 1,
                    },
                    title: if long {
                        "界".repeat(96)
                    } else if variant {
                        "dynamic".into()
                    } else {
                        "renamed".into()
                    },
                })
                .collect();
            let (ids, mut rows, _) = catalogue(entries, |id| {
                Some(Identity {
                    app_key: format!("{:032x}", id.created_filetime % 5),
                    aumid: None,
                    exe: None,
                })
            });
            let icons: Vec<_> = ids
                .iter()
                .map(|id| Some(vec![id.created_filetime as u8]))
                .collect();
            let mut list = Json::object([("windows", Json::Array(std::mem::take(&mut rows)))]);
            add_window_details(&mut list, icons, vec![], vec![]);
            list.get("windows")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .zip(ids)
                .map(|(row, id)| {
                    assert_eq!(row.str_at("id"), Some(window_id(id).as_str()));
                    assert_eq!(
                        base64::decode(row.str_at("iconPng").unwrap()).unwrap(),
                        [id.created_filetime as u8]
                    );
                    (
                        row.str_at("appKey").unwrap().to_owned(),
                        id.hwnd,
                        id.pid,
                        id.created_filetime,
                    )
                })
                .collect::<Vec<_>>()
        };
        let mut order: Vec<_> = (1..=73).collect();
        let expected = run(&order, false);
        assert!(expected.windows(2).all(|w| w[0] < w[1]));
        if long {
            assert!((10..48).contains(&expected.len()))
        } else {
            assert_eq!(expected.len(), 48)
        }
        order.reverse();
        assert_eq!(run(&order, true), expected);
        let mut seed = 13u32;
        for _ in 0..16 {
            for i in (1..order.len()).rev() {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                order.swap(i, seed as usize % (i + 1));
            }
            assert_eq!(run(&order, true), expected);
        }
    }
}

#[test]
fn repeated_tray_label_retains_hd_pull_when_preview_does_not_fit() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut art = ArtCache {
        upgrades: Some(rx),
        ..Default::default()
    };
    tx.send(BTreeMap::from([(
        "Example Example".into(),
        vec![sample_png(128, 5000)],
    )]))
    .unwrap();
    let mut list = object();
    art.tray(
        &mut list,
        vec![Json::object([
            ("name", "Example Example".into()),
            ("label", "Example".into()),
        ])],
    );
    let row = &list.get("trayApps").unwrap().as_array().unwrap()[0];
    assert_eq!(row.str_at("name"), Some("Example"));
    assert!(row.str_at("iconDataUrl").is_none());
    let chunk = art
        .chunk(&Json::object([
            ("artId", row.get("artId").unwrap().clone()),
            ("revision", row.get("artRevision").unwrap().clone()),
            ("offset", 0.into()),
        ]))
        .unwrap();
    assert_eq!(
        png_edge(&base64::decode(chunk.str_at("data").unwrap()).unwrap()),
        Some(128)
    );
}

#[test]
fn unified_tray_pending_and_32px_pull() {
    for window_pending in [false, true] {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut art = ArtCache {
            upgrades: Some(rx),
            ..Default::default()
        };
        let mut list = Json::object([("iconsPending", window_pending.into())]);
        art.tray(
            &mut list,
            vec![
                Json::object([("name", "late".into())]),
                Json::object([("name", "shown".into()), ("iconDataUrl", "ready".into())]),
            ],
        );
        assert_eq!(list.bool_at("iconsPending"), Some(true));
        let row = &list.get("trayApps").unwrap().as_array().unwrap()[0];
        let request = Json::object([
            ("artId", row.get("artId").unwrap().clone()),
            ("revision", row.get("artRevision").unwrap().clone()),
            ("offset", 0.into()),
        ]);
        tx.send(BTreeMap::from([("late".into(), vec![sample_png(32, 150)])]))
            .unwrap();
        let chunk = art.chunk(&request).unwrap();
        assert_eq!(
            png_edge(&base64::decode(chunk.str_at("data").unwrap()).unwrap()),
            Some(32)
        );
        art.finish_tray(&mut list);
        assert_eq!(list.bool_at("iconsPending"), Some(true));
        art.inline_first(list.get_mut("trayApps").unwrap().as_array_mut().unwrap());
        art.finish_tray(&mut list);
        assert_eq!(list.bool_at("iconsPending"), Some(window_pending));
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let mut art = ArtCache {
        upgrades: Some(rx),
        ..Default::default()
    };
    let mut list = object();
    art.tray(&mut list, vec![Json::object([("name", "late".into())])]);
    list.get_mut("trayApps").unwrap().as_array_mut().unwrap()[0].remove("artRevision");
    art.finish_tray(&mut list);
    assert_eq!(list.bool_at("iconsPending"), Some(false));
    drop(tx);
}
