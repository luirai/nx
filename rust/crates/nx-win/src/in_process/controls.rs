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

use super::scene::Rect;

#[link(name = "user32")]
extern "system" {
    fn MonitorFromWindow(hwnd: isize, flags: u32) -> isize;
    fn GetDpiForWindow(hwnd: isize) -> u32;
    fn SetThreadDpiAwarenessContext(mode: isize) -> isize;
    fn GetAsyncKeyState(key: i32) -> i16;
}

pub(super) fn output(hwnd: isize) -> (isize, u32) {
    unsafe { (MonitorFromWindow(hwnd, 2), GetDpiForWindow(hwnd)) }
}

struct DpiGuard(isize);
impl Drop for DpiGuard {
    fn drop(&mut self) {
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}

pub fn resize_limits(target: WindowId) -> Option<[i32; 4]> {
    dimensions(target)?;
    let h = target.hwnd;
    unsafe {
        let context = SetThreadDpiAwarenessContext(-4);
        if context == 0 {
            return None;
        }
        let _guard = DpiGuard(context);
        let work = super::display::work_area(MonitorFromWindow(h, 2))?;
        let mut info = [0i32; 10];
        let mut result = 0;
        if SendMessageTimeoutW(h, 0x24, 0, info.as_mut_ptr() as isize, 2, 180, &mut result) == 0 {
            return None;
        }
        limits(work, info)
    }
}

fn limits(work: Rect, info: [i32; 10]) -> Option<[i32; 4]> {
    let limit = |span: i32, cap: i32, app: i32| span.min(cap).min(if app > 0 { app } else { cap });
    let mw = limit(work.right.checked_sub(work.left)?, 3840, info[8]);
    let mh = limit(work.bottom.checked_sub(work.top)?, 2160, info[9]);
    let (lw, lh) = (info[6].max(16), info[7].max(16));
    (lw <= mw && lh <= mh).then_some([lw, lh, mw, mh])
}
fn fit(old: Rect, work: Rect, info: [i32; 10], width: i32, height: i32) -> Option<Rect> {
    let [lw, lh, mw, mh] = limits(work, info)?;
    if width <= 0 || height <= 0 {
        return None;
    }
    let scale = 1f64
        .max(lw as f64 / width as f64)
        .max(lh as f64 / height as f64)
        .min(mw as f64 / width as f64)
        .min(mh as f64 / height as f64);
    let width = ((width as f64 * scale).round() as i32).clamp(lw, mw);
    let height = ((height as f64 * scale).round() as i32).clamp(lh, mh);
    let left = old.left.clamp(work.left, work.right - width);
    let top = old.top.clamp(work.top, work.bottom - height);
    Some(Rect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    })
}

pub fn resize(target: WindowId, width: i64, height: i64) -> Result<[i32; 2], &'static str> {
    resize_guarded(target, width, height, || true)
}
pub fn resize_guarded(
    target: WindowId,
    width: i64,
    height: i64,
    guard: impl Fn() -> bool,
) -> Result<[i32; 2], &'static str> {
    if !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
        return Err("invalid_size");
    }
    let h = target.hwnd;
    unsafe {
        let context = SetThreadDpiAwarenessContext(-4);
        if context == 0 {
            return Err("dpi_unavailable");
        }
        let _guard = DpiGuard(context);
        let read = || {
            dimensions(target)?;
            let mut r = Rect::default();
            (GetWindowRect(h, &mut r) != 0).then_some(r)
        };
        let old = read().ok_or("not_resizable")?;
        let monitor = MonitorFromWindow(h, 2);
        let dpi = GetDpiForWindow(h);
        let work = super::display::work_area(monitor).ok_or("monitor_unavailable")?;
        if dpi == 0 {
            return Err("monitor_unavailable");
        }
        let mut info = [0i32; 10];
        let mut result = 0;
        if SendMessageTimeoutW(h, 0x24, 0, info.as_mut_ptr() as isize, 2, 180, &mut result) == 0 {
            return Err("window_busy");
        }
        let mut goal = fit(old, work, info, width as i32, height as i32).ok_or("size_limits")?;
        let mut expected = old;
        let apply = |r: Rect| {
            guard()
                && SetWindowPos(
                    h,
                    0,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    0x214,
                ) != 0
        };
        let unchanged = |r| GetAsyncKeyState(1) >= 0 && read() == Some(r);
        for _ in 0..2 {
            if !unchanged(expected) {
                return Err("window_moved");
            }
            if !apply(goal) {
                break;
            }
            expected = read().ok_or("window_unavailable")?;
            let (w, hgt) = (
                expected.right - expected.left,
                expected.bottom - expected.top,
            );
            let Some(corrected) = fit(expected, work, info, w, hgt) else {
                break;
            };
            if corrected == expected
                && MonitorFromWindow(h, 2) == monitor
                && GetDpiForWindow(h) == dpi
            {
                return Ok([w, hgt]);
            }
            goal = corrected;
        }
        if expected != old
            && unchanged(expected)
            && fit(
                old,
                work,
                info,
                old.right - old.left,
                old.bottom - old.top,
            ) == Some(old)
        {
            apply(old);
        }
        Err("resize_failed")
    }
}

#[test]
fn fit_signed_work_area_and_encoder_limits() {
    let work = Rect {
        left: -1920,
        top: -100,
        right: 0,
        bottom: 3000,
    };
    let old = Rect {
        left: -200,
        top: 2800,
        ..Default::default()
    };
    assert_eq!(
        fit(old, work, [0; 10], 1500, 3000),
        Some(Rect {
            left: -1080,
            top: 840,
            right: 0,
            bottom: 3000
        })
    );
    let mut info = [0; 10];
    info[7] = 2161;
    assert_eq!(fit(old, work, info, 100, 200), None);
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
