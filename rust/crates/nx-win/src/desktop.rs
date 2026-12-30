use super::*;
use crate::in_process::Rect;
use std::{ffi::c_void, sync::OnceLock};
#[link(name = "kernel32")]
extern "system" {
    fn QueryPerformanceCounter(value: *mut i64) -> i32;
    fn QueryPerformanceFrequency(value: *mut i64) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn GetProcessTimes(
        process: *mut c_void,
        created: *mut u64,
        exit: *mut u64,
        kernel: *mut u64,
        user: *mut u64,
    ) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn QueryFullProcessImageNameW(
        process: *mut c_void,
        flags: u32,
        path: *mut u16,
        len: *mut u32,
    ) -> i32;
}
#[link(name = "user32")]
extern "system" {
    fn EnumWindows(callback: unsafe extern "system" fn(isize, isize) -> i32, data: isize) -> i32;
    fn GetShellWindow() -> isize;
    fn GetAncestor(hwnd: isize, flags: u32) -> isize;
    fn GetDesktopWindow() -> isize;
    fn IsWindowEnabled(hwnd: isize) -> i32;
    fn IsIconic(hwnd: isize) -> i32;
    fn ShowWindowAsync(hwnd: isize, command: i32) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn GetWindowLongW(hwnd: isize, index: i32) -> i32;
    fn GetWindowTextW(hwnd: isize, text: *mut u16, count: i32) -> i32;
    fn GetClassNameW(hwnd: isize, text: *mut u16, count: i32) -> i32;
    fn GetWindowRect(hwnd: isize, rect: *mut Rect) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmGetWindowAttribute(hwnd: isize, attribute: u32, value: *mut c_void, size: u32) -> i32;
}

const NON_INTERACTIVE_STYLES: i32 = 0x80 /* WS_EX_TOOLWINDOW */ | 0x0800_0000 /* WS_EX_NOACTIVATE */;

fn visible_application(visible: bool, style: i32, cloaked: bool, bounds: [i32; 4]) -> bool {
    let [left, top, right, bottom] = bounds;
    const WS_EX_APPWINDOW: i32 = 0x0004_0000;
    let interactive = style & NON_INTERACTIVE_STYLES == 0
        || (style & WS_EX_APPWINDOW != 0 && style & 0x0800_0000 == 0);
    visible && interactive && !cloaked && right > left && bottom > top
}

fn shell_overlay(class: &str, title: &str, image: Option<&str>) -> bool {
    if matches!(
        class,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "TrayNotifyWnd"
            | "Windows.UI.NotificationWindow"
            | "ToastWnd"
            | "ToastWindow"
            | "Windows.UI.ToastNotification"
            | "Shell_InputSwitchTopLevelWindow"
            | "Xaml_WindowedPopupClass"
            | "Microsoft.UI.Content.PopupWindowSiteBridge"
            | "IME"
            | "MSCTFIME UI"
            | "CiceroUIWndFrame"
    ) {
        return true;
    }
    let Some(image) = image else {
        return matches!(
            title.trim(),
            "Windows 输入体验" | "Windows Input Experience"
        );
    };
    let name = image
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(image)
        .to_ascii_lowercase();
    matches!(
        name.as_str(),
        "textinputhost.exe"
            | "inputapp.exe"
            | "sihost.exe"
            | "shellhost.exe"
            | "ctfmon.exe"
            | "notificationux.exe"
            | "tabtip.exe"
            | "shellexperiencehost.exe"
            | "startmenuexperiencehost.exe"
            | "searchhost.exe"
            | "searchapp.exe"
            | "lockapp.exe"
            | "widgets.exe"
    ) || class == "Windows.UI.Core.CoreWindow"
        && matches!(
            name.as_str(),
            "applicationframehost.exe" | "runtimebroker.exe" | "explorer.exe"
        )
}
fn follow_application(pid: u32, path: &str) -> bool {
    pid != std::process::id()
        && !path
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or_default()
            .eq_ignore_ascii_case("ChatGPTnx.exe")
}

