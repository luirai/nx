//! Linux/macOS panel host on wry (WebKitGTK / WKWebView) + tao.
//!
//! Semantics mirror the Windows WebView2 panel (`native.rs`):
//! - The desktop document is served exactly once, only for the synthetic
//!   panel URL, with the same CSP. Here the synthetic origin is carried by
//!   the `nxpanel://panel.invalid/` custom protocol because WebKit cannot
//!   intercept `https://panel.invalid/`; every other navigation, new
//!   window, download and permission request is denied.
//! - The injected bridge adapter speaks `window.chrome.webview`; a
//!   main-frame-only initialization script shims that onto wry IPC before
//!   any page script runs. Replies are dispatched back through the shim.
//! - `nx-panel-ready` / `nx-health:` / `nx-panel-map:` control messages,
//!   the 64-message inbox cap and the request-size cap match Windows.
//! - Ready means the first `get_data` reply was delivered and the page
//!   confirmed rendering, exactly like the Windows panel.
//!
//! Tray: `tray-icon` with the KSNI (StatusNotifierItem, pure D-Bus)
//! backend on Linux — no GTK main loop to fight tao's — and the native
//! NSStatusItem backend on macOS. Left click toggles the panel, the
//! menu offers show/hide and quit, `hidden` starts in the tray, and
//! closing the window hides to the tray, mirroring Windows. When no
//! tray is available (no D-Bus session / no StatusNotifierWatcher /
//! headless) creation fails soft: the panel shows once ready and
//! closing quits, exactly the pre-tray behaviour.
//!
//! Remaining degradations versus Windows:
//! - No global hotkey; the tray click is the only summon path.
//! - The tray menu omits the service-coupled Windows items (next-relay
//!   candidate, autostart toggle); show/hide and quit only.
//! - `notify` has no balloon API on either backend, so it shells out
//!   to `notify-send` (Linux) / `osascript` (macOS) and reports spawn
//!   success; switch-notice sink still reports `None`.
//! - Glass/backdrop material and blur leases are ignored; the page gets
//!   the solid material. `native_appearance` only records the theme.

use super::{
    validate_webview_config, DocumentKind, HostedDocument, IncomingWebMessage, WebMessageReply,
    WebViewConfig, WebViewError, WebViewHost, SYNTHETIC_ORIGIN, SYNTHETIC_URL,
};
use crate::bridge::MAX_REQUEST_BYTES;
use crate::panel_focus::BlurLeases;
use crate::service::Service;
use crate::shell::PanelView;
use std::borrow::Cow;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::{Window, WindowBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use wry::http::{header, Request, Response};
use wry::{NewWindowResponse, PermissionResponse, WebContext, WebView, WebViewBuilder};

/// Custom-protocol carrier for the synthetic panel origin on WebKit.
const PANEL_PROTOCOL: &str = "nxpanel";
const PANEL_URL: &str = "nxpanel://panel.invalid/";
const PANEL_URL_INDEX: &str = "nxpanel://panel.invalid/index.html";

const CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; \
    style-src 'unsafe-inline'; img-src data: blob:; font-src data:; \
    frame-ancestors 'none'; form-action 'none'; base-uri 'none'";

/// Main-frame shim: expose the WebView2-shaped `window.chrome.webview`
/// the bridge adapter expects, backed by wry IPC.
const IPC_SHIM: &str = r#"(() => {
  'use strict';
  const listeners = [];
  const webview = {
    postMessage: message => {
      try {
        window.ipc.postMessage(typeof message === 'string' ? message : JSON.stringify(message));
      } catch (_) {}
    },
    addEventListener: (type, listener) => {
      if (type === 'message' && typeof listener === 'function') listeners.push(listener);
    },
    removeEventListener: (type, listener) => {
      const index = listeners.indexOf(listener);
      if (type === 'message' && index >= 0) listeners.splice(index, 1);
    }
  };
  try {
    Object.defineProperty(window, 'chrome', { value: { webview }, configurable: true });
  } catch (_) {
    window.chrome = { webview };
  }
  Object.defineProperty(window, '__nxHostDispatch', {
    value: data => {
      for (const listener of [...listeners]) {
        try { listener({ data }); } catch (_) {}
      }
    },
    configurable: false,
    writable: false
  });
})();"#;

#[derive(Default)]
struct Shared {
    /// Document body awaiting its single serve; `None` after serving.
    document: Option<Vec<u8>>,
    generation: u64,
    inbox: VecDeque<IncomingWebMessage>,
    confirmed: bool,
    pong: String,
}

struct Tray {
    _icon: TrayIcon,
    toggle_item: MenuItem,
}

