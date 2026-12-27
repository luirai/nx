use super::{Desktop, Layer, Rect, WindowId};
use std::io::{self, ErrorKind};

pub(super) mod draw;
pub mod focus;

const GA_ROOT: u32 = 2;
const GW_OWNER: u32 = 4;
const GW_HWNDPREV: u32 = 3;
const MAX_POPUPS: usize = 4;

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

#[derive(Default)]
#[repr(C)]
struct ComboInfo {
    size: u32,
    item: Rect,
    button: Rect,
    state: u32,
    combo: isize,
    edit: isize,
    list: isize,
}

type Visit = unsafe extern "system" fn(isize, isize) -> i32;
#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> isize;
    fn GetWindow(hwnd: isize, command: u32) -> isize;
    fn GetAncestor(hwnd: isize, flags: u32) -> isize;
    fn GetClassNameW(hwnd: isize, name: *mut u16, size: i32) -> i32;
    fn GetGUIThreadInfo(thread: u32, info: *mut GuiThreadInfo) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    fn GetWindowLongW(hwnd: isize, index: i32) -> i32;
    fn GetDlgCtrlID(hwnd: isize) -> i32;
    fn GetComboBoxInfo(hwnd: isize, info: *mut ComboInfo) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn IsWindowEnabled(hwnd: isize) -> i32;
    fn IsIconic(hwnd: isize) -> i32;
    fn EnumThreadWindows(thread: u32, callback: Visit, data: isize) -> i32;
    fn EnumChildWindows(hwnd: isize, callback: Visit, data: isize) -> i32;
    fn GetWindowRect(hwnd: isize, rect: *mut Rect) -> i32;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmGetWindowAttribute(hwnd: isize, key: u32, out: *mut std::ffi::c_void, size: u32) -> i32;
}

pub(super) fn foreground() -> isize {
    // SAFETY: this query takes no pointers.
    unsafe { GetForegroundWindow() }
}

pub(super) fn bounds(hwnd: isize) -> io::Result<Rect> {
    let mut rect = Rect::default();
    // SAFETY: DWMWA_EXTENDED_FRAME_BOUNDS returns a RECT. Some menu
    // windows expose only the regular bounds in our per-monitor DPI context.
    unsafe {
        if DwmGetWindowAttribute(
            hwnd,
            9,
            (&mut rect as *mut Rect).cast(),
            size_of::<Rect>() as u32,
        ) < 0
            && GetWindowRect(hwnd, &mut rect) == 0
        {
            return Err(ErrorKind::WouldBlock.into());
        }
    }
    rect.size()?;
    Ok(rect)
}

fn class(hwnd: isize) -> String {
    let mut buf = [0u16; 96];
    // SAFETY: buf has space for the requested number of UTF-16 code units.
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize]).to_ascii_lowercase()
}

fn owned_by(mut hwnd: isize, root: isize, owner: impl Fn(isize) -> isize) -> bool {
    for _ in 0..8 {
        hwnd = owner(hwnd);
        if hwnd == 0 {
            return false;
        }
        if hwnd == root {
            return true;
        }
    }
    false
}

fn owner(hwnd: isize) -> isize {
    // SAFETY: User32 validates the supplied HWND.
    unsafe { GetWindow(hwnd, GW_OWNER) }
}

#[derive(Default)]
struct PickerControls {
    view: bool,
    file_name: bool,
    accept: bool,
    cancel: bool,
    sensitive: bool,
}

impl PickerControls {
    fn valid(&self) -> bool {
        self.view && self.file_name && self.accept && self.cancel && !self.sensitive
    }
}

unsafe extern "system" fn inspect_control(hwnd: isize, data: isize) -> i32 {
    // SAFETY: EnumChildWindows passes the caller's stack allocation back
    // synchronously. All User32 queries here take scalar values only.
    unsafe {
        let controls = &mut *(data as *mut PickerControls);
        let name = class(hwnd);
        if name == "edit" && GetWindowLongW(hwnd, -16) & 0x20 != 0 {
            controls.sensitive = true;
            return 0;
        }
        if IsWindowVisible(hwnd) != 0 {
            match (name.as_str(), GetDlgCtrlID(hwnd)) {
                ("shelldll_defview", _) => controls.view = true,
                ("comboboxex32" | "combobox" | "edit", 1148 | 1152) => controls.file_name = true,
                ("button", 1) => controls.accept = true,
                ("button", 2) => controls.cancel = true,
                _ => {}
            }
        }
        1
    }
}

#[cfg(test)]
pub(super) fn picker(root: WindowId, hwnd: isize) -> Option<WindowId> {
    dialog(root, hwnd, false)
}

pub(super) fn owned_dialog(root: WindowId, hwnd: isize) -> Option<WindowId> {
    dialog(root, hwnd, true)
}

fn dialog(root: WindowId, hwnd: isize, modal: bool) -> Option<WindowId> {
    if hwnd == 0 || hwnd == root.hwnd || !owned_by(hwnd, root.hwnd, owner) {
        return None;
    }
    let standard_dialog = class(hwnd) == "#32770";
    if !modal && !standard_dialog {
        return None;
    }
    let id = Desktop::identity(hwnd).ok()?;
    let mut controls = PickerControls::default();
    // SAFETY: inspect_control borrows controls only for the synchronous enumeration.
    unsafe {
        if GetAncestor(hwnd, GA_ROOT) != hwnd
            || IsWindowVisible(hwnd) == 0
            || IsIconic(hwnd) != 0
            || IsWindowEnabled(hwnd) == 0
        {
            return None;
        }
        EnumChildWindows(hwnd, inspect_control, &mut controls as *mut _ as isize);
    }
    let owned_modal = modal
        && !controls.sensitive
        && id.pid == root.pid
        && id.created_filetime == root.created_filetime
        && Desktop::window_visibility(id).ok() == Some("ready")
        // A regular owned tool window must never become the capture base.
        && unsafe { IsWindowEnabled(root.hwnd) == 0 };
    ((standard_dialog && controls.valid() || owned_modal)
        && foreground() == hwnd
        && owned_by(hwnd, root.hwnd, owner)
        && Desktop::identity(root.hwnd).ok() == Some(root)
        && Desktop::identity(hwnd).ok() == Some(id))
    .then_some(id)
}