#[test]
fn follow_excludes_toast_tray_ime_and_self() {
    for class in [
        "Shell_TrayWnd",
        "TrayNotifyWnd",
        "NotifyIconOverflowWindow",
        "Windows.UI.NotificationWindow",
        "ToastWnd",
        "IME",
        "MSCTFIME UI",
    ] {
        assert!(shell_overlay(class, "message", Some("explorer.exe")));
    }
    assert!(shell_overlay(
        "Windows.UI.Core.CoreWindow",
        "notification",
        Some("ShellExperienceHost.exe")
    ));
    assert!(!follow_application(std::process::id(), "test.exe"));
    assert!(!follow_application(0, r"D:\Tools\CHATGPTnx.exe"));
    assert!(follow_application(1, "chrome.exe"));
}

pub fn monotonic_qpc_us() -> u64 {
    static HZ: OnceLock<i64> = OnceLock::new();
    let hz = *HZ.get_or_init(|| {
        let mut hz = 0;
        // SAFETY: writable LARGE_INTEGER storage.
        assert!(unsafe { QueryPerformanceFrequency(&mut hz) } != 0 && hz > 0);
        hz
    });
    let mut ticks = 0;
    // SAFETY: writable LARGE_INTEGER storage.
    assert_ne!(unsafe { QueryPerformanceCounter(&mut ticks) }, 0);
    (ticks as i128 * 1_000_000 / hz as i128) as u64
}
pub struct Desktop;
impl Desktop {
    pub fn window_visibility(window: WindowId) -> io::Result<&'static str> {
        if Self::identity(window.hwnd)? != window {
            return Err(io::ErrorKind::NotFound.into());
        }
        let mut cloak = 0u32;
        // The identity check above limits this probe to the selected window.
        unsafe {
            if IsIconic(window.hwnd) != 0 {
                return Ok("minimized");
            }
            DwmGetWindowAttribute(window.hwnd, 14, (&mut cloak as *mut u32).cast(), 4);
            Ok(if IsWindowVisible(window.hwnd) == 0 || cloak != 0 {
                "hidden"
            } else {
                "ready"
            })
        }
    }

    pub fn restore_window(window: WindowId) -> io::Result<&'static str> {
        let status = Self::window_visibility(window)?;
        if status == "hidden" {
            // A cloaked window may belong to another virtual desktop. Only
            // reveal an actually hidden, previously selected top-level window.
            let mut cloak = 0u32;
            unsafe {
                if IsWindowVisible(window.hwnd) != 0
                    || GetAncestor(window.hwnd, 2) != window.hwnd
                    || DwmGetWindowAttribute(window.hwnd, 14, (&mut cloak as *mut u32).cast(), 4)
                        < 0
                    || cloak != 0
                {
                    return Ok(status);
                }
            }
            Self::show_hidden(window)?;
            return Self::window_visibility(window);
        }
        if status == "minimized" {
            // SW_RESTORE is an explicit user action. The receiver can finish
            // asynchronously, so report the observed state after the request.
            if unsafe { ShowWindowAsync(window.hwnd, 9) } == 0 {
                return Err(io::Error::last_os_error());
            }
            return Self::window_visibility(window);
        }
        Ok(status)
    }

    pub(crate) fn hidden_apps() -> Vec<(String, WindowId)> {
        unsafe extern "system" fn hidden(hwnd: isize, data: isize) -> i32 {
            // SAFETY: EnumWindows calls synchronously with a live vector.
            unsafe {
                if IsWindowVisible(hwnd) != 0
                    || GetAncestor(hwnd, 3) != hwnd
                    || GetWindowLongW(hwnd, -20) & 0x80 != 0
                {
                    return 1;
                }
                let mut rect = Rect::default();
                if GetWindowRect(hwnd, &mut rect) == 0
                    || rect.right - rect.left < 280
                    || rect.bottom - rect.top < 180
                {
                    return 1;
                }
                let mut title = [0u16; 128];
                let n = GetWindowTextW(hwnd, title.as_mut_ptr(), 128);
                if n <= 0 {
                    return 1;
                }
                let label = String::from_utf16_lossy(&title[..n as usize]);
                if let Ok((id, Some(path))) = Desktop::inspect(hwnd, true) {
                    let exe = path.rsplit('\\').next().unwrap_or("").to_ascii_lowercase();
                    if matches!(
                        (exe.as_str(), label.as_str()),
                        ("wechat.exe" | "weixin.exe", "微信" | "WeChat" | "Weixin")
                            | ("qq.exe", "QQ")
                            | ("chatgpt.exe", "ChatGPT")
                    ) {
                        (*(data as *mut Vec<(String, WindowId)>)).push((label, id));
                    }
                }
            }
            1
        }
        let mut apps = Vec::<(String, WindowId)>::new();
        // SAFETY: callback does not retain the vector.
        unsafe {
            EnumWindows(hidden, &mut apps as *mut _ as isize);
        }
        apps
    }

    pub(crate) fn show_hidden(id: WindowId) -> io::Result<()> {
        if Self::identity(id.hwnd)? != id {
            return Err(io::ErrorKind::NotFound.into());
        }
        // SAFETY: SW_SHOW only on the freshly matched process window.
        if unsafe { ShowWindowAsync(id.hwnd, 5) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(crate) fn identity(hwnd: isize) -> io::Result<WindowId> {
        Self::inspect(hwnd, false).map(|(id, _)| id)
    }

    fn inspect(hwnd: isize, image_name: bool) -> io::Result<(WindowId, Option<String>)> {
        let mut pid = 0;
        // SAFETY: User32 validates the handle and writes to this PID slot.
        if hwnd == 0 || unsafe { GetWindowThreadProcessId(hwnd, &mut pid) } == 0 {
            return Err(io::ErrorKind::NotFound.into());
        }
        // SAFETY: all FILETIME outputs have eight bytes, and the handle is closed once.
        unsafe {
            let process = OpenProcess(0x1000, 0, pid);
            if process.is_null() {
                return Err(io::Error::last_os_error());
            }
            let (mut created, mut exit, mut kernel, mut user) = (0, 0, 0, 0);
            let ok = GetProcessTimes(process, &mut created, &mut exit, &mut kernel, &mut user);
            let error = (ok == 0).then(io::Error::last_os_error);
            let image = if ok != 0 && image_name {
                let mut path = [0; 1024];
                let mut len = path.len() as u32;
                if QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len) != 0 {
                    Some(String::from_utf16_lossy(&path[..len as usize]))
                } else {
                    None
                }
            } else {
                None
            };
            if CloseHandle(process) == 0 {
                return Err(io::Error::last_os_error());
            }
            if let Some(error) = error {
                return Err(error);
            }
            let mut current = 0;
            if GetWindowThreadProcessId(hwnd, &mut current) == 0 || current != pid {
                return Err(io::ErrorKind::NotFound.into());
            }
            Ok((
                WindowId {
                    hwnd,
                    pid,
                    created_filetime: created,
                },
                image,
            ))
        }
    }

    // Probe just the foreground HWND with the same filters as EnumWindows.
    // Manual selection may also list disabled owners and minimized windows.
    pub fn follow_candidate(hwnd: isize) -> Option<WindowEntry> {
        let entry = Self::entry(hwnd)?;
        let (id, image) = Self::inspect(hwnd, true).ok()?;
        if entry.id != id || !follow_application(id.pid, &image?) {
            return None;
        }
        // SAFETY: User32 accepts an opaque HWND. Reject owned dialogs too.
        unsafe {
            (GetAncestor(hwnd, 3) == hwnd && IsWindowEnabled(hwnd) != 0 && IsIconic(hwnd) == 0)
                .then_some(entry)
        }
    }

    pub(crate) fn entry(hwnd: isize) -> Option<WindowEntry> {
        let mut entries = Vec::<WindowEntry>::new();
        // SAFETY: restrict lookup to one top-level HWND and pass the same
        // writable storage used by the synchronous enumeration callback.
        unsafe {
            if hwnd != 0 && GetAncestor(hwnd, 2) == hwnd {
                visit(hwnd, &mut entries as *mut _ as isize);
            }
        }
        entries.pop()
    }
}
impl WindowCatalog for Desktop {
    fn enumerate(&self) -> io::Result<Vec<WindowEntry>> {
        let mut entries = Vec::<WindowEntry>::new();
        // SAFETY: synchronous callback borrows entries only during enumeration.
        if unsafe { EnumWindows(visit, &mut entries as *mut _ as isize) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(entries)
    }
}
unsafe extern "system" fn visit(hwnd: isize, data: isize) -> i32 {
    // SAFETY: HWND is checked by User32. All outputs are local buffers of the
    // requested sizes. The process handle is owned until the single CloseHandle.
    unsafe {
        const GWL_EXSTYLE: i32 = -20;
        if hwnd == GetShellWindow() || hwnd == GetDesktopWindow() || IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let mut bounds = Rect::default();
        if GetWindowRect(hwnd, &mut bounds) == 0 {
            return 1;
        }
        let mut cloaked = 0u32;
        const DWMWA_CLOAKED: u32 = 14;
        let is_cloaked = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        ) >= 0
            && cloaked != 0;
        if !visible_application(
            true,
            GetWindowLongW(hwnd, GWL_EXSTYLE),
            is_cloaked,
            [bounds.left, bounds.top, bounds.right, bounds.bottom],
        ) {
            return 1;
        }
        let mut buf = [0; 1024];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if n <= 0 {
            return 1;
        }
        let title = String::from_utf16_lossy(&buf[..n as usize]);
        if title.trim().is_empty() {
            return 1;
        }
        let mut class = [0; 256];
        let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        let class = String::from_utf16_lossy(&class[..len as usize]);
        if let Ok((id, image)) = Desktop::inspect(hwnd, true) {
            if shell_overlay(&class, &title, image.as_deref()) {
                return 1;
            }
            // EnumWindows passes the original exclusive Vec pointer back unchanged.
            (*(data as *mut Vec<WindowEntry>)).push(WindowEntry { id, title });
        }
    }
    1
}