struct Inner {
    event_loop: EventLoop<()>,
    window: Window,
    webview: WebView,
    _context: WebContext,
    shared: Arc<Mutex<Shared>>,
    loaded: bool,
    delivered: bool,
    ready: bool,
    /// Last visibility state pushed to the page via nxShown/nxHidden.
    notified_visible: bool,
    /// Window currently shown.
    shown: bool,
    /// Desired visibility: tray toggle / menu / hide set this, pump()
    /// reconciles the window once the bridge is ready.
    want_visible: bool,
    tray: Option<Tray>,
    closed: bool,
    view: PanelView,
    appearance: Option<(bool, bool)>,
}

pub struct UnixWebViewHost {
    profile: Option<PathBuf>,
    #[allow(dead_code)] // Recorded for parity; blur leases need a tray popup.
    blur_leases: BlurLeases,
    inner: Option<Inner>,
}

impl Default for UnixWebViewHost {
    fn default() -> Self {
        Self::new()
    }
}

impl UnixWebViewHost {
    pub fn new() -> Self {
        Self {
            profile: None,
            blur_leases: BlurLeases::default(),
            inner: None,
        }
    }

    pub fn with_profile(mut self, path: PathBuf) -> Self {
        self.profile = Some(path);
        self
    }

    /// Unix counterpart of the Windows health probe: `Some(1)` once the
    /// panel is ready (and the health pong matches, when challenged).
    pub fn healthy_panel(&self, challenge: Option<&str>) -> Option<isize> {
        let inner = self.inner.as_ref()?;
        if !inner.ready {
            return None;
        }
        if let Some(challenge) = challenge {
            let shared = inner.shared.lock().ok()?;
            if shared.pong != challenge {
                return None;
            }
        }
        Some(1)
    }
}

fn host_error(detail: impl Into<String>) -> WebViewError {
    WebViewError::new("webview_unavailable", detail)
}

fn parse_background(value: &str) -> (u8, u8, u8, u8) {
    let hex = value.trim_start_matches('#');
    let channel = |range: std::ops::Range<usize>| {
        hex.get(range)
            .and_then(|part| u8::from_str_radix(part, 16).ok())
            .unwrap_or(0xff)
    };
    if hex.len() == 6 {
        (channel(0..2), channel(2..4), channel(4..6), 0xff)
    } else {
        (0xff, 0xff, 0xff, 0xff)
    }
}

fn is_panel_url(url: &str) -> bool {
    url == PANEL_URL || url == PANEL_URL_INDEX
}

impl WebViewHost for UnixWebViewHost {
    fn set_blur_leases(&mut self, leases: BlurLeases) {
        self.blur_leases = leases;
    }

    fn panel_visible(&self) -> Option<bool> {
        self.inner.as_ref().map(|inner| inner.notified_visible)
    }

    fn notify(&mut self, message: &str) -> bool {
        // No balloon API on either tray backend; use the platform
        // notification command. Without a tray, report undelivered so
        // the notice is not silently dropped upstream.
        let Some(inner) = self.inner.as_ref() else {
            return false;
        };
        if inner.tray.is_none() {
            return false;
        }
        notify_command(message)
    }

    fn create(&mut self, config: &WebViewConfig) -> Result<(), WebViewError> {
        validate_webview_config(config)?;
        if self.inner.is_some() {
            return Err(host_error("panel already created"));
        }
        // Private profile directory, mirroring the Windows InPrivate
        // profile: never share the system browser's cookies/storage.
        let profile = self.profile.clone();
        if let Some(dir) = &profile {
            std::fs::create_dir_all(dir)
                .map_err(|error| host_error(format!("panel profile unavailable: {error}")))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
            }
        }
        let event_loop = EventLoop::new();
        let window = WindowBuilder::new()
            .with_title(&config.title)
            .with_inner_size(LogicalSize::new(
                f64::from(config.width.max(1)),
                f64::from(config.height.max(1)),
            ))
            .with_min_inner_size(LogicalSize::new(
                f64::from(config.min_width.max(1)),
                f64::from(config.min_height.max(1)),
            ))
            .with_resizable(config.resizable)
            .with_decorations(!config.frameless)
            .with_always_on_top(config.topmost)
            .with_transparent(config.transparent)
            // Start hidden; pump() reveals once the bridge is ready
            // unless config.hidden and a tray exists to summon from.
            .with_visible(false)
            .build(&event_loop)
            .map_err(|error| host_error(format!("panel window unavailable: {error}")))?;

