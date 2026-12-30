//! WebView2 single-document host. Only the synthetic top-level URL receives
//! the embedded panel; no development server, local file mapping or remote UI.
use super::{
    com::*,
    window::{messages, Bounds, Window},
    DocumentKind, HostedDocument, IncomingWebMessage, PanelReply, WebViewConfig, MAX_REQUEST_BYTES,
    SYNTHETIC_ORIGIN, SYNTHETIC_URL,
};
use crate::{
    panel_focus::BlurLeases,
    remote_media_channel::{panel::Map, MediaChannels},
    service::SwitchNotice,
};
use nx_vault::json::Json;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    path::Path,
    ptr::null_mut,
    rc::Rc,
    time::{Duration, Instant},
};
#[link(name = "shlwapi")]
extern "system" {
    fn SHCreateMemStream(bytes: *const u8, len: u32) -> Ptr;
}
use super::win32;

pub(super) struct Loader(pub(super) Ptr);
impl Drop for Loader {
    fn drop(&mut self) {
        if self.0.is_null() {
            return;
        }
        unsafe {
            win32::FreeLibrary(self.0);
        }
    }
}

fn check_creation(hr: i32) -> Result<()> {
    match hr as u32 {
        0x80070002 | 0x8007007e | 0x8007007f => Err(super::WebViewError::webview2_unavailable(
            "WebView2 file or entry point missing",
        )),
        _ => check(hr),
    }
}

fn wait_object(id: u128, start: impl FnOnce(Ptr) -> i32) -> Result<Com> {
    let result = Rc::new(RefCell::new(None));
    let out = result.clone();
    let cb = Handler::completion(id, move |hr, p| {
        *out.borrow_mut() = Some(check_creation(hr).and_then(|_| Com::retain(p)));
        Ok(())
    });
    check_creation(start(cb.0))?;
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(v) = result.borrow_mut().take() {
            return v;
        }
        if Instant::now() >= end || !messages() {
            return Err(error("WebView2 initialization timeout"));
        }
    }
}
fn environment(name: &str, dir: &Path) -> Result<(Loader, Com)> {
    if !dir.is_absolute() {
        return Err(error("Private directory must be absolute"));
    }
    nx_vault::atomic::assert_safe_path(dir).map_err(|_| error("Unsafe profile directory"))?;
    std::fs::create_dir_all(dir).map_err(|_| error("Cannot create private directory"))?;
    let folder = wide(dir.to_str().ok_or_else(|| error("Invalid profile path"))?);
    #[cfg(nx_static_webview)]
    if name == super::WEBVIEW2_LOADER_DLL {
        extern "system" {
            fn CreateCoreWebView2EnvironmentWithOptions(
                browser: *const u16,
                folder: *const u16,
                options: Ptr,
                callback: Ptr,
            ) -> i32;
        }
        let env = wait_object(0x4e8a3389_c9d8_4bd2_b6b5_124fee6cc14d, |cb| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                std::ptr::null(),
                folder.as_ptr(),
                null_mut(),
                cb,
            )
        })?;
        return Ok((Loader(null_mut()), env));
    }
    #[cfg(not(any(debug_assertions, test)))]
    return Err(super::WebViewError::webview2_unavailable(
        "Dynamic loader disabled",
    ));
    #[cfg(any(debug_assertions, test))]
    {
        // SAFETY: the module stays live through all interface releases. The export
        // signature is CreateCoreWebView2EnvironmentWithOptions from WebView2.h.
        let raw = unsafe { win32::LoadLibraryExW(wide(name).as_ptr(), null_mut(), 0xa00) };
        if raw.is_null() {
            return Err(super::WebViewError::webview2_unavailable(
                "Cannot load WebView2 runtime loader",
            ));
        }
        let module = Loader(raw);
        let export = unsafe {
            win32::GetProcAddress(raw, c"CreateCoreWebView2EnvironmentWithOptions".as_ptr())
        }
        .ok_or_else(|| super::WebViewError::webview2_unavailable("Missing WebView2 export"))?;
        let create: unsafe extern "system" fn(*const u16, *const u16, Ptr, Ptr) -> i32 =
            unsafe { std::mem::transmute(export) };
        let env = wait_object(0x4e8a3389_c9d8_4bd2_b6b5_124fee6cc14d, |cb| unsafe {
            create(std::ptr::null(), folder.as_ptr(), null_mut(), cb)
        })?;
        Ok((module, env))
    }
}