#[derive(Default)]
struct Candidates {
    items: Vec<isize>,
    overflow: bool,
}

unsafe extern "system" fn inspect_top(hwnd: isize, data: isize) -> i32 {
    // SAFETY: data is exclusively borrowed during EnumThreadWindows.
    unsafe {
        let windows = &mut *(data as *mut Candidates);
        if IsWindowVisible(hwnd) != 0 && matches!(class(hwnd).as_str(), "combolbox" | "#32768") {
            if windows.items.len() >= MAX_POPUPS {
                windows.overflow = true;
                return 0;
            }
            windows.items.push(hwnd);
        }
    }
    1
}

unsafe extern "system" fn inspect_combo(hwnd: isize, data: isize) -> i32 {
    // SAFETY: data and info have the layouts expected by the synchronous APIs.
    unsafe {
        let list = &mut *(data as *mut isize);
        if class(hwnd) == "combobox" && IsWindowVisible(hwnd) != 0 {
            let mut info = ComboInfo {
                size: size_of::<ComboInfo>() as u32,
                ..Default::default()
            };
            if GetComboBoxInfo(hwnd, &mut info) != 0 && info.combo == hwnd && info.list == *list {
                *list = 0;
                return 0;
            }
        }
    }
    1
}

fn is_combo_of(base: isize, popup: isize) -> bool {
    let mut list = popup;
    // SAFETY: list remains live until enumeration has completed.
    unsafe { EnumChildWindows(base, inspect_combo, &mut list as *mut _ as isize) };
    list == 0
}

pub(super) fn popups(base: WindowId) -> io::Result<Vec<Layer>> {
    let mut items = Candidates::default();
    let mut pid = 0;
    // SAFETY: the PID and callback data remain live for these calls.
    let thread = unsafe { GetWindowThreadProcessId(base.hwnd, &mut pid) };
    if thread == 0 || pid != base.pid {
        return Err(ErrorKind::WouldBlock.into());
    }
    unsafe { EnumThreadWindows(thread, inspect_top, &mut items as *mut _ as isize) };
    if items.overflow {
        return Err(ErrorKind::WouldBlock.into());
    }
    let mut layers = Vec::new();
    if items.items.is_empty() {
        return Ok(layers);
    }
    let mut gui = GuiThreadInfo {
        size: size_of::<GuiThreadInfo>() as u32,
        ..Default::default()
    };
    // SAFETY: the GUI information struct has the matching Win32 layout.
    if unsafe { GetGUIThreadInfo(thread, &mut gui) } == 0 || gui.active != base.hwnd {
        return Err(ErrorKind::WouldBlock.into());
    }
    for hwnd in items.items {
        if hwnd == base.hwnd {
            continue;
        }
        // Menu windows can have no GW_OWNER. Require both the active
        // thread and a live menu owner in this exact sharing surface.
        let belongs = match class(hwnd).as_str() {
            "combolbox" => is_combo_of(base.hwnd, hwnd),
            "#32768" => {
                gui.flags & (4 | 8 | 16) != 0
                    && gui.menu != 0
                    && unsafe { GetAncestor(gui.menu, GA_ROOT) } == base.hwnd
                    && (owner(hwnd) == 0 || owned_by(hwnd, base.hwnd, owner))
            }
            _ => false,
        };
        if !belongs {
            continue;
        }
        let id = Desktop::identity(hwnd).map_err(|_| ErrorKind::WouldBlock)?;
        if id.pid != base.pid || id.created_filetime != base.created_filetime {
            return Err(ErrorKind::WouldBlock.into());
        }
        layers.push(Layer {
            id,
            rect: bounds(hwnd)?,
        });
    }
    // EnumThreadWindows does not promise Z order. For cascading menus,
    // count the windows above each HWND without capturing any of them.
    if layers.len() > 1 {
        layers.sort_by_cached_key(|layer| {
            let mut hwnd = layer.id.hwnd;
            (0..128)
                .take_while(|_| {
                    // SAFETY: a bounded scalar lookup in the current Z order.
                    hwnd = unsafe { GetWindow(hwnd, GW_HWNDPREV) };
                    hwnd != 0
                })
                .count()
        });
    }
    Ok(layers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_confirmed_owner_chain_reaches_root() {
        let owner = |h| match h {
            2 => 1,
            3 => 2,
            4 => 5,
            5 => 4,
            _ => 0,
        };
        assert!(owned_by(3, 1, owner));
        assert!(!owned_by(3, 7, owner));
        assert!(!owned_by(4, 1, owner));
        assert!(!owned_by(6, 1, owner));
    }

    #[test]
    fn generic_or_password_dialog_is_not_a_picker() {
        let mut controls = PickerControls {
            view: false,
            file_name: true,
            accept: true,
            cancel: true,
            sensitive: false,
        };
        assert!(!controls.valid());
        controls.view = true;
        assert!(controls.valid());
        controls.sensitive = true;
        assert!(!controls.valid());
    }
}

#[cfg(test)]
mod picker_test;
