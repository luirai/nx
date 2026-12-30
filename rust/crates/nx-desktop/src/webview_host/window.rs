//! Win32 messages are collected first. WebView and service calls happen
//! outside the window procedure so nested COM message loops cannot reenter them.
use super::com::*;
use crate::panel_focus::{BlurLeases, BlurReason};
use crate::shell::{
    self, FocusGuardController, GuardObservation, PanelView, TrayController, Win32TrayPort,
};
use std::{
    cell::{Cell, RefCell},
    ptr::null_mut,
    sync::mpsc,
    time::{Duration, Instant},
};
#[repr(C)]
struct Class {
    style: u32,
    proc: extern "system" fn(Ptr, u32, usize, isize) -> isize,
    cls: i32,
    wnd: i32,
    instance: Ptr,
    icon: Ptr,
    cursor: Ptr,
    background: Ptr,
    menu: *const u16,
    name: *const u16,
}
#[repr(C)]
pub(super) struct Bounds(pub i32, pub i32, pub i32, pub i32);
#[repr(C)]
struct Msg {
    hwnd: Ptr,
    msg: u32,
    w: usize,
    l: isize,
    time: u32,
    x: i32,
    y: i32,
    private: u32,
}
#[link(name = "user32")]
extern "system" {
    fn CreatePopupMenu() -> Ptr;
    fn MessageBoxW(owner: Ptr, text: *const u16, title: *const u16, flags: u32) -> i32;
    fn AppendMenuW(menu: Ptr, flags: u32, id: usize, label: *const u16) -> i32;
    fn TrackPopupMenu(
        menu: Ptr,
        flags: u32,
        x: i32,
        y: i32,
        reserved: i32,
        owner: Ptr,
        rect: Ptr,
    ) -> i32;
    fn DestroyMenu(menu: Ptr) -> i32;
    fn PostMessageW(hwnd: Ptr, msg: u32, w: usize, l: isize) -> i32;
    fn IsIconic(hwnd: Ptr) -> i32;
    fn RegisterClassW(c: *const Class) -> u16;
    fn UnregisterClassW(name: *const u16, module: Ptr) -> i32;
    fn RegisterWindowMessageW(name: *const u16) -> u32;
    fn CreateWindowExW(
        ex: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: Ptr,
        menu: Ptr,
        instance: Ptr,
        param: Ptr,
    ) -> Ptr;
    fn DestroyWindow(h: Ptr) -> i32;
    fn DefWindowProcW(h: Ptr, m: u32, w: usize, l: isize) -> isize;
    fn PeekMessageW(msg: *mut Msg, h: Ptr, first: u32, last: u32, remove: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn SetWindowPos(h: Ptr, after: Ptr, x: i32, y: i32, w: i32, height: i32, flags: u32) -> i32;
    fn ShowWindow(h: Ptr, action: i32) -> i32;
    fn SetForegroundWindow(h: Ptr) -> i32;
    fn IsWindowVisible(h: Ptr) -> i32;
    fn MsgWaitForMultipleObjectsEx(
        count: u32,
        handles: *const Ptr,
        timeout: u32,
        mask: u32,
        flags: u32,
    ) -> u32;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Ptr;
}
thread_local! {
 static ACTIONS: RefCell<std::collections::VecDeque<Action>> = const { RefCell::new(std::collections::VecDeque::new()) };
 static RESTART:Cell<u32>=const{Cell::new(0)};
 static PANEL_PORT:RefCell<BlurLeases>=RefCell::new(BlurLeases::default());
 static CLEANUP: Cell<Option<mpsc::Receiver<()>>> = const { Cell::new(None) };
 static POWER:Cell<Option<bool>>=const{Cell::new(None)};
 static PANEL_OPENED:Cell<bool>=const{Cell::new(false)};
}

// Both WndProc and WebView callbacks run on this STA, including nested
// modal loops. Read the attached lifecycle without borrowing Window.
pub(super) fn display_generation() -> u64 {
    PANEL_PORT.with_borrow(BlurLeases::generation)
}

const TRAY_ID: u32 = 1;
const WM_ENDSESSION: u32 = 0x16;
// Allow for the service's 750 ms input-release budget, never wait on join here.
const SESSION_BUDGET: Duration = Duration::from_secs(1);

pub(super) fn watch_cleanup(done: mpsc::Receiver<()>) -> impl Drop {
    struct Watch;
    impl Drop for Watch {
        fn drop(&mut self) {
            CLEANUP.take();
        }
    }
    CLEANUP.set(Some(done));
    Watch
}

fn end_session(hwnd: Ptr) {
    let deadline = Instant::now() + SESSION_BUDGET;
    // Signal the service and close dialog admission even inside TrackPopupMenu.
    if !PANEL_PORT.with_borrow(BlurLeases::end_session) {
        return;
    }
    // A nested message may interrupt a mutable Window borrow. NIM_DELETE only
    // needs the icon key, so never borrow the live controller from the WndProc.
    if !hwnd.is_null() {
        TrayController::new(Win32TrayPort, hwnd as isize, TRAY_ID, "").destroy();
        unsafe {
            ShowWindow(hwnd, 0);
        }
    }
    if let Some(done) = CLEANUP.take() {
        let _ = done.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    }
}

pub(super) fn quota_environment() -> (Option<bool>, bool) {
    (POWER.take(), PANEL_OPENED.take())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Toggle(Option<shell::Point>),
    Open,
    Close,
    Stop,
    Readd,
    Blur(u64),
    Restyle(bool),
    Menu,
}
use Action::*;

fn enqueue(action: Action) {
    ACTIONS.with_borrow_mut(|q| q.push_back(action));
}

fn next_action() -> Option<Action> {
    ACTIONS.with_borrow_mut(|q| q.pop_front())
}

const WAKE: u32 = 0x8000 + 4;
pub(super) fn wake(hwnd: isize) {
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as Ptr, WAKE, 0, 0);
        }
    }
}

