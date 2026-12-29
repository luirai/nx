//! The Explorer tray is queried through UI Automation on one bounded worker.
use super::{guid, Apartment, Com, Guid, Hr, Raw};
use std::{
    collections::BTreeMap,
    io::{self, ErrorKind},
    ptr::null_mut,
    sync::{mpsc, OnceLock},
    time::{Duration, Instant},
};

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoCreateInstance(
        class: *const Guid,
        outer: Raw,
        context: u32,
        iid: *const Guid,
        object: *mut Raw,
    ) -> Hr;
}

#[link(name = "oleaut32")]
unsafe extern "system" {
    fn SysStringLen(value: *const u16) -> u32;
    fn SysFreeString(value: *mut u16);
}

#[link(name = "user32")]
unsafe extern "system" {
    fn FindWindowW(class: *const u16, name: *const u16) -> isize;
    fn GetShellWindow() -> isize;
    fn GetWindowThreadProcessId(window: isize, pid: *mut u32) -> u32;
}

enum Request {
    List(mpsc::Sender<Vec<String>>),
    Invoke {
        name: String,
        allowed: Box<dyn Fn() -> bool + Send>,
        deadline: Instant,
        reply: mpsc::Sender<bool>,
    },
}

fn queue(request: Request) -> io::Result<()> {
    static WORKER: OnceLock<Option<mpsc::SyncSender<Request>>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let (sender, receiver) = mpsc::sync_channel(1);
            std::thread::Builder::new()
                .name("nx-tray-uia".into())
                .spawn(move || {
                    for request in receiver {
                        match request {
                            Request::List(reply) => {
                                let _ = reply.send(buttons().map_or_else(Vec::new, |scan| {
                                    scan.entries.into_iter().map(|(name, _)| short_label(&name).to_owned()).collect()
                                }));
                            }
                            Request::Invoke {
                                name,
                                allowed,
                                deadline,
                                reply,
                            } => {
                                let ok = Instant::now() < deadline
                                    && allowed()
                                    && buttons().is_some_and(|scan| {
                                        let mut candidates =
                                            scan.entries.iter().filter(|(label, _)| short_label(label).eq_ignore_ascii_case(&name));
                                        let Some((_, element)) = candidates.next() else {
                                            return false;
                                        };
                                        if candidates.next().is_some() {
                                            return false;
                                        }
                                        let Some(pattern) = invoke_pattern(element) else {
                                            return false;
                                        };
                                        // Providers may outlive the original request or Explorer instance.
                                        Instant::now() < deadline
                                            && shell_pid() == scan.pid
                                            && allowed()
                                            && unsafe { com!(pattern.raw(),3,()->Hr) >= 0 }
                                    });
                                let _ = reply.send(ok);
                            }
                        }
                    }
                })
                .ok()?;
            Some(sender)
        })
        .as_ref()
        .ok_or(ErrorKind::Unsupported)?
        .try_send(request)
        .map_err(|_| ErrorKind::WouldBlock.into())
}

fn short_label(label: &str) -> &str {
    label.split([':', '：', '·', '\n', '\r']).next().unwrap_or_default().trim()
}

pub fn names() -> io::Result<Vec<String>> {
    let (reply, rx) = mpsc::channel();
    let mut names = if queue(Request::List(reply)).is_ok() {
        rx.recv_timeout(Duration::from_millis(300)).unwrap_or_default()
    } else {
        Vec::new()
    };
    names.extend(
        crate::Desktop::hidden_apps()
            .into_iter()
            .map(|(name, _)| name),
    );
    Ok(names)
}

pub type Batch = BTreeMap<String, Vec<Vec<u8>>>;
pub fn icons(names: Vec<String>) -> io::Result<Batch> {
    icon_batch(names).map(|b| b.0)
}
pub fn icon_batch(names: Vec<String>) -> io::Result<(Batch, Option<mpsc::Receiver<Batch>>)> {
    if names.is_empty() {
        return Ok((BTreeMap::new(), None));
    }
    type Job = (
        Vec<String>,
        mpsc::Sender<(Batch, Option<mpsc::Receiver<Batch>>)>,
    );
    static WORKER: OnceLock<Option<mpsc::SyncSender<Job>>> = OnceLock::new();
    let worker = WORKER
        .get_or_init(|| {
            let (send, receive) = mpsc::sync_channel::<Job>(1);
            std::thread::Builder::new()
                .name("nx-tray-icons".into())
                .spawn(move || {
                    use super::icons::RunningArtwork;
                    for (names, reply) in receive {
                        let (first, upgrades) = RunningArtwork::tray_upgrades(&names);
                        let _ = reply.send((first, upgrades));
                    }
                })
                .ok()?;
            Some(send)
        })
        .as_ref()
        .ok_or(ErrorKind::Unsupported)?;
    let (reply, rx) = mpsc::channel();
    worker
        .try_send((names, reply))
        .map_err(|_| ErrorKind::WouldBlock)?;
    rx.recv_timeout(Duration::from_millis(400))
        .map_err(|_| ErrorKind::TimedOut.into())
}