        let shared = Arc::new(Mutex::new(Shared::default()));
        let protocol_shared = Arc::clone(&shared);
        let ipc_shared = Arc::clone(&shared);
        let mut context = WebContext::new(profile);
        let webview = WebViewBuilder::new_with_web_context(&mut context)
            .with_background_color(parse_background(&config.background_color))
            .with_devtools(config.debug)
            .with_incognito(config.private_mode)
            .with_initialization_script_for_main_only(IPC_SHIM, true)
            .with_custom_protocol(PANEL_PROTOCOL.to_owned(), move |_id, request| {
                serve_document(&protocol_shared, &request)
            })
            .with_ipc_handler(move |request| {
                receive_message(&ipc_shared, &request);
            })
            .with_navigation_handler(|url| url == "about:blank" || is_panel_url(&url))
            .with_new_window_req_handler(|_url, _features| NewWindowResponse::Deny)
            .with_permission_handler(|_kind| PermissionResponse::Deny)
            .with_download_started_handler(|_url, _path| false);
        // Linux: build inside the GTK window. A hidden tao window has no
        // X11 handle yet, so wry's handle-based build fails before the
        // panel can ever be shown; build_gtk also covers Wayland.
        #[cfg(target_os = "linux")]
        let webview = {
            use gtk::prelude::*;
            use tao::platform::unix::WindowExtUnix;
            use wry::WebViewBuilderExtUnix;
            // tao's GTK window already holds a GtkBox; the webview goes
            // into that box (GtkBin windows take only one child).
            let gtk_window = window.gtk_window();
            let container = gtk_window
                .children()
                .into_iter()
                .next()
                .and_then(|child| child.downcast::<gtk::Box>().ok());
            match container {
                Some(container) => webview.build_gtk(&container),
                None => webview.build_gtk(gtk_window),
            }
            .map_err(|error| host_error(format!("panel webview unavailable: {error}")))?
        };
        #[cfg(not(target_os = "linux"))]
        let webview = webview
            .build(&window)
            .map_err(|error| host_error(format!("panel webview unavailable: {error}")))?;

