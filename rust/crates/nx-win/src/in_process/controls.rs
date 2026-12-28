use super::{verify_window, WindowId};

#[link(name = "user32")]
extern "system" {
    fn GetWindowLongW(h: isize, index: i32) -> i32;
    fn IsZoomed(h: isize) -> i32;
    fn IsIconic(h: isize) -> i32;
    fn GetWindowRect(h: isize, rect: *mut super::scene::Rect) -> i32;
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
    fn GetClipboardSequenceNumber() -> u32;
    fn IsClipboardFormatAvailable(format: u32) -> i32;
    fn OpenClipboard(owner: isize) -> i32;
    fn CloseClipboard() -> i32;
    fn GetClipboardData(format: u32) -> isize;
}
#[link(name = "kernel32")]
extern "system" {
    fn GlobalSize(h: isize) -> usize;
    fn GlobalLock(h: isize) -> *const u16;
    fn GlobalUnlock(h: isize) -> i32;
}

pub fn dimensions(target: WindowId) -> Option<[i32; 2]> {
    if target.is_display() || verify_window(target).is_err() {
        return None;
    }
    let h = target.hwnd;
    let mut rect = super::scene::Rect::default();
    // SAFETY: RECT has four LONG fields and User32 validates the HWND.
    unsafe {
        if IsZoomed(h) != 0
            || IsIconic(h) != 0
            || GetWindowLongW(h, -16) & 0x40000 == 0
            || GetWindowRect(h, &mut rect) == 0
        {
            return None;
        }
    }
    Some([rect.right - rect.left, rect.bottom - rect.top])
}

pub fn resize(target: WindowId, width: i64, height: i64) -> bool {
    if dimensions(target).is_none()
        || !(1..=16384).contains(&width)
        || !(1..=16384).contains(&height)
    {
        return false;
    }
    let mut info = [0i32; 10];
    let mut result = 0;
    // SAFETY: WM_GETMINMAXINFO marshals five POINTs synchronously.
    unsafe {
        if SendMessageTimeoutW(
            target.hwnd,
            0x24,
            0,
            info.as_mut_ptr() as isize,
            2,
            180,
            &mut result,
        ) == 0
        {
            return false;
        }
    }
    let size = |value: i64, i: usize| {
        let hi = if info[i + 2] > 0 {
            info[i + 2].min(16384)
        } else {
            16384
        };
        (value as i32).clamp(info[i].clamp(1, hi), hi)
    };
    if dimensions(target).is_none() {
        return false;
    }
    // SAFETY: preserve position, Z order, owner order and activation.
    unsafe { SetWindowPos(target.hwnd, 0, 0, 0, size(width, 6), size(height, 7), 0x216) != 0 }
}

pub fn clipboard_sequence() -> u32 {
    // SAFETY: scalar metadata only.
    unsafe {
        if IsClipboardFormatAvailable(13) != 0 {
            GetClipboardSequenceNumber()
        } else {
            0
        }
    }
}

pub fn clipboard_text(sequence: i64) -> Option<String> {
    if sequence <= 0 || sequence != i64::from(clipboard_sequence()) {
        return None;
    }
    // SAFETY: while open and locked the Unicode buffer stays valid within GlobalSize.
    unsafe {
        if OpenClipboard(0) == 0 {
            return None;
        }
        let text = (|| {
            if sequence != i64::from(clipboard_sequence()) {
                return None;
            }
            let h = GetClipboardData(13);
            let bytes = GlobalSize(h);
            if !(2..=32770).contains(&bytes) {
                return None;
            }
            let p = GlobalLock(h);
            if p.is_null() {
                return None;
            }
            let units = std::slice::from_raw_parts(p, bytes / 2);
            let value = units
                .iter()
                .position(|v| *v == 0)
                .and_then(|n| String::from_utf16(&units[..n]).ok());
            GlobalUnlock(h);
            value.filter(|s| !s.is_empty() && s.len() <= 16384)
        })();
        CloseClipboard();
        text
    }
}
