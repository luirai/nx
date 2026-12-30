#[cfg(target_pointer_width = "64")]
pub mod elevation;
pub mod physical;

use super::{scene::Rect, verify_window, WindowId, WindowScene};
use std::io;
use windows_sys::Win32::{
    System::Threading::{AttachThreadInput, GetCurrentThreadId},
    UI::{
        Input::KeyboardAndMouse::GetActiveWindow,
        WindowsAndMessaging::{BringWindowToTop, IsHungAppWindow, PeekMessageW, MSG, PM_NOREMOVE},
    },
};

#[derive(Clone, Copy, Debug)]
#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[derive(Default)]
#[repr(C)]
struct GuiThreadInfo {
    size: u32,
    flags: u32,
    active: isize,
    focus: isize,
    capture: isize,
    menu: isize,
    move_size: isize,
    caret: isize,
    caret_rect: Rect,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Mouse {
    dx: i32,
    dy: i32,
    data: u32,
    flags: u32,
    time: u32,
    extra: usize,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Key {
    vk: u16,
    scan: u16,
    flags: u32,
    time: u32,
    extra: usize,
}

#[repr(C)]
union Payload {
    mouse: Mouse,
    key: Key,
}

#[repr(C)]
struct Input {
    kind: u32,
    payload: Payload,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    fn GetForegroundWindow() -> isize;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn SetForegroundWindow(window: isize) -> i32;
    fn GetAncestor(window: isize, flag: u32) -> isize;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn WindowFromPoint(point: Point) -> isize;
    fn GetSystemMetrics(index: i32) -> i32;
    fn MonitorFromPoint(point: Point, flags: u32) -> isize;
    fn MonitorFromWindow(hwnd: isize, flags: u32) -> isize;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    fn GetWindowDisplayAffinity(hwnd: isize, mode: *mut u32) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn IsWindowEnabled(hwnd: isize) -> i32;
    fn GetClientRect(hwnd: isize, rect: *mut Rect) -> i32;
    fn ScreenToClient(hwnd: isize, point: *mut Point) -> i32;
    fn GetGUIThreadInfo(thread: u32, info: *mut GuiThreadInfo) -> i32;
}

// Drained by the control thread after each operation. No native identifiers.
#[derive(Default, Debug, Clone, Copy)]
pub struct InputTrace {
    pub foreground: Option<&'static str>,
    pub hit: Option<&'static str>,
    pub foreground_api: bool,
    pub accepted: Option<bool>,
    pub sent: u32,
    pub requested: u32,
}

thread_local! {
    static TRACE: std::cell::RefCell<InputTrace> = Default::default();
}

pub fn take_trace() -> InputTrace {
    TRACE.with(|t| t.take())
}

fn send(inputs: &[Input]) -> io::Result<()> {
    // SAFETY: the contiguous array contains inputs in Win32 INPUT layout.
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<Input>() as i32,
        )
    };
    let error = (sent as usize != inputs.len()).then(io::Error::last_os_error);
    TRACE.with_borrow_mut(|trace| {
        trace.requested = trace.requested.saturating_add(inputs.len() as u32);
        trace.sent = trace.sent.saturating_add(sent);
    });
    error.map_or(Ok(()), Err)
}

fn mouse(dx: i32, dy: i32, flags: u32, data: u32) -> Input {
    Input {
        kind: 0,
        payload: Payload {
            mouse: Mouse {
                dx,
                dy,
                data,
                flags,
                time: 0,
                extra: physical::MARKER,
            },
        },
    }
}

fn key(vk: u16, scan: u16, flags: u32) -> Input {
    Input {
        kind: 1,
        payload: Payload {
            key: Key {
                vk,
                scan,
                flags,
                time: 0,
                extra: physical::MARKER,
            },
        },
    }
}

fn foreground(window: WindowId) -> io::Result<()> {
    // Membership of the active popup may change while handling a click.
    // Only a genuine foreground change revokes the lease.
    super::scene::check_foreground(window)
}

pub fn focused(window: WindowId) -> bool {
    !foreground(window).is_err_and(|err| {
        !err.get_ref()
            .is_some_and(|cause| cause.is::<super::scene::NoForeground>())
    })
}

/// Only for a heartbeat. The probe must neither activate a window nor send input.
/// Recheck the full authorization on each pass. A real change of owner, loss
/// of permission or any other failure must stop the check immediately.
pub fn heartbeat_focus(mut probe: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    use std::time::{Duration, Instant};
    let mut result = probe();
    let deadline = Instant::now() + Duration::from_millis(40);
    while result.as_ref().is_err_and(|err| {
        err.get_ref()
            .is_some_and(|cause| cause.is::<super::scene::NoForeground>())
    }) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
        result = probe();
    }
    result
}

