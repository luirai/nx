#[cfg(target_pointer_width = "64")]
pub mod elevation;
pub mod physical;

use super::{scene::Rect, verify_window, WindowId, WindowScene};
use std::{io, os::windows::io::OwnedHandle};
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

// Issue at most one foreground operation. Only the disposable child may
// synchronously notify another GUI queue. The parent never waits on User32.
#[derive(Debug)]
pub struct ElevatedForeground;
impl std::fmt::Display for ElevatedForeground {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("elevated foreground declined activation")
    }
}
impl std::error::Error for ElevatedForeground {}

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
    } else if !accepted && previous_class == "elevated" {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            ElevatedForeground,
        ))
    } else {
        Err(io::ErrorKind::Interrupted.into())
    }
}

fn last_input() -> io::Result<u32> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.dwTime)
}

// This value crosses the input guard as an Interrupted error. It grants
// nothing: the channel still needs positive focus and a new presented frame.
#[derive(Clone, Copy, Debug)]
pub struct RaisePlan {
    window: WindowId,
    previous: isize,
    input: u32,
    generation: u64,
    deadline: u64,
}
impl std::fmt::Display for RaisePlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("foreground request pending")
    }
}
impl std::error::Error for RaisePlan {}

fn preflight(window: WindowId, previous: isize) -> io::Result<()> {
    validate_target(window)?;
    if super::Desktop::window_visibility(window)? != "ready" {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    can_raise(previous)
}

/// Passive verification on the media thread. No attach, activation or wait.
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
    let plan = RaisePlan {
        window,
        previous: foreground_owner(),
        input: last_input()?,
        generation: physical::generation(),
        deadline: crate::monotonic_qpc_us().saturating_add(500_000),
    };
    preflight(window, plan.previous)?;
    TRACE.with_borrow_mut(|t| t.foreground = Some(recipient_class(plan.previous)));
    Err(io::Error::new(io::ErrorKind::Interrupted, plan))
}

pub struct PendingRaise {
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    result: std::sync::mpsc::Receiver<io::Result<()>>,
}
impl Drop for PendingRaise {
    fn drop(&mut self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Release);
    }
}
impl PendingRaise {
    pub fn poll(&self) -> Option<io::Result<()>> {
        use std::sync::mpsc::TryRecvError;
        match self.result.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(io::ErrorKind::BrokenPipe.into())),
        }
    }
}

pub const RAISE_MODE: &str = "--nx-foreground-once";
const RAISED: u8 = 0;
const UNCONFIRMED: u8 = 10;
const ELEVATED: u8 = 11;
const BUSY: u8 = 12;
const REFUSED: u8 = 13;

impl RaisePlan {
    pub fn start(
        self,
        previous: isize,
        live: impl Fn() -> bool + Send + 'static,
    ) -> io::Result<PendingRaise> {
        self.start_notifying(previous, live, || {})
    }

    pub fn start_notifying(
        self,
        previous: isize,
        live: impl Fn() -> bool + Send + 'static,
        ready: impl FnOnce() + Send + 'static,
    ) -> io::Result<PendingRaise> {
        self.launch(previous, live, None, ready)
    }

    fn launch(
        self,
        previous: isize,
        live: impl Fn() -> bool + Send + 'static,
        harness: Option<&'static str>,
        ready: impl FnOnce() + Send + 'static,
    ) -> io::Result<PendingRaise> {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };
        if self.previous != previous {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        let (tx, result) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("nx-foreground-watch".into())
            .spawn(move || {
                let allowed = || {
                    !cancelled.load(Ordering::Acquire)
                        && live()
                        && physical::generation() == self.generation
                        && !physical::blocked()
                };
                if tx.send(self.supervise(allowed, harness)).is_ok() {
                    ready();
                }
            })?;
        Ok(PendingRaise { cancel, result })
    }