#[test]
fn catalogue_rejects_hidden_cloaked_small_and_non_interactive_windows() {
    let normal = [10, 10, 610, 410];
    assert!(visible_application(true, 0, false, normal));
    assert!(!visible_application(false, 0, false, normal));
    assert!(!visible_application(true, 0, true, normal));
    assert!(!visible_application(true, 0x80, false, normal));
    assert!(visible_application(true, 0x40080, false, normal));
    assert!(!visible_application(true, 0x40080, true, normal));
    assert!(!visible_application(true, 0x0804_0080, false, normal));
    for class in [
        "Chrome_WidgetWin_1",
        "ApplicationFrameWindow",
        "Windows.UI.Core.CoreWindow",
    ] {
        assert!(!shell_overlay(
            class,
            "ChatGPT",
            Some(r"C:\WindowsApps\OpenAI.ChatGPT\ChatGPT.exe")
        ));
    }
    assert!(!visible_application(true, 0x0800_0000, false, normal));
    assert!(!visible_application(true, 0, false, [0; 4]));
}

#[test]
fn catalogue_filters_input_and_shell_surfaces_without_filtering_uwp_apps() {
    for process in [
        "TextInputHost.exe",
        "InputApp.exe",
        "ShellExperienceHost.exe",
        "StartMenuExperienceHost.exe",
        "SearchHost.exe",
        "LockApp.exe",
        "Widgets.exe",
    ] {
        assert!(shell_overlay("SomeWindow", "Window", Some(process)));
    }
    assert!(shell_overlay("SomeWindow", "Windows 输入体验", None));
    assert!(shell_overlay(
        "Windows.UI.Core.CoreWindow",
        "Input",
        Some(r"C:\Windows\SystemApps\Package\TextInputHost.EXE")
    ));
    assert!(shell_overlay(
        "SomeWindow",
        "Windows Input Experience",
        None
    ));
    assert!(shell_overlay("WorkerW", "Desktop", Some("explorer.exe")));
    assert!(shell_overlay("Progman", "Desktop", Some("explorer.exe")));
    assert!(shell_overlay(
        "Windows.UI.Core.CoreWindow",
        "Host",
        Some("RuntimeBroker.exe")
    ));
    assert!(!shell_overlay(
        "Windows.UI.Core.CoreWindow",
        "Calculator",
        Some("CalculatorApp.exe")
    ));
    assert!(!shell_overlay(
        "Windows.UI.Core.CoreWindow",
        "Calculator",
        None
    ));
    assert!(!shell_overlay(
        "ApplicationFrameWindow",
        "Photos",
        Some("ApplicationFrameHost.exe")
    ));
    assert!(!shell_overlay(
        "CabinetWClass",
        "Explorer",
        Some("explorer.exe")
    ));
}
#[test]
fn clock_and_catalog() {
    let start = monotonic_qpc_us();
    for entry in Desktop.enumerate().unwrap() {
        assert!(!entry.title.trim().is_empty());
        assert_ne!(entry.id.pid, 0);
        assert_ne!(entry.id.created_filetime, 0)
    }
    assert!(monotonic_qpc_us() >= start);
}
