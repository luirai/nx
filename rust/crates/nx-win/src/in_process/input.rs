use super::{verify_window, WindowId};
use std::io;

#[derive(Clone, Copy)]
#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[derive(Default)]
#[repr(C)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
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
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmGetWindowAttribute(window: isize, attribute: u32, value: Raw, size: u32) -> i32;
}
use std::ffi::c_void;
type Raw = *mut c_void;

fn send(inputs: &[Input]) -> io::Result<()> {
    // SAFETY: the contiguous array contains inputs in Win32 INPUT layout.
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<Input>() as i32,
        )
    };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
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
                extra: 0,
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
                extra: 0,
            },
        },
    }
}

fn foreground(window: WindowId) -> io::Result<()> {
    verify_window(window)?;
    // SAFETY: GetForegroundWindow has no pointer parameters.
    if unsafe { GetForegroundWindow() } != window.hwnd {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "target is outside the foreground",
        ));
    }
    Ok(())
}

pub fn acquire(window: WindowId, automatic: bool) -> io::Result<()> {
    if automatic {
        return foreground(window);
    }
    if foreground(window).is_ok() {
        return Ok(());
    }
    verify_window(window)?;
    // Do not interrupt a local drag. Match the original explicit selection
    // path with a relative zero-distance move, never a click or keypress.
    // SAFETY: these are the five Win32 mouse button virtual keys.
    if [1, 2, 4, 5, 6]
        .iter()
        .any(|&key| unsafe { GetAsyncKeyState(key) } < 0)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    send(&[mouse(0, 0, 1, 0)])?;
    verify_window(window)?;
    // SAFETY: the caller explicitly selected this verified HWND.
    let previous = unsafe { GetForegroundWindow() };
    let accepted = unsafe { SetForegroundWindow(window.hwnd) };
    // A foreground transition across input queues can finish asynchronously.
    for tick in 0..20 {
        // The zero-distance event may still be queued at the first call.
        // Never retry over a new foreground owner or a local drag.
        if tick == 2 && accepted == 0 {
            verify_window(window)?;
            // SAFETY: queries take scalar arguments and the HWND was revalidated.
            unsafe {
                if GetForegroundWindow() == previous
                    && [1, 2, 4, 5, 6]
                        .iter()
                        .all(|&key| GetAsyncKeyState(key) >= 0)
                {
                    SetForegroundWindow(window.hwnd);
                }
            }
        }
        if foreground(window).is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    foreground(window)
}

fn hit(window: WindowId, point: Point) -> bool {
    // SAFETY: WindowFromPoint takes a point by value; GetAncestor accepts HWND.
    unsafe { GetAncestor(WindowFromPoint(point), 2) == window.hwnd }
}

fn cursor_on(window: WindowId) -> io::Result<Point> {
    let mut point = Point { x: 0, y: 0 };
    // SAFETY: point is writable Win32 POINT storage.
    if unsafe { GetCursorPos(&mut point) } == 0 || !hit(window, point) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(point)
}

fn foreground_bounds(window: WindowId) -> io::Result<Rect> {
    foreground(window)?;
    let mut rect = Rect::default();
    // SAFETY: RECT storage has the exact size expected for extended frame bounds.
    super::check(
        unsafe {
            DwmGetWindowAttribute(
                window.hwnd,
                9,
                (&mut rect as *mut Rect).cast(),
                size_of::<Rect>() as u32,
            )
        },
        "DWM window bounds",
    )?;
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(rect)
}

fn coordinate(start: i32, end: i32, value: u16) -> i32 {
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

/// Report only a verified foreground window's own normalized coordinates.
pub fn cursor_position(window: WindowId) -> Option<(u16, u16)> {
    let rect = foreground_bounds(window).ok()?;
    let point = cursor_on(window).ok()?;
    foreground(window).ok()?;
    relative_position(rect, point)
}

pub fn move_pointer(window: WindowId, x: u16, y: u16) -> io::Result<()> {
    let rect = foreground_bounds(window)?;
    let point = Point {
        x: coordinate(rect.left, rect.right, x),
        y: coordinate(rect.top, rect.bottom, y),
    };
    if !hit(window, point) {
        // A rounded corner or an overlapping window is not an input target.
        foreground(window)?;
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
    if width <= 1 || height <= 1 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let scale = |point, origin, size| {
        ((i64::from(point - origin) * 65535) / i64::from(size - 1)).clamp(0, 65535) as i32
    };
    send(&[mouse(
        scale(point.x, left, width),
        scale(point.y, top, height),
        0xc001,
        0,
    )])
}

pub fn mouse_button(window: Option<WindowId>, button: u8, down: bool) -> io::Result<()> {
    if let Some(window) = window {
        foreground(window)?;
        cursor_on(window)?;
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
    send(&[mouse(0, 0, if down { flag } else { flag << 1 }, data)])
}

pub fn keyboard(window: Option<WindowId>, vk: u16, down: bool) -> io::Result<()> {
    if let Some(window) = window {
        foreground(window)?;
    } else if down {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if !(0x08..=0xfe).contains(&vk) || matches!(vk, 0x5b | 0x5c) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let extended = u32::from(matches!(vk, 0x21..=0x28 | 0x2d..=0x2e | 0x5b | 0x6f | 0xa3 | 0xa5));
    send(&[key(vk, 0, extended | if down { 0 } else { 2 })])
}

pub fn wheel(window: WindowId, delta: i16) -> io::Result<()> {
    scroll(window, delta, 0x800)
}

pub fn horizontal_wheel(window: WindowId, delta: i16) -> io::Result<()> {
    scroll(window, delta, 0x1000)
}

fn scroll(window: WindowId, delta: i16, flag: u32) -> io::Result<()> {
    foreground(window)?;
    cursor_on(window)?;
    send(&[mouse(0, 0, flag, i32::from(delta) as u32)])
}

pub fn text(window: WindowId, value: &str) -> io::Result<()> {
    if value.len() > 1024 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for code in value.encode_utf16() {
        foreground(window)?;
        if let Err(error) = send(&[key(0, code, 4), key(0, code, 6)]) {
            let _ = send(&[key(0, code, 6)]);
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