    fn supervise(self, live: impl Fn() -> bool, harness: Option<&str>) -> io::Result<()> {
        use std::{io::Write, os::windows::io::AsRawHandle, time::Duration};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
        let check = || {
            if crate::monotonic_qpc_us() >= self.deadline {
                Err(io::Error::from(io::ErrorKind::TimedOut))
            } else if !live() {
                Err(io::ErrorKind::WouldBlock.into())
            } else {
                Ok(())
            }
        };
        check()?;
        #[cfg(test)]
        let harness = harness.or(Some("in_process::input::tests::foreground_child"));
        // No request bytes are sent until kill-on-close is armed.
        let (child, job, mut pipe) = spawn_foreground(harness)?;
        check()?;
        let w = self.window;
        writeln!(
            pipe,
            "{} {} {} {} {} {}",
            w.hwnd, w.pid, w.created_filetime, self.previous, self.input, self.deadline
        )?;
        drop(pipe);
        loop {
            // SAFETY: child owns the process handle throughout supervision.
            let wait = unsafe { WaitForSingleObject(child.as_raw_handle(), 0) };
            if wait == windows_sys::Win32::Foundation::WAIT_FAILED {
                return Err(io::Error::last_os_error());
            }
            if wait == 0 {
                check()?;
                let mut code = 0;
                if unsafe { GetExitCodeProcess(child.as_raw_handle(), &mut code) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                return match u8::try_from(code) {
                    Ok(RAISED) => Ok(()),
                    Ok(UNCONFIRMED) => Err(io::ErrorKind::Interrupted.into()),
                    Ok(ELEVATED) => Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        ElevatedForeground,
                    )),
                    Ok(BUSY) => Err(io::ErrorKind::ResourceBusy.into()),
                    Ok(REFUSED) => Err(io::ErrorKind::PermissionDenied.into()),
                    _ => Err(io::Error::other("foreground helper failed")),
                };
            }
            if let Err(error) = check() {
                drop(job);
                #[cfg(test)]
                {
                    assert_eq!(
                        unsafe { WaitForSingleObject(child.as_raw_handle(), 200) },
                        0,
                        "stuck helper survived job close"
                    );
                }
                return Err(error);
            }
            std::thread::sleep(Duration::from_millis(4));
        }
    }
}

fn spawn_foreground(
    harness: Option<&str>,
) -> io::Result<(OwnedHandle, OwnedHandle, io::PipeWriter)> {
    use std::{
        os::windows::{
            ffi::OsStrExt,
            io::{AsRawHandle, FromRawHandle},
        },
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT},
        System::Threading::*,
    };

    let exe: Vec<_> = std::env::current_exe()?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let mut command = vec![b'"' as u16];
    command.extend_from_slice(&exe[..exe.len() - 1]);
    command.push(b'"' as u16);
    let mut environment = Vec::<u16>::new();
    if let Some(test) = harness {
        // libtest needs a child-only marker. Production inherits the environment.
        command.extend(format!(" --ignored --exact {test}").encode_utf16());
        let mut vars: Vec<_> = std::env::vars_os().collect();
        vars.push(("NX_TEST_RAISE_HELPER".into(), "1".into()));
        vars.sort_by_key(|(key, _)| key.to_ascii_uppercase());
        for (key, value) in vars {
            environment.extend(key.encode_wide());
            environment.push(b'=' as u16);
            environment.extend(value.encode_wide());
            environment.push(0);
        }
        environment.push(0);
    } else {
        command.push(b' ' as u16);
        command.extend(RAISE_MODE.encode_utf16());
    }
    command.push(0);
    let (reader, writer) = io::pipe()?;
    let nul = std::fs::File::options().write(true).open("NUL")?;
    let handles = [reader.as_raw_handle(), nul.as_raw_handle()];
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of_val(&startup) as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = handles[0];
    startup.StartupInfo.hStdOutput = handles[1];
    startup.StartupInfo.hStdError = handles[1];
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: pointer-aligned storage and both owned handles outlive the attribute
    // list. Only these two handles may cross into the child, never the writer.
    unsafe {
        let mut bytes = 0;
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes);
        if bytes == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let list = storage.as_mut_ptr().cast();
        if InitializeProcThreadAttributeList(list, 1, 0, &mut bytes) == 0 {
            return Err(io::Error::last_os_error());
        }
        startup.lpAttributeList = list;
        let ok = UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            handles.as_ptr().cast(),
            size_of_val(&handles),
            null_mut(),
            null(),
        ) != 0
            && handles
                .iter()
                .all(|&h| SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) != 0)
            && CreateProcessW(
                exe.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                if environment.is_empty() {
                    null()
                } else {
                    environment.as_ptr().cast()
                },
                null(),
                &startup.StartupInfo,
                &mut info,
            ) != 0;
        let error = (!ok).then(io::Error::last_os_error);
        DeleteProcThreadAttributeList(list);
        drop(reader);
        drop(nul);
        if let Some(error) = error {
            return Err(error);
        }
        drop(OwnedHandle::from_raw_handle(info.hThread));
        let child = OwnedHandle::from_raw_handle(info.hProcess);
        let job = kill_on_close(&child).inspect_err(|_| {
            TerminateProcess(child.as_raw_handle(), 1);
        })?;
        Ok((child, job, writer))
    }
}