extern "system" fn procedure(h: Ptr, m: u32, w: usize, l: isize) -> isize {
    let action = match m {
        shell::WM_TRAYCALLBACK => match l as u32 & 0xffff {
            shell::WM_LBUTTONUP => Toggle((l as u32 >> 16 == 1).then_some(shell::Point {
                x: w as i16 as i32,
                y: (w >> 16) as i16 as i32,
            })),
            shell::WM_RBUTTONUP | shell::WM_CONTEXTMENU => Menu,
            shell::NIN_BALLOONUSERCLICK => Open,
            _ => return 0,
        },
        WAKE => return 0,
        shell::WM_TRAY_SHOW => Open,
        WM_ENDSESSION => {
            if w != 0 {
                end_session(h);
            }
            return 0;
        }
        shell::WM_STOP | 0x10 if PANEL_PORT.with_borrow(|l| l.holds(BlurReason::NativeDialog)) => {
            return 0
        }
        shell::WM_STOP => Stop,
        0x10 => Close,
        0x218 => {
            match w {
                4 => POWER.set(Some(false)),
                18 => POWER.set(Some(true)),
                _ => {}
            }
            return unsafe { DefWindowProcW(h, m, w, l) };
        }
        0x1a | 0x31a | 0x31e | 0x2e0 | 0x7e => {
            enqueue(Restyle(matches!(m, 0x1a | 0x31a | 0x2e0)));
            return unsafe { DefWindowProcW(h, m, w, l) };
        }
        0x06 if w & 0xffff == 0 => {
            PANEL_PORT.with_borrow(|leases| {
                let revision = leases.revision();
                if !leases.suppressed() {
                    enqueue(Blur(revision));
                }
            });
            return 0;
        }
        _ if m != 0 && m == RESTART.get() => Readd,
        _ => return unsafe { DefWindowProcW(h, m, w, l) },
    };
    enqueue(action);
    0
}

#[test]
fn tray_stop_shuts_down_connected_phone_without_confirmation() {
    use super::{DynamicWebView2Host, PanelState, Service, WebViewConfig, WebViewRuntime};
    let mut service = Service::new();
    let phone = service.connect_test_phone();
    let leases = service.blur_leases().clone();
    let mut host = DynamicWebView2Host::new();
    host.shell = Some(Window::new(leases.clone()).unwrap());
    let mut runtime = WebViewRuntime::new(host, service);
    enqueue(Stop);
    let mut state = PanelState::default();
    assert!(!runtime
        .pump_panel(&mut state, &WebViewConfig::default(), false)
        .unwrap());
    assert!(!runtime.host().shell.as_ref().unwrap().visible());
    assert!(leases.native_dialog().is_none());
    runtime.destroy();
    assert!(runtime.bridge.as_ref().unwrap().service().is_quitting());
    let deadline = Instant::now() + Duration::from_secs(1);
    while phone.live() {
        assert!(Instant::now() < deadline, "phone channel still open");
        std::thread::yield_now();
    }
}

