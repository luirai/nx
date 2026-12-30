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
                                    scan.entries
                                        .into_iter()
                                        .map(|(name, _)| action_key(&name).to_owned())
                                        .collect()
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
                                            scan.entries.iter().filter(|(label, _)| {
                                                action_key(label).eq_ignore_ascii_case(&name)
                                            });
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

// Keep the original key for UIA invocation, including repeated tooltips.
pub fn display_label(name: &str) -> &str {
    let name = name.trim();
    for (i, c) in name.char_indices() {
        if i == 0 || !(c.is_whitespace() || matches!(c, '-' | '–' | '—')) {
            continue;
        }
        let first = &name[..i];
        let mut rest = &name[i..];
        while !rest.is_empty() {
            let next = rest
                .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '–' | '—'));
            if next.len() == rest.len() {
                break;
            }
            let Some(tail) = next.strip_prefix(first) else {
                break;
            };
            if tail.is_empty() {
                return first;
            }
            rest = tail;
        }
    }
    name
}

#[test]
fn repeated_tray_segments_only_fold_for_display() {
    for name in [
        "Example Example",
        "Example\nExample",
        "Example - Example",
        "Example Example Example",
    ] {
        assert_eq!(display_label(name), "Example");
        assert_eq!(action_key(name), name);
    }
    assert_eq!(display_label("Two Words - Two Words"), "Two Words");
    assert_eq!(display_label("Two Words - Two"), "Two Words - Two");
}

fn action_key(label: &str) -> &str {
    if display_label(label) != label.trim() {
        label.trim()
    } else {
        short_label(label)
    }
}

pub(super) fn short_label(label: &str) -> &str {
    label
        .split([':', '：', '·', '\n', '\r'])
        .next()
        .unwrap_or_default()
        .trim()
}

pub fn names() -> io::Result<Vec<String>> {
    let (reply, rx) = mpsc::channel();
    let mut names = if queue(Request::List(reply)).is_ok() {
        rx.recv_timeout(Duration::from_millis(300))
            .unwrap_or_default()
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
// The backend trait only carries PNGs. Capture the local identity evidence
// during this exact synchronous callback, never across catalogue generations.
thread_local! {
    static CAPTURE: std::cell::Cell<Option<super::icons::Sources>> = const { std::cell::Cell::new(None) };
}
pub fn with_sources<T>(batch: impl FnOnce() -> T) -> (T, super::icons::Sources) {
    struct Restore(Option<super::icons::Sources>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CAPTURE.set(self.0.take());
        }
    }
    let _guard = Restore(CAPTURE.replace(Some(Default::default())));
    let result = batch();
    (result, CAPTURE.take().unwrap_or_default())
}

// Retain only the latest small batch. Never reuse by label alone.
#[derive(Default)]
struct FirstCache {
    revision: u64,
    entries: BTreeMap<String, (super::icons::TraySource, Vec<Vec<u8>>)>,
}
impl FirstCache {
    fn store(&mut self, sources: &super::icons::Sources, images: &Batch) {
        if images.is_empty() {
            return;
        }
        let entries: BTreeMap<_, _> = images
            .iter()
            .filter_map(|(name, images)| {
                Some((name.clone(), (sources.get(name)?.clone(), images.clone())))
            })
            .take(64)
            .collect();
        if !entries.is_empty() && entries != self.entries {
            self.entries = entries;
            self.revision = self.revision.wrapping_add(1);
        }
    }
    fn matching(&self, sources: &super::icons::Sources) -> Batch {
        self.entries
            .iter()
            .filter(|(name, (source, _))| sources.get(*name) == Some(source))
            .map(|(name, (_, images))| (name.clone(), images.clone()))
            .collect()
    }
}
fn first_cache() -> &'static std::sync::Mutex<FirstCache> {
    static CACHE: OnceLock<std::sync::Mutex<FirstCache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}
pub(super) fn remember_first(sources: &super::icons::Sources, images: &Batch) {
    first_cache().lock().unwrap().store(sources, images);
}
pub fn artwork_revision() -> u64 {
    first_cache().lock().unwrap().revision
}