fn kill_on_close(child: &OwnedHandle) -> io::Result<OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows_sys::Win32::System::JobObjects::*;
    // SAFETY: the unnamed job handle is not inheritable. Only our newly
    // created subprocess, still blocked on its private pipe, is assigned.
    unsafe {
        let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(handle);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(handle, child.as_raw_handle()) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }
}

fn read_plan() -> Option<RaisePlan> {
    use std::io::Read;
    let mut data = String::new();
    std::io::stdin()
        .lock()
        .take(160)
        .read_to_string(&mut data)
        .ok()?;
    let mut parts = data.split_whitespace();
    let plan = RaisePlan {
        window: WindowId {
            hwnd: parts.next()?.parse().ok()?,
            pid: parts.next()?.parse().ok()?,
            created_filetime: parts.next()?.parse().ok()?,
        },
        previous: parts.next()?.parse().ok()?,
        input: parts.next()?.parse().ok()?,
        generation: 0,
        deadline: parts.next()?.parse().ok()?,
    };
    let remaining = plan.deadline.checked_sub(crate::monotonic_qpc_us())?;
    (parts.next().is_none()
        && remaining <= 500_000
        && !plan.window.is_display()
        && plan.previous != 0)
        .then_some(plan)
}

/// Dedicated child entry. Never initialize the desktop application or its locks.
pub fn foreground_child() -> u8 {
    let Some(plan) = read_plan() else {
        return REFUSED;
    };
    let RaisePlan {
        window, previous, ..
    } = plan;
    let class = recipient_class(previous);
    let check = || {
        preflight(window, previous)?;
        if foreground_owner() != previous
            || last_input()? != plan.input
            || crate::monotonic_qpc_us() >= plan.deadline
        {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(())
    };
    let result = request_focus(
        class,
        check,
        || {
            if unsafe { SetForegroundWindow(window.hwnd) } != 0 {
                return true;
            }
            class == "ordinary"
                && foreground_owner() == previous
                && raise_from_queue(previous, window, || {
                    recipient_class(previous) == "ordinary" && check().is_ok()
                })
        },
        || foreground(window).is_ok(),
    );
    match result {
        Ok(()) => RAISED,
        Err(e) if e.get_ref().is_some_and(|v| v.is::<ElevatedForeground>()) => ELEVATED,
        Err(e) if e.kind() == io::ErrorKind::Interrupted => UNCONFIRMED,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::ResourceBusy
            ) =>
        {
            BUSY
        }
        _ => REFUSED,
    }
}