#[test]
fn tray_stop_without_webview_exits_on_first_pump() {
    use super::{DynamicWebView2Host, WebViewHost};
    let leases = BlurLeases::default();
    let mut host = DynamicWebView2Host::with_loader_name("nx-missing-loader-test.dll");
    host.shell = Some(Window::new(leases.clone()).unwrap());
    host.missing_runtime = true;
    host.isolate_panel();
    assert!(host.shell.as_ref().unwrap().dependency_missing);
    enqueue(Stop);
    assert!(!host.pump().unwrap());
    assert!(leases.native_dialog().is_none());
    assert!(!host.shell.as_ref().unwrap().visible());
}

#[test]
fn blur_leases_gate_native_activation_events() {
    let leases = BlurLeases::default();
    PANEL_PORT.with(|panel| *panel.borrow_mut() = leases.clone());
    let remote = leases.acquire(BlurReason::Remote);
    let switch = leases.acquire(BlurReason::Switch);
    procedure(null_mut(), 0x06, 0, 0);
    assert_eq!(next_action(), None);
    drop(switch);
    procedure(null_mut(), 0x06, 0, 0);
    assert_eq!(next_action(), None);
    drop(remote);
    procedure(null_mut(), 0x06, 0, 0);
    assert_eq!(next_action(), Some(Blur(leases.revision())));
    PANEL_PORT.with(|panel| *panel.borrow_mut() = BlurLeases::default());
}
// RegisterHotKey(NULL, ...) targets the thread that owns Service.
pub(super) fn take_hotkey() -> Option<i32> {
    unsafe {
        let mut msg: Msg = std::mem::zeroed();
        (PeekMessageW(&mut msg, -1isize as Ptr, 0x312, 0x312, 1) != 0 && msg.msg == 0x312)
            .then_some(msg.w as i32)
    }
}

pub(super) fn messages() -> bool {
    dispatch(false)
}