struct Job {
    names: Vec<String>,
    evidence: mpsc::Sender<super::icons::Sources>,
    first: mpsc::SyncSender<(Batch, bool)>,
    hd: mpsc::Sender<Batch>,
}
#[derive(Default)]
struct Queue {
    jobs: std::sync::Mutex<std::collections::VecDeque<Job>>,
    ready: std::sync::Condvar,
}
impl Queue {
    fn push(&self, job: Job) {
        let mut jobs = self.jobs.lock().unwrap();
        // Bound outstanding generations, favour the newest catalogue under overload.
        if jobs.len() >= 8 {
            jobs.pop_front();
        }
        jobs.push_back(job);
        self.ready.notify_one();
    }
    fn pop(&self) -> Job {
        let jobs = self.jobs.lock().unwrap();
        self.ready
            .wait_while(jobs, |q| q.is_empty())
            .unwrap()
            .pop_front()
            .unwrap()
    }
    fn submit(&self, names: Vec<String>, wait: Duration) -> (Batch, Option<mpsc::Receiver<Batch>>) {
        // Rendezvous makes timeout atomic: an unconsumed first batch is
        // returned to the producer, even at the exact deadline.
        let (first, rx) = mpsc::sync_channel(0);
        let (hd, upgrades) = mpsc::channel();
        let (evidence, sources) = mpsc::channel();
        self.push(Job {
            names,
            evidence,
            first,
            hd,
        });
        let (mut initial, pending) = match rx.recv_timeout(wait) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => (Batch::new(), true),
            Err(mpsc::RecvTimeoutError::Disconnected) => (Batch::new(), false),
        };
        let sources = sources.try_recv().unwrap_or_default();
        if initial.is_empty() && pending && !sources.is_empty() {
            initial = first_cache().lock().unwrap().matching(&sources);
        }
        if CAPTURE.take().is_some() {
            CAPTURE.set(Some(sources));
        }
        (initial, pending.then_some(upgrades))
    }
}

pub fn icon_batch(names: Vec<String>) -> io::Result<(Batch, Option<mpsc::Receiver<Batch>>)> {
    if names.is_empty() {
        return Ok((Batch::new(), None));
    }
    static WORKER: OnceLock<Option<std::sync::Arc<Queue>>> = OnceLock::new();
    let worker = WORKER
        .get_or_init(|| {
            let queue = std::sync::Arc::new(Queue::default());
            let worker = queue.clone();
            std::thread::Builder::new()
                .name("nx-tray-icons".into())
                .spawn(move || loop {
                    let job = worker.pop();
                    super::icons::RunningArtwork::render_batch(
                        job.names,
                        job.evidence,
                        job.first,
                        job.hd,
                    );
                })
                .ok()?;
            Some(queue)
        })
        .as_ref()
        .ok_or(ErrorKind::Unsupported)?;
    Ok(worker.submit(names, Duration::from_millis(400)))
}

#[test]
fn cold_busy_batches_keep_independent_late_replies() {
    let queue = Queue::default();
    let replies: Vec<_> = (0..3)
        .map(|_| {
            let (first, rx) = queue.submit(vec!["Widget".into()], Duration::ZERO);
            assert!(first.is_empty());
            rx.unwrap()
        })
        .collect();
    for (version, rx) in replies.into_iter().enumerate() {
        let job = queue.pop();
        assert!(job.first.send(Default::default()).is_err());
        job.hd
            .send(Batch::from([("Widget".into(), vec![vec![version as u8]])]))
            .unwrap();
        assert_eq!(rx.recv().unwrap()["Widget"][0], [version as u8]);
    }
}

#[test]
fn audit_late_first_survives_400ms_without_hd() {
    let queue = Queue::default();
    let (initial, rx) = queue.submit(vec!["Widget".into()], Duration::from_millis(400));
    assert!(initial.is_empty());
    let job = queue.pop();
    let images = Batch::from([("Widget".into(), vec![vec![32]])]);
    let sources = super::icons::Sources::from([("Widget".into(), Default::default())]);
    let before = artwork_revision();
    let reply = super::icons::BatchReply::begin(job.first, job.hd, &sources, images.clone(), true);
    assert!(artwork_revision() > before);
    assert_eq!(first_cache().lock().unwrap().matching(&sources), images);
    assert!(first_cache()
        .lock()
        .unwrap()
        .matching(&Default::default())
        .is_empty());
    drop(reply);
    assert_eq!(rx.unwrap().recv().unwrap(), images);
}