pub fn invoke(name: String, allowed: impl Fn() -> bool + Send + 'static) -> io::Result<()> {
    let (reply, rx) = mpsc::channel();
    let mut matches = crate::Desktop::hidden_apps().into_iter()
        .filter(|(label, _)| label.eq_ignore_ascii_case(&name));
    if let Some((_, id)) = matches.next() {
        if matches.next().is_some() {
            return Err(ErrorKind::InvalidInput.into());
        }
        if !allowed() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        return crate::Desktop::show_hidden(id);
    }
    let budget = Duration::from_millis(650);
    queue(Request::Invoke {
        name,
        allowed: Box::new(allowed),
        deadline: Instant::now() + budget,
        reply,
    })?;
    if rx.recv_timeout(budget).map_err(|_| ErrorKind::TimedOut)? {
        Ok(())
    } else {
        Err(ErrorKind::NotFound.into())
    }
}

struct Scan {
    entries: Vec<(String, Com)>,
    pid: u32,
    _apartment: Apartment,
}

fn process(hwnd: isize) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

fn shell_pid() -> u32 {
    process(unsafe { GetShellWindow() })
}

fn buttons() -> Option<Scan> {
    let apartment = Apartment::open().ok()?;
    let pid = shell_pid();
    if pid == 0 {
        return None;
    }
    let mut raw = null_mut();
    let hr = unsafe {
        CoCreateInstance(
            &guid(0xff48dba460ef4201aa8754103eef594e),
            null_mut(),
            1,
            &guid(0x30cbe57dd9d0452aab137ac5ac4825ee),
            &mut raw,
        )
    };
    (hr >= 0).then_some(())?;
    let ui = Com::take(raw).ok()?;
    let walker = object(|out| unsafe { com!(ui.raw(),16,(*mut Raw)->Hr,out) })?;
    let mut entries = Vec::new();
    for class in [
        "Shell_TrayWnd",
        "NotifyIconOverflowWindow",
        "TopLevelWindowForOverflowXamlIsland",
    ] {
        let mut remaining = 450;
        let class: Vec<u16> = class.encode_utf16().chain([0]).collect();
        let hwnd = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
        if process(hwnd) != pid {
            continue;
        }
        if let Some(root) = object(|out| unsafe { com!(ui.raw(),6,(isize,*mut Raw)->Hr,hwnd,out) })
        {
            visit(&walker, root, pid, 0, &mut remaining, &mut entries);
        }
    }
    Some(Scan {
        entries,
        pid,
        _apartment: apartment,
    })
}

fn visit(
    walker: &Com,
    element: Com,
    pid: u32,
    depth: usize,
    remaining: &mut usize,
    entries: &mut Vec<(String, Com)>,
) {
    if *remaining == 0 || depth == 18 || entries.len() == 64 {
        return;
    }
    *remaining -= 1;
    let int = |slot| {
        let mut v = 0;
        (unsafe { com!(element.raw(),slot,(*mut i32)->Hr,&mut v) } >= 0).then_some(v)
    };
    if int(20) == Some(pid as i32)
        && int(21) == Some(50000)
        && int(28) == Some(1)
        // Collapsed overflow items are offscreen but remain invokable.
        && string(&element, 29).as_deref() == Some("NotifyItemIcon")
        && invoke_pattern(&element).is_some()
    {
        if let Some(name) = string(&element, 23) {
            entries.push((name, element));
        }
        return;
    }
    let mut child =
        object(|out| unsafe { com!(walker.raw(),4,(Raw,*mut Raw)->Hr,element.raw(),out) });
    while let Some(current) = child.take() {
        if *remaining == 0 || entries.len() == 64 {
            break;
        }
        child = object(|out| unsafe { com!(walker.raw(),6,(Raw,*mut Raw)->Hr,current.raw(),out) });
        visit(walker, current, pid, depth + 1, remaining, entries);
    }
}

fn object(call: impl FnOnce(*mut Raw) -> Hr) -> Option<Com> {
    let mut out = null_mut();
    (call(&mut out) >= 0).then_some(())?;
    Com::take(out).ok()
}

fn invoke_pattern(el: &Com) -> Option<Com> {
    object(|out| unsafe { com!(el.raw(),16,(i32,*mut Raw)->Hr,10000,out) })?
        .query(guid(0xfb377fbe8ea646d59c736499642d3059))
        .ok()
}

fn string(el: &Com, slot: usize) -> Option<String> {
    let mut out = null_mut();
    let hr = unsafe { com!(el.raw(),slot,(*mut *mut u16)->Hr,&mut out) };
    if out.is_null() {
        return None;
    }
    let size = unsafe { SysStringLen(out) } as usize;
    let value = (hr >= 0 && (1..=96).contains(&size))
        .then(|| String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(out, size) }));
    unsafe { SysFreeString(out) };
    value
}