fn dispatch(interactive: bool) -> bool {
    // During COM initialization we must finish pumping before consuming actions.
    unsafe {
        let mut msg: Msg = std::mem::zeroed();
        for index in 0..96 {
            if interactive && ACTIONS.with_borrow(|q| !q.is_empty()) {
                break;
            }
            if PeekMessageW(&mut msg, null_mut(), 0, 0, 1) == 0 {
                if index == 0 && (!interactive || ACTIONS.with_borrow(|q| q.is_empty())) {
                    MsgWaitForMultipleObjectsEx(0, std::ptr::null(), 12, 0x04ff, 4);
                    continue;
                }
                break;
            }
            if msg.msg == 0x12 {
                return false;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    true
}

pub(super) struct Window {
    pub hwnd: Ptr,
    module: Ptr,
    name: Vec<u16>,
    tray: TrayController<Win32TrayPort>,
    retry: Instant,
    fallback_shown: bool,
    pub view: PanelView,
    focus: FocusGuardController,
    pub dependency_missing: bool,
    anchor: Option<shell::Rect>,
    pub rect: Option<shell::Rect>,
    pub dpi: u32,
    pub focus_requested: bool,
    pub restyle: bool,
    edges: super::corners::Edges,
    _network_changes: Option<crate::service::NetworkChanges>,
}
impl Window {
    pub fn new(blur_leases: BlurLeases) -> Result<Self> {
        let name = if cfg!(test) {
            // Parallel fixtures register and unregister their own Win32 classes.
            wide(&format!(
                "ChatGPTnxIsolatedTestPanel{:?}",
                std::thread::current().id()
            ))
        } else {
            wide(shell::TRAY_WINDOW_CLASS)
        };
        ACTIONS.with_borrow_mut(|q| q.clear());
        // SAFETY: class data and terminated names are valid through registration;
        // the owned HWND is destroyed before unregistering its class.
        unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            let class = Class {
                style: 0,
                proc: procedure,
                cls: 0,
                wnd: 0,
                instance: module,
                icon: shell::win32::window_icon(),
                cursor: null_mut(),
                background: 6usize as Ptr, // COLOR_WINDOW + 1, safe placeholder until the view is ready.
                menu: std::ptr::null(),
                name: name.as_ptr(),
            };
            if RegisterClassW(&class) == 0 {
                return Err(error("Cannot register panel class"));
            }
            RESTART.set(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()));
            let hwnd = CreateWindowExW(
                0x88,
                name.as_ptr(),
                wide("nx").as_ptr(),
                0x80000000,
                0,
                0,
                312,
                458,
                null_mut(),
                null_mut(),
                module,
                null_mut(),
            );
            if hwnd.is_null() {
                UnregisterClassW(name.as_ptr(), module);
                return Err(error("Cannot create panel"));
            }
            windows_sys::Win32::UI::WindowsAndMessaging::ChangeWindowMessageFilterEx(
                hwnd,
                shell::WM_TRAY_SHOW,
                1,
                null_mut(),
            );
            let tray = TrayController::new(Win32TrayPort, hwnd as isize, TRAY_ID, "nx");
            PANEL_PORT.with(|panel| *panel.borrow_mut() = blur_leases.clone());
            Ok(Self {
                hwnd,
                module,
                name,
                tray,
                retry: Instant::now(),
                fallback_shown: false,
                view: PanelView::Home,
                focus: FocusGuardController::with_blur_leases(blur_leases),
                dependency_missing: false,
                anchor: None,
                rect: None,
                dpi: 0,
                focus_requested: false,
                restyle: false,
                edges: Default::default(),
                _network_changes: (!cfg!(test)).then(crate::service::NetworkChanges::register),
            })
        }
    }
    pub fn position(&mut self) -> Bounds {
        let hwnd = self.hwnd as isize;
        if self.anchor.is_none() {
            self.anchor = shell::win32::tray_icon_rect(hwnd, TRAY_ID);
        }
        let icon = self.anchor;
        self.dpi = shell::window_dpi(hwnd);
        let cursor = if icon.is_none() {
            shell::win32::cursor_pos().unwrap_or_default()
        } else {
            shell::Point::default()
        };
        let point = icon.unwrap_or(shell::Rect::new(
            cursor.x,
            cursor.y,
            cursor.x + 1,
            cursor.y + 1,
        ));
        let (monitor, work) = shell::monitor_for_rect(point).unwrap_or((point, point));
        let rect = shell::place_at_tray(icon, cursor, work, monitor, self.view, self.dpi);
        if self.rect != Some(rect) {
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    (-1isize) as Ptr,
                    rect.left,
                    rect.top,
                    rect.width(),
                    rect.height(),
                    0x10,
                );
            }
            self.rect = Some(rect);
        }
        Bounds(0, 0, rect.width(), rect.height())
    }
    pub fn move_edges(&self) {
        if let Some(rect) = self.rect {
            let r = ((16 * self.dpi + 48) / 96).max(1) as i32;
            self.edges.reposition(rect, r);
        }
    }
    pub fn shape(&mut self, w: i32, h: i32, dark: bool, glass: bool) {
        let r = ((16 * self.dpi + 48) / 96).max(1) as i32;
        let bgra = match (glass, dark) {
            (true, true) => [255, 237, 226, 59],
            (true, false) => [255, 255, 255, 196],
            (false, true) => [29, 29, 29, 255],
            (false, false) => [255; 4],
        };
        if !self.edges.apply(self.hwnd, w, h, r, bgra) {
            self.edges.reset(self.hwnd);
        }
        self.edges
            .visible(unsafe { IsWindowVisible(self.hwnd) } != 0);
    }
    #[cfg(test)]
    pub fn check_layers(&self, visible: bool) {
        self.edges.check(visible);
    }
    pub(super) fn lifecycle(&self) -> &BlurLeases {
        &self.focus.panel
    }
    pub fn visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd) != 0 && IsIconic(self.hwnd) == 0 }
    }
    pub fn generation(&self) -> u64 {
        self.focus.display_generation()
    }

    pub fn hide(&mut self) {
        self.focus.hide();
        self.focus_requested = false;
        self.edges.visible(false);
        unsafe {
            ShowWindow(self.hwnd, 0);
        }
    }

    pub fn show(&mut self) {
        if self.dependency_missing {
            let Some(_dialog) = self.focus.panel.native_dialog() else {
                return;
            };
            unsafe {
                MessageBoxW(self.hwnd, wide("无法打开 nx 面板。请重新安装完整的 nx 和 Microsoft Edge WebView2 运行时，然后重新启动 nx。").as_ptr(), wide("缺少 WebView2 组件").as_ptr(), 0x10010);
            }
            return;
        }
        self.focus.show();
        self.focus_requested = true;
        unsafe {
            let minimized = IsIconic(self.hwnd) != 0;
            if minimized || IsWindowVisible(self.hwnd) == 0 {
                PANEL_OPENED.set(true);
                ShowWindow(self.hwnd, if minimized { 9 } else { 5 });
                self.edges.visible(true);
            }
            SetForegroundWindow(self.hwnd);
        }
    }

    fn track_tray_popup(&self) -> Option<Action> {
        let pinned = [
            BlurReason::Switch,
            BlurReason::Login,
            BlurReason::NativeDialog,
            BlurReason::AddAccount,
            BlurReason::Credentials,
        ]
        .into_iter()
        .any(|reason| self.focus.panel.holds(reason));
        let Some(point) = shell::win32::cursor_pos() else {
            return Some(Open);
        };
        let _blur = self.focus.panel.native_dialog()?;
        // TrackPopupMenu runs a nested message loop, outside the window procedure.
        // Return a command instead of invoking the service reentrantly.
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return Some(Open);
            }
            let ok = AppendMenuW(menu, 0, 1, wide("打开 nx").as_ptr()) != 0
                && AppendMenuW(
                    menu,
                    if pinned { 1 } else { 0 },
                    2,
                    wide("退出 nx").as_ptr(),
                ) != 0;
            if !ok {
                DestroyMenu(menu);
                return Some(Open);
            }
            SetForegroundWindow(self.hwnd);
            let id = TrackPopupMenu(menu, 0x102, point.x, point.y, 0, self.hwnd, null_mut());
            DestroyMenu(menu);
            PostMessageW(self.hwnd, 0, 0, 0);
            match id {
                1 => Some(Open),
                2 if !pinned => Some(Stop),
                _ => None,
            }
        }
    }
    pub fn notify(&mut self, message: &str) -> bool {
        self.tray.notify(message, "nx")
    }
    pub fn tray_added(&self) -> bool {
        !self.focus.panel.session_ended() && self.tray.added()
    }

    #[cfg(all(test, nx_static_webview))]
    pub(super) fn register_fixture_icon(&mut self) {
        self.tray.register();
    }

    #[cfg(all(test, nx_static_webview))]
    pub(super) fn verify_session_removal(&self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;
        assert!(self.tray_added());
        unsafe {
            SendMessageW(self.hwnd, WM_ENDSESSION, 1, 0);
        }
        // A fresh NIM_ADD (not the modify fallback) proves this HWND/id was
        // released synchronously, before any further pump or Window::drop.
        let mut probe = TrayController::new(Win32TrayPort, self.hwnd as isize, TRAY_ID, "nx");
        probe.register();
        let added = probe.added();
        probe.destroy();
        assert!(added);
    }

    pub(super) fn attach(&mut self, leases: BlurLeases) {
        PANEL_PORT.with(|panel| *panel.borrow_mut() = leases.clone());
        self.focus.activate(leases);
    }

    pub fn update(&mut self) -> bool {
        if !dispatch(true) || self.focus.panel.session_ended() {
            return false;
        }
        // Windows may hide or minimize the HWND independently of the WebView.
        let visible = self.visible();
        if visible != self.focus.visible() {
            if visible {
                self.focus.show()
            } else {
                self.focus.hide();
            }
        }
        let action = match next_action() {
            Some(Menu) => self.track_tray_popup(),
            other => other,
        };
        if self.focus.panel.session_ended() {
            return false;
        }
        let action = action.and_then(|a| {
            guard_exit(a, &self.focus.panel).or_else(|| {
                self.notify("请先完成当前操作或关闭对话框，再退出 nx");
                None
            })
        });
        let now = shell::observation_now_ms();
        match action {
            Some(Stop) if self.focus.panel.begin_exit() => return false,
            Some(Open) => self.show(),
            Some(Toggle(_)) if self.visible() => self.hide(),
            Some(Toggle(point)) => {
                self.show();
                if point.is_some_and(|p| !self.anchor.is_some_and(|r| r.contains(p))) {
                    self.anchor = None;
                    self.restyle = true;
                }
            }
            Some(Close) => self.hide(),
            Some(Blur(revision)) if revision == self.focus.panel.revision() => {
                self.focus.arm_blur(&GuardObservation {
                    now_ms: now,
                    ..Default::default()
                });
            }
            Some(Restyle(icon)) => {
                self.anchor = None;
                self.restyle = true;
                if icon && !cfg!(test) {
                    self.tray.refresh_icon();
                }
            }
            _ => {}
        }
        if self.focus.pending_hide().is_some_and(|p| now >= p.due_ms) {
            let observation =
                shell::observe_tray(self.hwnd as isize, TRAY_ID).unwrap_or_else(|| {
                    GuardObservation {
                        now_ms: now,
                        foreground_is_ours: shell::win32::foreground_window() == self.hwnd,
                        ..Default::default()
                    }
                });
            if self.focus.confirm_hide(&observation) {
                self.hide();
            }
        }
        if !cfg!(test)
            && !self.focus.panel.session_ended()
            && (action == Some(Readd) || !self.tray.registered() && Instant::now() >= self.retry)
        {
            if action == Some(Readd) {
                self.tray.taskbar_created();
            } else {
                self.tray.register();
            }
            self.retry = Instant::now() + Duration::from_secs(2);
            self.anchor = None;
            self.restyle = true;
            if !self.tray.registered() && !self.fallback_shown && !self.visible() {
                self.fallback_shown = true;
                self.show();
            }
        }
        true
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        PANEL_PORT.with(|panel| *panel.borrow_mut() = BlurLeases::default());
        if self.tray.registered() && !self.focus.panel.session_ended() {
            self.tray.destroy();
        }
        unsafe {
            self.edges.clear();
            DestroyWindow(self.hwnd);
            UnregisterClassW(self.name.as_ptr(), self.module);
        }
    }
}

