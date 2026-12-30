//! Embedded WebView2 host contract and security policy.
//!
//! The desktop panel is served only from the synthetic origin
//! `https://panel.invalid/`. Navigation, subframes, popups, downloads,
//! permissions and remote resources are denied by default. The
//! `window.pywebview.api` adapter is injected only into the main-frame desktop
//! document, never into mobile assets. The native host itself is abstracted
//! behind [`WebViewHost`]; when the WebView2 SDK static loader/headers are not
//! present the dynamic loader reports an explicit `webview2_unavailable`
//! error instead of downloading anything or faking a runtime.

use crate::assets;
use crate::bridge::{self, Bridge, BRIDGE_ADAPTER_MARKER, MAX_REQUEST_BYTES};
use crate::panel_focus::BlurLeases;
use crate::service::{Service, SwitchNotice, SwitchNoticeSink};
use nx_vault::json::Json;
use std::fmt;
use std::path::PathBuf;
#[cfg(windows)]
mod backdrop;
#[cfg(windows)]
mod com;
#[cfg(windows)]
pub(crate) use com::Apartment;
#[cfg(windows)]
mod corners;
#[cfg(windows)]
mod material;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod window;

#[cfg(all(windows, not(any(debug_assertions, test, nx_static_webview))))]
compile_error!("Set NX_WEBVIEW2_LIB for the Windows release build");

pub const SYNTHETIC_ORIGIN: &str = "https://panel.invalid";
pub const SYNTHETIC_URL: &str = "https://panel.invalid/";
pub const WEBVIEW2_LOADER_DLL: &str = "WebView2Loader.dll";
pub const WEBVIEW2_ENVIRONMENT_ENTRY: &str = "CreateCoreWebView2EnvironmentWithOptions";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebViewError {
    pub code: &'static str,
    pub detail: String,
}

impl WebViewError {
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }

    pub fn webview2_unavailable(detail: impl Into<String>) -> Self {
        Self::new("webview2_unavailable", detail)
    }

    pub fn invalid_config(detail: impl Into<String>) -> Self {
        Self::new("invalid_config", detail)
    }
}

impl fmt::Display for WebViewError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for WebViewError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebViewConfig {
    pub title: String,
    pub width: i32,
    pub height: i32,
    pub min_width: i32,
    pub min_height: i32,
    pub hidden: bool,
    pub private_mode: bool,
    pub debug: bool,
    pub frameless: bool,
    pub shadow: bool,
    pub resizable: bool,
    pub topmost: bool,
    pub transparent: bool,
    pub easy_drag: bool,
    pub background_color: String,
    pub origin: String,
}

impl Default for WebViewConfig {
    fn default() -> Self {
        Self {
            title: "nx".to_owned(),
            width: 312,
            height: 458,
            min_width: 300,
            min_height: 96,
            hidden: true,
            private_mode: true,
            debug: false,
            frameless: true,
            shadow: false,
            resizable: false,
            topmost: true,
            transparent: false,
            easy_drag: false,
            background_color: "#ffffff".to_owned(),
            origin: SYNTHETIC_ORIGIN.to_owned(),
        }
    }
}

