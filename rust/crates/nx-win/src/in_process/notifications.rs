//! Compatibility polling for hosts on which the already-authorized WinRT
//! listener is available. The caller never accesses notification visuals.
use super::{Com, Guid, Hr, Raw, check, guid};
use std::{
    io::{self, ErrorKind},
    ptr::null_mut,
    time::{Duration, Instant},
};

#[link(name = "runtimeobject")]
unsafe extern "system" {
    fn RoInitialize(mode: u32) -> Hr;
    fn RoUninitialize();
    fn RoGetActivationFactory(name: Raw, iid: *const Guid, result: *mut Raw) -> Hr;
    fn WindowsCreateString(text: *const u16, length: u32, result: *mut Raw) -> Hr;
    fn WindowsDeleteString(string: Raw) -> Hr;
    fn WindowsGetStringRawBuffer(string: Raw, length: *mut u32) -> *const u16;
}

struct Runtime;

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

struct HString(Raw);

impl Drop for HString {
    fn drop(&mut self) {
        unsafe { WindowsDeleteString(self.0) };
    }
}

fn object(call: impl FnOnce(*mut Raw) -> Hr) -> io::Result<Com> {
    let mut raw = null_mut();
    check(call(&mut raw), "notification metadata")?;
    Com::take(raw)
}

fn property(interface: &Com, slot: usize) -> Option<String> {
    let mut raw = null_mut();
    let status = unsafe { com!(interface.raw(),slot,(*mut Raw)->Hr,&mut raw) };
    let string = HString(raw);
    if status < 0 || string.0.is_null() {
        return None;
    }
    let mut length = 0;
    let buffer = unsafe { WindowsGetStringRawBuffer(string.0, &mut length) };
    if buffer.is_null() || !(1..=256).contains(&length) {
        return None;
    }
    String::from_utf16(unsafe { std::slice::from_raw_parts(buffer, length as usize) }).ok()
}

pub struct NotificationMetadata {
    pub id: i64,
    pub filetime: i64,
    pub app_id: String,
    pub display_name: Option<String>,
}

pub fn recent(after: (i64, i64)) -> io::Result<Vec<NotificationMetadata>> {
    check(unsafe { RoInitialize(1) }, "notification runtime")?;
    let _runtime = Runtime;
    let name: Vec<u16> = "Windows.UI.Notifications.Management.UserNotificationListener"
        .encode_utf16()
        .collect();
    let mut raw = null_mut();
    check(
        unsafe { WindowsCreateString(name.as_ptr(), name.len() as u32, &mut raw) },
        "notification class",
    )?;
    let class = HString(raw);
    let iid = guid(0xff6123cf43864aa3b73db804e5b63b23);
    let factory = object(|out| unsafe { RoGetActivationFactory(class.0, &iid, out) })?;
    let listener = object(|out| unsafe { com!(factory.raw(),6,(*mut Raw)->Hr,out) })?;
    let mut access = 0;
    check(
        unsafe { com!(listener.raw(),7,(*mut i32)->Hr,&mut access) },
        "notification access",
    )?;
    if access != 1 {
        return Err(ErrorKind::PermissionDenied.into());
    }
    let op = object(|out| unsafe { com!(listener.raw(),10,(u32,*mut Raw)->Hr,1,out) })?;
    let info = op.query(guid(0x0000003600000000c000000000000046))?;
    let deadline = Instant::now() + Duration::from_millis(350);
    loop {
        let mut state = 0;
        check(
            unsafe { com!(info.raw(),7,(*mut i32)->Hr,&mut state) },
            "notification query status",
        )?;
        match state {
            1 => break,
            0 if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            0 => {
                let _ = unsafe { com!(info.raw(),9,()->Hr) };
                return Err(ErrorKind::TimedOut.into());
            }
            _ => return Err(ErrorKind::Unsupported.into()),
        }
    }
    let results = object(|out| unsafe { com!(op.raw(),8,(*mut Raw)->Hr,out) })?;
    let mut size = 0;
    check(
        unsafe { com!(results.raw(),7,(*mut u32)->Hr,&mut size) },
        "notification count",
    )?;
    let mut rows: Vec<_> = (0..size.min(1024))
        .filter_map(|index| {
            let entry =
                object(|out| unsafe { com!(results.raw(),6,(u32,*mut Raw)->Hr,index,out) }).ok()?;
            let mut filetime = 0i64;
            let mut id = 0u32;
            if unsafe { com!(entry.raw(),8,(*mut u32)->Hr,&mut id) } < 0
                || unsafe { com!(entry.raw(),9,(*mut i64)->Hr,&mut filetime) } < 0
                || (filetime, i64::from(id)) <= after
            {
                return None;
            }
            let app = object(|out| unsafe { com!(entry.raw(),7,(*mut Raw)->Hr,out) }).ok()?;
            let app_id = property(&app, 7)?;
            if app_id
                .to_ascii_lowercase()
                .starts_with("windows.systemtoast.")
            {
                return None;
            }
            let display_name = object(|out| unsafe { com!(app.raw(),8,(*mut Raw)->Hr,out) })
                .ok()
                .and_then(|display| property(&display, 6));
            Some(NotificationMetadata {
                filetime,
                id: i64::from(id),
                app_id,
                display_name,
            })
        })
        .collect();
    rows.sort_by_key(|row| (row.filetime, row.id));
    rows.truncate(64);
    Ok(rows)
}