type Inbox = Rc<RefCell<VecDeque<(IncomingWebMessage, u64)>>>;
impl Panel {
    pub(super) fn switch_notice(&self, id: Option<&str>, notice: SwitchNotice) {
        let message = Json::object([
            ("event", "switch_notice".into()),
            ("operation_id", id.map_or(Json::Null, Json::from)),
            ("result", notice.is_result().into()),
            ("start", notice.begins().into()),
            ("active", notice.in_progress().into()),
            ("persistent", notice.needs_attention().into()),
            ("resume_outcome", notice.resume_outcome().into()),
            ("tone", notice.tone().into()),
            ("text", notice.display_text().into()),
        ]);
        if let Ok(json) = message.to_compact() {
            let _ = invoke!(self.view.0,32,i32,*const u16=>wide(&json).as_ptr());
        }
    }
}

pub(super) struct Panel {
    view: Rc<Com>,
    controller: Com,
    appearance: Option<(bool, bool)>,
    env: Rc<Com>,
    backdrop: Option<super::backdrop::Backdrop>,
    pub(super) window: Window,
    inbox: Inbox,
    browse: Rc<RefCell<Option<std::sync::Arc<Map>>>>,
    loaded: bool,
    pub ready: bool,
    delivered: bool,
    confirmed: Rc<Cell<bool>>,
    pong: Rc<RefCell<String>>,
    js_visible: bool,
    cleared: Rc<Cell<u64>>,
    clear_pending: Option<(u64, Instant)>,
    layout: Option<(i32, i32, u32, Option<(bool, bool)>)>,
    isolated: bool,
    reopen: bool,
    rebuilding: Option<(Instant, Rc<RefCell<Option<Result<Com>>>>)>,
    _module: Loader,
    _sta: Apartment,
}
impl Panel {
    pub fn new(
        name: &str,
        dir: &Path,
        config: &WebViewConfig,
        shell: &mut Option<Window>,
    ) -> Result<Self> {
        let window = shell
            .as_mut()
            .ok_or_else(|| error("Missing native window"))?;
        let sta = Apartment::new()?;
        let (module, env) = environment(name, dir)?;
        let env10 = env.query(iid(0xee0eb9df_6f12_46ce_b53f_3f47b9c928e0))?;
        let options = env10.object(20)?;
        options.flag(6, 1)?; // InPrivate; never share normal Edge cookies.
        let controller = wait_object(
            0x6c4819f3_c9b7_4260_8127_c9f5bde7f68c,
            |cb| invoke!(env10.0,21,i32,Ptr=>window.hwnd,Ptr=>options.0,Ptr=>cb),
        )?;
        let prepared = (|| -> Result<Rc<Com>> {
            let view = Rc::new(controller.object(25)?);
            let settings = view.object(3)?;
            for slot in [8, 10, 12, 14, 16, 18, 20] {
                settings.flag(slot, 0)?;
            }
            let rect = window.position();
            check(invoke!(controller.0,6,i32,Bounds=>rect))?;
            controller.flag(4, 1)?;
            Ok(view)
        })();
        let view = prepared.inspect_err(|_| {
            invoke!(controller.0, 24, i32);
        })?;
        window.restyle = false;
        if !config.hidden {
            window.show();
        }
        let window = shell.take().unwrap();
        Ok(Self {
            view,
            controller,
            appearance: None,
            env: Rc::new(env),
            backdrop: None,
            window,
            inbox: Rc::default(),
            browse: Rc::default(),
            loaded: false,
            ready: false,
            delivered: false,
            confirmed: Rc::default(),
            pong: Rc::default(),
            js_visible: false,
            cleared: Rc::default(),
            clear_pending: None,
            layout: None,
            isolated: false,
            reopen: false,
            rebuilding: None,
            _module: module,
            _sta: sta,
        })
    }
    // Keep the native HWND and tray alive. Poll the asynchronous COM completion
    // from the normal loop so remote and quota work continue during recovery.
    pub fn isolate(&mut self) {
        self.reopen |= self.window.visible();
        self.window.hide();
        self.ready = false;
        self.js_visible = false;
        self.clear_pending = None;
        self.cleared = Rc::default();
        self.layout = None;
        self.loaded = false;
        self.delivered = false;
        self.inbox = Rc::default();
        self.confirmed = Rc::default();
        self.browse = Rc::default();
        self.pong = Rc::default();
        self.rebuilding = None;
        if !self.isolated {
            invoke!(self.controller.0, 24, i32);
        }
        self.isolated = true;
    }
    pub fn retry_requested(&self) -> bool {
        self.window.visible()
    }
    pub fn rebuild(&mut self) -> Result<bool> {
        if let Some((since, result)) = &self.rebuilding {
            let Some(controller) = result.borrow_mut().take() else {
                return if since.elapsed() > Duration::from_secs(15) {
                    Err(error("Panel timeout"))
                } else {
                    Ok(false)
                };
            };
            self.rebuilding = None;
            self.controller = controller?;
            self.isolated = false;
            self.view = Rc::new(self.controller.object(25)?);
            let settings = self.view.object(3)?;
            for slot in [8, 10, 12, 14, 16, 18, 20] {
                settings.flag(slot, 0)?
            }
            self.bounds()?;
            self.controller.flag(4, 1)?;
            if std::mem::take(&mut self.reopen) {
                self.window.show();
            }
            return Ok(true);
        }
        let env = self
            .env
            .query(iid(0xee0eb9df_6f12_46ce_b53f_3f47b9c928e0))?;
        let options = env.object(20)?;
        options.flag(6, 1)?;
        let result = Rc::new(RefCell::new(None));
        let out = Rc::downgrade(&result);
        let cb = Handler::completion(0x6c4819f3_c9b7_4260_8127_c9f5bde7f68c, move |hr, p| {
            if let Some(out) = out.upgrade() {
                *out.borrow_mut() = Some(check(hr).and_then(|_| Com::retain(p)))
            } else if hr >= 0 && !p.is_null() {
                invoke!(p, 24, i32);
            }
            Ok(())
        });
        check(invoke!(env.0,21,i32,Ptr=>self.window.hwnd,Ptr=>options.0,Ptr=>cb.0))?;
        self.rebuilding = Some((Instant::now(), result));
        Ok(false)
    }
    fn bounds(&mut self) -> Result<()> {
        let old = self.window.rect;
        let rect = self.window.position();
        let (w, h) = (rect.2, rect.3);
        self.window.restyle = false;
        let layout = (w, h, self.window.dpi, self.appearance);
        if self.layout == Some(layout) {
            if old != self.window.rect {
                self.window.move_edges();
            }
            return Ok(());
        }
        check(invoke!(self.controller.0,6,i32,Bounds=>rect))?;
        self.layout = Some(layout);
        if let Some((dark, glass)) = self.appearance {
            let mode = super::material::apply(
                &mut self.backdrop,
                self.window.hwnd,
                &self.controller,
                w,
                h,
                dark,
                glass,
            );
            self.window.shape(w, h, dark, mode == "blur");
            self.script(&format!(
                "window.nxNativeBackdrop?.('{mode}',{{width:{w},height:{h}}})"
            ))?;
        }
        Ok(())
    }
    #[cfg(test)]
    pub fn observe_denied_navigation(&self) -> Result<Rc<Cell<bool>>> {
        let denied = Rc::new(Cell::new(false));
        let complete = denied.clone();
        self.view
            .listen(15, 0xd33a35bf_1c49_4f98_93ab_006e0533fe1c, move |a| {
                let mut success = 0;
                check(invoke!(a,3,i32,*mut i32=>&mut success))?;
                complete.set(success == 0);
                Ok(())
            })?;
        Ok(denied)
    }