pub fn invoke(name: String, allowed: impl Fn() -> bool + Send + 'static) -> io::Result<()> {
    let (reply, rx) = mpsc::channel();
    let mut matches = crate::Desktop::hidden_apps()
        .into_iter()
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

pub(super) fn hidden_labels(mut visit: impl FnMut(&str, u32)) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetClassNameW, GetWindowTextW, IsWindowVisible, HWND_MESSAGE,
    };
    // A bounded walk also covers message-only windows. Do not send WM_GETTEXT
    // to our own UI thread or retain arbitrary captions in the icon cache.
    for parent in [null_mut(), HWND_MESSAGE] {
        let mut hwnd = null_mut();
        for _ in 0..2048 {
            hwnd = unsafe { FindWindowExW(parent, hwnd, std::ptr::null(), std::ptr::null()) };
            if hwnd.is_null() {
                break;
            }
            let pid = process(hwnd as isize);
            if pid == 0 || pid == std::process::id() || unsafe { IsWindowVisible(hwnd) } != 0 {
                continue;
            }
            for read in [GetClassNameW, GetWindowTextW] {
                let mut buf = [0u16; 128];
                let len = unsafe { read(hwnd, buf.as_mut_ptr(), 128) };
                if (1..127).contains(&len) {
                    visit(&String::from_utf16_lossy(&buf[..len as usize]), pid);
                }
            }
        }
    }
}

fn process(hwnd: isize) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

fn shell_pid() -> u32 {
    process(unsafe { GetShellWindow() })
}

// A non-shell UIA provider can identify artwork only. Never route an Invoke
// through it or transfer its COM object outside this apartment.
type Providers = BTreeMap<String, Option<u32>>;
static PROVIDERS: std::sync::Mutex<Option<(Instant, Providers)>> = std::sync::Mutex::new(None);
pub(super) fn provider(label: &str) -> Option<u32> {
    let scan = PROVIDERS.lock().ok()?;
    let (at, providers) = scan.as_ref()?;
    if at.elapsed() > Duration::from_secs(5) {
        return None;
    }
    providers.get(label).copied().flatten()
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
    let mut providers = Providers::new();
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
            visit(
                &walker,
                root,
                pid,
                0,
                &mut remaining,
                &mut entries,
                &mut providers,
            );
        }
    }
    *PROVIDERS.lock().ok()? = Some((Instant::now(), providers));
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
    providers: &mut Providers,
) {
    if *remaining == 0 || depth == 18 || entries.len() == 64 {
        return;
    }
    *remaining -= 1;
    let int = |slot| {
        let mut v = 0;
        (unsafe { com!(element.raw(),slot,(*mut i32)->Hr,&mut v) } >= 0).then_some(v)
    };
    if int(21) == Some(50000)
        && int(28) == Some(1)
        // Collapsed overflow items are offscreen but remain invokable.
        && string(&element, 29).as_deref() == Some("NotifyItemIcon")
        && invoke_pattern(&element).is_some()
    {
        if let Some(name) = string(&element, 23) {
            if let Some(owner) = int(20).filter(|&id| id > 0).map(|id| id as u32) {
                let label = display_label(short_label(&name)).to_lowercase();
                // A delegated element can also appear below the shell button.
                // Keep the Explorer button as the only action endpoint.
                if owner != pid {
                    providers
                        .entry(label)
                        .and_modify(|old| {
                            if *old != Some(owner) {
                                *old = None;
                            }
                        })
                        .or_insert(Some(owner));
                } else {
                    if let Some(child) = object(|out| unsafe {
                        com!(walker.raw(),4,(Raw,*mut Raw)->Hr,element.raw(),out)
                    }) {
                        let mut child_pid = 0i32;
                        if unsafe { com!(child.raw(),20,(*mut i32)->Hr,&mut child_pid) } >= 0
                            && child_pid > 0
                            && child_pid as u32 != pid
                        {
                            providers
                                .entry(label)
                                .and_modify(|old| *old = None)
                                .or_insert(Some(child_pid as u32));
                        }
                    }
                    entries.push((name, element));
                }
            }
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
        visit(
            walker,
            current,
            pid,
            depth + 1,
            remaining,
            entries,
            providers,
        );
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
