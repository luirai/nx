//! Physical-pixel geometry. Serialize by HWND and fence each native write with
//! a fresh lease/incarnation check. Never persist a placement across launches.
use super::{verify_window, window_capture_protected, WindowId};
use std::mem::size_of;
type Result<T> = std::result::Result<T, &'static str>;
const LIMIT: &str = "size_limits";
const MOVED: &str = "window_moved";
const FAILED: &str = "restore_failed";
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
impl Bounds {
    pub fn size(self) -> Result<[i32; 2]> {
        let w = self.right.checked_sub(self.left).ok_or(LIMIT)?;
        let h = self.bottom.checked_sub(self.top).ok_or(LIMIT)?;
        if w <= 0 || h <= 0 {
            Err(LIMIT)
        } else {
            Ok([w, h])
        }
    }
    fn at(x: i64, y: i64, [w, h]: [i32; 2]) -> Result<Self> {
        let int = |n: i64| i32::try_from(n).map_err(|_| LIMIT);
        Ok(Self {
            left: int(x)?,
            top: int(y)?,
            right: int(x + w as i64)?,
            bottom: int(y + h as i64)?,
        })
    }
    fn edges(self) -> [i32; 4] {
        [self.left, self.top, self.right, self.bottom]
    }
    fn clamp(self, x: i64, y: i64, [w, h]: [i32; 2]) -> Result<Self> {
        let [a, b] = self.size()?;
        if w <= 0 || h <= 0 || w > a || h > b {
            return Err(LIMIT);
        }
        Self::at(
            x.clamp(self.left as i64, (self.right - w) as i64),
            y.clamp(self.top as i64, (self.bottom - h) as i64),
            [w, h],
        )
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Placement {
    pub length: u32,
    pub flags: u32,
    pub show_cmd: u32,
    pub min: [i32; 2],
    pub max: [i32; 2],
    pub normal: Bounds,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Display {
    pub path: Vec<u16>,
    pub name: Vec<u16>,
    pub monitor: Bounds,
    pub work: Bounds,
    pub dpi: u32,
    pub primary: bool,
}
impl Display {
    fn same(&self, other: &Self) -> bool {
        if self.path.is_empty() && other.path.is_empty() {
            self.name == other.name
        } else {
            !self.path.is_empty() && self.path == other.path
        }
    }
    fn convert(&self, r: Bounds, tool: bool, to_screen: bool) -> Result<Bounds> {
        let sign = if tool {
            0
        } else if to_screen {
            1
        } else {
            -1
        };
        Bounds::at(
            r.left as i64 + sign * (self.work.left as i64 - self.monitor.left as i64),
            r.top as i64 + sign * (self.work.top as i64 - self.monitor.top as i64),
            r.size()?,
        )
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginalWindowPlacement {
    pub id: WindowId,
    pub placement: Placement,
    pub was_maximized: bool,
    pub iconic: bool,
    pub normal_screen: Bounds,
    pub outer: Bounds,
    pub visible: Bounds,
    pub approximate: bool,
    pub display: Display,
    pub tool_window: bool,
}
impl OriginalWindowPlacement {
    pub fn borders(&self) -> [i64; 4] {
        let o = self.outer;
        let v = self.visible;
        [
            v.left as i64 - o.left as i64,
            v.top as i64 - o.top as i64,
            o.right as i64 - v.right as i64,
            o.bottom as i64 - v.bottom as i64,
        ]
    }
}
/// Compare against the last *measured* outer rect, even across DWM outages.
pub fn relinquish(
    last: &OriginalWindowPlacement,
    now: &OriginalWindowPlacement,
    physical: bool,
    drag: bool,
) -> bool {
    drag || last.id != now.id
        || last.was_maximized != now.was_maximized
        || last.iconic != now.iconic
        || !last.display.same(&now.display)
        || last
            .outer
            .edges()
            .into_iter()
            .zip(now.outer.edges())
            .any(|(a, b)| a.abs_diff(b) > if physical { 0 } else { 2 })
}

fn ratio_goal(s: &OriginalWindowPlacement, [w, h]: [u32; 2], limits: [i32; 10]) -> Result<Bounds> {
    sized_goal(s, [w, h], limits, None)
}
fn sized_goal(
    s: &State,
    [w, h]: [u32; 2],
    limits: [i32; 10],
    logical: Option<[u32; 2]>,
) -> Result<Bounds> {
    if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) {
        return Err("invalid_ratio");
    }
    let [vw, vh] = s.visible.size()?;
    let [l, t, r, b] = s.borders();
    let work = s.display.work;
    let span = work.size()?;
    let mut lo = 0f64;
    let mut hi = f64::INFINITY;
    let mut bounds = [(0, 0); 2];
    let ratio = [w as f64, h as f64];
    let frame = [l + r, t + b];
    for i in 0..2 {
        let min = limits[6 + i].max(16);
        let max = span[i].min([3840, 2160][i]).min(if limits[8 + i] > 0 {
            limits[8 + i]
        } else {
            i32::MAX
        });
        bounds[i] = (min, max);
        lo = lo.max((min as i64 - frame[i]).max(1) as f64 / ratio[i]);
        hi = hi.min((max as i64 - frame[i]) as f64 / ratio[i]);
    }
    if lo > hi {
        return Err(LIMIT);
    }
    let area = logical.map_or(vw as f64 * vh as f64, |[x, y]| {
        x as f64 * y as f64 * (s.display.dpi as f64 / 96.).powi(2)
    });
    let k = (area / (ratio[0] * ratio[1])).sqrt().clamp(lo, hi);
    let mut size = [0; 2];
    for i in 0..2 {
        let n = i32::try_from((k * ratio[i]).round() as i64 + frame[i]).map_err(|_| LIMIT)?;
        if !(bounds[i].0..=bounds[i].1).contains(&n) {
            return Err(LIMIT);
        }
        size[i] = n;
    }
    work.clamp(s.outer.left as i64, s.outer.top as i64, size)
}

fn restore_plan(
    original: &OriginalWindowPlacement,
    target: &Display,
    min: [i32; 2],
) -> Result<Placement> {
    let r = original.normal_screen;
    let from = original.display.work;
    let to = target.work;
    let mut size = r.size()?;
    let span = to.size()?;
    for i in 0..2 {
        if min[i] > span[i] {
            return Err(LIMIT);
        }
        size[i] = size[i].max(min[i]).min(span[i]);
    }
    let safe = to.clamp(
        r.left as i64 - from.left as i64 + to.left as i64,
        r.top as i64 - from.top as i64 + to.top as i64,
        size,
    )?;
    let mut p = original.placement;
    p.normal = target.convert(safe, original.tool_window, false)?;
    p.show_cmd = if original.was_maximized { 3 } else { 4 };
    if !original.display.same(target) || from != to || original.display.monitor != target.monitor {
        p.max = [-1, -1];
        p.min = [-1, -1];
        p.flags = 0;
    }
    Ok(p)
}

#[repr(C)]
#[derive(Default)]
struct MonitorInfo {
    size: u32,
    rect: Bounds,
    work: Bounds,
    flags: u32,
    name: [u16; 32],
}
#[repr(C)]
struct Device {
    size: u32,
    name: [u16; 32],
    description: [u16; 128],
    flags: u32,
    path: [u16; 128],
    key: [u16; 128],
}
type Visit = unsafe extern "system" fn(isize, isize, *const super::Rect, isize) -> i32;
#[link(name = "user32")]
extern "system" {
    fn IsWindow(h: isize) -> i32;
    fn IsWindowVisible(h: isize) -> i32;
    fn IsZoomed(h: isize) -> i32;
    fn IsIconic(h: isize) -> i32;
    fn GetForegroundWindow() -> isize;
    fn GetWindowLongW(h: isize, index: i32) -> i32;
    fn GetWindowRect(h: isize, r: *mut Bounds) -> i32;
    fn GetWindowPlacement(h: isize, p: *mut Placement) -> i32;
    fn SetWindowPlacement(h: isize, p: *const Placement) -> i32;
    fn GetMonitorInfoW(h: isize, p: *mut MonitorInfo) -> i32;
    fn EnumDisplayDevicesW(name: *const u16, index: u32, device: *mut Device, flags: u32) -> i32;
    fn EnumDisplayMonitors(dc: isize, r: *const super::Rect, visit: Visit, data: isize) -> i32;
    fn SetThreadDpiAwarenessContext(mode: isize) -> isize;
    fn ShowWindow(h: isize, mode: i32) -> i32;
    fn SetWindowPos(h: isize, after: isize, x: i32, y: i32, w: i32, height: i32, flags: u32)
        -> i32;
    fn SendMessageTimeoutW(
        h: isize,
        msg: u32,
        w: usize,
        l: isize,
        flags: u32,
        timeout: u32,
        result: *mut usize,
    ) -> isize;
}
#[link(name = "dwmapi")]
extern "system" {
    fn DwmGetWindowAttribute(h: isize, attr: u32, out: *mut std::ffi::c_void, len: u32) -> i32;
}
struct DpiGuard(isize);
impl DpiGuard {
    fn enter() -> Result<Self> {
        let old = unsafe { SetThreadDpiAwarenessContext(-4) };
        if old == 0 {
            Err("dpi_unavailable")
        } else {
            Ok(Self(old))
        }
    }
}
impl Drop for DpiGuard {
    fn drop(&mut self) {
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}

fn display(handle: isize, dpi: u32) -> Result<Display> {
    let mut info = MonitorInfo {
        size: size_of::<MonitorInfo>() as u32,
        ..Default::default()
    };
    if handle == 0 || unsafe { GetMonitorInfoW(handle, &mut info) } == 0 {
        return Err("monitor_unavailable");
    }
    info.work.size()?;
    let units = |s: &[u16]| s.iter().copied().take_while(|&u| u != 0).collect();
    let mut device: Device = unsafe { std::mem::zeroed() };
    device.size = size_of::<Device>() as u32;
    let path = if unsafe { EnumDisplayDevicesW(info.name.as_ptr(), 0, &mut device, 1) } != 0 {
        units(&device.path)
    } else {
        vec![]
    };
    Ok(Display {
        path,
        name: units(&info.name),
        monitor: info.rect,
        work: info.work,
        dpi,
        primary: info.flags & 1 != 0,
    })
}
fn choose<'a>(
    original: &Display,
    current: &Display,
    screens: &'a [Display],
) -> Result<&'a Display> {
    screens
        .iter()
        .find(|d| d.same(original))
        .or_else(|| screens.iter().find(|d| d.same(current)))
        .or_else(|| screens.iter().find(|d| d.primary))
        .ok_or("monitor_unavailable")
}
fn screens() -> Result<Vec<Display>> {
    unsafe extern "system" fn visit(h: isize, _: isize, _: *const super::Rect, data: isize) -> i32 {
        if let Ok(d) = display(h, 0) {
            unsafe { &mut *(data as *mut Vec<Display>) }.push(d)
        }
        1
    }
    let mut out = Vec::<Display>::new();
    // EnumDisplayMonitors invokes callbacks synchronously on this thread.
    if unsafe { EnumDisplayMonitors(0, std::ptr::null(), visit, &mut out as *mut _ as isize) } == 0
    {
        return Err("monitor_unavailable");
    }
    Ok(out)
}
fn eligible(id: WindowId) -> bool {
    let h = id.hwnd;
    !id.is_display()
        && unsafe {
            IsWindow(h) != 0
                && IsWindowVisible(h) != 0
                && GetWindowLongW(h, -16) & 0x40040000 == 0x40000
        }
        && verify_window(id).is_ok()
        && !window_capture_protected(id)
}
pub fn probe_resize(id: WindowId) -> bool {
    DpiGuard::enter().is_ok_and(|_guard| eligible(id) && unsafe { IsIconic(id.hwnd) == 0 })
}
pub fn capture(id: WindowId) -> Result<OriginalWindowPlacement> {
    let _guard = DpiGuard::enter()?;
    if !eligible(id) {
        return Err("not_resizable");
    }
    let h = id.hwnd;
    let mut placement = Placement {
        length: size_of::<Placement>() as u32,
        ..Default::default()
    };
    let mut outer = Bounds::default();
    let mut visible = outer;
    // Both RECTs and WINDOWPLACEMENT have the native C layout.
    unsafe {
        if GetWindowPlacement(h, &mut placement) == 0 || GetWindowRect(h, &mut outer) == 0 {
            // A failed observation does not prove that the user moved it.
            return Err("readback_unavailable");
        }
        outer.size()?;
        let approximate = DwmGetWindowAttribute(
            h,
            9,
            (&mut visible as *mut Bounds).cast(),
            size_of::<Bounds>() as u32,
        ) < 0
            || visible.size().is_err();
        if approximate {
            visible = outer
        }
        let (monitor, dpi) = super::controls::output(h);
        let display = display(monitor, dpi)?;
        let tool_window = GetWindowLongW(h, -20) & 0x80 != 0;
        let normal_screen = display.convert(placement.normal, tool_window, true)?;
        let was_maximized = IsZoomed(h) != 0;
        let iconic = IsIconic(h) != 0;
        if dpi == 0 {
            return Err("dpi_unavailable");
        }
        if !eligible(id) {
            return Err(MOVED);
        }
        Ok(OriginalWindowPlacement {
            id,
            placement,
            was_maximized,
            iconic,
            normal_screen,
            outer,
            visible,
            approximate,
            display,
            tool_window,
        })
    }
}
fn constraints(h: isize) -> Result<[i32; 10]> {
    let mut info = [0i32; 10];
    let mut result = 0;
    if unsafe { SendMessageTimeoutW(h, 0x24, 0, info.as_mut_ptr() as isize, 2, 180, &mut result) }
        == 0
    {
        return Err("window_busy");
    }
    Ok(info)
}

type State = OriginalWindowPlacement;
fn unchanged(expected: &State, guard: &impl Fn() -> bool, foreground: bool) -> Result<()> {
    let actual = capture(expected.id)?;
    if expected.iconic
        || relinquish(expected, &actual, true, false)
        || actual.display != expected.display
    {
        return Err(MOVED);
    }
    if !guard() || (foreground && unsafe { GetForegroundWindow() } != expected.id.hwnd) {
        return Err("window_busy");
    }
    Ok(())
}

fn restore_check(last: &State, current: &State, latest: &State, physical: bool) -> Result<()> {
    if relinquish(last, latest, physical, false)
        || relinquish(current, latest, true, false)
        || current.display != latest.display
        || current.tool_window != latest.tool_window
    {
        return Err("manual_override");
    }
    Ok(())
}

/// Caller must fence every write against the current connection generation,
/// physical takeover and window incarnation, including rollback and retries.
pub fn restore_window_placement(
    original: &State,
    last: &State,
    physical: impl Fn() -> bool,
    guard: impl Fn() -> bool,
) -> Result<State> {
    let _dpi = DpiGuard::enter()?;
    let current = capture(last.id)?;
    if original.id != last.id
        || current.iconic
        || current.tool_window != original.tool_window
        || relinquish(last, &current, physical(), false)
    {
        return Err("manual_override");
    }
    if !guard() {
        return Err("window_busy");
    }
    let limits = constraints(last.id.hwnd)?;
    let screens = screens()?;
    let target = choose(&original.display, &current.display, &screens)?;
    let plan = restore_plan(original, target, [limits[6], limits[7]])?;
    // Re-read after the cross-process min/max query and monitor enumeration.
    // Compare both to the frozen baseline and to this attempt's first read.
    let final_state = capture(current.id)?;
    restore_check(last, &current, &final_state, physical())?;
    if original.was_maximized && unsafe { GetForegroundWindow() } != current.id.hwnd {
        return Err("window_busy");
    }
    if !guard() {
        return Err("window_busy");
    }
    if unsafe { SetWindowPlacement(last.id.hwnd, &plan) } == 0 {
        return Err(FAILED);
    }
    let actual = capture(last.id)?;
    if actual.iconic
        || actual.was_maximized != original.was_maximized
        || !actual.display.same(target)
        || actual.placement.normal != plan.normal
    {
        return Err(FAILED);
    }
    Ok(actual)
}

#[derive(Debug)]
pub struct Applied {
    pub requested: Bounds,
    pub actual: State,
}
#[derive(Debug)]
pub struct ApplyFailure {
    pub code: &'static str,
    pub residual: Option<Residual>,
}
#[derive(Debug)]
pub enum Residual {
    /// Last measured intermediate state after a failed rollback.
    Verified(Box<State>),
    /// Expected geometry only. Never use it as the measured baseline.
    PendingVerify(Box<State>),
}
impl From<&'static str> for ApplyFailure {
    fn from(code: &'static str) -> Self {
        Self {
            code,
            residual: None,
        }
    }
}

trait WindowOps {
    fn verify(&self, s: &State) -> Result<()>;
    fn verify_rollback(&self, s: &State) -> Result<()> {
        self.verify(s)
    }
    fn unzoom(&mut self) -> Result<State>;
    fn limits(&self) -> Result<[i32; 10]>;
    fn set(&mut self, r: Bounds) -> Result<State>;
    fn rollback(&mut self, before: &State, last: &State) -> Result<()>;
}
struct Native<F> {
    id: WindowId,
    guard: F,
}
impl<F: Fn() -> bool> WindowOps for Native<F> {
    fn verify(&self, s: &State) -> Result<()> {
        unchanged(s, &self.guard, true)
    }
    fn verify_rollback(&self, s: &State) -> Result<()> {
        // A lost foreground may defer maximization, but a confirmed
        // intermediate state must still be available for a later retry.
        unchanged(s, &|| true, false)
    }
    fn unzoom(&mut self) -> Result<State> {
        unsafe {
            ShowWindow(self.id.hwnd, 9);
        }
        capture(self.id)
    }
    fn limits(&self) -> Result<[i32; 10]> {
        constraints(self.id.hwnd)
    }
    fn set(&mut self, r: Bounds) -> Result<State> {
        let [w, h] = r.size()?;
        if unsafe { SetWindowPos(self.id.hwnd, 0, r.left, r.top, w, h, 0x214) } == 0 {
            return Err("resize_failed");
        }
        capture(self.id)
    }
    fn rollback(&mut self, before: &State, last: &State) -> Result<()> {
        // Rollback only when geometry is byte-for-byte unchanged.
        restore_window_placement(before, last, || true, &self.guard).map(|_| ())
    }
}
fn apply(
    ops: &mut impl WindowOps,
    before: &State,
    ratio: [u32; 2],
) -> std::result::Result<Applied, ApplyFailure> {
    apply_sized(ops, before, ratio, None)
}
fn apply_sized(
    ops: &mut impl WindowOps,
    before: &State,
    ratio: [u32; 2],
    logical: Option<[u32; 2]>,
) -> std::result::Result<Applied, ApplyFailure> {
    if !ratio.iter().all(|v| (1..=16384).contains(v)) {
        return Err("invalid_ratio".into());
    }
    let mut now = before.clone();
    // Set before each write and clear only once the readback is available.
    // A failure between these two points must not be mistaken for a no-op.
    let mut uncertain = None;
    let attempt = (|| {
        ops.verify(before)?;
        if before.was_maximized {
            let mut expected = before.clone();
            expected.was_maximized = false;
            expected.outer = before.normal_screen;
            uncertain = Some(expected);
            now = ops.unzoom()?;
            uncertain = None;
            if now.iconic || now.was_maximized || now.id != before.id {
                return Err(MOVED);
            }
            ops.verify(&now)?;
        }
        let limits = ops.limits()?;
        let mut goal = if logical.is_some() {
            sized_goal(&now, ratio, limits, logical)?
        } else {
            ratio_goal(&now, ratio, limits)?
        };
        let display = now.display.clone();
        for _ in 0..2 {
            ops.verify(&now)?;
            if goal != now.outer {
                let mut expected = now.clone();
                expected.outer = goal;
                uncertain = Some(expected);
                now = ops.set(goal)?;
                uncertain = None;
            }
            if now.id != before.id || now.iconic || now.was_maximized || now.display != display {
                return Err(MOVED);
            }
            ops.verify(&now)?;
            let [w, h] = now.outer.size()?;
            if w > 3840
                || h > 2160
                || w < limits[6]
                || h < limits[7]
                || (limits[8] > 0 && w > limits[8])
                || (limits[9] > 0 && h > limits[9])
            {
                return Err(LIMIT);
            }
            let corrected =
                display
                    .work
                    .clamp(now.outer.left as i64, now.outer.top as i64, [w, h])?;
            if corrected == now.outer {
                return Ok(Applied {
                    requested: goal,
                    actual: now.clone(),
                });
            }
            goal = corrected;
        }
        Err("resize_failed")
    })();
    match attempt {
        Ok(a) => Ok(a),
        Err(code) => {
            let pending = |s| ApplyFailure {
                code,
                residual: Some(Residual::PendingVerify(Box::new(s))),
            };
            if let Some(expected) = uncertain {
                // SetWindowPos explicitly refused the write. Any earlier
                // successful unzoom still needs the normal rollback below.
                if code != "resize_failed" {
                    return Err(pending(expected));
                }
            }
            if code != MOVED
                && (now.outer != before.outer || now.was_maximized != before.was_maximized)
            {
                let verify = |ops: &dyn WindowOps| {
                    ops.verify_rollback(&now).map_err(|e| {
                        if e == MOVED {
                            e.into()
                        } else {
                            pending(now.clone())
                        }
                    })
                };
                verify(ops)?;
                if ops.rollback(before, &now).is_err() {
                    verify(ops)?;
                    return Err(ApplyFailure {
                        code: FAILED,
                        residual: Some(Residual::Verified(Box::new(now))),
                    });
                }
            }
            Err(code.into())
        }
    }
}
/// Pass the pending snapshot captured before any SW_RESTORE.
pub fn apply_saved_ratio(
    before: &State,
    ratio: [u32; 2],
    logical: [u32; 2],
    guard: impl Fn() -> bool,
) -> std::result::Result<Applied, ApplyFailure> {
    let _dpi = DpiGuard::enter()?;
    apply_sized(
        &mut Native {
            id: before.id,
            guard,
        },
        before,
        ratio,
        Some(logical),
    )
}

pub fn apply_visible_ratio(
    before: &State,
    ratio: [u32; 2],
    guard: impl Fn() -> bool,
) -> std::result::Result<Applied, ApplyFailure> {
    let _dpi = DpiGuard::enter()?;
    apply(
        &mut Native {
            id: before.id,
            guard,
        },
        before,
        ratio,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowEvent {
    Destroy(isize),
    Drag(isize),
    Minimize(isize),
    Location(isize),
}
type Callback = extern "system" fn(isize, u32, isize, i32, i32, u32, u32);
#[link(name = "user32")]
extern "system" {
    fn SetWinEventHook(
        first: u32,
        last: u32,
        module: isize,
        callback: Callback,
        pid: u32,
        thread: u32,
        flags: u32,
    ) -> isize;
    fn UnhookWinEvent(h: isize) -> i32;
}
thread_local! {
static EVENTS:std::cell::RefCell<Option<std::sync::mpsc::Sender<WindowEvent>>>=const{std::cell::RefCell::new(None)};
}
extern "system" fn notify(_: isize, event: u32, h: isize, obj: i32, child: i32, _: u32, _: u32) {
    if h == 0 || obj != 0 || child != 0 {
        return;
    }
    let msg = match event {
        0x8001 => WindowEvent::Destroy(h),
        0x800b => WindowEvent::Location(h),
        10 => WindowEvent::Drag(h),
        22 => WindowEvent::Minimize(h),
        _ => return,
    };
    EVENTS.with(|tx| {
        if let Some(tx) = tx.borrow().as_ref() {
            let _ = tx.send(msg);
        }
    });
}
/// Install and keep on a message-pumping thread. Drain events before taking
/// a new incarnation. Poll owned HWNDs every 250 ms in addition to events.
pub fn pump_events() {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn PeekMessageW(msg: *mut usize, h: isize, min: u32, max: u32, flags: u32) -> i32;
    }
    let mut msg = [0usize; 12];
    // SAFETY: the buffer exceeds MSG on both Windows ABIs. This dedicated
    // thread owns no windows and needs only the outstanding WinEvent calls.
    unsafe { while PeekMessageW(msg.as_mut_ptr(), 0, 0, 0, 1) != 0 {} }
}

pub struct Hooks(Vec<isize>, std::marker::PhantomData<std::rc::Rc<()>>);
impl Hooks {
    pub fn install(tx: std::sync::mpsc::Sender<WindowEvent>) -> Result<Self> {
        if EVENTS.with(|v| v.borrow().is_some()) {
            return Err("window_busy");
        }
        EVENTS.with(|v| *v.borrow_mut() = Some(tx));
        let mut hooks = Self(vec![], std::marker::PhantomData);
        for event in [0x8001, 0x800b, 10, 22] {
            let hook = unsafe { SetWinEventHook(event, event, 0, notify, 0, 0, 0) };
            if hook == 0 {
                return Err("hooks_unavailable");
            }
            hooks.0.push(hook)
        }
        Ok(hooks)
    }
}
impl Drop for Hooks {
    fn drop(&mut self) {
        for handle in self.0.drain(..) {
            unsafe {
                UnhookWinEvent(handle);
            }
        }
        EVENTS.with(|v| *v.borrow_mut() = None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bounds(x: i64, y: i64, w: i32, h: i32) -> Bounds {
        Bounds::at(x, y, [w, h]).unwrap()
    }
    fn fixture() -> State {
        let outer = bounds(-1600, 120, 816, 608);
        let display = Display {
            monitor: bounds(-1920, 0, 1920, 1080),
            work: bounds(-1880, 40, 1880, 1040),
            path: vec![1],
            dpi: 144,
            ..Default::default()
        };
        State {
            id: WindowId {
                hwnd: 11,
                pid: 2,
                created_filetime: 3,
            },
            placement: Placement {
                normal: display.convert(outer, false, false).unwrap(),
                length: 44,
                ..Default::default()
            },
            was_maximized: false,
            iconic: false,
            normal_screen: outer,
            outer,
            visible: bounds(-1592, 120, 800, 600),
            display,
            approximate: false,
            tool_window: false,
        }
    }
    #[test]
    fn workspace_roundtrip_no_dpi_drift() {
        assert_eq!(size_of::<Placement>(), 44);
        let mut s = fixture();
        assert_eq!(s.placement.normal, bounds(-1640, 80, 816, 608));
        for dpi in [96, 144, 192] {
            s.display.dpi = dpi;
            for tool in [true, false] {
                let mut r = s.outer;
                for _ in 0..100 {
                    let p = s.display.convert(r, tool, false).unwrap();
                    if tool {
                        assert_eq!(p, r)
                    }
                    r = s.display.convert(p, tool, true).unwrap()
                }
                assert_eq!(r, s.outer)
            }
        }
    }
    #[test]
    fn unplug_fallback_and_safe_unmaximize() {
        let mut s = fixture();
        s.was_maximized = true;
        let primary = Display {
            monitor: bounds(0, 0, 800, 600),
            work: bounds(0, 40, 800, 560),
            path: vec![2],
            primary: true,
            dpi: 96,
            ..Default::default()
        };
        let other = Display {
            path: vec![3],
            primary: false,
            ..primary.clone()
        };
        let list = [primary.clone(), other.clone()];
        assert_eq!(choose(&s.display, &other, &list).unwrap(), &other);
        let d = choose(&s.display, &s.display, &list).unwrap();
        assert_eq!(d, &primary);
        let p = restore_plan(&s, d, [0, 0]).unwrap();
        assert_eq!(p.show_cmd, 3);
        assert_eq!(d.convert(p.normal, false, true).unwrap(), primary.work);
        assert_eq!(restore_plan(&s, d, [801, 1]), Err(LIMIT));
        assert!(choose(d, d, &[]).is_err());
    }
    #[test]
    fn restore_not_encoder_limited() {
        let mut s = fixture();
        s.normal_screen = bounds(-5000, 30, 5000, 2500);
        s.display.work = bounds(-6000, 0, 6000, 3000);
        s.display.monitor = s.display.work;
        let p = restore_plan(&s, &s.display, [0, 0]).unwrap();
        assert_eq!(p.normal, s.normal_screen);
        assert_eq!(p.show_cmd, 4)
    }
    #[test]
    fn signed_frame_area_and_anchor() {
        let mut s = fixture();
        assert_eq!(ratio_goal(&s, [4, 3], [0; 10]).unwrap(), s.outer);
        assert_eq!(
            ratio_goal(&s, [1, 1], [0; 10]).unwrap().size().unwrap(),
            [709, 701]
        );
        s.visible = bounds(-1601, 119, 818, 610);
        assert_eq!(s.borders(), [-1, -1, -1, -1]);
        s.outer = bounds(-100, 900, 816, 608);
        s.visible = s.outer;
        s.approximate = true;
        let r = ratio_goal(&s, [1, 1], [0; 10]).unwrap();
        assert_eq!((r.right, r.bottom), (0, 1080));
    }
    #[test]
    fn min_max_and_overflow() {
        let s = fixture();
        let mut info = [0; 10];
        info[6] = 1200;
        info[9] = 600;
        assert_eq!(ratio_goal(&s, [1, 1], info), Err(LIMIT));
        assert_eq!(ratio_goal(&s, [0, 1], info), Err("invalid_ratio"));
        assert!(Bounds::at(i32::MAX as i64, 0, [1, 1]).is_err());
        let mut big = s.clone();
        big.display.work = bounds(-5000, 0, 10000, 5000);
        big.visible = bounds(-4500, 0, 8000, 4500);
        big.outer = big.visible;
        assert_eq!(
            ratio_goal(&big, [16, 9], [0; 10]).unwrap().size().unwrap(),
            [3840, 2160]
        );
    }
    #[test]
    fn tolerance_does_not_roll() {
        let s = fixture();
        let mut now = s.clone();
        now.approximate = true;
        now.visible = now.outer;
        assert!(!relinquish(&s, &now, true, false));
        for px in 1..=3 {
            now.outer.right += 1;
            assert_eq!(relinquish(&s, &now, false, false), px > 2);
            assert!(relinquish(&s, &now, true, false))
        }
        for i in 0..4 {
            let mut now = s.clone();
            match i {
                0 => now.iconic = true,
                1 => now.was_maximized = true,
                2 => now.display.path.push(4),
                _ => {}
            }
            assert!(relinquish(&s, &now, false, i == 3))
        }
    }
    struct Mock {
        now: State,
        busy: bool,
        fail: bool,
        drag: bool,
        rolled: bool,
        read_error: bool,
    }
    impl Mock {
        fn new() -> Self {
            let mut now = fixture();
            now.was_maximized = true;
            Self {
                now,
                busy: false,
                fail: false,
                drag: false,
                rolled: false,
                read_error: false,
            }
        }
    }
    impl WindowOps for Mock {
        fn verify(&self, s: &State) -> Result<()> {
            if (&self.now != s) || (!s.was_maximized && self.drag) {
                Err(MOVED)
            } else {
                Ok(())
            }
        }
        fn limits(&self) -> Result<[i32; 10]> {
            if self.busy {
                Err("window_busy")
            } else {
                Ok([0; 10])
            }
        }
        fn unzoom(&mut self) -> Result<State> {
            self.now.was_maximized = false;
            if self.read_error {
                return Err("monitor_unavailable");
            }
            Ok(self.now.clone())
        }
        fn set(&mut self, mut r: Bounds) -> Result<State> {
            r.right -= 1;
            self.now.outer = r;
            self.now.visible = r;
            if self.read_error {
                return Err("monitor_unavailable");
            }
            Ok(self.now.clone())
        }
        fn rollback(&mut self, before: &State, _: &State) -> Result<()> {
            self.rolled = true;
            if self.fail {
                return Err(FAILED);
            }
            self.now = before.clone();
            Ok(())
        }
    }
    #[test]
    fn unzoom_lost_readback_keeps_residual() {
        let mut m = Mock::new();
        m.read_error = true;
        let original = m.now.clone();
        let e = apply(&mut m, &original, [3, 4]).unwrap_err();
        assert_eq!(e.code, "monitor_unavailable");
        assert!(!m.now.was_maximized);
        assert!(
            e.residual.is_some(),
            "SW_RESTORE succeeded but residual was lost"
        );
        let Some(Residual::PendingVerify(expected)) = e.residual else {
            panic!("unverified placement published")
        };
        assert!(!expected.was_maximized);
        assert_eq!(expected.outer, original.normal_screen);
        assert_eq!(expected.placement.normal, original.placement.normal);
    }
    #[test]
    fn set_pos_lost_readback_keeps_request_unverified() {
        let mut m = Mock::new();
        m.now.was_maximized = false;
        m.read_error = true;
        let original = m.now.clone();
        let e = apply(&mut m, &original, [1, 1]).unwrap_err();
        assert_eq!(e.code, "monitor_unavailable");
        let Some(Residual::PendingVerify(expected)) = e.residual else {
            panic!("request promoted without readback")
        };
        assert_ne!(m.now.outer, original.outer);
        assert_eq!(expected.outer.right, m.now.outer.right + 1);
        assert!(!m.rolled);
    }
    #[test]
    fn restore_rechecks_physical_and_geometry_after_planning() {
        let last = fixture();
        let mut current = last.clone();
        current.outer.right += 1;
        assert_eq!(restore_check(&last, &current, &current, false), Ok(()));
        assert_eq!(
            restore_check(&last, &current, &current, true),
            Err("manual_override")
        );
        assert_eq!(
            restore_check(&last, &last, &current, false),
            Err("manual_override")
        );
    }
    #[test]
    fn maximize_apply_restore_and_cancel() {
        let mut m = Mock::new();
        let original = m.now.clone();
        let a = apply(&mut m, &original, [3, 4]).unwrap();
        assert!(!a.actual.was_maximized);
        assert_ne!(a.requested, a.actual.outer);
        let p = restore_plan(&original, &a.actual.display, [0, 0]).unwrap();
        assert_eq!(p.show_cmd, 3);
        assert_eq!(
            original.display.convert(p.normal, false, true).unwrap(),
            original.normal_screen
        )
    }
    #[test]
    fn timeout_rollback_and_residual() {
        for fail in [false, true] {
            let mut m = Mock::new();
            m.busy = true;
            m.fail = fail;
            let original = m.now.clone();
            let err = apply(&mut m, &original, [9, 14]).unwrap_err();
            assert!(m.rolled);
            assert_eq!(err.residual.is_some(), fail);
            assert_eq!(m.now.was_maximized, !fail)
        }
    }
    #[test]
    fn takeover_after_unzoom_never_rolls_back() {
        let mut m = Mock::new();
        m.drag = true;
        let original = m.now.clone();
        assert_eq!(apply(&mut m, &original, [3, 4]).unwrap_err().code, MOVED);
        assert!(!m.rolled)
    }
}
