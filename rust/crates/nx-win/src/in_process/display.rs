//! Explicit physical display targets. All coordinates use the same physical
//! pixel space as WGC and the per-monitor-aware input worker.
use super::{scene::Rect, Size, WindowId};
use crate::WindowEntry;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, ErrorKind},
    ptr::null_mut,
};

#[repr(C)]
#[derive(Default)]
struct MonitorInfo {
    cb_size: u32,
    monitor: Rect,
    work: Rect,
    flags: u32,
    device: [u16; 32],
}

pub(super) fn work_area(handle: isize) -> Option<Rect> {
    let mut info = MonitorInfo {
        cb_size: std::mem::size_of::<MonitorInfo>() as u32,
        ..Default::default()
    };
    (handle != 0 && unsafe { GetMonitorInfoW(handle, &mut info) } != 0).then_some(info.work)
}

type Visit = unsafe extern "system" fn(isize, isize, *const Rect, isize) -> i32;
#[link(name = "user32")]
unsafe extern "system" {
    fn EnumDisplayMonitors(dc: isize, clip: *const Rect, visit: Visit, data: isize) -> i32;
    fn GetMonitorInfoW(monitor: isize, info: *mut MonitorInfo) -> i32;
    fn GetThreadDesktop(thread: u32) -> isize;
    fn GetUserObjectInformationW(
        handle: isize,
        index: i32,
        value: *mut i32,
        bytes: u32,
        required: *mut u32,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

fn check_interactive() -> io::Result<()> {
    // UOI_IO checks this thread's own desktop. Do not open, follow or switch
    // to the desktop that took over at a lock screen or secure prompt.
    const UOI_IO: i32 = 6;
    let mut receiving = 0;
    // SAFETY: borrowed HDESK and one writable BOOL. No ownership transfer.
    let active = unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId());
        desktop != 0
            && GetUserObjectInformationW(
                desktop,
                UOI_IO,
                &mut receiving,
                size_of::<i32>() as u32,
                null_mut(),
            ) != 0
            && receiving != 0
    };
    if !active {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

#[derive(Clone, Copy, Hash)]
struct Monitor {
    handle: isize,
    primary: bool,
    device: [u16; 32],
    region: [i32; 4],
}

impl Monitor {
    fn id(&self, revision: u64) -> WindowId {
        WindowId {
            hwnd: self.handle,
            pid: 0,
            created_filetime: revision,
        }
    }

    fn rect(&self) -> Rect {
        let [left, top, right, bottom] = self.region;
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }
}

unsafe extern "system" fn visit(handle: isize, _: isize, _: *const Rect, data: isize) -> i32 {
    let mut info = MonitorInfo {
        cb_size: size_of::<MonitorInfo>() as u32,
        ..Default::default()
    };
    // SAFETY: the enumerator supplies a valid HMONITOR and the caller lends
    // a vector for the duration of this synchronous enumeration only.
    unsafe {
        if handle == 0 || GetMonitorInfoW(handle, &mut info) == 0 {
            return 0;
        }
        let r = info.monitor;
        (&mut *(data as *mut Vec<Monitor>)).push(Monitor {
            handle,
            primary: info.flags & 1 != 0,
            device: info.device,
            region: [r.left, r.top, r.right, r.bottom],
        });
    }
    1
}

fn revision(monitors: &mut [Monitor]) -> io::Result<u64> {
    // Enumeration order alone must not revoke a selection. A changed origin,
    // role, size, device or handle invalidates even the unchanged neighbour.
    monitors.sort_unstable_by_key(|m| (!m.primary, m.device, m.handle));
    if monitors.iter().filter(|m| m.primary).count() != 1 {
        return Err(ErrorKind::NotFound.into());
    }
    let mut state = DefaultHasher::new();
    monitors.hash(&mut state);
    Ok(state.finish().max(1))
}

fn topology() -> io::Result<(Vec<Monitor>, u64)> {
    check_interactive()?;
    let mut rows = Vec::<Monitor>::with_capacity(2);
    // SAFETY: null DC and clip request all monitors. The synchronous callback
    // stops enumeration on any failed query rather than publishing a partial map.
    if unsafe { EnumDisplayMonitors(0, std::ptr::null(), visit, &mut rows as *mut _ as isize) } == 0
    {
        return Err(ErrorKind::NotFound.into());
    }
    let stamp = revision(&mut rows)?;
    Ok((rows, stamp))
}

pub(super) fn size(rect: Rect) -> io::Result<Size> {
    let width = rect.right.saturating_sub(rect.left);
    let height = rect.bottom.saturating_sub(rect.top);
    // Keep the 4K allocation ceiling in either orientation.
    if width.min(height) < 16 || width.max(height) > 3840 || width.min(height) > 2160 {
        return Err(ErrorKind::Unsupported.into());
    }
    Ok(Size { width, height })
}

pub(super) fn bounds(id: WindowId) -> io::Result<Rect> {
    let (rows, stamp) = topology()?;
    let rect = rows
        .iter()
        .find(|m| m.id(stamp) == id)
        .ok_or(ErrorKind::NotFound)?
        .rect();
    size(rect)?;
    Ok(rect)
}

pub fn displays() -> io::Result<Vec<WindowEntry>> {
    let (rows, stamp) = topology()?;
    let mut result = Vec::new();
    for (index, monitor) in rows.iter().enumerate() {
        let Ok(Size { width, height }) = size(monitor.rect()) else {
            continue;
        };
        let name = if monitor.primary {
            "主屏".to_owned()
        } else if rows.len() == 2 {
            "副屏".to_owned()
        } else {
            format!("副屏 {index}")
        };
        result.push(WindowEntry {
            id: monitor.id(stamp),
            title: format!("{name} · {width} × {height}"),
        });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{in_process::WindowCapture, CaptureSource};
    use std::time::{Duration, Instant};

    #[test]
    fn display_identity_tracks_topology_not_enumeration_order() {
        let primary = Monitor {
            handle: 1,
            primary: true,
            device: [1; 32],
            region: [0, 0, 2880, 1920],
        };
        let other = Monitor {
            handle: 2,
            primary: false,
            device: [2; 32],
            region: [191, -1440, 2751, 0],
        };
        let mut rows = [other, primary];
        let stamp = revision(&mut rows).unwrap();
        assert_eq!(rows[0].handle, primary.handle);
        assert_eq!(revision(&mut [primary, other]).unwrap(), stamp);
        let selected = other.id(stamp);
        assert!(selected.is_display());
        assert!(!WindowId {
            pid: 17,
            ..selected
        }
        .is_display());
        assert!(!other.id(0).is_display());
        assert_ne!(primary.id(stamp), selected);
        assert_eq!(size(other.rect()).unwrap().width, 2560);
        rows[1].region[0] -= 1;
        assert_ne!(revision(&mut rows).unwrap(), stamp);
        assert_ne!(revision(&mut [primary]).unwrap(), stamp);
        assert!(revision(&mut [other]).is_err());
        assert!(size(Rect {
            right: 2160,
            bottom: 3840,
            ..Default::default()
        })
        .is_ok());
        assert!(size(Rect {
            right: 3840,
            bottom: 3840,
            ..Default::default()
        })
        .is_err());
    }

    #[test]
    #[ignore = "local WGC smoke test, no pixels saved or transmitted"]
    fn display_capture_local() {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn SetThreadDpiAwarenessContext(context: isize) -> isize;
        }
        // SAFETY: -4 is PER_MONITOR_AWARE_V2. This is a dedicated test thread.
        assert_ne!(unsafe { SetThreadDpiAwarenessContext(-4) }, 0);
        let entries = displays().unwrap();
        assert!(!entries.is_empty());
        for entry in entries {
            let rect = bounds(entry.id).unwrap();
            let expected = size(rect).unwrap();
            let mut stale = entry.id;
            stale.created_filetime ^= 1;
            assert!(bounds(stale).is_err());
            let mut capture = WindowCapture::open_with_pointer(entry.id, true).unwrap();
            let start = Instant::now();
            let frame = loop {
                match capture.capture(1, 1) {
                    Ok(surface) => break surface,
                    Err(e)
                        if e.kind() == ErrorKind::WouldBlock
                            && start.elapsed() < Duration::from_secs(3) =>
                    {
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    Err(e) => panic!("display capture failed: {e}"),
                }
            };
            assert_eq!(frame.width, expected.width as usize);
            assert_eq!(frame.height, expected.height as usize);
            assert_eq!(frame.bgra.len(), frame.width * frame.height * 4);
            let scene = capture.scene().unwrap();
            assert_eq!(scene.bounds(), rect);
            scene.validate(entry.id).unwrap();
            assert!(scene.validate(stale).is_err());
            eprintln!("WGC {} × {} validated", frame.width, frame.height);
        }
    }
}
