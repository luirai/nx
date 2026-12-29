//! Classify input recipients without requesting elevation.
use super::verify_window;
use crate::WindowId;
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    ptr::null_mut,
};

const INVALID: RawHandle = (-1isize) as RawHandle;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> RawHandle;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: RawHandle, access: u32, token: *mut RawHandle) -> i32;
    fn GetTokenInformation(
        token: RawHandle,
        class: u32,
        data: RawHandle,
        len: u32,
        needed: *mut u32,
    ) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn OpenInputDesktop(flags: u32, inherit: i32, access: u32) -> RawHandle;
    fn CloseDesktop(desktop: RawHandle) -> i32;
    fn GetUserObjectInformationW(
        object: isize,
        index: i32,
        buffer: *mut i32,
        length: u32,
        needed: *mut u32,
    ) -> i32;
}

fn handle(raw: RawHandle) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn process(pid: u32) -> io::Result<OwnedHandle> {
    handle(unsafe { OpenProcess(0x1000, 0, pid) })
}

fn token_elevation(process: RawHandle) -> Elevation {
    const TOKEN_ELEVATION: u32 = 20;
    let mut raw = null_mut();
    if unsafe { OpenProcessToken(process, 0x0008, &mut raw) } == 0 {
        return Elevation::Unknown;
    }
    let Ok(token) = handle(raw) else {
        return Elevation::Unknown;
    };
    let mut elevated = 0u32;
    let mut size = 0;
    let len = size_of::<u32>() as u32;
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TOKEN_ELEVATION,
            (&mut elevated as *mut u32).cast(),
            len,
            &mut size,
        )
    };
    if ok == 0 || size != len {
        Elevation::Unknown
    } else if elevated == 0 {
        Elevation::Ordinary
    } else {
        Elevation::Elevated
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Elevation {
    Ordinary,
    Elevated,
    Unknown,
}

pub(super) fn classify_process(pid: u32) -> Elevation {
    process(pid).map_or(Elevation::Unknown, |p| token_elevation(p.as_raw_handle()))
}

pub fn classify_window(target: WindowId) -> Elevation {
    if target.is_display() {
        // Monitor handles have no token. Classify the actual recipient at dispatch.
        Elevation::Ordinary
    } else if verify_window(target).is_err() {
        Elevation::Unknown
    } else {
        classify_process(target.pid)
    }
}

pub(super) fn default_desktop() -> bool {
    let desktop = unsafe { OpenInputDesktop(0, 0, 1) };
    if desktop.is_null() {
        return false;
    }
    let mut name = [0u16; 32];
    let mut needed = 0;
    let ok = unsafe {
        let ok = GetUserObjectInformationW(
            desktop as isize,
            2,
            name.as_mut_ptr().cast(),
            64,
            &mut needed,
        ) != 0;
        CloseDesktop(desktop);
        ok
    };
    ok && name[..8] == [68, 101, 102, 97, 117, 108, 116, 0]
}