fn guard_exit(action: Action, leases: &BlurLeases) -> Option<Action> {
    match action {
        Stop | Close
            if [
                BlurReason::Switch,
                BlurReason::Login,
                BlurReason::NativeDialog,
            ]
            .into_iter()
            .any(|r| leases.holds(r)) =>
        {
            None
        }
        Close if leases.holds(BlurReason::Setup) => Some(Stop),
        _ => Some(action),
    }
}

#[test]
fn reliability_exit_guards() {
    let leases = BlurLeases::default();
    assert_eq!(guard_exit(Close, &leases), Some(Close));
    let _setup = leases.acquire(BlurReason::Setup);
    assert_eq!(guard_exit(Close, &leases), Some(Stop));
    for reason in [
        BlurReason::Switch,
        BlurReason::Login,
        BlurReason::NativeDialog,
    ] {
        let _guard = leases.acquire(reason);
        assert_eq!(guard_exit(Stop, &leases), None);
        assert_eq!(guard_exit(Close, &leases), None);
    }
    let dialog = leases.native_dialog().unwrap();
    assert!(!leases.begin_exit());
    drop(dialog);
    assert!(leases.begin_exit());
    assert!(leases.native_dialog().is_none());
}

#[test]
fn tray_order_and_stale_visibility() {
    for event in [
        shell::WM_LBUTTONUP,
        shell::WM_LBUTTONUP,
        shell::NIN_BALLOONUSERCLICK,
        shell::WM_RBUTTONUP,
        shell::NIN_BALLOONTIMEOUT,
    ] {
        procedure(null_mut(), shell::WM_TRAYCALLBACK, 0, event as isize);
    }
    assert_eq!(next_action(), Some(Toggle(None)));
    assert_eq!(next_action(), Some(Toggle(None)));
    assert_eq!(next_action(), Some(Open));
    assert_eq!(next_action(), Some(Menu));
    assert_eq!(next_action(), None);
}