// Foreground activation is the only path that may raise another process.
// Recheck both the physical observer and the actual foreground queue, including
// keys held before the observer started and menu/modal capture without buttons.
fn can_raise(previous: isize) -> io::Result<()> {
    if physical::blocked() {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    let gui = gui_thread().ok_or(io::ErrorKind::ResourceBusy)?;
    check_queue(
        previous,
        gui,
        (1..=254).any(|key| unsafe { GetAsyncKeyState(key) } < 0),
    )
}

fn check_queue(previous: isize, gui: GuiThreadInfo, key_down: bool) -> io::Result<()> {
    if key_down {
        return Err(io::ErrorKind::ResourceBusy.into());
    }
    if gui.active != previous || previous == 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if gui.capture != 0 || gui.move_size != 0 || gui.menu != 0 || gui.flags & 0x1e != 0 {
        return Err(io::ErrorKind::ResourceBusy.into());
    }
    Ok(())
}

pub fn foreground_owner() -> isize {
    unsafe { GetForegroundWindow() }
}

pub fn foreground_class() -> &'static str {
    recipient_class(foreground_owner())
}

fn recipient_class(hwnd: isize) -> &'static str {
    let mut pid = 0;
    if hwnd == 0 || unsafe { GetWindowThreadProcessId(hwnd, &mut pid) } == 0 {
        return "unknown";
    }
    #[cfg(target_pointer_width = "64")]
    match elevation::classify_process(pid) {
        elevation::Elevation::Elevated => "elevated",
        elevation::Elevation::Unknown => "unknown",
        elevation::Elevation::Ordinary => "ordinary",
    }
    #[cfg(not(target_pointer_width = "64"))]
    "unknown"
}

fn ordinary_recipient(class: &'static str) -> bool {
    TRACE.with_borrow_mut(|t| t.hit = Some(class));
    class == "ordinary"
}

