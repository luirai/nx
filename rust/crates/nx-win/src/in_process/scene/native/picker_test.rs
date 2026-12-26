//! Opt-in interactive smoke test. Never sample the desktop, inject input,
//! pick a user file or post messages to another process.
use super::super::{CaptureSource, WindowCapture};
use super::*;
use std::{
    os::windows::ffi::OsStrExt,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[repr(C)]
struct OpenFile {
    size: u32,
    owner: isize,
    instance: usize,
    filter: *const u16,
    custom: usize,
    max_custom: u32,
    index: u32,
    file: *mut u16,
    max_file: u32,
    title: usize,
    max_title: u32,
    dir: *const u16,
    caption: *const u16,
    flags: u32,
    offset: u16,
    ext: u16,
    default_ext: usize,
    data: usize,
    hook: usize,
    template: usize,
    reserved: usize,
    reserved_dw: u32,
    flags_ex: u32,
}

#[link(name = "comdlg32")]
unsafe extern "system" {
    fn GetOpenFileNameW(dialog: *mut OpenFile) -> i32;
    fn CommDlgExtendedError() -> u32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateWindowExW(
        ex: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: isize,
        menu: isize,
        instance: isize,
        parameter: *mut std::ffi::c_void,
    ) -> isize;
    fn DestroyWindow(hwnd: isize) -> i32;
    fn GetLastActivePopup(hwnd: isize) -> isize;
    fn GetDpiForWindow(hwnd: isize) -> u32;
    fn GetSystemMetrics(index: i32) -> i32;
    fn SetThreadDpiAwarenessContext(mode: isize) -> isize;
    fn UpdateWindow(hwnd: isize) -> i32;
    fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
}

fn fixture(created: mpsc::Sender<WindowId>, finish: mpsc::Receiver<()>) {
    // SAFETY: this is a fresh fixture-only thread.
    unsafe { SetThreadDpiAwarenessContext(-4) };
    let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let caption: Vec<u16> = "nx isolated picker check\0".encode_utf16().collect();
    // SAFETY: all inputs remain live until the test-owned HWND has been destroyed.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            caption.as_ptr(),
            0x10cf0000,
            40,
            40,
            360,
            260,
            0,
            0,
            0,
            std::ptr::null_mut(),
        )
    };
    let root = Desktop::identity(hwnd).unwrap();
    assert_eq!(root.pid, std::process::id());
    let mut filter = String::new();
    for n in 0..16 {
        filter.push_str(&format!("nx fixture {n}\0*.nx{n}\0"));
    }
    filter.push('\0');
    let filter = filter.encode_utf16().collect::<Vec<_>>();
    let directory: Vec<u16> = std::env::current_dir()
        .unwrap()
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let mut file = [0u16; 1024];
    // SAFETY: OPENFILENAMEW contains integers and nullable pointers only.
    let mut dialog: OpenFile = unsafe { std::mem::zeroed() };
    dialog.size = size_of::<OpenFile>() as u32;
    dialog.owner = hwnd;
    dialog.caption = caption.as_ptr();
    dialog.file = file.as_mut_ptr();
    dialog.max_file = file.len() as u32;
    dialog.filter = filter.as_ptr();
    dialog.index = 1;
    dialog.dir = directory.as_ptr();
    dialog.flags = 0x0208_180c; // DONTADDTORECENT, EXPLORER, FILE/PATHMUSTEXIST, NOCHANGEDIR.
    created.send(root).unwrap();
    // SAFETY: dialog and its buffers outlive the synchronous modal loop.
    let selected = unsafe { GetOpenFileNameW(&mut dialog) };
    let error = unsafe { CommDlgExtendedError() };
    unsafe { UpdateWindow(hwnd) };
    let _ = finish.recv_timeout(Duration::from_secs(8));
    // SAFETY: only our local HWND is destroyed on its own thread.
    unsafe { DestroyWindow(hwnd) };
    assert_eq!((selected, error), (0, 0));
}

unsafe extern "system" fn find_format(hwnd: isize, data: isize) -> i32 {
    // SAFETY: the output slot is owned by the synchronous caller.
    unsafe {
        if class(hwnd) == "combobox" && GetDlgCtrlID(hwnd) == 1136 {
            *(data as *mut isize) = hwnd;
            return 0;
        }
    }
    1
}

struct DialogGuard(WindowId);
impl DialogGuard {
    fn post(&self, hwnd: isize, message: u32, param: usize) {
        let Some(id) = Desktop::identity(hwnd).ok() else {
            return;
        };
        if id.pid == std::process::id()
            && self.0.pid == id.pid
            && Desktop::identity(self.0.hwnd).ok() == Some(self.0)
            && unsafe { GetAncestor(hwnd, GA_ROOT) } == self.0.hwnd
        {
            // SAFETY: only test-owned combo and dialog HWNDs receive scalar messages.
            unsafe { PostMessageW(hwnd, message, param, 0) };
        }
    }
}
impl Drop for DialogGuard {
    fn drop(&mut self) {
        self.post(self.0.hwnd, 0x10, 0); // WM_CLOSE cancels the file dialog.
    }
}