#[test]
fn end_session_stops_service_before_procedure_returns_without_update() {
    use super::{business_loop, Bridge, Events, Service, Shared};
    use std::sync::{atomic::Ordering, Arc};
    let (tx, rx) = mpsc::channel();
    let (init, leases) = mpsc::channel();
    let (events, _replies) = mpsc::channel();
    let (done, cleanup) = mpsc::channel();
    let _watch = watch_cleanup(cleanup);
    let (finished, observed) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let service = Service::new();
        init.send(service.blur_leases().clone()).unwrap();
        let shared = Arc::new(Shared::default());
        shared.generation.store(1, Ordering::Release);
        let (clean, _) = business_loop(Bridge::new(service), rx, Events(events, shared));
        std::thread::sleep(Duration::from_millis(25));
        finished.send(clean).unwrap();
        let _ = done.send(());
    });
    let leases = leases.recv().unwrap();
    PANEL_PORT.set(leases.clone());
    let menu = leases.native_dialog().unwrap();
    procedure(null_mut(), WM_ENDSESSION, 0, 0);
    assert!(!leases.session_ended());
    assert!(leases.native_dialog().is_some());
    let start = Instant::now();
    procedure(null_mut(), WM_ENDSESSION, 1, 0);
    let clean = observed.try_recv();
    eprintln!("session cleanup in {:?}", start.elapsed());
    drop(tx);
    worker.join().unwrap();
    assert_eq!(clean, Ok(true));
    drop(menu);
    assert!(leases.native_dialog().is_none());
    assert_eq!(next_action(), None);
    PANEL_PORT.set(BlurLeases::default());
}