pub fn validate_webview_config(config: &WebViewConfig) -> Result<(), WebViewError> {
    if config.origin != SYNTHETIC_ORIGIN {
        return Err(WebViewError::invalid_config(
            "webview origin must be the synthetic panel origin",
        ));
    }
    if config.debug {
        return Err(WebViewError::invalid_config("debug mode is disabled"));
    }
    if !config.private_mode {
        return Err(WebViewError::invalid_config("private mode is required"));
    }
    if config.transparent || config.easy_drag || config.resizable || config.shadow {
        return Err(WebViewError::invalid_config(
            "panel window must be opaque, fixed-size, frameless and non-draggable",
        ));
    }
    if config.width < config.min_width || config.height < config.min_height {
        return Err(WebViewError::invalid_config(
            "panel size is below the minimum size",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentKind {
    Desktop,
    Mobile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedDocument {
    pub kind: DocumentKind,
    pub url: String,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

/// Native WebView host boundary. Real Win32/WebView2 COM work lives behind
/// this trait; tests and policy checks use a recording host.
pub trait WebViewHost {
    #[cfg(windows)]
    fn poll_panel(&self, _media: &crate::remote_media_channel::MediaChannels) {}
    fn wake_window(&self) -> isize {
        0
    }
    fn display_generation(&self) -> u64 {
        0
    }
    fn switch_in_progress(&self) -> bool {
        false
    }
    fn dependency_missing(&self) -> bool {
        false
    }
    fn show_dependency_error(&mut self) {}
    fn activate(&mut self, leases: BlurLeases) {
        self.set_blur_leases(leases);
    }
    fn set_blur_leases(&mut self, _leases: BlurLeases) {}

    fn panel_visible(&self) -> Option<bool> {
        None
    }

    fn switch_notice_sink(&self) -> Option<SwitchNoticeSink> {
        None
    }

    fn switch_notice(&self, id: Option<&str>, notice: SwitchNotice) {
        if let Some(sink) = self.switch_notice_sink() {
            sink(id, notice);
        }
    }

    fn notify(&mut self, _message: &str) -> bool {
        false
    }
    fn create(&mut self, config: &WebViewConfig) -> Result<(), WebViewError>;
    fn load(&mut self, generation: u64, document: &HostedDocument) -> Result<(), WebViewError>;
    fn run_script(&mut self, script: &str) -> Result<(), WebViewError>;
    fn destroy(&mut self) -> Result<(), WebViewError>;

    fn supports_panel_recovery(&self) -> bool {
        true
    }
    fn isolate_panel(&mut self) {
        let _ = self.destroy();
    }
    fn rebuild_panel(&mut self, config: &WebViewConfig) -> Result<bool, WebViewError> {
        self.create(config)?;
        Ok(true)
    }
    fn retry_requested(&self) -> bool {
        false
    }
    fn take_message(&mut self) -> Option<(IncomingWebMessage, u64)> {
        None
    }
    fn reply(&mut self, _reply: &PanelReply) -> Result<(), WebViewError> {
        Ok(())
    }
    fn needs_handshake(&self) -> bool {
        false
    }

    /// Advance the native window message loop once. Returning `false` means
    /// the loop has exited. Hosts without a loop keep the default.
    fn pump(&mut self) -> Result<bool, WebViewError> {
        Ok(false)
    }

    fn pump_with_remote(&mut self, _connected: &dyn Fn() -> bool) -> Result<bool, WebViewError> {
        self.pump()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedResponse {
    pub kind: DocumentKind,
    pub url: String,
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceKind {
    Document,
    Script,
    Stylesheet,
    Image,
    Font,
    Fetch,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceRequest {
    pub url: String,
    pub kind: ResourceKind,
    pub is_main_frame: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceDecision {
    ServeDesktop,
    Deny(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavigationAttempt {
    MainFrame { url: String },
    Subframe { url: String },
    NewWindow { url: String },
    Download { url: String },
    Permission { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecurityDecision {
    AllowDesktopDocument,
    Deny(&'static str),
}

/// Strict synthetic URL parser: only `https://panel.invalid/` (and its
/// `/index.html` entry) is accepted. Userinfo, ports, other hosts, queries,
/// fragments, backslashes and control characters are rejected.
fn synthetic_path(url: &str) -> Option<&str> {
    if url.is_empty()
        || url
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte == b' ' || byte == b'\\')
    {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    if !authority.eq_ignore_ascii_case("panel.invalid") {
        return None;
    }
    if path.contains('?') || path.contains('#') {
        return None;
    }
    Some(path)
}

fn is_desktop_path(path: &str) -> bool {
    matches!(path, "/" | "/index.html")
}

pub fn evaluate_resource_request(request: &ResourceRequest) -> ResourceDecision {
    if !request.is_main_frame {
        return ResourceDecision::Deny("subframe_rejected");
    }
    let Some(path) = synthetic_path(&request.url) else {
        return ResourceDecision::Deny(if matches!(request.kind, ResourceKind::Document) {
            "external_navigation_rejected"
        } else {
            "remote_resource_rejected"
        });
    };
    if !matches!(request.kind, ResourceKind::Document) {
        return ResourceDecision::Deny("remote_resource_rejected");
    }
    if !is_desktop_path(path) {
        return ResourceDecision::Deny("not_found");
    }
    ResourceDecision::ServeDesktop
}

pub fn evaluate_navigation(attempt: &NavigationAttempt) -> SecurityDecision {
    match attempt {
        NavigationAttempt::MainFrame { url } => match synthetic_path(url) {
            Some(path) if is_desktop_path(path) => SecurityDecision::AllowDesktopDocument,
            _ => SecurityDecision::Deny("external_navigation_rejected"),
        },
        NavigationAttempt::Subframe { .. } => SecurityDecision::Deny("subframe_rejected"),
        NavigationAttempt::NewWindow { .. } => SecurityDecision::Deny("popup_rejected"),
        NavigationAttempt::Download { .. } => SecurityDecision::Deny("download_rejected"),
        NavigationAttempt::Permission { .. } => SecurityDecision::Deny("permission_rejected"),
    }
}

/// Inject the Promise adapter only into the trusted desktop document.
pub fn inject_bridge_adapter(html: &str) -> String {
    if html.contains(BRIDGE_ADAPTER_MARKER) {
        return html.to_owned();
    }
    let block = format!(
        "<script>{}</script><script>{}</script>",
        include_str!("../../../../src/ui/vendor/jsQR.js"),
        bridge::bridge_adapter_js()
    );
    match html.find("</head>") {
        Some(index) => {
            let mut output = String::with_capacity(html.len() + block.len());
            output.push_str(&html[..index]);
            output.push_str(&block);
            output.push_str(&html[index..]);
            output
        }
        None => format!("{block}{html}"),
    }
}

pub fn desktop_response(setup: Option<&Json>) -> HostedResponse {
    let base = match setup {
        Some(setup) => assets::desktop_html_with_setup(setup),
        None => assets::desktop_html().to_owned(),
    };
    let html = inject_bridge_adapter(&base);
    HostedResponse {
        kind: DocumentKind::Desktop,
        url: SYNTHETIC_URL.to_owned(),
        status: 200,
        content_type: "text/html; charset=utf-8",
        body: html.into_bytes(),
    }
}

fn mobile_content_type(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// Embedded mobile asset response. Mobile HTML/JS never receives the desktop
/// bridge adapter and is never served from the synthetic desktop origin.
pub fn mobile_response(name: &str) -> Option<HostedResponse> {
    let asset = assets::mobile_asset(name)?;
    Some(HostedResponse {
        kind: DocumentKind::Mobile,
        url: format!("/remote-mobile/{name}"),
        status: 200,
        content_type: mobile_content_type(name),
        body: asset.bytes.to_vec(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingWebMessage {
    pub origin: String,
    pub is_main_frame: bool,
    pub document_kind: DocumentKind,
    pub navigation_generation: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebMessageReply {
    pub bytes: Vec<u8>,
}

impl WebMessageReply {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }

    pub fn json(&self) -> Option<Json> {
        Json::parse(&self.text()).ok()
    }

    pub fn error_code(&self) -> Option<String> {
        self.json()?
            .get("error")?
            .get("code")?
            .as_str()
            .map(str::to_owned)
    }
}

fn error_envelope(code: &str, message: &str) -> Vec<u8> {
    Json::object([
        ("id", Json::Null),
        (
            "error",
            Json::object([("code", Json::from(code)), ("message", Json::from(message))]),
        ),
    ])
    .to_compact()
    .unwrap_or_else(|_| "{\"id\":null,\"error\":{\"code\":\"host_error\"}}".to_owned())
    .into_bytes()
}

pub fn bridge_destroy_script() -> String {
    "(function(){try{if(typeof window.__nxBridgeDestroy==='function'){window.__nxBridgeDestroy();}else{window.dispatchEvent(new Event('pagehide'));}}catch(_){}})();".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestroyReport {
    pub already_destroyed: bool,
    pub rejected_promises: Vec<String>,
    pub destroy_script_ran: bool,
    pub host_destroyed: bool,
}

/// Runtime controller wiring the policy, bridge and native host together.
pub struct WebViewRuntime<H: WebViewHost> {
    host: H,
    // Only policy fixtures and the pre-commit health probe use an inline bridge.
    bridge: Option<Bridge>,
    resident: Option<Resident>,
    restart: Option<PathBuf>,
    generation: u64,
    document: Option<DocumentKind>,
    host_created: bool,
    created_config: Option<WebViewConfig>,
    destroyed: bool,
    pending_promises: Vec<String>,
}

#[derive(Default)]
struct PanelState {
    degraded: bool,
    missing: bool,
    repairs: u8,
    handshake: Option<std::time::Instant>,
}

use std::sync::{
    atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant};

/// Only owned messages cross the STA boundary. The service and all of its
/// non-Send ports are constructed and shut down on the same worker.
enum Command {
    #[cfg(all(test, windows))]
    SlowSwitch(mpsc::Sender<()>),
    #[cfg(windows)]
    Ready,
    Request(IncomingWebMessage, u64),
    Visibility(bool),
    Navigate,
    #[cfg(windows)]
    Environment(Option<bool>, bool),
}

pub struct PanelReply {
    message: WebMessageReply,
    view: Option<crate::shell::PanelView>,
    appearance: Option<(bool, bool)>,
    delivered: bool,
    hide: bool,
}

impl PanelReply {
    fn new(message: WebMessageReply, response: &Json, method: &str, service: &Service) -> Self {
        let result = response.get("result");
        let ok = result.and_then(|r| r.bool_at("ok")) == Some(true);
        let (theme, material) = service.appearance();
        Self {
            message,
            view: crate::shell::PanelView::parse(service.view()),
            appearance: (method == "native_appearance" && ok)
                .then_some((theme == "dark", material == "glass")),
            delivered: method == "get_data"
                && result.and_then(|r| r.get("accounts")?.as_array()).is_some(),
            hide: method == "hide"
                && ok
                && result.and_then(|r| r.bool_at("applied")) != Some(false),
        }
    }
}

enum Event {
    Reply(u64, u64, PanelReply),
    Switch(u64, Option<String>, SwitchNotice),
    Balloon(String, mpsc::Sender<bool>),
    Quit,
}

#[derive(Default)]
struct Shared {
    hwnd: AtomicIsize,
    connected: AtomicBool,
    generation: AtomicU64,
    display: AtomicU64,
    #[cfg(windows)]
    media: std::sync::Mutex<Option<crate::remote_media_channel::MediaChannels>>,
}

#[derive(Clone)]
struct Events(mpsc::Sender<Event>, Arc<Shared>);
impl Events {
    fn notify(&self, message: &str) -> bool {
        let (tx, rx) = mpsc::channel();
        self.post(Event::Balloon(message.into(), tx));
        rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
    }

    fn post(&self, event: Event) {
        if self.0.send(event).is_ok() {
            #[cfg(windows)]
            window::wake(self.1.hwnd.load(Ordering::Acquire));
        }
    }
}

struct Resident {
    commands: mpsc::Sender<Command>,
    events: mpsc::Receiver<Event>,
    shared: Arc<Shared>,
    setup: Option<Json>,
    visible: Option<bool>,
    in_flight: usize,
}

fn business_loop(
    mut bridge: Bridge,
    commands: mpsc::Receiver<Command>,
    events: Events,
) -> (bool, Option<PathBuf>) {
    let sink = events.clone();
    bridge
        .service_mut()
        .set_switch_notice_sink(Some(Arc::new(move |id, notice| {
            sink.post(Event::Switch(
                sink.1.generation.load(Ordering::Acquire),
                id.map(str::to_owned),
                notice,
            ));
        })));
    let mut deadline = Instant::now();
    let mut uninstall_check = deadline;
    let leases = bridge.service().blur_leases().clone();
    while events.1.generation.load(Ordering::Acquire) != 0
        && !leases.session_ended()
        && !bridge.service().is_quitting()
    {
        if Instant::now() >= deadline {
            let service = bridge.service_mut();
            #[cfg(windows)]
            {
                if let Some(id) = window::take_hotkey() {
                    service.handle_hotkey(id);
                }
                if crate::service::take_network_change() {
                    service.mobile_environment_changed();
                    service.quota_environment(None, true, false);
                }
            }
            if Instant::now() >= uninstall_check {
                if service.poll_uninstall().is_err() {
                    events.notify("卸载未能开始，请完成当前操作后重试。");
                }
                if service.is_quitting() {
                    break;
                }
                uninstall_check = Instant::now() + Duration::from_millis(500);
            }
            service.poll_updates();
            service.poll_agents();
            service.poll_bot_resume();
            service.poll_mobile();
            #[cfg(windows)]
            if let Ok(mut slot) = events.1.media.try_lock() {
                *slot = service.panel_media();
            }
            events
                .1
                .connected
                .store(service.remote_connected(), Ordering::Release);
            if leases.session_ended() {
                break;
            }
            service.deliver_notice(|message| events.notify(message));
            deadline = Instant::now() + Duration::from_millis(12);
            if service.is_quitting() {
                break;
            }
        }
        match commands.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            _ if leases.session_ended() => break,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
            #[cfg(all(test, windows))]
            Ok(Command::SlowSwitch(started)) => {
                let _lease = bridge
                    .service()
                    .blur_leases()
                    .acquire(crate::panel_focus::BlurReason::Switch);
                started.send(()).unwrap();
                std::thread::sleep(Duration::from_secs(5));
            }
            #[cfg(windows)]
            Ok(Command::Ready) => bridge.service().register_installation(),
            Ok(Command::Visibility(visible)) => {
                bridge.service_mut().set_panel_focus_visible(visible)
            }
            Ok(Command::Navigate) => {
                bridge.begin_navigation();
            }
            #[cfg(windows)]
            Ok(Command::Environment(power, opened)) => {
                if power == Some(true) {
                    bridge.service_mut().mobile_environment_changed();
                }
                bridge.service_mut().quota_environment(power, false, opened);
            }
            Ok(Command::Request(request, display)) => {
                let generation = request.navigation_generation;
                if generation != events.1.generation.load(Ordering::Acquire) {
                    continue;
                }
                let payload = Json::parse_bytes(&request.payload).ok();
                let method = payload
                    .as_ref()
                    .and_then(|v| v.str_at("method"))
                    .unwrap_or_default();
                let stale = display != events.1.display.load(Ordering::Acquire);
                let response = match payload.as_ref() {
                    Some(v) if stale && matches!(method, "hide" | "set_panel_focus_guard") => {
                        Json::object([
                            ("id", v.get("id").cloned().unwrap_or(Json::Null)),
                            (
                                "result",
                                Json::object([("ok", true.into()), ("applied", false.into())]),
                            ),
                        ])
                    }
                    Some(v) => bridge.dispatch_value(generation, v),
                    None => bridge.dispatch_str(generation, ""),
                };
                let message = WebMessageReply {
                    bytes: response
                        .to_compact()
                        .map(String::into_bytes)
                        .unwrap_or_else(|_| {
                            error_envelope("serialization_failed", "bridge reply failed")
                        }),
                };
                events.post(Event::Reply(
                    generation,
                    display,
                    PanelReply::new(message, &response, method, bridge.service()),
                ));
            }
        }
    }
    events.post(Event::Quit);
    let service = bridge.service_mut();
    (service.shutdown(), service.restart_path())
}

impl Resident {
    fn sync<H: WebViewHost>(
        &mut self,
        host: &mut H,
        generation: u64,
        degraded: bool,
    ) -> Result<bool, WebViewError> {
        let display = host.display_generation();
        self.shared.display.store(display, Ordering::Release);
        self.shared
            .hwnd
            .store(host.wake_window(), Ordering::Release);
        let visible = host.panel_visible();
        if self.visible != visible {
            self.visible = visible;
            let _ = self
                .commands
                .send(Command::Visibility(self.visible.unwrap_or(false)));
        }
        #[cfg(windows)]
        {
            let (power, opened) = window::quota_environment();
            if power.is_some() || opened {
                let _ = self.commands.send(Command::Environment(power, opened));
            }
            let media = self.shared.media.try_lock().ok().and_then(|m| m.clone());
            if !degraded {
                if let Some(media) = media {
                    host.poll_panel(&media);
                }
            }
        }
        let start = Instant::now();
        for _ in 0..32 {
            match self.events.try_recv() {
                Ok(Event::Reply(nav, epoch, mut reply)) if !degraded && nav == generation => {
                    self.in_flight = self.in_flight.saturating_sub(1);
                    if epoch != host.display_generation() {
                        reply.hide = false;
                    }
                    host.reply(&reply)?;
                }
                Ok(Event::Switch(nav, id, notice)) if !degraded && nav == generation => {
                    host.switch_notice(id.as_deref(), notice);
                }
                Ok(Event::Balloon(text, ack)) => {
                    let _ = ack.send(host.notify(&text));
                }
                Ok(Event::Quit) | Err(mpsc::TryRecvError::Disconnected) => return Ok(false),
                Err(mpsc::TryRecvError::Empty) => break,
                _ => {}
            }
            if start.elapsed() >= Duration::from_millis(3) {
                break;
            }
        }
        while !degraded && self.in_flight < 32 && start.elapsed() < Duration::from_millis(3) {
            let Some((request, epoch)) = host.take_message() else {
                break;
            };
            if request.is_main_frame
                && request.origin == SYNTHETIC_ORIGIN
                && request.document_kind == DocumentKind::Desktop
                && request.navigation_generation == generation
                && request.payload.len() <= MAX_REQUEST_BYTES
            {
                if self
                    .commands
                    .send(Command::Request(request, epoch))
                    .is_err()
                {
                    return Ok(false);
                }
                self.in_flight += 1;
            }
        }
        Ok(true)
    }
}

impl<H: WebViewHost> WebViewRuntime<H> {
    #[cfg(test)]
    fn deliver(&mut self) -> Result<(), WebViewError> {
        self.deliver_mode(false)
    }
    fn deliver_mode(&mut self, health: bool) -> Result<(), WebViewError> {
        if let Some(visible) = self.host.panel_visible() {
            self.bridge
                .as_mut()
                .unwrap()
                .service_mut()
                .set_panel_focus_visible(visible);
        }
        for _ in 0..32 {
            let Some((request, _)) = self.host.take_message() else {
                break;
            };
            let payload = Json::parse_bytes(&request.payload).ok();
            let method = payload
                .as_ref()
                .and_then(|v| v.str_at("method"))
                .unwrap_or_default();
            if health && !matches!(method, "get_data" | "native_appearance") {
                continue;
            }
            let reply = self.dispatch_web_message(&request);
            let response = reply.json().unwrap_or(Json::Null);
            self.host.reply(&PanelReply::new(
                reply,
                &response,
                method,
                self.bridge.as_ref().unwrap().service(),
            ))?;
        }
        Ok(())
    }
    pub fn start_for_cli(
        &mut self,
        config: &WebViewConfig,
        activate: impl FnOnce() -> Result<Service, String> + Send,
        acknowledge: Option<impl FnOnce(&mut H) -> std::io::Result<()>>,
    ) -> Result<i32, WebViewError> {
        self.run_shell(config, None, activate, acknowledge)
    }

    fn begin_panel(
        &mut self,
        config: &WebViewConfig,
        health: bool,
    ) -> Result<PanelState, WebViewError> {
        let mut state = PanelState::default();
        if let Err(error) = self.create(config).and_then(|_| self.load_panel(health)) {
            self.isolate_panel(&mut state, error)?;
            if state.missing && !config.hidden {
                self.host.show_dependency_error();
            }
        }
        Ok(state)
    }

    fn load_panel(&mut self, health: bool) -> Result<(), WebViewError> {
        let setup = if health {
            None
        } else {
            self.resident.as_ref().and_then(|r| r.setup.clone())
        };
        self.navigate_desktop(setup.as_ref())?;
        Ok(())
    }

    fn isolate_panel(
        &mut self,
        state: &mut PanelState,
        error: WebViewError,
    ) -> Result<(), WebViewError> {
        if !self.host.supports_panel_recovery()
            || !matches!(
                error.code,
                "webview2_host" | "webview2_unavailable" | "bridge_timeout"
            )
        {
            return Err(error);
        }
        if state.degraded {
            state.repairs = (state.repairs + 1).min(2);
        }
        state.degraded = true;
        state.missing = self.host.dependency_missing();
        state.handshake = None;
        if let Some(live) = &mut self.resident {
            let _ = live.commands.send(Command::Visibility(false));
            live.visible = Some(false);
        } else if let Some(bridge) = &mut self.bridge {
            bridge.service_mut().set_panel_focus_visible(false);
            bridge.service_mut().set_switch_notice_sink(None);
        }
        self.pending_promises.clear();
        self.next_generation();
        self.document = None;
        self.host.isolate_panel();
        Ok(())
    }

    // The initial handshake, update probe and resident service use one fault
    // boundary. The native shell remains pumpable even without a renderer.
    fn pump_panel(
        &mut self,
        state: &mut PanelState,
        config: &WebViewConfig,
        health: bool,
    ) -> Result<bool, WebViewError> {
        let step = (|| {
            if !self.host.pump_with_remote(&|| {
                self.resident
                    .as_ref()
                    .is_some_and(|r| r.shared.connected.load(Ordering::Acquire))
            })? {
                return Ok(false);
            }
            if let Some(live) = &mut self.resident {
                if !live.sync(&mut self.host, self.generation, state.degraded)? {
                    return Ok(false);
                }
            }
            if state.missing {
                return Ok(true);
            }
            if state.degraded {
                if state.repairs >= 2 && self.host.retry_requested() {
                    state.repairs = 0;
                }
                if state.repairs < 2 && self.host.rebuild_panel(config)? {
                    state.repairs += 1;
                    state.degraded = false;
                    self.host_created = true;
                    self.created_config = Some(config.clone());
                    self.load_panel(health)?;
                }
            } else {
                if health {
                    self.deliver_mode(true)?;
                }
                if !self.host.needs_handshake() {
                    state.repairs = 0;
                    state.handshake = None;
                } else if self.resident.is_some() && self.host.switch_in_progress() {
                    // A long transaction can delay get_data independently of renderer health.
                    state.handshake = None;
                } else if state
                    .handshake
                    .get_or_insert_with(std::time::Instant::now)
                    .elapsed()
                    .as_secs()
                    >= 15
                {
                    return Err(WebViewError::new(
                        "bridge_timeout",
                        "Panel handshake timed out",
                    ));
                }
            }
            Ok(true)
        })();
        match step {
            Ok(running) => Ok(running),
            Err(error) => {
                self.isolate_panel(state, error)?;
                Ok(true)
            }
        }
    }

    fn run_shell(
        &mut self,
        config: &WebViewConfig,
        initial: Option<PanelState>,
        activate: impl FnOnce() -> Result<Service, String> + Send,
        mut acknowledge: Option<impl FnOnce(&mut H) -> std::io::Result<()>>,
    ) -> Result<i32, WebViewError> {
        std::thread::scope(|scope| {
            let (commands, rx) = mpsc::channel();
            let (tx, events) = mpsc::channel();
            let (ready, startup) = mpsc::channel();
            let shared = Arc::new(Shared::default());
            // Also cancel the scoped worker if the UI unwinds while owning the sender.
            struct Stop(Arc<Shared>);
            impl Drop for Stop {
                fn drop(&mut self) {
                    self.0.generation.store(0, Ordering::Release);
                }
            }
            let stop = Stop(shared.clone());
            #[cfg(windows)]
            let (cleaned, cleanup) = mpsc::channel();
            let sender = Events(tx, shared.clone());
            let generation = self.generation;
            shared.generation.store(generation, Ordering::Release);
            let worker = std::thread::Builder::new()
                .name("nx-service".into())
                .spawn_scoped(scope, move || {
                    let service = match activate() {
                        Ok(service) => service,
                        Err(error) => {
                            let _ = ready.send(Err(error));
                            return (false, None);
                        }
                    };
                    let mut bridge = Bridge::new(service);
                    while bridge.navigation_generation() != generation {
                        bridge.begin_navigation();
                    }
                    let _ = ready.send(Ok((
                        bridge.service().blur_leases().clone(),
                        bridge.service().setup_data(),
                    )));
                    let result = business_loop(bridge, rx, sender);
                    #[cfg(windows)]
                    let _ = cleaned.send(());
                    result
                })
                .map_err(|e| WebViewError::new("activation_failed", e.to_string()))?;
            let (leases, setup) = startup
                .recv()
                .map_err(|_| WebViewError::new("activation_failed", "service stopped"))?
                .map_err(|e| WebViewError::new("activation_failed", e))?;
            #[cfg(windows)]
            let _cleanup = window::watch_cleanup(cleanup);
            self.bridge.take();
            if initial.is_some() {
                self.host.activate(leases);
            } else {
                self.host.set_blur_leases(leases);
            }
            self.resident = Some(Resident {
                commands,
                events,
                shared,
                setup,
                visible: None,
                in_flight: 0,
            });
            let outcome = (|| {
                let mut state = match initial {
                    Some(state) => state,
                    None => self.begin_panel(config, false)?,
                };
                let mut ready = false;
                loop {
                    if !ready && !state.degraded && !self.host.needs_handshake() {
                        if let Some(ack) = acknowledge.take() {
                            ack(self.host_mut()).map_err(|e| {
                                WebViewError::new("update_ack_failed", e.to_string())
                            })?;
                        }
                        #[cfg(windows)]
                        let _ = self
                            .resident
                            .as_ref()
                            .unwrap()
                            .commands
                            .send(Command::Ready);
                        ready = true;
                    }
                    if !self.pump_panel(&mut state, config, false)? {
                        break;
                    }
                }
                Ok(())
            })();
            drop(stop);
            self.resident.take();
            let (clean, restart) = worker
                .join()
                .map_err(|_| WebViewError::new("service_failed", "service stopped"))?;
            self.restart = restart;
            self.destroy();
            outcome.map(|()| i32::from(!clean))
        })
    }

    pub fn new(host: H, service: Service) -> Self {
        Self {
            bridge: Some(Bridge::new(service)),
            ..Self::shell(host)
        }
    }

    pub fn shell(host: H) -> Self {
        Self {
            host,
            bridge: None,
            resident: None,
            restart: None,
            generation: 1,
            document: None,
            host_created: false,
            created_config: None,
            destroyed: false,
            pending_promises: Vec::new(),
        }
    }

    pub fn host(&self) -> &H {
        &self.host
    }

    pub fn restart_path(&self) -> Option<std::path::PathBuf> {
        self.restart.clone()
    }
    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn document(&self) -> Option<DocumentKind> {
        self.document
    }

    pub fn is_destroyed(&self) -> bool {
        self.destroyed
    }

    pub fn created_config(&self) -> Option<&WebViewConfig> {
        self.created_config.as_ref()
    }

    pub fn pending_promises(&self) -> &[String] {
        &self.pending_promises
    }

    pub fn create(&mut self, config: &WebViewConfig) -> Result<(), WebViewError> {
        if self.destroyed {
            return Err(WebViewError::new(
                "bridge_destroyed",
                "webview host was destroyed",
            ));
        }
        validate_webview_config(config)?;
        if let Some(bridge) = &self.bridge {
            self.host
                .set_blur_leases(bridge.service().blur_leases().clone());
        }
        self.host.create(config)?;
        if let Some(bridge) = &mut self.bridge {
            bridge
                .service_mut()
                .set_switch_notice_sink(self.host.switch_notice_sink());
        }
        self.created_config = Some(config.clone());
        self.host_created = true;
        Ok(())
    }

    fn next_generation(&mut self) -> u64 {
        if let Some(live) = &mut self.resident {
            self.generation = self.generation.wrapping_add(1);
            live.shared
                .generation
                .store(self.generation, Ordering::Release);
            live.in_flight = 0;
            let _ = live.commands.send(Command::Navigate);
        } else {
            self.generation = self
                .bridge
                .as_mut()
                .map_or(self.generation.wrapping_add(1), Bridge::begin_navigation);
        }
        self.generation
    }

    pub fn navigate_desktop(
        &mut self,
        setup: Option<&Json>,
    ) -> Result<HostedResponse, WebViewError> {
        if self.destroyed {
            return Err(WebViewError::new(
                "bridge_destroyed",
                "webview host was destroyed",
            ));
        }
        let generation = self.next_generation();
        let response = desktop_response(setup);
        let document = HostedDocument {
            kind: DocumentKind::Desktop,
            url: response.url.clone(),
            content_type: response.content_type,
            body: response.body.clone(),
        };
        self.host.load(generation, &document)?;
        self.document = Some(DocumentKind::Desktop);
        Ok(response)
    }

    pub fn load_mobile(&mut self, name: &str) -> Result<HostedResponse, WebViewError> {
        if self.destroyed {
            return Err(WebViewError::new(
                "bridge_destroyed",
                "webview host was destroyed",
            ));
        }
        let response = mobile_response(name)
            .ok_or_else(|| WebViewError::new("asset_not_found", "mobile asset not found"))?;
        let generation = self.next_generation();
        let document = HostedDocument {
            kind: DocumentKind::Mobile,
            url: response.url.clone(),
            content_type: response.content_type,
            body: response.body.clone(),
        };
        self.host.load(generation, &document)?;
        self.document = Some(DocumentKind::Mobile);
        Ok(response)
    }

    pub fn serve_resource(&self, request: &ResourceRequest) -> ResourceDecision {
        evaluate_resource_request(request)
    }

    pub fn handle_navigation(&mut self, attempt: &NavigationAttempt) -> SecurityDecision {
        let decision = evaluate_navigation(attempt);
        if matches!(decision, SecurityDecision::AllowDesktopDocument) {
            if let Err(error) = self.navigate_desktop(None) {
                if error.code == "bridge_destroyed" {
                    return SecurityDecision::Deny("bridge_destroyed");
                }
                return SecurityDecision::Deny("navigation_failed");
            }
        }
        decision
    }

    pub fn dispatch_web_message(&mut self, message: &IncomingWebMessage) -> WebMessageReply {
        if self.destroyed {
            return WebMessageReply {
                bytes: error_envelope("bridge_destroyed", "webview host was destroyed"),
            };
        }
        if !message.is_main_frame {
            return WebMessageReply {
                bytes: error_envelope("subframe_rejected", "web messages require the main frame"),
            };
        }
        if message.origin != SYNTHETIC_ORIGIN {
            return WebMessageReply {
                bytes: error_envelope("origin_rejected", "web message origin is not trusted"),
            };
        }
        if message.document_kind != DocumentKind::Desktop
            || self.document != Some(DocumentKind::Desktop)
        {
            return WebMessageReply {
                bytes: error_envelope(
                    "wrong_document",
                    "bridge is only available to the desktop panel",
                ),
            };
        }
        let Some(bridge) = &mut self.bridge else {
            return WebMessageReply {
                bytes: error_envelope("bridge_unavailable", "bridge runs on service thread"),
            };
        };
        if message.navigation_generation != self.generation
            || message.navigation_generation != bridge.navigation_generation()
        {
            return WebMessageReply {
                bytes: error_envelope(
                    "stale_navigation",
                    "web message belongs to a stale navigation generation",
                ),
            };
        }
        if message.payload.len() > MAX_REQUEST_BYTES {
            return WebMessageReply {
                bytes: error_envelope(
                    "request_too_large",
                    "bridge request exceeds the maximum size",
                ),
            };
        }
        let bytes = bridge.dispatch_bytes(message.navigation_generation, &message.payload);
        WebMessageReply { bytes }
    }

    pub fn register_pending(&mut self, id: impl Into<String>) {
        self.pending_promises.push(id.into());
    }

    pub fn complete_pending(&mut self, id: &str) -> bool {
        if let Some(index) = self
            .pending_promises
            .iter()
            .position(|candidate| candidate == id)
        {
            self.pending_promises.remove(index);
            true
        } else {
            false
        }
    }

    /// Destroy the host and reject every unfinished Promise. The injected
    /// adapter's `__nxBridgeDestroy` hook rejects pending JS promises with
    /// `bridge_destroyed`; host-side pending ids are returned to the caller.
    pub fn destroy(&mut self) -> DestroyReport {
        if self.destroyed {
            return DestroyReport {
                already_destroyed: true,
                rejected_promises: Vec::new(),
                destroy_script_ran: false,
                host_destroyed: false,
            };
        }
        if let Some(bridge) = &mut self.bridge {
            bridge.service_mut().shutdown();
        }
        self.destroyed = true;
        self.document = None;
        let rejected_promises = std::mem::take(&mut self.pending_promises);
        let mut destroy_script_ran = false;
        let mut host_destroyed = false;
        if self.host_created || self.host.wake_window() != 0 {
            destroy_script_ran =
                self.host_created && self.host.run_script(&bridge_destroy_script()).is_ok();
            host_destroyed = self.host.destroy().is_ok();
            self.host_created = false;
        }
        DestroyReport {
            already_destroyed: false,
            rejected_promises,
            destroy_script_ran,
            host_destroyed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WebView2Probe {
    pub loader_present: bool,
    pub entrypoint_present: bool,
    pub runtime_present: bool,
}

/// Prefer a pinned static loader when linked. Explicit DLL probes are
/// restricted to the application/system search paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicWebView2Loader {
    library_name: String,
}

impl Default for DynamicWebView2Loader {
    fn default() -> Self {
        Self {
            library_name: WEBVIEW2_LOADER_DLL.to_owned(),
        }
    }
}

impl DynamicWebView2Loader {
    pub fn new(library_name: impl Into<String>) -> Self {
        Self {
            library_name: library_name.into(),
        }
    }

    pub fn library_name(&self) -> &str {
        &self.library_name
    }

    pub fn probe(&self) -> WebView2Probe {
        #[cfg(nx_static_webview)]
        if self.library_name == WEBVIEW2_LOADER_DLL {
            return WebView2Probe {
                loader_present: true,
                entrypoint_present: true,
                runtime_present: webview2_runtime_directory_present(),
            };
        }
        #[cfg(any(debug_assertions, test))]
        let mut probe = probe_dynamic_loader(&self.library_name);
        #[cfg(not(any(debug_assertions, test)))]
        let mut probe = WebView2Probe::default();
        probe.runtime_present = webview2_runtime_directory_present();
        probe
    }
}

/// Desktop host with an app-local WebView2 SDK loader.
pub struct DynamicWebView2Host {
    loader: DynamicWebView2Loader,
    probe: WebView2Probe,
    missing_runtime: bool,
    #[cfg(windows)]
    panel: Option<native::Panel>,
    // Until a controller is completely configured the HWND and tray stay
    // here. A failed first creation must not drop the native message source.
    #[cfg(windows)]
    shell: Option<window::Window>,
    profile: Option<PathBuf>,
    blur_leases: BlurLeases,
}

impl Default for DynamicWebView2Host {
    fn default() -> Self {
        Self::new()
    }
}

impl DynamicWebView2Host {
    pub fn new() -> Self {
        Self::with_loader_name(WEBVIEW2_LOADER_DLL)
    }

    pub fn with_loader_name(library_name: impl Into<String>) -> Self {
        let loader = DynamicWebView2Loader::new(library_name);
        let probe = loader.probe();
        Self {
            loader,
            probe,
            missing_runtime: false,
            profile: None,
            blur_leases: BlurLeases::default(),
            #[cfg(windows)]
            panel: None,
            #[cfg(windows)]
            shell: None,
        }
    }

    pub fn with_profile(mut self, path: PathBuf) -> Self {
        self.profile = Some(path);
        self
    }

    pub fn probe(&self) -> WebView2Probe {
        self.probe
    }

    pub fn loader_name(&self) -> &str {
        self.loader.library_name()
    }
}

impl WebViewHost for DynamicWebView2Host {
    #[cfg(windows)]
    fn show_dependency_error(&mut self) {
        if let Some(shell) = &mut self.shell {
            shell.show();
        }
    }
    fn switch_in_progress(&self) -> bool {
        self.blur_leases
            .holds(crate::panel_focus::BlurReason::Switch)
    }
    fn dependency_missing(&self) -> bool {
        self.missing_runtime || !self.probe.loader_present || !self.probe.entrypoint_present
    }
    #[cfg(windows)]
    fn wake_window(&self) -> isize {
        self.panel
            .as_ref()
            .map(|p| p.window.hwnd as isize)
            .or_else(|| self.shell.as_ref().map(|w| w.hwnd as isize))
            .unwrap_or_default()
    }
    #[cfg(windows)]
    fn display_generation(&self) -> u64 {
        self.panel.as_ref().map_or(0, |p| p.window.generation())
    }
    fn activate(&mut self, leases: BlurLeases) {
        self.set_blur_leases(leases.clone());
        #[cfg(windows)]
        if let Some(panel) = self.panel.as_mut() {
            panel.activate(leases);
        }
    }
    fn supports_panel_recovery(&self) -> bool {
        // A loader-only probe has no private profile or resident desktop.
        // Never create a tray or acknowledge an update on its behalf.
        cfg!(windows) && self.profile.is_some()
    }
    #[cfg(windows)]
    fn isolate_panel(&mut self) {
        if let Some(p) = self.panel.as_mut() {
            p.isolate();
        } else {
            let missing = self.dependency_missing();
            if let Some(window) = self.shell.as_mut() {
                window.dependency_missing = missing;
                window.hide();
            }
        }
    }
    #[cfg(windows)]
    fn rebuild_panel(&mut self, config: &WebViewConfig) -> Result<bool, WebViewError> {
        if let Some(panel) = self.panel.as_mut() {
            return panel.rebuild();
        }
        self.create(config)?;
        Ok(true)
    }
    #[cfg(windows)]
    fn retry_requested(&self) -> bool {
        self.panel.as_ref().is_some_and(|p| p.retry_requested())
            || self.shell.as_ref().is_some_and(|w| w.visible())
    }

    #[cfg(windows)]
    fn poll_panel(&self, media: &crate::remote_media_channel::MediaChannels) {
        if let Some(panel) = self.panel.as_ref() {
            panel.poll_input(media, !self.blur_leases.suppressed());
        }
    }
    fn set_blur_leases(&mut self, leases: BlurLeases) {
        self.blur_leases = leases;
    }

    #[cfg(windows)]
    fn panel_visible(&self) -> Option<bool> {
        self.panel.as_ref().map(native::Panel::visible)
    }

    #[cfg(windows)]
    fn switch_notice(&self, id: Option<&str>, notice: SwitchNotice) {
        if let Some(panel) = &self.panel {
            panel.switch_notice(id, notice);
        }
    }

    fn create(&mut self, config: &WebViewConfig) -> Result<(), WebViewError> {
        validate_webview_config(config)?;
        #[cfg(windows)]
        if self.profile.is_some() && self.shell.is_none() {
            self.shell = Some(
                window::Window::new(self.blur_leases.clone())
                    .map_err(|e| WebViewError::new("native_shell", e.detail))?,
            );
        }
        self.probe = self.loader.probe();
        self.missing_runtime = false;
        if self.dependency_missing() {
            return Err(WebViewError::webview2_unavailable(format!(
                "{} could not be loaded or does not export {WEBVIEW2_ENVIRONMENT_ENTRY}; \
                 the WebView2 SDK static loader/headers are not present in this build",
                self.loader.library_name()
            )));
        }
        #[cfg(windows)]
        {
            let dir = self.profile.as_deref().ok_or_else(|| {
                WebViewError::webview2_unavailable("Missing private panel directory")
            })?;
            self.panel = Some(
                native::Panel::new(self.loader.library_name(), dir, config, &mut self.shell)
                    .inspect_err(|e| self.missing_runtime = e.code == "webview2_unavailable")?,
            );
            Ok(())
        }
        #[cfg(not(windows))]
        Err(WebViewError::webview2_unavailable("Windows only"))
    }

    fn load(&mut self, _generation: u64, _document: &HostedDocument) -> Result<(), WebViewError> {
        #[cfg(windows)]
        if let Some(panel) = &mut self.panel {
            return panel.load(_generation, _document);
        }
        Err(WebViewError::webview2_unavailable(
            "WebView2 host is unavailable",
        ))
    }

    fn run_script(&mut self, _script: &str) -> Result<(), WebViewError> {
        #[cfg(windows)]
        if let Some(panel) = &mut self.panel {
            return panel.script(_script);
        }
        Err(WebViewError::webview2_unavailable(
            "WebView2 host is unavailable",
        ))
    }

    fn destroy(&mut self) -> Result<(), WebViewError> {
        #[cfg(windows)]
        {
            self.panel.take();
            self.shell.take();
        }
        Ok(())
    }
    #[cfg(windows)]
    fn notify(&mut self, message: &str) -> bool {
        self.panel.as_mut().is_some_and(|p| p.notify(message))
            || self.shell.as_mut().is_some_and(|w| w.notify(message))
    }
    #[cfg(windows)]
    fn pump(&mut self) -> Result<bool, WebViewError> {
        self.pump_with_remote(&|| false)
    }
    #[cfg(windows)]
    fn pump_with_remote(&mut self, connected: &dyn Fn() -> bool) -> Result<bool, WebViewError> {
        match &mut self.panel {
            Some(p) => p.pump(connected),
            None => Ok(self.shell.as_mut().is_some_and(|w| w.update(connected))),
        }
    }
    #[cfg(windows)]
    fn take_message(&mut self) -> Option<(IncomingWebMessage, u64)> {
        self.panel.as_mut()?.take()
    }
    #[cfg(windows)]
    fn reply(&mut self, reply: &PanelReply) -> Result<(), WebViewError> {
        self.panel
            .as_mut()
            .ok_or_else(|| com::error("Panel closed"))?
            .reply(reply)
    }
    #[cfg(windows)]
    fn needs_handshake(&self) -> bool {
        self.panel.as_ref().is_some_and(|p| !p.ready)
    }
}

fn webview2_runtime_directory_present() -> bool {
    #[cfg(windows)]
    {
        let root = std::env::var_os("ProgramFiles(x86)")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
        root.join("Microsoft")
            .join("EdgeWebView")
            .join("Application")
            .is_dir()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(any(debug_assertions, test))]
fn probe_dynamic_loader(library_name: &str) -> WebView2Probe {
    #[cfg(windows)]
    {
        win32::probe_loader(library_name)
    }
    #[cfg(not(windows))]
    {
        let _ = library_name;
        WebView2Probe::default()
    }
}

#[cfg(windows)]
mod win32 {
    #[cfg(any(debug_assertions, test))]
    use super::{WebView2Probe, WEBVIEW2_ENVIRONMENT_ENTRY};
    use std::ffi::c_void;

    pub(super) type FarProc = Option<unsafe extern "system" fn() -> isize>;

    #[link(name = "kernel32")]
    extern "system" {
        pub(super) fn LoadLibraryExW(
            name: *const u16,
            file: *mut c_void,
            flags: u32,
        ) -> *mut c_void;
        pub(super) fn GetProcAddress(
            module: *mut c_void,
            name: *const std::os::raw::c_char,
        ) -> FarProc;
        pub(super) fn FreeLibrary(module: *mut c_void) -> i32;
    }

    #[cfg(any(debug_assertions, test))]
    pub fn probe_loader(library_name: &str) -> WebView2Probe {
        const LOAD_LIBRARY_SEARCH_APPLICATION_DIR: u32 = 0x0000_0200;
        const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
        let wide: Vec<u16> = library_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 string; restricted search
        // flags keep the DLL load to the application directory or System32.
        let module = unsafe {
            LoadLibraryExW(
                wide.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return WebView2Probe::default();
        }
        let mut entrypoint = Vec::with_capacity(WEBVIEW2_ENVIRONMENT_ENTRY.len() + 1);
        entrypoint.extend_from_slice(WEBVIEW2_ENVIRONMENT_ENTRY.as_bytes());
        entrypoint.push(0);
        // SAFETY: `module` is a loaded HMODULE and `entrypoint` is a
        // NUL-terminated ASCII symbol name.
        let function =
            unsafe { GetProcAddress(module, entrypoint.as_ptr().cast::<std::os::raw::c_char>()) };
        // SAFETY: `module` came from LoadLibraryExW and is released once.
        unsafe {
            let _ = FreeLibrary(module);
        }
        WebView2Probe {
            loader_present: true,
            entrypoint_present: function.is_some(),
            runtime_present: false,
        }
    }
}

impl DynamicWebView2Host {
    fn ping(&mut self, challenge: &str) -> Result<(), WebViewError> {
        self.run_script(&format!(
            "if(document.getElementById('app')?.childElementCount) window.chrome.webview.postMessage('nx-health:{challenge}')"
        ))
    }

    pub fn healthy_panel(&self, _challenge: Option<&str>) -> Option<isize> {
        #[cfg(windows)]
        return self.panel.as_ref()?.health(_challenge);
        #[cfg(not(windows))]
        None
    }
}

impl WebViewRuntime<DynamicWebView2Host> {
    /// Keep the actual WebView, window, STA and tray alive across the commit.
    /// Until then only the in-memory headless service may answer rendering calls.
    pub fn start_health(
        &mut self,
        health: crate::updater::Health,
        activate: impl FnOnce() -> Result<Service, String> + Send,
    ) -> Result<i32, WebViewError> {
        let failure = |e: std::io::Error| WebViewError::new("health_failed", e.to_string());
        let config = WebViewConfig {
            hidden: true,
            ..Default::default()
        };
        self.bridge
            .get_or_insert_with(|| Bridge::new(Service::new()));
        let mut state = self.begin_panel(&config, true)?;
        if state.missing {
            return Err(WebViewError::webview2_unavailable(
                "WebView2 dependency missing",
            ));
        }
        let mut ping = false;
        let mut acknowledged = false;
        while health.pending().map_err(failure)? {
            if !self.pump_panel(&mut state, &config, true)? {
                return Err(WebViewError::new("health_failed", "panel closed"));
            }
            if state.degraded {
                ping = false;
            } else if !ping && !self.host.needs_handshake() {
                match self.host.ping(health.challenge()) {
                    Ok(()) => ping = true,
                    Err(error) => self.isolate_panel(&mut state, error)?,
                }
            }
            // Never acknowledge a degraded probe. If the installer already
            // committed during this pump, carry the repair into the live loop.
            if let Some(hwnd) = self
                .host
                .healthy_panel(Some(health.challenge()))
                .filter(|_| !state.degraded && ping)
            {
                if !acknowledged {
                    health.acknowledge(hwnd).map_err(failure)?;
                    acknowledged = true;
                }
            } else if acknowledged && health.pending().map_err(failure)? {
                return Err(WebViewError::new("health_failed", "lost tray or panel"));
            }
        }
        if !acknowledged {
            return Err(WebViewError::new(
                "health_failed",
                "missing acknowledgement",
            ));
        }
        self.run_shell(
            &config,
            Some(state),
            activate,
            None::<fn(&mut DynamicWebView2Host) -> std::io::Result<()>>,
        )
    }
}

impl crate::updater::Readiness for DynamicWebView2Host {
    fn window_ready(&mut self, _timeout: std::time::Duration) -> std::io::Result<bool> {
        #[cfg(windows)]
        return Ok(self.panel.as_ref().is_some_and(|p| p.ready));
        #[cfg(not(windows))]
        Ok(false)
    }
    fn bridge_and_app_ready(&mut self, _timeout: std::time::Duration) -> std::io::Result<bool> {
        self.window_ready(_timeout)
    }
}

#[cfg(all(test, windows, nx_static_webview))]
#[test]
#[ignore = "Requires an isolated D: WebView2 profile and a Windows shell"]
fn private_resident_round_trip() {
    let root = PathBuf::from(std::env::var_os("NX_PANEL_FIXTURE").expect("private profile"));
    assert!(root.is_absolute() && root.to_string_lossy().starts_with("D:\\"));
    let host = DynamicWebView2Host::new().with_profile(root.join("resident"));
    let mut runtime = WebViewRuntime::shell(host);
    let mut acknowledged = false;
    let result = runtime.start_for_cli(
        &WebViewConfig {
            hidden: false,
            ..Default::default()
        },
        || Ok(Service::new()),
        Some(|host: &mut DynamicWebView2Host| {
            let panel = host.panel.as_mut().unwrap();
            assert!(panel.ready && panel.visible());
            // Keep a full batch ahead of Esc in the COM inbox until after reopen.
            let epoch = panel.window.generation();
            let token = crate::updater::random_token().unwrap();
            panel
                .script(&format!(
                    "for(let i=0;i<32;i++)window.pywebview.api.chatgpt_status();
                window.pywebview.api.hide('old_escape');
                window.chrome.webview.postMessage('nx-health:{token}')"
                ))
                .unwrap();
            let end = Instant::now() + Duration::from_secs(3);
            while !panel.ping_received(&token) {
                assert!(Instant::now() < end && panel.pump(&|| false).unwrap());
            }
            panel.window.hide();
            panel.notify_visibility(false).unwrap();
            panel.window.show();
            let (index, (_, queued)) = std::iter::from_fn(|| panel.take())
                .enumerate()
                .find(|(_, (m, _))| {
                    Json::parse_bytes(&m.payload).unwrap().str_at("method") == Some("hide")
                })
                .expect("queued Esc");
            assert!(index >= 32);
            assert_eq!(queued, epoch);
            assert_ne!(queued, panel.window.generation());
            let start = Instant::now();
            while !panel.renderer_visible() {
                assert!(start.elapsed() < Duration::from_secs(3));
                assert!(panel.pump(&|| false).unwrap());
            }
            acknowledged = true;
            unsafe {
                assert_ne!(
                    windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                        panel.window.hwnd,
                        crate::shell::WM_STOP,
                        0,
                        0
                    ),
                    0
                );
            }
            Ok(())
        }),
    );
    assert!(acknowledged && result == Ok(0));
}

#[cfg(all(test, windows, nx_static_webview))]
#[test]
#[ignore = "Requires an isolated D: WebView2 profile and a Windows shell"]
fn private_health_round_trip() {
    private_health_fixture(true);
}

#[cfg(all(test, windows, nx_static_webview))]
#[test]
#[ignore = "Requires an isolated D: WebView2 profile"]
fn private_panel_ping_without_tray_is_not_ready() {
    private_health_fixture(false);
}

#[cfg(all(test, windows, nx_static_webview))]
fn private_health_fixture(with_tray: bool) {
    use std::time::{Duration, Instant};
    let root = PathBuf::from(std::env::var_os("NX_PANEL_FIXTURE").expect("private profile"));
    assert!(root.is_absolute() && root.to_string_lossy().starts_with("D:\\"));
    let profile = root.join(if with_tray { "health" } else { "panel-only" });
    assert!(!profile.exists());
    let mut runtime = WebViewRuntime::new(
        DynamicWebView2Host::new().with_profile(profile),
        Service::new(),
    );
    let end = Instant::now() + Duration::from_secs(15);
    runtime
        .create(&WebViewConfig {
            hidden: true,
            ..Default::default()
        })
        .unwrap();
    runtime.navigate_desktop(None).unwrap();
    while runtime.host.needs_handshake() {
        assert!(Instant::now() < end && runtime.host.pump().unwrap());
        runtime.deliver_mode(true).unwrap();
    }
    assert!(runtime.host.healthy_panel(None).is_none());
    let challenge = crate::updater::random_token().unwrap();
    runtime.host.ping(&challenge).unwrap();
    while !runtime
        .host
        .panel
        .as_ref()
        .unwrap()
        .ping_received(&challenge)
    {
        assert!(Instant::now() < end && runtime.host.pump().unwrap());
        runtime.deliver_mode(true).unwrap();
    }
    assert!(runtime.host.healthy_panel(Some(&challenge)).is_none());
    if with_tray {
        for _ in 0..3 {
            runtime.host.panel.as_mut().unwrap().register_fixture_icon();
            if runtime.host.healthy_panel(None).is_some() {
                break;
            }
            let retry = Instant::now() + Duration::from_secs(2);
            while Instant::now() < retry {
                assert!(runtime.host.pump().unwrap());
                runtime.deliver_mode(true).unwrap();
            }
        }
        assert!(
            runtime.host.healthy_panel(None).is_some(),
            "Shell_NotifyIconW(NIM_ADD)"
        );
    }
    let stable = Instant::now() + Duration::from_secs(3);
    while Instant::now() < stable {
        assert!(Instant::now() < end && runtime.host.pump().unwrap());
        runtime.deliver_mode(true).unwrap();
        assert!(runtime
            .host
            .panel
            .as_ref()
            .unwrap()
            .ping_received(&challenge));
        assert_eq!(
            runtime.host.healthy_panel(Some(&challenge)).is_some(),
            with_tray
        );
        assert!(runtime.host.healthy_panel(Some("old")).is_none());
    }
    if with_tray {
        runtime
            .host
            .panel
            .as_ref()
            .unwrap()
            .window
            .verify_session_removal();
    }
    assert!(runtime.destroy().host_destroyed);
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "Requires an isolated D: profile and a staged Microsoft WebView2 loader"]
fn private_panel_round_trip() {
    use std::time::{Duration, Instant};
    let folder = PathBuf::from(std::env::var_os("NX_PANEL_FIXTURE").expect("fixture directory"));
    assert!(folder.is_absolute() && folder.to_string_lossy().starts_with("D:\\"));
    #[cfg(nx_static_webview)]
    let host = DynamicWebView2Host::new();
    #[cfg(not(nx_static_webview))]
    let host =
        DynamicWebView2Host::with_loader_name(folder.join("WebView2Loader.dll").to_str().unwrap());
    let host = host.with_profile(folder.join("profile"));
    let mut runtime = WebViewRuntime::new(host, Service::new());
    runtime.create(&WebViewConfig::default()).unwrap();
    runtime.navigate_desktop(None).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while runtime.host.needs_handshake() {
        assert!(
            Instant::now() < end,
            "embedded app never requested get_data"
        );
        assert!(runtime.host.pump().unwrap());
        runtime.deliver().unwrap();
    }
    if std::env::var_os("NX_VERIFY_GLASS").is_some() {
        assert!(material::allowed());
        runtime
            .host
            .run_script(
                r#"(async()=>{
            const api=window.pywebview.api;
            await api.native_appearance(document.documentElement.dataset.appearance,'glass');
            for(let i=0;i<60;i++){
                if(document.documentElement.dataset.backdrop==='blur'){
                    await api.hide('glass_verified');return;
                }
                await new Promise(resolve=>setTimeout(resolve,25));
            }
        })()"#,
            )
            .unwrap();
        while runtime.bridge.as_ref().unwrap().service().hidden_reason() != Some("glass_verified") {
            assert!(Instant::now() < end, "host backdrop did not reach the page");
            assert!(runtime.host.pump().unwrap());
            runtime.deliver().unwrap();
        }
        let panel = runtime.host.panel.as_mut().unwrap();
        panel.verify_edges();
    }
    runtime.host.run_script("window.lifecycle=[];for(const key of ['nxShown','nxHidden']){const old=window[key];window[key]=()=>{window.lifecycle.push(key);old()}}").unwrap();
    let panel = runtime.host.panel.as_mut().unwrap();
    panel.notify_visibility(true).unwrap();
    panel.notify_visibility(false).unwrap();
    runtime
        .host
        .run_script(
            r#"(async()=>{
        if(window.lifecycle.join(',')!=='nxShown,nxHidden')return;
        const api=window.pywebview.api;
        const notification=document.createElement('div');
        notification.innerHTML=NXFeedback.status({tone:'progress'});
        if(!notification.querySelector('.status-text')?.textContent.trim())return;
        const nextFrame=()=>new Promise(resolve=>setTimeout(resolve,60));
        for(const [theme,mode] of [['dark','solid'],['light','glass']]){
            if(!(await api.native_appearance(theme,mode)).ok)return;
            await nextFrame();
            const root=document.documentElement;
            if(!root.style.getPropertyValue('--native-panel-width'))return;
            if(mode==='solid'&&root.dataset.material!=='solid')return;
        }
        const data=await api.get_data(false);
        if(!Array.isArray(data.accounts)||location.origin!=='https://panel.invalid')return;
        const batch=await Promise.allSettled(Array.from({length:65},()=>api.chatgpt_status()));
        if(!batch.some(r=>r.status==='rejected'&&r.reason.message==='bridge_busy'))return;
        if(!batch.some(r=>r.status==='fulfilled'))return;
        await api.hide('round_trip');
    })()"#,
        )
        .unwrap();
    while runtime.bridge.as_ref().unwrap().service().hidden_reason() != Some("round_trip") {
        assert!(
            Instant::now() < end,
            "JavaScript did not receive the Rust reply"
        );
        assert!(runtime.host.pump().unwrap());
        runtime.deliver().unwrap();
    }
    let denied = runtime
        .host
        .panel
        .as_ref()
        .unwrap()
        .observe_denied_navigation()
        .unwrap();
    assert!(runtime
        .host
        .run_script("location.href='https://outside.invalid/'")
        .is_ok());
    // A pump that has work no longer waits. Wait for the cancellation itself
    // so the next script is never submitted to an in-flight navigation.
    while !denied.get() {
        assert!(
            Instant::now() < end,
            "external navigation was not cancelled"
        );
        assert!(runtime.host.pump().unwrap());
        runtime.deliver().unwrap();
    }
    runtime
        .host
        .run_script("window.pywebview.api.hide('navigation_blocked')")
        .unwrap();
    while runtime.bridge.as_ref().unwrap().service().hidden_reason() != Some("navigation_blocked") {
        assert!(
            Instant::now() < end,
            "external navigation replaced the trusted panel"
        );
        assert!(runtime.host.pump().unwrap());
        runtime.deliver().unwrap();
    }
    assert!(runtime.destroy().host_destroyed);
}

#[cfg(test)]
#[test]
fn b1_activated_runtime_isolates_panel_failure() {
    #[derive(Default)]
    struct Panel {
        pumps: usize,
        creates: usize,
    }
    impl WebViewHost for Panel {
        fn create(&mut self, _: &WebViewConfig) -> Result<(), WebViewError> {
            self.creates += 1;
            Ok(())
        }
        fn load(&mut self, _: u64, _: &HostedDocument) -> Result<(), WebViewError> {
            Ok(())
        }
        fn run_script(&mut self, _: &str) -> Result<(), WebViewError> {
            Ok(())
        }
        fn destroy(&mut self) -> Result<(), WebViewError> {
            Ok(())
        }
        fn pump(&mut self) -> Result<bool, WebViewError> {
            self.pumps += 1;
            if self.pumps == 2 {
                return Err(WebViewError::new("webview2_host", "show"));
            }
            Ok(self.pumps < 5)
        }
    }
    let mut runtime = WebViewRuntime::new(Panel::default(), Service::new());
    runtime.create(&WebViewConfig::default()).unwrap();
    runtime.navigate_desktop(None).unwrap();
    assert!(runtime
        .run_shell(
            &WebViewConfig::default(),
            Some(PanelState::default()),
            || Ok(Service::new()),
            None::<fn(&mut Panel) -> std::io::Result<()>>
        )
        .is_ok());
    assert_eq!(runtime.host().pumps, 5);
    assert_eq!(runtime.host().creates, 2);
}