fn wait<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(Instant::now() < deadline, "timeout: {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "interactive owner + real system file picker; closes only its own dialog"]
fn follows_file_picker_and_overflowing_format_list() {
    // SAFETY: the test uses physical coordinates, as in the nx desktop host.
    unsafe { SetThreadDpiAwarenessContext(-4) };
    let (tx, rx) = mpsc::channel();
    let (done, finish) = mpsc::channel();
    let worker = thread::spawn(move || fixture(tx, finish));
    let root = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let dialog = wait("owned dialog", || {
        // SAFETY: scalar query on the fixture root.
        let hwnd = unsafe { GetLastActivePopup(root.hwnd) };
        (class(hwnd) == "#32770" && owned_by(hwnd, root.hwnd, owner))
            .then(|| Desktop::identity(hwnd).ok())
            .flatten()
    });
    let cancel = DialogGuard(dialog);
    assert_eq!(dialog.pid, std::process::id());
    let combo = wait("format combo", || {
        let mut hwnd = 0isize;
        // SAFETY: only synchronous traversal of this fixture's children.
        unsafe { EnumChildWindows(dialog.hwnd, find_format, &mut hwnd as *mut _ as isize) };
        (hwnd != 0).then_some(hwnd)
    });
    eprintln!("picker is foreground: {}", foreground() == dialog.hwnd);
    wait("recognize foreground picker", || picker(root, dialog.hwnd));
    let has_wgc = crate::in_process::WgcSource::open_with_pointer(root, true).is_ok();
    let mut capture = WindowCapture::open_with_pointer(root, true).unwrap();
    let mut read = |base: WindowId, popup: bool| {
        wait("window scene", || match capture.capture(1, 1) {
            Ok(frame) => {
                let scene = capture.scene()?.clone();
                (scene.base.id == base && scene.popups.is_empty() != popup)
                    .then_some((scene, frame))
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => None,
            Err(e) => panic!("capture failed: {e}"),
        })
    };
    let (picker_scene, frame) = read(dialog, false);
    assert_eq!(picker_scene.depth(), 1);
    assert!(frame.bgra.chunks_exact(4).any(|p| p[1] > 16));
    cancel.post(combo, 0x14f, 1); // CB_SHOWDROPDOWN
    let popup = wait("verified ComboLBox", || {
        popups(dialog).ok()?.first().copied()
    });
    eprintln!("picker {:?}, combo {:?}", picker_scene.bounds(), popup.rect);
    let (open, image) = read(dialog, true);
    assert_eq!(open.depth(), 2);
    assert_ne!(open.bounds(), picker_scene.bounds());
    assert!(picker_scene.validate(root).is_err());
    let canvas = open.bounds();
    assert_eq!(canvas.size().unwrap(), (image.width, image.height));
    let x = (popup.rect.left + popup.rect.right) / 2;
    let y = if popup.rect.bottom > open.base.rect.bottom {
        (open.base.rect.bottom + popup.rect.bottom) / 2
    } else {
        (open.base.rect.top + popup.rect.top) / 2
    };
    // SAFETY: read-only system queries. No cursor movement or input injection.
    let (dpi, count) = unsafe { (GetDpiForWindow(dialog.hwnd), GetSystemMetrics(80)) };
    eprintln!("DPI={dpi} monitors={count} outside pixel=({x},{y})");
    assert!(!open.base.rect.contains(x, y));
    assert!(crate::in_process::input::mapped_hit(&open, x, y));
    assert!(!crate::in_process::input::mapped_hit(&picker_scene, x, y));
    assert!(image.bgra.chunks_exact(4).enumerate().any(|(i, pixel)| {
        let x = canvas.left + (i % image.width) as i32;
        let y = canvas.top + (i / image.width) as i32;
        !open.base.rect.contains(x, y)
            && popup.rect.contains(x, y)
            && pixel[1] > 16
            && open.hit(popup.id.hwnd, x, y)
    }));
    cancel.post(combo, 0x14f, 0);
    let _ = read(dialog, false);
    drop(cancel);
    let returned = wait("return to selected window", || {
        if Desktop::identity(dialog.hwnd).is_ok() {
            return None;
        }
        let scene = super::super::WindowScene::snapshot(root).ok()?;
        (scene.depth() == 0).then_some(scene)
    });
    if has_wgc {
        let _ = read(root, false);
    } else {
        assert!(!super::draw::allowed(&returned, root));
        eprintln!("WGC unavailable on this host, verified root restoration without sampling root");
    }
    assert_eq!(returned.base.id, root);
    assert!(open.validate(root).is_err());
    done.send(()).unwrap();
    worker.join().unwrap();
}