        // Tray creation must never block the panel: any failure (no
        // D-Bus, no watcher, headless) degrades to show-on-ready.
        let tray = build_tray();
        let want_visible = !config.hidden || tray.is_none();
        self.inner = Some(Inner {
            event_loop,
            window,
            webview,
            _context: context,
            shared,
            loaded: false,
            delivered: false,
            ready: false,
            notified_visible: false,
            shown: false,
            want_visible,
            tray,
            closed: false,
            view: PanelView::Home,
            appearance: None,
        });
        Ok(())
    }

    fn load(&mut self, generation: u64, document: &HostedDocument) -> Result<(), WebViewError> {
        let inner = self
            .inner
            .as_mut()
            .ok_or_else(|| host_error("panel not created"))?;
        if inner.loaded || document.kind != DocumentKind::Desktop || document.url != SYNTHETIC_URL {
            return Err(host_error("Untrusted or repeated navigation"));
        }
        inner.loaded = true;
        {
            let mut shared = inner
                .shared
                .lock()
                .map_err(|_| host_error("panel state unavailable"))?;
            shared.document = Some(document.body.clone());
            shared.generation = generation;
        }
        inner
            .webview
            .load_url(PANEL_URL)
            .map_err(|error| host_error(format!("panel navigation failed: {error}")))
    }

    fn run_script(&mut self, script: &str) -> Result<(), WebViewError> {
        let inner = self
            .inner
            .as_ref()
            .ok_or_else(|| host_error("panel not created"))?;
        inner
            .webview
            .evaluate_script(script)
            .map_err(|error| host_error(format!("panel script failed: {error}")))
    }

    fn destroy(&mut self) -> Result<(), WebViewError> {
        if let Some(inner) = self.inner.take() {
            inner.window.set_visible(false);
            // Dropping window/webview/event loop tears the panel down.
            drop(inner);
        }
        Ok(())
    }

    fn take_message(&mut self) -> Option<IncomingWebMessage> {
        let inner = self.inner.as_ref()?;
        inner.shared.lock().ok()?.inbox.pop_front()
    }

    fn reply(
        &mut self,
        reply: &WebMessageReply,
        service: &Service,
        method: &str,
    ) -> Result<(), WebViewError> {
        let inner = self
            .inner
            .as_mut()
            .ok_or_else(|| host_error("panel not created"))?;
        let literal = serde_json::to_string(&reply.text())
            .map_err(|_| host_error("panel reply encoding failed"))?;
        inner
            .webview
            .evaluate_script(&format!("window.__nxHostDispatch({literal})"))
            .map_err(|error| host_error(format!("panel reply failed: {error}")))?;
        let Some(result) = reply.json().and_then(|r| r.get("result").cloned()) else {
            return Ok(());
        };
        if method == "get_data" && result.get("accounts").and_then(|a| a.as_array()).is_some() {
            inner.delivered = true;
        }
        if method == "hide"
            && result.bool_at("ok") == Some(true)
            && result.bool_at("applied") != Some(false)
        {
            inner.want_visible = false;
            inner.window.set_visible(false);
            inner.shown = false;
            sync_tray_label(inner);
            notify_visibility(inner, false)?;
        }
        if method == "native_appearance" && result.bool_at("ok") == Some(true) {
            let (theme, material) = service.appearance();
            inner.appearance = Some((theme == "dark", material == "glass"));
            // No backdrop material on Unix; the page stays solid.
        }
        if let Some(view) = PanelView::parse(service.view()) {
            if view != inner.view {
                inner.view = view;
                let size = view.logical_size();
                inner.window.set_inner_size(LogicalSize::new(
                    f64::from(size.width),
                    f64::from(size.height),
                ));
            }
        }
        Ok(())
    }

    fn needs_handshake(&self) -> bool {
        self.inner.as_ref().is_some_and(|inner| !inner.ready)
    }

    fn pump(&mut self) -> Result<bool, WebViewError> {
        let Some(inner) = self.inner.as_mut() else {
            return Ok(false);
        };
        if inner.closed {
            return Ok(false);
        }
        // Tray events arrive on crossbeam channels (KSNI worker thread
        // on Linux, main-thread callbacks on macOS); drain them here so
        // all state changes stay on the pump thread. No second event
        // loop: tao's run_return below is the only loop, and on macOS
        // it is what drives the NSStatusItem callbacks.
        if inner.tray.is_some() {
            while let Ok(event) = TrayIconEvent::receiver().try_recv() {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    inner.want_visible = !inner.want_visible;
                }
            }
            while let Ok(event) = MenuEvent::receiver().try_recv() {
                match event.id.as_ref() {
                    TOGGLE_ID => inner.want_visible = !inner.want_visible,
                    QUIT_ID => {
                        inner.closed = true;
                        return Ok(false);
                    }
                    _ => {}
                }
            }
        }
        // Advance the tao loop once, waiting briefly so the runtime's
        // pump/deliver/poll cycle does not busy-spin.
        let deadline = Instant::now() + Duration::from_millis(16);
        let mut close_requested = false;
        inner.event_loop.run_return(|event, _target, control_flow| {
            *control_flow = ControlFlow::WaitUntil(deadline);
            match event {
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested,
                    ..
                } => {
                    close_requested = true;
                    *control_flow = ControlFlow::Exit;
                }
                Event::MainEventsCleared => {
                    *control_flow = ControlFlow::Exit;
                }
                _ => {}
            }
        });
        if close_requested {
            if inner.tray.is_some() {
                // Normal close hides to the tray, like Windows.
                inner.want_visible = false;
            } else {
                inner.closed = true;
                return Ok(false);
            }
        }
        let confirmed = inner
            .shared
            .lock()
            .map(|shared| shared.confirmed)
            .unwrap_or(false);
        inner.ready = inner.delivered && confirmed;
        if inner.ready && inner.want_visible && !inner.shown {
            inner.window.set_visible(true);
            inner.window.set_focus();
            inner.shown = true;
        } else if !inner.want_visible && inner.shown {
            inner.window.set_visible(false);
            inner.shown = false;
        }
        sync_tray_label(inner);
        notify_visibility(inner, inner.shown && inner.ready)?;
        Ok(true)
    }
}

const TOGGLE_ID: &str = "nx-toggle-panel";
const QUIT_ID: &str = "nx-quit";

/// Build the tray icon + menu. `None` on any failure: the caller then
/// falls back to show-on-ready / close-quits.
fn build_tray() -> Option<Tray> {
    let toggle_item = MenuItem::with_id(TOGGLE_ID, "显示面板", true, None);
    let quit_item = MenuItem::with_id(QUIT_ID, "退出 nx", true, None);
    let menu = Menu::new();
    menu.append_items(&[&toggle_item, &PredefinedMenuItem::separator(), &quit_item])
        .ok()?;
    let icon = tray_icon_image()?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        // Left click toggles the panel (Windows semantics); the menu
        // stays on right click.
        .with_menu_on_left_click(false)
        .with_tooltip("nx")
        .with_icon(icon)
        .build()
        .ok()?;
    Some(Tray {
        _icon: tray,
        toggle_item,
    })
}