#[test]
fn end_session_wait_is_bounded_with_a_blocked_worker() {
    let (_blocked, cleanup) = mpsc::channel();
    let _watch = watch_cleanup(cleanup);
    let start = Instant::now();
    procedure(null_mut(), WM_ENDSESSION, 1, 0);
    procedure(null_mut(), WM_ENDSESSION, 1, 0);
    let elapsed = start.elapsed();
    eprintln!("session timeout in {elapsed:?}");
    assert!((SESSION_BUDGET..SESSION_BUDGET + Duration::from_millis(500)).contains(&elapsed));
    PANEL_PORT.set(BlurLeases::default());
}

#[test]
fn slow_switch_does_not_block_tray_hwnd() {
    use super::{business_loop, Bridge, Command, Events, Service, Shared};
    use std::sync::{mpsc, Arc};
    let (tx, rx) = mpsc::channel();
    let (started, wait) = mpsc::channel();
    let (init, leases) = mpsc::channel();
    let (events, _replies) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let service = Service::new();
        init.send(service.blur_leases().clone()).unwrap();
        let shared = Arc::new(Shared::default());
        shared
            .generation
            .store(1, std::sync::atomic::Ordering::Release);
        business_loop(Bridge::new(service), rx, Events(events, shared))
    });
    let leases = leases.recv().unwrap();
    let mut window = Window::new(leases.clone()).unwrap();
    window.position();
    tx.send(Command::SlowSwitch(started)).unwrap();
    wait.recv_timeout(Duration::from_secs(2)).unwrap();
    let mut measure = |expected| {
        let start = Instant::now();
        assert_ne!(
            unsafe {
                PostMessageW(
                    window.hwnd,
                    shell::WM_TRAYCALLBACK,
                    0,
                    shell::WM_LBUTTONUP as isize,
                )
            },
            0
        );
        while window.visible() != expected {
            assert!(window.update());
            assert!(
                start.elapsed() < Duration::from_millis(50),
                "tray dispatch {:?}",
                start.elapsed()
            );
        }
        let elapsed = start.elapsed();
        eprintln!("tray visible={expected} in {elapsed:?}");
        assert!(elapsed < Duration::from_millis(50));
        assert!(leases.holds(BlurReason::Switch));
    };
    measure(true);
    measure(false);
    // A system hide can occur while JS still believes the panel is visible.
    window.show();
    unsafe {
        ShowWindow(window.hwnd, 0);
    }
    enqueue(Toggle(None));
    assert!(window.update() && window.visible());
    unsafe {
        ShowWindow(window.hwnd, 6);
    }
    enqueue(Open);
    assert!(window.update() && window.visible());
    let generation = window.generation();
    enqueue(Open);
    assert!(window.update() && window.visible());
    assert!(window.generation() > generation);
    window.hide();
    drop(tx);
    assert!(worker.join().unwrap().0);
    assert!(!leases.suppressed());
}
