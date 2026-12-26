//! Some Windows versions reject WGC for owned dialogs and tool windows.
//! Only an unprotected, currently verified picker or its list/menu can
//! paint itself into this empty bitmap. No screen or window DC is read.
use super::{bounds, GetWindowRect, Rect, WindowId};
use crate::in_process::{Surface, WindowScene};
use std::io::{self, ErrorKind};

#[link(name = "user32")]
unsafe extern "system" {
    fn GetWindowDisplayAffinity(hwnd: isize, mode: *mut u32) -> i32;
    fn SendMessageTimeoutW(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
        flags: u32,
        timeout: u32,
        result: *mut usize,
    ) -> isize;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(dc: isize) -> isize;
    fn DeleteDC(dc: isize) -> i32;
    fn CreateDIBSection(
        dc: isize,
        info: *const i32,
        usage: u32,
        bits: *mut *mut u8,
        section: isize,
        offset: u32,
    ) -> isize;
    fn SelectObject(dc: isize, object: isize) -> isize;
    fn DeleteObject(object: isize) -> i32;
    fn GdiFlush() -> i32;
}

pub(in super::super) fn affinity(id: WindowId) -> Option<u32> {
    let mut mode = u32::MAX;
    // SAFETY: the HWND is validated by User32, mode is writable DWORD storage.
    (unsafe { GetWindowDisplayAffinity(id.hwnd, &mut mode) } != 0).then_some(mode)
}

pub(in super::super) fn allowed(layout: &WindowScene, id: WindowId) -> bool {
    id != layout.root
        && (id == layout.base.id || layout.popups.iter().any(|p| p.id == id))
        && layout.validate(layout.root).is_ok()
        && affinity(layout.root) == Some(0)
        && affinity(layout.base.id) == Some(0)
        && affinity(id) == Some(0)
}

pub(in super::super) fn render(layout: &WindowScene, id: WindowId) -> io::Result<Surface> {
    let mut window = Rect::default();
    // SAFETY: the caller uses physical per-monitor coordinates.
    if !allowed(layout, id) || unsafe { GetWindowRect(id.hwnd, &mut window) } == 0 {
        return Err(ErrorKind::WouldBlock.into());
    }
    let (w, h) = window.size()?;
    let visible = bounds(id.hwnd)?;
    if visible.union(window) != window {
        return Err(ErrorKind::WouldBlock.into());
    }
    let (width, height) = visible.size()?;
    let offset =
        ((visible.top - window.top) as usize * w + (visible.left - window.left) as usize) * 4;
    let header = [40, w as i32, -(h as i32), 32 << 16 | 1, 0, 0, 0, 0, 0, 0];
    let mut bits = std::ptr::null_mut();
    let mut bgra = Vec::with_capacity(width * height * 4);
    let sample_us = crate::monotonic_qpc_us();
    // SAFETY: the memory DC owns a 32bpp top-down DIB; never select a
    // desktop/window surface. WM_PRINT receives an HDC, not a raw pointer.
    // Read only on completed synchronous drawing, after flushing GDI.
    unsafe {
        let dc = CreateCompatibleDC(0);
        if dc == 0 {
            return Err(ErrorKind::WouldBlock.into());
        }
        let bitmap = CreateDIBSection(dc, header.as_ptr(), 0, &mut bits, 0, 0);
        if bitmap != 0 && !bits.is_null() {
            std::ptr::write_bytes(bits, 0, 4 * w * h);
            let old = SelectObject(dc, bitmap);
            if old != 0 && old != -1 {
                let mut result = 0;
                // WM_PRINT; visible, non-client, client, erase, child windows.
                // Never PRF_OWNED. Bound the wait and abort on destruction.
                if SendMessageTimeoutW(id.hwnd, 0x0317, dc as usize, 0x1f, 0x23, 95, &mut result)
                    != 0
                    && GdiFlush() != 0
                {
                    for y in 0..height {
                        let src = bits.add(offset + y * w * 4);
                        bgra.extend_from_slice(std::slice::from_raw_parts(src, width * 4));
                    }
                }
                SelectObject(dc, old);
            }
        }
        if bitmap != 0 {
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
    }
    if bgra.is_empty() || !allowed(layout, id) || bgra.chunks_exact(4).all(|p| p[..3] == bgra[..3])
    {
        return Err(ErrorKind::WouldBlock.into());
    }
    for p in bgra.chunks_exact_mut(4) {
        p[3] = 255;
    }
    Ok(Surface {
        width,
        height,
        sample_us,
        bgra,
    })
}