fn validate_target(window: WindowId) -> io::Result<()> {
    verify_window(window)?;
    #[cfg(target_pointer_width = "64")]
    if !elevation::default_desktop()
        || elevation::classify_window(window) != elevation::Elevation::Ordinary
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if unsafe { IsWindowEnabled(window.hwnd) } == 0 {
        return Err(io::ErrorKind::Unsupported.into());
    }
    if super::window_capture_protected(window) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub fn check_restore(window: WindowId) -> io::Result<()> {
    if window.is_display() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let previous = foreground_owner();
    validate_target(window)?;
    can_raise(previous)
}

// Join the previous foreground queue only. Do not separately attach to the target.
// No sleeps, synthetic keys, message pump or policy changes while joined.
struct JoinedQueue(u32, u32);
impl Drop for JoinedQueue {
    fn drop(&mut self) {
        unsafe {
            AttachThreadInput(self.0, self.1, 0);
        }
    }
}

fn raise_from_queue(
    previous: isize,
    window: WindowId,
    still_current: impl FnOnce() -> bool,
) -> bool {
    // SAFETY: PeekMessage creates a queue on a non-GUI worker. It can dispatch
    // sent messages, so validate the request again after creating the queue.
    unsafe {
        let current = GetCurrentThreadId();
        let owner = GetWindowThreadProcessId(previous, std::ptr::null_mut());
        if owner == 0
            || current == owner
            || IsHungAppWindow(previous as _) != 0
            || IsHungAppWindow(window.hwnd as _) != 0
        {
            return false;
        }
        PeekMessageW(&mut MSG::default(), std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
        if !still_current() || AttachThreadInput(current, owner, 1) == 0 {
            return false;
        }
        let _joined = JoinedQueue(current, owner);
        if GetActiveWindow() as isize != previous || physical::blocked() {
            return false;
        }
        // Activation alone can leave an overlapped window behind its cover.
        BringWindowToTop(window.hwnd as _);
        let now = foreground_owner();
        now == window.hwnd
            || (now == previous && !physical::blocked() && SetForegroundWindow(window.hwnd) != 0)
    }
}

// One bounded operation per explicit claim. No input is sent to either queue.
// Let the channel recheck actual focus on later ticks, even when Windows
// returned zero during a restore. Never reissue the raise or wait under lock.
fn request_focus(
    previous_class: &'static str,
    preflight: impl FnOnce() -> io::Result<()>,
    request: impl FnOnce() -> bool,
    confirmed: impl FnOnce() -> bool,
) -> io::Result<()> {
    TRACE.with_borrow_mut(|t| t.foreground = Some(previous_class));
    preflight()?;
    let accepted = request();
    TRACE.with_borrow_mut(|t| {
        t.foreground_api = true;
        t.accepted = Some(accepted);
    });
    if confirmed() {
        Ok(())
    } else {
        Err(io::ErrorKind::Interrupted.into())
    }
}

pub fn acquire(window: WindowId, automatic: bool) -> io::Result<()> {
    if physical::blocked() {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    if window.is_display() {
        return foreground(window);
    }
    if super::Desktop::window_visibility(window)? != "ready" {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    #[cfg(target_pointer_width = "64")]
    if elevation::classify_window(window) != elevation::Elevation::Ordinary {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let focus = foreground(window);

    if automatic || focus.is_ok() {
        return focus;
    }
    let previous = foreground_owner();
    let class = recipient_class(previous);
    let generation = physical::generation();
    let preflight = || {
        validate_target(window)?;
        if super::Desktop::window_visibility(window)? != "ready" {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        can_raise(previous)
    };
    request_focus(
        class,
        preflight,
        || {
            if unsafe { SetForegroundWindow(window.hwnd) } != 0 {
                return true;
            }
            // A zero return can also mean that hand-off is already underway.
            class == "ordinary"
                && foreground_owner() == previous
                && raise_from_queue(previous, window, || {
                    recipient_class(previous) == "ordinary"
                        && preflight().is_ok()
                        && physical::generation() == generation
                        && foreground_owner() == previous
                })
        },
        || foreground(window).is_ok(),
    )
}

pub(super) fn monitor(hwnd: isize) -> isize {
    // SAFETY: The call validates the HWND and returns null if off-screen.
    unsafe { MonitorFromWindow(hwnd, 0) }
}

fn gui_thread() -> Option<GuiThreadInfo> {
    let mut gui = GuiThreadInfo {
        size: size_of::<GuiThreadInfo>() as u32,
        ..Default::default()
    };
    // SAFETY: use the foreground queue and a fully sized GUITHREADINFO.
    (unsafe { GetGUIThreadInfo(0, &mut gui) } != 0).then_some(gui)
}

// A display share may cross ordinary windows. Never inject into the local
// approval UI (including its child webview) or a capture-protected surface.
fn display_target(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    // SAFETY: User32 validates each HWND; PID and affinity use DWORD storage.
    unsafe {
        let root = GetAncestor(hwnd, 2);
        let owner = GetAncestor(hwnd, 3);
        for (index, window) in [hwnd, root, owner].into_iter().enumerate() {
            if (index == 1 && root == hwnd) || (index == 2 && owner == root) {
                continue;
            }
            let mut pid = 0;
            let mut mode = 0;
            if window == 0
                || GetWindowThreadProcessId(window, &mut pid) == 0
                || pid == 0
                || !ordinary_recipient(recipient_class(window))
                || pid == std::process::id()
                || (GetWindowDisplayAffinity(window, &mut mode) != 0 && mode != 0)
            {
                return false;
            }
        }
    }
    true
}

fn on_display(hwnd: isize, monitor: isize) -> bool {
    // SAFETY: use MONITOR_DEFAULTTONULL, never fall back to a different screen.
    display_target(hwnd) && unsafe { MonitorFromWindow(hwnd, 0) == monitor }
}

/// A refused movement over our own foreground UI. This is never a permit
/// for SendInput. The UI thread must match its registered HWND and may only
/// perform a separately allowlisted navigation in the embedded document.
#[derive(Debug, Clone, Copy)]
pub struct PanelHit {
    root: isize,
    point: Point,
    display: WindowId,
    pub position: [u16; 2],
}

impl std::fmt::Display for PanelHit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("local panel")
    }
}
impl std::error::Error for PanelHit {}

impl PanelHit {
    fn at(display: WindowId, root: isize, point: Point) -> Option<Self> {
        if !display.is_display() || root == 0 {
            return None;
        }
        let gui = gui_thread()?;
        if gui.active != root || gui.menu != 0 || gui.capture != 0 || gui.move_size != 0 {
            return None;
        }
        let mut pid = 0;
        let mut mode = 0;
        let mut client = point;
        let mut rect = Rect::default();
        // SAFETY: all outputs are stack-allocated Win32 POINT, RECT or DWORD.
        unsafe {
            if root != GetForegroundWindow()
                || GetWindowThreadProcessId(root, &mut pid) == 0
                || pid != std::process::id()
                || IsWindowVisible(root) == 0
                || IsWindowEnabled(root) == 0
                || GetAncestor(root, 3) != root
                || GetAncestor(WindowFromPoint(point), 2) != root
                || MonitorFromPoint(point, 0) != display.hwnd
                || MonitorFromWindow(root, 0) != display.hwnd
                || (GetWindowDisplayAffinity(root, &mut mode) != 0 && mode != 0)
                || GetClientRect(root, &mut rect) == 0
                || ScreenToClient(root, &mut client) == 0
            {
                return None;
            }
        }
        let (x, y) = relative_position(rect, client)?;
        Some(Self {
            root,
            point,
            display,
            position: [x, y],
        })
    }

    pub fn matches(&self, hwnd: isize, display: WindowId) -> bool {
        self.root == hwnd
            && self.display == display
            && verify_window(display).is_ok()
            && Self::at(display, hwnd, self.point).is_some_and(|hit| hit.position == self.position)
    }
}

fn hit(scene: &WindowScene, point: Point) -> bool {
    // SAFETY: WindowFromPoint takes a point by value; GetAncestor accepts HWND.
    let leaf = unsafe { WindowFromPoint(point) };
    if !scene.root().is_display() {
        let root = |hwnd| unsafe { GetAncestor(hwnd, 2) };
        let allowed = |hwnd| {
            let ancestor = root(hwnd);
            ordinary_recipient(recipient_class(hwnd))
                && (ancestor == hwnd || ordinary_recipient(recipient_class(ancestor)))
                && scene.hit(ancestor, point.x, point.y)
        };
        return allowed(leaf)
            && gui_thread().is_some_and(|gui| {
                [gui.capture, gui.move_size, gui.menu]
                    .into_iter()
                    .all(|hwnd| hwnd == 0 || allowed(hwnd))
            });
    }
    let monitor = scene.root().hwnd;
    // SAFETY: the monitor query accepts a POINT by value, without fallback.
    relative_position(scene.bounds(), point).is_some()
        && unsafe { MonitorFromPoint(point, 0) == monitor }
        && display_target(leaf)
        && gui_thread().is_some_and(|gui| {
            // Captured mouse input can otherwise go to an entirely different
            // window even when WindowFromPoint reports the expected target.
            [gui.capture, gui.move_size, gui.menu]
                .into_iter()
                .all(|window| window == 0 || on_display(window, monitor))
        })
}

fn display_recipient(
    snapshot: isize,
    now: isize,
    gui: &GuiThreadInfo,
    accepts: impl Fn(isize) -> bool,
) -> Option<isize> {
    if snapshot == 0 || snapshot != now || now != gui.active || gui.move_size != 0 {
        return None;
    }
    let focus = if gui.focus == 0 {
        gui.active
    } else {
        gui.focus
    };
    (accepts(gui.active)
        && (focus == gui.active || accepts(focus))
        && (gui.menu == 0 || accepts(gui.menu)))
    .then_some(focus)
}

fn keyboard_recipient(scene: &WindowScene) -> io::Result<isize> {
    scene.validate(scene.root())?;
    if !scene.root().is_display() {
        let gui = gui_thread().ok_or(io::ErrorKind::WouldBlock)?;
        if ![gui.active, gui.focus, gui.menu]
            .into_iter()
            .all(|hwnd| hwnd == 0 || ordinary_recipient(recipient_class(hwnd)))
            || gui.active == 0
            || gui.active != foreground_owner()
        {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        return Ok(0);
    }
    let retry = io::ErrorKind::WouldBlock;
    let gui = gui_thread().ok_or(retry)?;
    let monitor = scene.root().hwnd;
    // Keyboard input goes to the foreground thread, not the mouse position.
    // Require a fresh frame after a focus change and check the focused child
    // as well, for windows spanning more than one monitor.
    // SAFETY: GetForegroundWindow has no pointer arguments.
    let now = unsafe { GetForegroundWindow() };
    display_recipient(scene.display_focus(), now, &gui, |hwnd| {
        on_display(hwnd, monitor)
    })
    .ok_or_else(|| retry.into())
}

fn cursor_on(scene: &WindowScene) -> io::Result<Point> {
    let mut point = Point { x: 0, y: 0 };
    // SAFETY: point is writable Win32 POINT storage.
    if unsafe { GetCursorPos(&mut point) } == 0 || !hit(scene, point) {
        if scene.root().is_display() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(point)
}

pub(super) fn coordinate(start: i32, end: i32, value: u16) -> i32 {
    let span = i64::from(end) - i64::from(start) - 1;
    (i64::from(start) + span * i64::from(value) / 65535) as i32
}

fn relative_position(rect: Rect, point: Point) -> Option<(u16, u16)> {
    let axis = |start: i32, end: i32, pixel: i32| {
        if !(start..end).contains(&pixel) {
            return None;
        }
        // Invert coordinate's floor so replaying a sampled position stays
        // on the same pixel, including on monitors with a negative origin.
        let span = u64::from((end - 1).abs_diff(start)).max(1);
        Some((u64::from(pixel.abs_diff(start)) * 65535).div_ceil(span) as u16)
    };
    Some((
        axis(rect.left, rect.right, point.x)?,
        axis(rect.top, rect.bottom, point.y)?,
    ))
}

#[cfg(test)]
pub(super) fn mapped_hit(scene: &WindowScene, x: i32, y: i32) -> bool {
    let rect = scene.bounds();
    let Some((u, v)) = relative_position(rect, Point { x, y }) else {
        return false;
    };
    let point = Point {
        x: coordinate(rect.left, rect.right, u),
        y: coordinate(rect.top, rect.bottom, v),
    };
    point.x == x && point.y == y && hit(scene, point)
}

/// Only report the cursor inside the validated target's visible bounds.
pub fn cursor_position(window: WindowId) -> Option<(u16, u16)> {
    let scene = WindowScene::foreground(window).ok()?;
    cursor_position_on(window, &scene)
}

pub fn cursor_position_on(window: WindowId, scene: &WindowScene) -> Option<(u16, u16)> {
    scene.validate(window).ok()?;
    let point = cursor_on(scene).ok()?;
    scene.validate(window).ok()?;
    relative_position(scene.bounds(), point)
}

fn absolute_axis(pixel: i32, origin: i32, size: i32) -> io::Result<i32> {
    // Target the middle of a physical pixel in the 16-bit absolute range.
    // Clamping an out-of-bounds point could turn it into a click on a
    // neighbouring monitor after a display has been unplugged.
    let offset = i64::from(pixel) - i64::from(origin);
    let size = i64::from(size);
    if !(1..=65536).contains(&size) || !(0..size).contains(&offset) {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    Ok(((offset * 65536 + 32768) / size) as i32)
}

pub fn move_pointer(scene: &WindowScene, x: u16, y: u16) -> io::Result<()> {
    scene.validate(scene.root())?;
    let rect = scene.bounds();
    let point = Point {
        x: coordinate(rect.left, rect.right, x),
        y: coordinate(rect.top, rect.bottom, y),
    };
    if !hit(scene, point) {
        // A rounded corner or an overlapping window is not an input target.
        foreground(scene.root())?;
        if let Some(hit) = PanelHit::at(scene.root(), scene.display_focus(), point) {
            return Err(io::Error::new(io::ErrorKind::WouldBlock, hit));
        }
        return Err(io::ErrorKind::WouldBlock.into());
    }
    // SAFETY: the virtual-screen metrics accept numeric indices and return scalars.
    let (left, top, width, height) = unsafe {
        (
            GetSystemMetrics(76),
            GetSystemMetrics(77),
            GetSystemMetrics(78),
            GetSystemMetrics(79),
        )
    };
    send(&[mouse(
        absolute_axis(point.x, left, width)?,
        absolute_axis(point.y, top, height)?,
        0xc001,
        0,
    )])
}

fn send_press(
    down: bool,
    vk: usize,
    held: impl FnOnce(usize) -> bool,
    inject: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    // The release remains in the owning ledger until it is safe to deliver.
    if !down && held(vk) {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    inject()
}

pub fn mouse_button(scene: Option<&WindowScene>, button: u8, down: bool) -> io::Result<()> {
    if let Some(scene) = scene {
        scene.validate(scene.root())?;
        cursor_on(scene)?;
    } else if down {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let (flag, data) = match button {
        0 => (2, 0),
        1 => (0x20, 0),
        2 => (8, 0),
        3 => (0x80, 1),
        4 => (0x80, 2),
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    send_press(
        down,
        [1, 4, 2, 5, 6][button as usize],
        physical::held,
        || send(&[mouse(0, 0, if down { flag } else { flag << 1 }, data)]),
    )
}

pub fn supported_key(vk: u16) -> bool {
    (0x08..=0xfe).contains(&vk) && !matches!(vk, 0x5b | 0x5c)
}

pub fn keyboard(scene: Option<&WindowScene>, vk: u16, down: bool) -> io::Result<()> {
    if let Some(scene) = scene {
        keyboard_recipient(scene)?;
    } else if down {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if !supported_key(vk) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let extended = u32::from(matches!(vk, 0x21..=0x28 | 0x2d..=0x2e | 0x5b | 0x6f | 0xa3 | 0xa5));
    send_press(down, vk as usize, physical::held, || {
        send(&[key(vk, 0, extended | if down { 0 } else { 2 })])
    })
}

pub fn wheel(scene: &WindowScene, delta: i16) -> io::Result<()> {
    scroll(scene, delta, 0x800)
}

pub fn horizontal_wheel(scene: &WindowScene, delta: i16) -> io::Result<()> {
    scroll(scene, delta, 0x1000)
}

fn scroll(scene: &WindowScene, delta: i16, flag: u32) -> io::Result<()> {
    // Depending on the system wheel routing preference, Windows may deliver
    // a wheel event to the foreground receiver instead of the hovered one.
    keyboard_recipient(scene)?;
    cursor_on(scene)?;
    send(&[mouse(0, 0, flag, i32::from(delta) as u32)])
}

fn unicode_packet(code: u16) -> [Input; 2] {
    // KEYEVENTF_UNICODE produces VK_PACKET. Include line feeds and tabs
    // verbatim, never synthesize a virtual Return or Tab key.
    const UNICODE: u32 = 0x04;
    const UP: u32 = 0x02;
    [key(0, code, UNICODE), key(0, code, UNICODE | UP)]
}

#[derive(Debug)]
pub struct TextInterrupted {
    pub utf16_units_sent: usize,
}

impl std::fmt::Display for TextInterrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Physical input interrupted remote text")
    }
}

impl std::error::Error for TextInterrupted {}

pub fn text(scene: &WindowScene, value: &str) -> io::Result<()> {
    let generation = physical::generation();
    send_text(
        value,
        || keyboard_recipient(scene),
        || physical::generation() != generation || physical::blocked(),
        send,
    )
}

fn send_text(
    value: &str,
    mut recipient_at: impl FnMut() -> io::Result<isize>,
    mut interrupted: impl FnMut() -> bool,
    mut send: impl FnMut(&[Input]) -> io::Result<()>,
) -> io::Result<()> {
    if value.len() > 1024 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut recipient = None;
    let mut utf16_units_sent = 0;
    let interrupt = |utf16_units_sent| {
        io::Error::new(
            io::ErrorKind::Interrupted,
            TextInterrupted { utf16_units_sent },
        )
    };
    for character in value.chars() {
        if interrupted() {
            return Err(interrupt(utf16_units_sent));
        }
        let current = recipient_at()?;
        if recipient
            .replace(current)
            .is_some_and(|prior| prior != current)
        {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let mut codes = [0; 2];
        let units = character.encode_utf16(&mut codes);
        let [first_down, first_up] = unicode_packet(units[0]);
        let [second_down, second_up] = unicode_packet(*units.last().unwrap());
        let packet = [first_down, first_up, second_down, second_up];
        if interrupted() {
            return Err(interrupt(utf16_units_sent));
        }
        if let Err(error) = send(&packet[..units.len() * 2]) {
            for &code in units.iter().rev() {
                let _ = send(&unicode_packet(code)[1..]);
            }
            return Err(error);
        }
        utf16_units_sent += units.len();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_queue_raises_covered_window_on_private_desktop() {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::{
            System::StationsAndDesktops::{CloseDesktop, CreateDesktopW, SetThreadDesktop},
            UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, DispatchMessageW, GetWindow, GW_HWNDPREV,
                PM_REMOVE, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
            },
        };
        // Never switch the input desktop. Windows reports NULL foreground on
        // inactive desktops, so check the real queue's active HWND and z-order.
        unsafe {
            let name: Vec<_> = format!("nx-raise-{}\0", std::process::id())
                .encode_utf16()
                .collect();
            let desktop = CreateDesktopW(name.as_ptr(), null(), null(), 0, 0x1ff, null()) as isize;
            assert_ne!(desktop, 0);
            let result = std::thread::spawn(move || {
                assert_ne!(SetThreadDesktop(desktop as _), 0);
                let make = || {
                    let hwnd = CreateWindowExW(
                        0,
                        windows_sys::core::w!("STATIC"),
                        null(),
                        WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                        10,
                        10,
                        320,
                        240,
                        null_mut(),
                        null_mut(),
                        null_mut(),
                        null(),
                    );
                    super::super::Desktop::identity(hwnd as isize).unwrap()
                };
                let mut target = make();
                let mut cover = make();
                for _ in 0..20 {
                    assert_eq!(GetActiveWindow() as isize, cover.hwnd);
                    let thread = std::thread::spawn(move || {
                        assert_ne!(SetThreadDesktop(desktop as _), 0);
                        assert!(GetActiveWindow().is_null());
                        assert_eq!(SetForegroundWindow(target.hwnd), 0);
                        raise_from_queue(cover.hwnd, target, || true);
                        assert!(GetActiveWindow().is_null());
                    });
                    while !thread.is_finished() {
                        let mut msg = MSG::default();
                        if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                            DispatchMessageW(&msg);
                        }
                        std::thread::yield_now();
                    }
                    thread.join().unwrap();
                    assert_eq!(GetActiveWindow() as isize, target.hwnd);
                    let mut above = GetWindow(cover.hwnd as _, GW_HWNDPREV);
                    while !above.is_null() && above as isize != target.hwnd {
                        above = GetWindow(above, GW_HWNDPREV);
                    }
                    assert_eq!(above as isize, target.hwnd);
                    std::mem::swap(&mut target, &mut cover);
                }
                DestroyWindow(target.hwnd as _);
                DestroyWindow(cover.hwnd as _);
            })
            .join();
            CloseDesktop(desktop as _);
            result.unwrap();
        }
    }

    #[test]
    fn uipi_ordinary_request_from_admin_is_single_and_never_injects() {
        for (accepted, focused, expected) in [
            (true, true, None),
            (true, false, Some(io::ErrorKind::Interrupted)),
            (false, true, None),
            (false, false, Some(io::ErrorKind::Interrupted)),
        ] {
            take_trace();
            let mut calls = 0;
            let result = request_focus(
                "elevated",
                || Ok(()),
                || {
                    calls += 1;
                    accepted
                },
                || focused,
            );
            assert_eq!(result.err().map(|e| e.kind()), expected);
            let trace = take_trace();
            assert_eq!(calls, 1);
            assert_eq!(trace.foreground, Some("elevated"));
            assert_eq!(trace.requested, 0);
            assert_eq!(trace.accepted, Some(accepted));
        }
        for reason in [
            io::ErrorKind::Unsupported,
            io::ErrorKind::ResourceBusy,
            io::ErrorKind::PermissionDenied,
        ] {
            assert_eq!(
                request_focus("ordinary", || Err(reason.into()), || panic!(), || panic!())
                    .unwrap_err()
                    .kind(),
                reason
            );
            assert!(!take_trace().foreground_api);
        }
    }

    #[test]
    fn uipi_physical_hold_never_injects_or_acknowledges_up() {
        for key in [1, 17] {
            let blocked = send_press(false, key, |k| k == key, || panic!("physical hold"));
            assert_eq!(blocked.unwrap_err().kind(), io::ErrorKind::WouldBlock);
            let mut sent = 0;
            send_press(
                false,
                key,
                |_| false,
                || {
                    sent += 1;
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(sent, 1);
        }
    }

    #[test]
    fn uipi_pointer_and_keyboard_recipients_are_independent() {
        let mut clicks = 0;
        for class in ["elevated", "unknown", "ordinary"] {
            if ordinary_recipient(class) {
                clicks += 1;
            }
            assert_eq!(clicks, i32::from(class == "ordinary"));
        }
        let gui = GuiThreadInfo {
            active: 1,
            focus: 2,
            ..Default::default()
        };
        for restricted in [1, 2, 3] {
            let result = display_recipient(1, 1, &gui, |id| {
                ordinary_recipient(if id == restricted {
                    "elevated"
                } else {
                    "ordinary"
                })
            });
            assert_eq!(result, (restricted == 3).then_some(2));
        }
        assert_eq!(take_trace().requested, 0);
    }

    #[test]
    fn r5_busy_foreground_queue_is_not_a_physical_event() {
        for i in 0..5 {
            let gui = GuiThreadInfo {
                active: 12,
                menu: (i == 0) as isize,
                capture: (i == 1) as isize,
                move_size: (i == 2) as isize,
                flags: (i == 3) as u32 * 4,
                ..Default::default()
            };
            assert_eq!(
                check_queue(12, gui, i == 4).unwrap_err().kind(),
                io::ErrorKind::ResourceBusy
            );
        }
    }

    #[test]
    fn physical_activity_interrupts_remaining_text_packets() {
        let sent = std::cell::Cell::new(0);
        let result = send_text(
            "A\u{1f642}Z",
            || Ok(1),
            || sent.get() >= 2,
            |packet| {
                sent.set(sent.get() + packet.len());
                Ok(())
            },
        );
        assert_eq!(sent.get(), 2);
        let error = result.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(
            error
                .get_ref()
                .unwrap()
                .downcast_ref::<TextInterrupted>()
                .unwrap()
                .utf16_units_sent,
            1
        );
    }

    #[test]
    fn heartbeat_rechecks_only_a_null_foreground() {
        let gap = || {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                super::super::scene::NoForeground,
            )
        };
        let denied = io::ErrorKind::PermissionDenied;
        assert_eq!(gap().kind(), denied);
        let mut sequence = [Err(gap()), Ok(())].into_iter();
        heartbeat_focus(|| sequence.next().unwrap()).unwrap();

        // Never wait for a different owner to switch back to the shared window.
        for owner in [
            vec![Err(denied.into())],
            vec![Err(gap()), Err(denied.into())],
        ] {
            let mut sequence = owner.into_iter();
            let result = heartbeat_focus(|| sequence.next().unwrap());
            assert_eq!(result.unwrap_err().kind(), denied);
            assert!(sequence.next().is_none());
        }
        let result = heartbeat_focus(|| Err(gap()));
        assert_eq!(result.unwrap_err().kind(), denied);
    }

    #[test]
    fn draft_whitespace_never_generates_virtual_key_commands() {
        for code in "a\n\t文🙂".encode_utf16() {
            for (input, flags) in unicode_packet(code).into_iter().zip([4, 6]) {
                assert_eq!(input.kind, 1);
                // SAFETY: kind 1 initializes the keyboard arm of INPUT.
                let event = unsafe { input.payload.key };
                assert_eq!((event.vk, event.scan, event.flags), (0, code, flags));
            }
        }
    }

    #[test]
    fn absolute_pixels_stay_on_the_selected_side_of_monitor_seams() {
        // A 2560×1440 secondary above the 2880×1920 primary and a separate
        // left-hand layout exercise negative origins and both sides of zero.
        for (origin, size) in [(-1440, 3360), (-2560, 5440), (0, 2880), (-1, 65536)] {
            for pixel in origin..origin + size {
                let pos = absolute_axis(pixel, origin, size).unwrap();
                let replay = i64::from(origin) + i64::from(pos) * i64::from(size) / 65536;
                assert_eq!(i64::from(pixel), replay);
            }
            assert!(absolute_axis(origin - 1, origin, size).is_err());
            assert!(absolute_axis(origin + size, origin, size).is_err());
        }
        assert!(absolute_axis(0, 0, 0).is_err());
        assert!(absolute_axis(0, 0, 65537).is_err());
    }

    #[test]
    fn screen_input_waits_for_a_matching_foreground_and_visible_focus() {
        let mut gui = GuiThreadInfo {
            active: 12,
            focus: 14,
            ..Default::default()
        };
        let selected = |hwnd| matches!(hwnd, 12 | 14);
        assert_eq!(display_recipient(12, 12, &gui, selected), Some(14));
        for (frame, now) in [(0, 12), (13, 12), (12, 13), (13, 13)] {
            assert_eq!(display_recipient(frame, now, &gui, selected), None);
        }
        assert_eq!(display_recipient(12, 12, &gui, |h| h == 14), None);
        gui.focus = 23;
        assert_eq!(display_recipient(12, 12, &gui, selected), None);
        gui.focus = 0;
        gui.menu = 25;
        assert_eq!(display_recipient(12, 12, &gui, selected), None);
        gui.menu = 0;
        assert_eq!(display_recipient(12, 12, &gui, selected), Some(12));
        gui.move_size = 12;
        assert_eq!(display_recipient(12, 12, &gui, selected), None);
    }

    #[test]
    fn cursor_sample_round_trips_window_pixels() {
        for x in -1920..0 {
            let rect = Rect {
                left: -1920,
                top: -70,
                right: 0,
                bottom: 1010,
            };
            let point = Point { x, y: 1009 };
            let (u, v) = relative_position(rect, point).unwrap();
            assert_eq!(coordinate(-1920, 0, u), x);
            assert_eq!(v, u16::MAX);
        }
    }

    #[test]
    fn cursor_sample_does_not_clamp_external_pixels() {
        let sample = |x, y| {
            let rect = Rect {
                left: 10,
                top: 20,
                right: 11,
                bottom: 30,
            };
            relative_position(rect, Point { x, y })
        };
        assert_eq!(sample(10, 20), Some((0, 0)));
        assert_eq!(sample(10, 29), Some((0, u16::MAX)));
        for (x, y) in [(9, 20), (11, 20), (10, 19), (10, 30)] {
            assert_eq!(sample(x, y), None);
        }
    }
}