    #[cfg(test)]
    pub fn verify_edges(&mut self) {
        assert!(self.backdrop.is_some(), "no backdrop");
        self.bounds().unwrap();
        self.window.show();
        self.window.check_layers(true);
        self.pump(&|| false).unwrap();
        self.window.hide();
        self.window.check_layers(false);
        self.notify_visibility(false).unwrap();
    }
    pub fn load(&mut self, generation: u64, doc: &HostedDocument) -> Result<()> {
        if self.loaded || doc.kind != DocumentKind::Desktop || doc.url != SYNTHETIC_URL {
            return Err(error("Untrusted or repeated navigation"));
        }
        self.loaded = true;
        let view = &self.view;
        let navigation = Cell::new(false);
        view.listen(7, 0x9adbe429_f36d_432b_9ddc_f8881fbd76e3, move |args| {
            if navigation.replace(true) || string(args, 3).as_deref() != Ok(SYNTHETIC_URL) {
                set(args, 8, 1)?
            }
            Ok(())
        })?;
        view.listen(17, 0x9adbe429_f36d_432b_9ddc_f8881fbd76e3, |a| set(a, 8, 1))?;
        view.listen(44, 0xd4c185fe_c81c_4989_97af_2d3fa7ab5651, |a| set(a, 6, 1))?;
        view.listen(23, 0x15e1c6a3_c72a_4df3_91d7_d097fbec6bfd, |a| set(a, 7, 2))?;
        view.query(iid(0x20d02d59_6df2_42dc_bd06_f98a694b1302))?
            .listen(75, 0xefedc989_c396_41ca_83f7_07f845a55724, |a| set(a, 5, 1))?;
        let inbox = self.inbox.clone();
        let confirmed = self.confirmed.clone();
        let cleared = self.cleared.clone();
        let pong = self.pong.clone();
        let browse = self.browse.clone();
        let hwnd = self.window.hwnd as isize;
        // CoreWebView2.WebMessageReceived is top-level only. No frame handlers.
        view.listen(34, 0x57213f19_00e6_49fa_8e07_898ea01ecbd2, move |args| {
            if string(args, 3)? != SYNTHETIC_URL {
                return Ok(());
            }
            let payload = string(args, 5)?.into_bytes();
            if let Some(data) = payload.strip_prefix(b"nx-panel-map:") {
                *browse.borrow_mut() = Map::parse(hwnd, data);
                return Ok(());
            }
            if let Some(value) = payload.strip_prefix(b"nx-health:") {
                if value.len() == 32 {
                    *pong.borrow_mut() = String::from_utf8_lossy(value).into_owned();
                }
                return Ok(());
            }
            if let Some(value) = payload.strip_prefix(b"nx-cleared:") {
                if let Ok(epoch) = String::from_utf8_lossy(value).parse() {
                    cleared.set(epoch);
                }
                return Ok(());
            }
            if payload == b"nx-panel-ready" {
                confirmed.set(true);
                return Ok(());
            }
            let mut q = inbox.borrow_mut();
            if q.len() < 64 && payload.len() <= MAX_REQUEST_BYTES {
                q.push_back((
                    IncomingWebMessage {
                        origin: SYNTHETIC_ORIGIN.into(),
                        is_main_frame: true,
                        document_kind: DocumentKind::Desktop,
                        navigation_generation: generation,
                        payload,
                    },
                    super::window::display_generation(),
                ));
            }
            Ok(())
        })?;
        let env = self.env.clone();
        let body = doc.body.clone();
        let served = Rc::new(Cell::new(false));
        let once = served.clone();
        view.listen(55, 0xab00b74c_15f1_4646_80e8_e76341d25d71, move |args| {
            let request = object(args, 3)?;
            let allow = string(request.0, 3)? == SYNTHETIC_URL
                && string(request.0, 5)? == "GET" && !once.replace(true);
            let bytes = if allow { body.as_slice() } else { b"Denied" };
            // SHCreateMemStream copies the embedded data and returns an owned IStream.
            let stream = Com::owned(unsafe { SHCreateMemStream(bytes.as_ptr(), bytes.len() as u32) })?;
            let reason = wide(if allow { "OK" } else { "Forbidden" });
            let headers = wide(concat!(
                "Content-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\n",
                "X-Content-Type-Options: nosniff\r\n",
                "Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; ",
                "style-src 'unsafe-inline'; img-src data: blob:; font-src data:; ",
                "frame-ancestors 'none'; form-action 'none'; base-uri 'none'\r\n"
            ));
            let mut response = null_mut();
            check(invoke!(env.0, 4, i32, Ptr => stream.0, i32 => if allow {200} else {403},
                *const u16 => reason.as_ptr(), *const u16 => headers.as_ptr(), *mut Ptr => &mut response))?;
            let response = Com::owned(response)?;
            check(invoke!(args, 5, i32, Ptr => response.0))
        })?;
        check(invoke!(view.0,57,i32,*const u16=>wide("*").as_ptr(),i32=>0))?;
        let finished = Rc::new(Cell::new(None));
        let status = finished.clone();
        view.listen(15, 0xd33a35bf_1c49_4f98_93ab_006e0533fe1c, move |a| {
            let mut ok = 0;
            check(invoke!(a,3,i32,*mut i32=>&mut ok))?;
            status.set(Some(ok != 0));
            Ok(())
        })?;
        check(invoke!(view.0,5,i32,*const u16=>wide(SYNTHETIC_URL).as_ptr()))?;
        let end = Instant::now() + Duration::from_secs(15);
        while finished.get().is_none() {
            if Instant::now() >= end || !messages() {
                return Err(error("Panel navigation timeout"));
            }
        }
        if finished.get() != Some(true) || !served.get() || string(view.0, 4)? != SYNTHETIC_URL {
            return Err(error("Embedded page unavailable"));
        }
        Ok(())
    }
    pub fn script(&self, code: &str) -> Result<()> {
        check(invoke!(self.view.0,29,i32,*const u16=>wide(code).as_ptr(),Ptr=>null_mut()))
    }
    pub fn take(&self) -> Option<(IncomingWebMessage, u64)> {
        self.inbox.borrow_mut().pop_front()
    }
    pub fn reply(&mut self, reply: &PanelReply) -> Result<()> {
        check(invoke!(self.view.0,32,i32,*const u16=>wide(&reply.message.text()).as_ptr()))?;
        self.delivered |= reply.delivered;
        if reply.hide {
            self.window.hide();
            self.notify_visibility(false)?;
        }
        if let Some(appearance) = reply.appearance {
            if self.appearance != Some(appearance) {
                self.appearance = Some(appearance);
                self.window.restyle = true;
            }
        }
        if let Some(view) = reply.view {
            if view != self.window.view {
                self.window.view = view;
                self.window.restyle = true;
            }
        }
        Ok(())
    }
    pub(super) fn notify_visibility(&mut self, visible: bool) -> Result<()> {
        if self.js_visible != visible {
            self.browse.borrow_mut().take();
            if visible {
                self.script("window.nxShown()")?;
            } else {
                // Hide the renderer immediately. A rapid reopen may show the
                // native background, never the old credential form.
                self.controller.flag(4, 0)?;
                let epoch = self.window.generation();
                self.cleared.set(epoch.wrapping_sub(1));
                self.clear_pending = Some((epoch, Instant::now()));
                self.script(&format!(
                    "window.nxHidden();window.chrome.webview.postMessage('nx-cleared:{epoch}')"
                ))?;
            }
            self.js_visible = visible;
        }
        if let Some((epoch, since)) = self.clear_pending {
            if self.cleared.get() == epoch {
                self.controller.flag(4, 1)?;
                self.clear_pending = None;
            } else if since.elapsed() >= Duration::from_secs(15) {
                return Err(error("Panel cleanup timed out"));
            }
        }
        Ok(())
    }
    #[cfg(all(test, nx_static_webview))]
    pub fn renderer_visible(&self) -> bool {
        let mut visible = 0;
        check(invoke!(self.controller.0,3,i32,*mut i32=>&mut visible)).unwrap();
        visible != 0 && self.js_visible && self.clear_pending.is_none()
    }