/// Decode the embedded production icon (nx-icon-32.png, same asset the
/// mobile UI ships) into the RGBA buffer tray-icon wants.
fn tray_icon_image() -> Option<tray_icon::Icon> {
    let asset = crate::assets::mobile_asset("nx-icon-32.png")?;
    let decoder = png::Decoder::new(std::io::Cursor::new(asset.bytes));
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    buffer.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buffer,
        png::ColorType::Rgb => buffer
            .chunks_exact(3)
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 0xff])
            .collect(),
        _ => return None,
    };
    tray_icon::Icon::from_rgba(rgba, info.width, info.height).ok()
}

fn sync_tray_label(inner: &Inner) {
    if let Some(tray) = &inner.tray {
        tray.toggle_item.set_text(if inner.shown {
            "隐藏面板"
        } else {
            "显示面板"
        });
    }
}

/// Platform notification command; `true` means it spawned. The message
/// is passed as an argument (Linux) or an escaped literal (macOS),
/// never through a shell.
fn notify_command(message: &str) -> bool {
    use std::process::{Command, Stdio};
    #[cfg(target_os = "macos")]
    let mut command = {
        let escaped = message.replace('\\', "\\\\").replace('"', "\\\"");
        let mut command = Command::new("osascript");
        command.arg("-e").arg(format!(
            "display notification \"{escaped}\" with title \"nx\""
        ));
        command
    };
    #[cfg(not(target_os = "macos"))]
    let mut command = {
        let mut command = Command::new("notify-send");
        command.arg("--app-name=nx").arg("nx").arg(message);
        command
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

fn notify_visibility(inner: &mut Inner, visible: bool) -> Result<(), WebViewError> {
    if inner.notified_visible != visible {
        inner
            .webview
            .evaluate_script(if visible {
                "window.nxShown()"
            } else {
                "window.nxHidden()"
            })
            .map_err(|error| host_error(format!("panel visibility failed: {error}")))?;
        inner.notified_visible = visible;
    }
    Ok(())
}

/// Serve the hosted document exactly once; deny everything else.
fn serve_document(
    shared: &Arc<Mutex<Shared>>,
    request: &Request<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    let allow =
        request.method() == wry::http::Method::GET && is_panel_url(&request.uri().to_string());
    let body = if allow {
        shared
            .lock()
            .ok()
            .and_then(|mut shared| shared.document.take())
    } else {
        None
    };
    match body {
        Some(body) => Response::builder()
            .status(200)
            .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store")
            .header("x-content-type-options", "nosniff")
            .header(header::CONTENT_SECURITY_POLICY, CSP)
            .body(Cow::Owned(body))
            .expect("static response headers"),
        None => Response::builder()
            .status(403)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Cow::Borrowed(b"Denied".as_slice()))
            .expect("static response headers"),
    }
}

/// IPC entry point: same control messages and caps as the Windows panel.
fn receive_message(shared: &Arc<Mutex<Shared>>, request: &Request<String>) {
    if !is_panel_url(&request.uri().to_string()) {
        return;
    }
    let payload = request.body().as_bytes();
    if payload == b"nx-panel-ready" {
        if let Ok(mut shared) = shared.lock() {
            shared.confirmed = true;
        }
        return;
    }
    if let Some(value) = payload.strip_prefix(b"nx-health:") {
        if value.len() == 32 {
            if let Ok(mut shared) = shared.lock() {
                shared.pong = String::from_utf8_lossy(value).into_owned();
            }
        }
        return;
    }
    if payload.starts_with(b"nx-panel-map:") {
        // Browse-map input routing is a Windows media feature; drop it.
        return;
    }
    if payload.len() > MAX_REQUEST_BYTES {
        return;
    }
    if let Ok(mut shared) = shared.lock() {
        if shared.inbox.len() < 64 {
            let generation = shared.generation;
            shared.inbox.push_back(IncomingWebMessage {
                origin: SYNTHETIC_ORIGIN.to_owned(),
                is_main_frame: true,
                document_kind: DocumentKind::Desktop,
                navigation_generation: generation,
                payload: payload.to_vec(),
            });
        }
    }
}

impl crate::updater::Readiness for UnixWebViewHost {
    fn window_ready(&mut self, _timeout: std::time::Duration) -> std::io::Result<bool> {
        Ok(self.inner.as_ref().is_some_and(|inner| inner.ready))
    }
    fn bridge_and_app_ready(&mut self, _timeout: std::time::Duration) -> std::io::Result<bool> {
        self.window_ready(_timeout)
    }
}