/// Standalone libtest probes have no desktop main() to dispatch the helper.
#[doc(hidden)]
pub fn probe_acquire(
    window: WindowId,
    automatic: bool,
    child_test: &'static str,
) -> io::Result<()> {
    let error = match acquire(window, automatic) {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    let Some(plan) = error.get_ref().and_then(|e| e.downcast_ref::<RaisePlan>()) else {
        return Err(error);
    };
    let pending = plan.launch(plan.previous, || true, Some(child_test), || {})?;
    pending
        .result
        .recv_timeout(std::time::Duration::from_millis(550))
        .map_err(|_| io::ErrorKind::TimedOut)??;
    foreground(window)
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
    #[ignore = "internal child entry for the private-desktop tests"]
    fn foreground_child() {
        use windows_sys::Win32::System::StationsAndDesktops::{OpenDesktopW, SetThreadDesktop};
        if std::env::var_os("NX_TEST_RAISE_HELPER").is_none() {
            return;
        }
        let Some(plan) = read_plan() else {
            std::process::exit(1)
        };
        // Only the test binary can join this non-input desktop. Never switch it.
        let name: Vec<_> = format!(
            "nx-{}-{}\0",
            if plan.input == 0 { "stall" } else { "raise" },
            plan.window.pid
        )
        .encode_utf16()
        .collect();
        unsafe {
            let desktop = OpenDesktopW(name.as_ptr(), 0, 0, 0x1ff);
            assert!(!desktop.is_null());
            assert_ne!(SetThreadDesktop(desktop), 0);
            assert_eq!(
                super::super::Desktop::identity(plan.window.hwnd).unwrap(),
                plan.window
            );
            assert_eq!(
                super::super::Desktop::identity(plan.previous).unwrap().pid,
                plan.window.pid
            );
            assert_eq!(foreground_owner(), 0);
            assert_eq!(SetForegroundWindow(plan.window.hwnd), 0);
            raise_from_queue(plan.previous, plan.window, || true);
            assert!(GetActiveWindow().is_null());
        }
        std::process::exit(0)
    }

    #[test]
    fn foreground_helper_excludes_unrelated_inheritable_handles() {
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::{
            Foundation::{
                CompareObjectHandles, DuplicateHandle, DUPLICATE_SAME_ACCESS, ERROR_INVALID_HANDLE,
                WAIT_TIMEOUT,
            },
            Security::SECURITY_ATTRIBUTES,
            System::Threading::{
                CreateEventW, GetCurrentProcess, GetExitCodeProcess, WaitForSingleObject,
            },
        };

        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            bInheritHandle: 1,
            ..Default::default()
        };
        // SAFETY: every successful creation or duplication transfers one owned handle.
        unsafe {
            let events: Vec<_> = (0..64)
                .map(|_| {
                    let raw = CreateEventW(&attrs, 1, 0, null());
                    assert!(!raw.is_null());
                    OwnedHandle::from_raw_handle(raw)
                })
                .collect();
            let (child, _job, writer) =
                spawn_foreground(Some("in_process::input::tests::foreground_child")).unwrap();
            let process = child.as_raw_handle();
            assert_eq!(WaitForSingleObject(process, 0), WAIT_TIMEOUT);
            let mut leaked = 0;
            for event in &events {
                // Inherited handles retain their values. A reused slot can instead
                // refer to a different object, so compare kernel identities too.
                let mut copy = null_mut();
                if DuplicateHandle(
                    process,
                    event.as_raw_handle(),
                    GetCurrentProcess(),
                    &mut copy,
                    0,
                    0,
                    DUPLICATE_SAME_ACCESS,
                ) == 0
                {
                    assert_eq!(
                        io::Error::last_os_error().raw_os_error(),
                        Some(ERROR_INVALID_HANDLE as i32)
                    );
                } else {
                    let copy = OwnedHandle::from_raw_handle(copy);
                    leaked += usize::from(
                        CompareObjectHandles(copy.as_raw_handle(), event.as_raw_handle()) != 0,
                    );
                }
            }
            drop(writer);
            assert_eq!(WaitForSingleObject(process, 2000), 0);
            let mut code = 0;
            assert_ne!(GetExitCodeProcess(process, &mut code), 0);
            assert_eq!(code, 1, "helper must reject the empty request");
            assert_eq!(leaked, 0);
        }
    }

    #[test]
    fn blocked_deactivation_is_reaped_without_holding_the_caller_lock() {
        use std::{
            ptr::{null, null_mut},
            sync::{
                atomic::{AtomicBool, Ordering},
                mpsc, Mutex,
            },
            time::{Duration, Instant},
        };
        use windows_sys::Win32::{
            Foundation::{HWND, LPARAM, LRESULT, WPARAM},
            System::StationsAndDesktops::{CloseDesktop, CreateDesktopW, SetThreadDesktop},
            UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, RegisterClassW,
                PM_REMOVE, WA_INACTIVE, WM_ACTIVATE, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
            },
        };
        static STALLED: AtomicBool = AtomicBool::new(false);
        static RELEASE: AtomicBool = AtomicBool::new(false);
        unsafe extern "system" fn stall(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            if msg == WM_ACTIVATE && w as u16 == WA_INACTIVE as u16 {
                STALLED.store(true, Ordering::Release);
                let limit = Instant::now() + Duration::from_secs(4);
                while !RELEASE.load(Ordering::Acquire) && Instant::now() < limit {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, w, l) }
        }
        let name: Vec<_> = format!("nx-stall-{}\0", std::process::id())
            .encode_utf16()
            .collect();
        let desktop =
            unsafe { CreateDesktopW(name.as_ptr(), null(), null(), 0, 0x1ff, null()) } as isize;
        assert_ne!(desktop, 0);
        let (ready, windows) = mpsc::channel();
        let owner = std::thread::spawn(move || unsafe {
            assert_ne!(SetThreadDesktop(desktop as _), 0);
            let class = windows_sys::core::w!("NxStalledCover");
            assert_ne!(
                RegisterClassW(&WNDCLASSW {
                    lpszClassName: class,
                    lpfnWndProc: Some(stall),
                    ..Default::default()
                }),
                0
            );
            let make = |name| {
                let h = CreateWindowExW(
                    0,
                    name,
                    null(),
                    WS_VISIBLE | WS_OVERLAPPEDWINDOW,
                    10,
                    10,
                    320,
                    240,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                );
                super::super::Desktop::identity(h as isize).unwrap()
            };
            let target = make(windows_sys::core::w!("STATIC"));
            let cover = make(class);
            assert_eq!(GetActiveWindow() as isize, cover.hwnd);
            ready.send((target, cover.hwnd)).unwrap();
            let limit = Instant::now() + Duration::from_secs(5);
            while !RELEASE.load(Ordering::Acquire) && Instant::now() < limit {
                let mut msg = MSG::default();
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            DestroyWindow(cover.hwnd as _);
            DestroyWindow(target.hwnd as _);
        });
        let (window, previous) = windows.recv_timeout(Duration::from_secs(2)).unwrap();
        let lock = Mutex::new(());
        let start = Instant::now();
        let task = {
            let _guard = lock.lock().unwrap();
            RaisePlan {
                window,
                previous,
                input: 0,
                generation: physical::generation(),
                deadline: crate::monotonic_qpc_us() + 500_000,
            }
            .start(previous, || true)
            .unwrap()
        };
        let returned = start.elapsed();
        let mut available = false;
        let outcome = loop {
            if STALLED.load(Ordering::Acquire) {
                available = lock.try_lock().is_ok();
            }
            if let Some(r) = task.poll() {
                break r;
            }
            if start.elapsed() > Duration::from_secs(2) {
                break Err(io::Error::other("watchdog stalled"));
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        let elapsed = start.elapsed();
        RELEASE.store(true, Ordering::Release);
        owner.join().unwrap();
        unsafe {
            CloseDesktop(desktop as _);
        }
        eprintln!("returned {returned:?}, blocked={}, lock available={available}, watchdog {elapsed:?}, {outcome:?}",STALLED.load(Ordering::Acquire));
        assert!(available && returned < Duration::from_millis(200));
        assert_eq!(outcome.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(elapsed < Duration::from_millis(900));
    }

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
                    let task = RaisePlan {
                        window: target,
                        previous: cover.hwnd,
                        input: 1,
                        generation: physical::generation(),
                        deadline: crate::monotonic_qpc_us() + 500_000,
                    }
                    .start(cover.hwnd, || true)
                    .unwrap();
                    let limit = std::time::Instant::now() + std::time::Duration::from_secs(2);
                    loop {
                        if let Some(done) = task.poll() {
                            done.unwrap();
                            break;
                        }
                        assert!(std::time::Instant::now() < limit);
                        let mut msg = MSG::default();
                        if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                            DispatchMessageW(&msg);
                        }
                        std::thread::yield_now();
                    }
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
            (false, false, Some(io::ErrorKind::PermissionDenied)),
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
            if !accepted && !focused {
                assert!(result
                    .as_ref()
                    .unwrap_err()
                    .get_ref()
                    .unwrap()
                    .is::<ElevatedForeground>());
            }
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