    pub(super) fn poll_input(&self, media: &MediaChannels, allowed: bool) {
        let map = if allowed && self.ready && self.clear_pending.is_none() && self.window.visible()
        {
            self.browse.borrow().clone()
        } else {
            None
        };
        media.poll_panel(map, |script| {
            let _ = self.script(script);
        });
    }
    pub fn notify(&mut self, message: &str) -> bool {
        self.window.notify(message)
    }
    pub(super) fn health(&self, token: Option<&str>) -> Option<isize> {
        (self.ready
            && self.window.tray_added()
            && token.is_none_or(|token| self.pong.borrow().as_str() == token))
        .then_some(self.window.hwnd as isize)
    }
    #[cfg(all(test, nx_static_webview))]
    pub(super) fn ping_received(&self, challenge: &str) -> bool {
        self.ready && self.pong.borrow().as_str() == challenge
    }
    #[cfg(all(test, nx_static_webview))]
    pub(super) fn register_fixture_icon(&mut self) {
        self.window.register_fixture_icon();
    }
    pub(super) fn activate(&mut self, leases: BlurLeases) {
        self.window.attach(leases);
        self.window.show();
    }

    pub fn pump(&mut self, connected: &dyn Fn() -> bool) -> Result<bool> {
        if !self.window.update(connected) {
            return Ok(false);
        }
        if self.isolated {
            return Ok(true);
        }
        self.ready = self.delivered && self.confirmed.get();
        let visible = self.window.visible();
        if self.window.restyle {
            self.bounds()?;
        }
        self.notify_visibility(visible)?;
        if std::mem::take(&mut self.window.exit_requested) && visible && self.ready {
            self.script("window.nxOpenExit()")?;
        }
        if visible
            && self.clear_pending.is_none()
            && std::mem::take(&mut self.window.focus_requested)
        {
            check(invoke!(self.controller.0,12,i32,i32=>0))?;
        }
        Ok(true)
    }
}
impl Drop for Panel {
    fn drop(&mut self) {
        if !self.isolated {
            invoke!(self.controller.0, 24, i32);
        }
    }
}
