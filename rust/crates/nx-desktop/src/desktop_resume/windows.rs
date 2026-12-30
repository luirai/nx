//! Bounded local IPC with the existing packaged desktop. No server launch.
use super::*;
use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    time::{Duration, Instant},
};
#[cfg(test)]
pub(super) mod lineage_tests;
type Handle = *mut c_void;
#[repr(C)]
struct Overlapped {
    internal: usize,
    high: usize,
    offset: u64,
    event: Handle,
}
#[link(name = "kernel32")]
extern "system" {
    fn GetNamedPipeServerProcessId(h: Handle, pid: *mut u32) -> i32;
    fn GetLongPathNameW(short: *const u16, long: *mut u16, size: u32) -> u32;
    fn GetPackagePathByFullName(name: *const u16, size: *mut u32, path: *mut u16) -> i32;
    fn CreateEventW(attrs: Handle, manual: i32, state: i32, name: *const u16) -> Handle;
    fn WriteFile(h: Handle, data: *const u8, len: u32, n: *mut u32, op: *mut Overlapped) -> i32;
    fn ReadFile(h: Handle, data: Handle, len: u32, n: *mut u32, op: Handle) -> i32;
    fn GetOverlappedResult(h: Handle, op: *mut Overlapped, n: *mut u32, wait: i32) -> i32;
    fn CancelIoEx(h: Handle, op: *mut Overlapped) -> i32;
    fn WaitForSingleObject(h: Handle, ms: u32) -> u32;
}

struct DesktopProcess {
    handle: crate::maintenance::PlatformProcess,
    image: PathBuf,
    pid: u32,
    ticks: i64,
}

impl DesktopProcess {
    fn open(pid: u32, logon: [u32; 2]) -> Option<Self> {
        let handle = local_process_handle(pid)?;
        let (path, ticks) = handle.identity().ok()?;
        let image = packaged_image(pid, PathBuf::from(path.to_str()?.to_ascii_lowercase()))?;
        let process = Self {
            handle,
            image,
            pid,
            ticks,
        };
        (process.handle.logon_id().ok()? == logon && process.alive()).then_some(process)
    }
    fn alive(&self) -> bool {
        self.handle.exited(Duration::ZERO).ok() == Some(false)
    }
    fn birth(&self) -> i64 {
        self.ticks / 10_000 - 11_644_473_600_000
    }
    fn generation(&self) -> String {
        format!("{}:{}", self.pid, self.birth())
    }
}

fn local_logon() -> Option<[u32; 2]> {
    local_process_handle(std::process::id())?.logon_id().ok()
}

fn packaged_image(_pid: u32, path: PathBuf) -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(image) = lineage_tests::fixture_image(_pid, &path) {
        return Some(image);
    }
    registered_image(&path).ok()?.then_some(path)
}

pub(crate) fn registered_image(path: &Path) -> Result<bool, ()> {
    matches_package(path, expand_short, package_root)
}

fn expand_short(path: &str) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let input: Vec<_> = path.encode_utf16().chain(Some(0)).collect();
    let mut buffer = vec![0u16; 32768];
    // SAFETY: input is terminated and size is the writable buffer capacity.
    let len = unsafe { GetLongPathNameW(input.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) }
        as usize;
    (len > 0 && len < buffer.len()).then(|| std::ffi::OsString::from_wide(&buffer[..len]).into())
}

fn normalized(path: &Path, expand: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    let raw = path.to_str()?;
    let bare = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix(r"\??\"));
    let unc;
    let path = match bare {
        Some(p) if p.get(..4).is_some_and(|v| v.eq_ignore_ascii_case(r"UNC\")) => {
            unc = format!(r"\\{}", &p[4..]);
            &unc
        }
        _ => bare.unwrap_or(raw),
    };
    if path.contains('~') {
        return expand(path);
    }
    Some(path.into())
}

#[cfg(test)]
fn same_image(path: &Path, expected: &Path) -> bool {
    path.as_os_str().eq_ignore_ascii_case(expected.as_os_str())
}

fn matches_package(
    path: &Path,
    expand: impl Fn(&str) -> Option<PathBuf>,
    resolve: impl FnOnce(&Path) -> Result<Option<PathBuf>, ()>,
) -> Result<bool, ()> {
    let path = normalized(path, &expand).ok_or(())?;
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(());
    }
    let Some(package) = path.ancestors().find(|p| {
        p.file_name().and_then(|v| v.to_str()).is_some_and(|v| {
            let v = v.to_ascii_lowercase();
            (v.starts_with("openai.codex_") || v.starts_with("openai.chatgpt_"))
                && v.ends_with("__2p2nqsd0c76g0")
        })
    }) else {
        return Ok(false);
    };
    // The registered root is authoritative, including secondary volumes.
    let Some(root) = resolve(package)? else {
        return Ok(false);
    };
    let root = normalized(&root, expand).ok_or(())?;
    Ok(package.as_os_str().eq_ignore_ascii_case(root.as_os_str()))
}

fn package_root(package: &Path) -> Result<Option<PathBuf>, ()> {
    let name: Vec<_> = package
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or(())?
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut buffer = vec![0u16; 32768];
    let mut len = buffer.len() as u32;
    // SAFETY: name is terminated, len is the writable capacity in UTF-16 units.
    match unsafe { GetPackagePathByFullName(name.as_ptr(), &mut len, buffer.as_mut_ptr()) } {
        1168 => Ok(None), // ERROR_NOT_FOUND
        0 if len > 1 && len as usize <= buffer.len() => {
            let root = String::from_utf16(&buffer[..len as usize - 1]).map_err(|_| ())?;
            Ok(Some(root.into()))
        }
        _ => Err(()),
    }
}

#[test]
fn failed_expansion_or_package_query_is_not_a_negative_match() {
    let root = Path::new(r"C:\WindowsApps\OpenAI.ChatGPT_1__2p2nqsd0c76g0");
    let image = root.join("ChatGPT.exe");
    let short = Path::new(r"C:\WINDOW~1\OPENAI~1\ChatGPT.exe");
    assert_eq!(matches_package(short, |_| None, |_| Ok(None)), Err(()));
    assert_eq!(matches_package(&image, |_| None, |_| Err(())), Err(()));
    assert_eq!(matches_package(&image, |_| None, |_| Ok(None)), Ok(false));
    assert_eq!(
        matches_package(&image, |_| None, |_| Ok(Some(root.into()))),
        Ok(true)
    );
    assert_eq!(
        matches_package(&image, |_| None, |_| Ok(Some(short.into()))),
        Err(())
    );
    assert_eq!(
        matches_package(
            Path::new(r"C:\AppData\Roaming\npm\codex.exe"),
            |_| None,
            |_| panic!()
        ),
        Ok(false)
    );
}

#[test]
fn package_paths_match_only_the_registered_component() {
    let root = r"C:\WindowsApps\OpenAI.Codex_1__2p2nqsd0c76g0";
    let short = r"C:\WINDOW~1\OPENAI~1";
    let expand = |path: &str| {
        path.strip_prefix(short)
            .map(|tail| PathBuf::from(format!("{root}{tail}")))
    };
    let matches = |image: &str, registered: &str| {
        matches_package(Path::new(image), expand, |_| Ok(Some(registered.into()))).unwrap()
    };
    assert!(matches(
        &format!(r"\\?\{}\app\codex.exe", root.to_uppercase()),
        &format!(r"\??\{short}")
    ));
    assert!(matches(&format!(r"\??\{short}\codex.exe"), root));
    assert!(matches(
        r"\\?\UNC\host\WindowsApps\OpenAI.Codex_1__2p2nqsd0c76g0\codex.exe",
        r"\\host\WindowsApps\OpenAI.Codex_1__2p2nqsd0c76g0"
    ));
    assert!(!matches(
        &format!(r"{root}_evil__2p2nqsd0c76g0\codex.exe"),
        root
    ));
    assert!(!matches(r"C:\Users\me\AppData\Roaming\npm\codex.exe", root));
}

#[cfg(test)]
fn local_process(pid: u32) -> Option<(PathBuf, i64)> {
    let handle = local_process_handle(pid)?;
    let (path, start) = handle.identity().ok()?;
    if handle.exited(Duration::ZERO).ok()? {
        return None;
    }
    let path = PathBuf::from(path.to_str()?.to_ascii_lowercase());
    Some((path, start / 10_000 - 11_644_473_600_000))
}

fn in_session(pid: u32, session: u32) -> bool {
    crate::ports::win_desktop::process_session(pid).ok() == Some(session)
}

fn local_process_handle(pid: u32) -> Option<crate::maintenance::PlatformProcess> {
    let process = crate::maintenance::PlatformProcess::open(pid).ok()?;
    if !in_session(pid, crate::ports::win_desktop::current_session_id().ok()?) {
        return None;
    }
    Some(process)
}

#[derive(Debug, PartialEq, Eq)]
struct CliProcess {
    image: PathBuf,
    birth: i64,
    logon: [u32; 2],
}

fn cli_identity(handle: &crate::maintenance::PlatformProcess) -> Option<CliProcess> {
    let (image, birth) = handle.identity().ok()?;
    let image = image.canonicalize().ok()?;
    let logon = handle.logon_id().ok()?;
    (!handle.exited(Duration::ZERO).ok()?).then_some(CliProcess {
        image,
        birth,
        logon,
    })
}

// Busy detection needs a live local writer, not a responsive IPC bridge.
pub(super) fn desktop_writer(pid: u32, started: i64) -> Result<bool, ()> {
    writer_in_desktop(
        pid,
        started,
        |pid| {
            let handle = local_process_handle(pid)?;
            let (path, born) = handle.identity().ok()?;
            (!handle.exited(Duration::ZERO).ok()?).then_some((path, born))
        },
        crate::ports::win_desktop::parent_pid,
        registered_image,
    )
}

fn writer_in_desktop(
    mut pid: u32,
    started: i64,
    inspect: impl Fn(u32) -> Option<(PathBuf, i64)>,
    parent: impl Fn(u32) -> Option<u32>,
    registered: impl Fn(&Path) -> Result<bool, ()>,
) -> Result<bool, ()> {
    let mut child = i64::MAX;
    for _ in 0..32 {
        let Some((path, birth)) = inspect(pid) else {
            return Err(());
        };
        if birth > child || birth / 10_000_000 - 11_644_473_600 > started {
            return Err(());
        }
        if registered(&path)?
            && (child == i64::MAX
                || path
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("ChatGPT.exe")))
        {
            return Ok(true);
        }
        // A standalone Codex executable outside the registered package
        // is independent of the desktop, even if launched from its terminal.
        if child == i64::MAX
            && path.file_name().is_some_and(|n| {
                [
                    "codex.exe",
                    "codex-x86_64-pc-windows-msvc.exe",
                    "codex-aarch64-pc-windows-msvc.exe",
                ]
                .iter()
                .any(|name| n.eq_ignore_ascii_case(*name))
            })
        {
            return Ok(false);
        }
        let Some(next) = parent(pid) else {
            return Err(());
        };
        if next == 0 || next == pid {
            return Err(());
        }
        child = birth;
        pid = next;
    }
    Err(())
}

#[test]
fn busy_requires_live_packaged_writer_or_desktop_ancestor() {
    let package = PathBuf::from(r"D:\WindowsApps\OpenAI.Codex_1__2p2nqsd0c76g0");
    let check = |pid, started| {
        writer_in_desktop(
            pid,
            started,
            |p| {
                let path = match p {
                    1 => package.join("ChatGPT.exe"),
                    2 => package.join("resources/codex.exe"),
                    3 => PathBuf::from("helper.exe"),
                    4 => PathBuf::from(r"C:\Users\me\AppData\Roaming\npm\codex.exe"),
                    5 => PathBuf::from("node.exe"),
                    6 => PathBuf::from("Orca.exe"),
                    _ => return None,
                };
                Some((path, (11_644_473_600 + 10) * 10_000_000))
            },
            |p| match p {
                3 => Some(1),
                4 => Some(5),
                5 => Some(6),
                _ => None,
            },
            |p| Ok(p.starts_with(&package)),
        )
    };
    for pid in 1..=3 {
        assert_eq!(check(pid, 10), Ok(true));
        assert_eq!(check(pid, 9), Err(()));
    }
    assert_eq!(check(4, 10), Ok(false));
    for pid in 5..=7 {
        assert_eq!(check(pid, 10), Err(()));
    }
}

#[derive(Debug)]
pub(crate) struct PinnedCli {
    handle: crate::maintenance::PlatformProcess,
    identity: CliProcess,
}

impl PinnedCli {
    pub(crate) fn image(&self) -> &Path {
        &self.identity.image
    }

    pub(crate) fn lifetime_ns(&self) -> Option<(u64, Option<u64>)> {
        let unix_ns = |stamp: i64| {
            u64::try_from(stamp.checked_sub(116_444_736_000_000_000)?)
                .ok()?
                .checked_mul(100)
        };
        let (birth, exit) = self.handle.lifetime().ok()?;
        if birth != self.identity.birth {
            return None;
        }
        Some((
            unix_ns(birth)?,
            match exit {
                Some(exit) => Some(unix_ns(exit)?),
                None => None,
            },
        ))
    }
}

pub(crate) fn pin_standalone_cli(pid: u32) -> Option<PinnedCli> {
    let handle = local_process_handle(pid)?;
    let process = cli_identity(&handle)?;
    if !process.image.file_name()?.eq_ignore_ascii_case("codex.exe")
        || process
            .image
            .components()
            .any(|part| part.as_os_str().eq_ignore_ascii_case("windowsapps"))
    {
        return None;
    }
    // CLI capture separately checks exact submission, creator, account and Orca ownership.
    if process.logon != local_logon()? {
        return None;
    }
    Some(PinnedCli {
        handle,
        identity: process,
    })
}
// Hold every handle until the proof is complete. Compare raw FILETIME values
// within the chain, using milliseconds only for the persisted pipe generation.
fn lineage(
    pid: u32,
    started: i64,
    commit: i64,
    anchor: &DesktopProcess,
) -> Result<Vec<DesktopProcess>, &'static str> {
    const INVALID: &str = "writer_process_mismatch";
    const GENERATION: &str = "writer_generation_mismatch";
    let logon = local_logon().ok_or(INVALID)?;
    let writer = DesktopProcess::open(pid, logon).ok_or(INVALID)?;
    if !writer.image.ends_with("codex.exe") || writer.birth() / 1000 > started {
        return Err(INVALID);
    }
    if writer.birth() < commit || anchor.birth() < commit || anchor.ticks > writer.ticks {
        return Err(GENERATION);
    }
    let mut chain = vec![writer];
    // A standalone codex is never a desktop writer, even for a self-hosted pipe.
    for _ in 0..4 {
        let child = chain.last().unwrap();
        let parent = crate::ports::win_desktop::parent_pid(child.pid).ok_or(INVALID)?;
        if chain.iter().any(|p| p.pid == parent) {
            return Err(INVALID);
        }
        let parent = DesktopProcess::open(parent, logon).ok_or(INVALID)?;
        if parent.ticks > child.ticks
            || !parent.image.ends_with("chatgpt.exe")
            || !parent.image.parent().is_some_and(|app| {
                if chain.len() == 1 {
                    child.image.starts_with(app)
                } else {
                    child.image.parent() == Some(app)
                }
            })
        {
            return Err(INVALID);
        }
        chain.push(parent);
        if chain
            .iter()
            .any(|p| p.pid == anchor.pid && p.ticks == anchor.ticks)
        {
            return (anchor.alive() && chain.iter().all(DesktopProcess::alive))
                .then_some(chain)
                .ok_or(INVALID);
        }
        if chain.last().unwrap().ticks < anchor.ticks {
            return Err(GENERATION);
        }
    }
    Err(GENERATION)
}

pub(crate) fn desktop_runtime(pid: u32, started: i64) -> bool {
    // A connected handle alone does not prove a responsive desktop host.
    Pipe::discover_until(0, bridge_deadline(), Some((pid, started)))
        .is_ok_and(|pipe| send_mode(pipe.catalog()).is_ok())
}

#[derive(Clone, Copy)]
pub(super) enum Probe<'a> {
    Catalogs,
    Health,
    Unique,
    Target {
        source: &'a str,
        thread: &'a str,
        turn: &'a str,
        check: Check,
    },
}

pub(crate) fn writer_generations(
    thread: &str,
    turn: &str,
    started: i64,
    running: bool,
    deadline: Instant,
) -> Vec<(u32, i64)> {
    let Ok(pipe) = Pipe::discover(
        0,
        deadline,
        None,
        None,
        Probe::Target {
            source: thread,
            thread,
            turn,
            check: if running {
                Check::Running
            } else {
                Check::Quota
            },
        },
    ) else {
        return vec![];
    };
    let Ok(processes) = crate::ports::win_desktop::named_processes(&["codex.exe"]) else {
        return vec![];
    };
    pipe.generations(processes.into_iter().map(|(_, pid)| pid), started)
}

pub(super) struct Pipe<'a> {
    cancelled: Option<&'a AtomicBool>,
    file: File,
    sequence: i64,
    server: DesktopProcess,
    chain: Vec<DesktopProcess>,
    deadline: Instant,
    catalog: Option<Json>,
    fault: &'static str,
}

// Only a live packaged desktop in our session can be stopped by this handoff.
// Orphaned history entries from a previous application lifetime are not active work.
pub(crate) fn desktop_since() -> Option<i64> {
    let logon = local_logon()?;
    let mut oldest = i64::MAX;
    for row in crate::ports::win_desktop::desktop_processes().ok()? {
        let Some(server) = DesktopProcess::open(row.pid, logon) else {
            continue;
        };
        let born = server.birth();
        oldest = oldest.min(born / 1000);
    }
    (oldest != i64::MAX).then_some(oldest)
}

impl<'a> Pipe<'a> {
    fn generations(&self, pids: impl Iterator<Item = u32>, started: i64) -> Vec<(u32, i64)> {
        pids.filter_map(|pid| {
            let chain = lineage(pid, started, 0, &self.server).ok()?;
            Some((pid, chain.first()?.birth()))
        })
        .collect()
    }

    fn identify(
        cancelled: Option<&'a AtomicBool>,
        commit: i64,
        deadline: Instant,
        writer: Option<(u32, i64)>,
        probe: Probe<'_>,
    ) -> Result<Vec<Self>, &'static str> {
        let prefix = "codex-app-tools-";
        let mut paths: Vec<_> = std::fs::read_dir(r"\\.\pipe\")
            .map_err(|_| "pipe_enumeration")?
            .filter_map(|entry| {
                let e = entry.ok()?;
                let name = e.file_name();
                let id = name.to_str()?.strip_prefix(prefix)?;
                // Never open a real client or a parallel test's pipe.
                #[cfg(test)]
                if !lineage_tests::private_endpoint(&e.path()) {
                    return None;
                }
                valid_thread_id(id).then(|| e.path())
            })
            .collect();
        if let Probe::Target { thread, turn, .. } = probe {
            let names = [thread, turn].map(|id| format!("{prefix}{id}"));
            let rank = |path: &PathBuf| {
                names
                    .iter()
                    .position(|name| path.file_name().is_some_and(|n| n == name.as_str()))
                    .unwrap_or(names.len())
            };
            paths.sort_by_key(rank);
        }
        Self::select_until(
            paths.into_iter().map(Ok),
            commit,
            deadline,
            writer,
            cancelled,
            probe,
        )
    }

    #[cfg(test)]
    fn select(
        paths: impl Iterator<Item = Result<PathBuf, &'static str>>,
        commit: i64,
        deadline: Instant,
        writer: Option<(u32, i64)>,
    ) -> Result<Self, &'static str> {
        Self::select_until(paths, commit, deadline, writer, None, Probe::Unique)
            .map(|mut pipes| pipes.remove(0))
    }

    fn select_until(
        paths: impl Iterator<Item = Result<PathBuf, &'static str>>,
        commit: i64,
        deadline: Instant,
        writer: Option<(u32, i64)>,
        cancelled: Option<&'a AtomicBool>,
        probe: Probe<'_>,
    ) -> Result<Vec<Self>, &'static str> {
        let logon = local_logon().ok_or("server_identity")?;
        let mut found = Vec::new();
        let mut reason = "zero_candidates";
        for path in paths {
            if cancelled.is_some_and(|c| c.load(Ordering::Acquire)) {
                return Err("cancelled");
            }
            if Instant::now() >= deadline {
                return Err("timeout");
            }
            // FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION
            let Ok(path) = path else { continue };
            let Ok(file) = OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(0x4011_0000)
                .open(path)
            else {
                reason = "pipe_open";
                continue;
            };
            let mut pid = 0;
            // SAFETY: the client handle remains open and the PID output is writable.
            if unsafe { GetNamedPipeServerProcessId(file.as_raw_handle(), &mut pid) } == 0 {
                reason = "server_identity";
                continue;
            }
            let Some(server) = DesktopProcess::open(pid, logon) else {
                reason = "server_identity";
                continue;
            };
            if !server.image.ends_with("chatgpt.exe") && !server.image.ends_with("codex.exe") {
                reason = "server_identity";
                continue;
            }
            if server.birth() < commit {
                reason = "server_generation";
                continue;
            }
            let chain = match writer {
                Some((pid, started)) => match lineage(pid, started, commit, &server) {
                    Ok(chain) => chain,
                    Err(code) => {
                        reason = code;
                        continue;
                    }
                },
                None => Vec::new(),
            };
            let mut pipe = Self {
                cancelled,
                file,
                sequence: 0,
                server,
                chain,
                deadline,
                catalog: None,
                fault: "response_shape",
            };
            // A name is a scheduling hint only. Only the exact live read
            // can disambiguate multiple healthy servers on the same lineage.
            if !matches!(probe, Probe::Unique) {
                pipe.deadline = deadline.min(Instant::now() + Duration::from_millis(500));
                if let Err(code) = pipe.load_catalog() {
                    reason = code;
                    continue;
                }
                pipe.deadline = deadline;
                if matches!(probe, Probe::Health) {
                    if send_mode(pipe.catalog()).is_ok() {
                        return Ok(vec![pipe]);
                    }
                    reason = "catalog";
                    continue;
                }
            } else if !found.is_empty() {
                return Err("multiple_candidates");
            }
            found.push(pipe);
        }
        if Instant::now() >= deadline {
            return Err("timeout");
        }
        if found.is_empty() {
            return Err(reason);
        }
        Ok(found)
    }

    pub(super) fn catalogs(
        commit: i64,
        deadline: Instant,
        cancelled: &'a AtomicBool,
    ) -> Result<Vec<Self>, &'static str> {
        Self::identify(Some(cancelled), commit, deadline, None, Probe::Catalogs)
    }

    pub(super) fn discover_until(
        commit: i64,
        deadline: Instant,
        writer: Option<(u32, i64)>,
    ) -> Result<Self, &'static str> {
        Self::discover(
            commit,
            deadline,
            writer,
            None,
            if writer.is_some() {
                Probe::Health
            } else {
                Probe::Unique
            },
        )
    }

    pub(super) fn discover(
        commit: i64,
        deadline: Instant,
        writer: Option<(u32, i64)>,
        cancelled: Option<&'a AtomicBool>,
        probe: Probe<'_>,
    ) -> Result<Self, &'static str> {
        let mut pipes = Self::identify(cancelled, commit, deadline, writer, probe)?;
        let index = match probe {
            Probe::Target {
                source,
                thread,
                turn,
                check,
            } => select_target(&mut pipes, source, thread, turn, check, deadline)?,
            _ => 0,
        };
        let mut pipe = pipes.swap_remove(index);
        pipe.deadline = deadline;
        if pipe.catalog.is_none() {
            pipe.load_catalog()?;
        }
        Ok(pipe)
    }
    fn load_catalog(&mut self) -> Result<(), &'static str> {
        let catalog = self
            .request(
                "tools/list",
                Json::object([("threadStartKind", "all".into())]),
            )
            .ok_or_else(|| self.failure())?;
        if read_fields(&catalog).is_none() {
            return Err("catalog");
        }
        self.catalog = Some(catalog);
        Ok(())
    }

    pub(super) fn catalog(&self) -> &Json {
        self.catalog.as_ref().unwrap()
    }

    fn check_processes(&mut self) -> Option<()> {
        if !self.server.alive() {
            self.fault = "server_identity";
            return None;
        }
        if !self.chain.iter().all(DesktopProcess::alive) {
            self.fault = "writer_process_mismatch";
            return None;
        }
        Some(())
    }

    fn cancelled(&self) -> bool {
        self.cancelled.is_some_and(|c| c.load(Ordering::Acquire))
    }

    fn transfer(&self, mut data: &mut [u8], write: bool, until: Instant) -> Option<()> {
        let h = self.file.as_raw_handle();
        while !data.is_empty() {
            if self.cancelled() || Instant::now() >= until {
                return None;
            }
            // SAFETY: neither data nor op is released before completion, including
            // cancellation; the event and pipe remain owned throughout the wait.
            let n = unsafe {
                let event = CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null());
                if event.is_null() {
                    return None;
                }
                let _event = OwnedHandle::from_raw_handle(event);
                let mut op = Overlapped {
                    internal: 0,
                    high: 0,
                    offset: 0,
                    event,
                };
                let mut n = 0;
                let ok = if write {
                    WriteFile(h, data.as_ptr(), data.len() as u32, &mut n, &mut op)
                } else {
                    ReadFile(
                        h,
                        data.as_mut_ptr().cast(),
                        data.len() as u32,
                        &mut n,
                        std::ptr::addr_of_mut!(op).cast(),
                    )
                };
                if ok == 0 {
                    if std::io::Error::last_os_error().raw_os_error() != Some(997) {
                        return None;
                    }
                    loop {
                        let left = until.saturating_duration_since(Instant::now());
                        if !self.cancelled() && !left.is_zero() {
                            match WaitForSingleObject(event, (left.as_millis() as u32 + 1).min(50))
                            {
                                0 => break,
                                258 => continue, // WAIT_TIMEOUT, check cancellation again
                                _ => {}
                            }
                        }
                        CancelIoEx(h, &mut op);
                        GetOverlappedResult(h, &mut op, &mut n, 1);
                        return None;
                    }
                }
                if GetOverlappedResult(h, &mut op, &mut n, 0) == 0 || n == 0 {
                    return None;
                }
                n as usize
            };
            data = data.get_mut(n..)?;
        }
        Some(())
    }
}
impl Bridge for Pipe<'_> {
    fn mode(&self) -> Result<SendMode, Outcome> {
        send_mode(self.catalog())
    }
    fn generation(&self) -> String {
        self.server.generation()
    }
    fn set_deadline(&mut self, until: Instant) {
        self.deadline = until;
    }
    fn failure(&self) -> &'static str {
        if self.cancelled() {
            "cancelled"
        } else if Instant::now() >= self.deadline {
            "timeout"
        } else {
            self.fault
        }
    }
    fn request(&mut self, method: &str, mut params: Json) -> Option<Json> {
        // A partial frame makes this stream unusable for the rest of the batch.
        if self.fault == "pipe_io" {
            return None;
        }
        self.check_processes()?;
        if self.cancelled() || Instant::now() >= self.deadline {
            return None;
        }
        if method == "tools/call" && params.str_at("tool") == Some("read_thread") {
            let fields = read_fields(self.catalog())?;
            let args = params.get_mut("arguments")?;
            for key in [
                "hostId",
                "turnLimit",
                "includeOutputs",
                "maxOutputCharsPerItem",
            ] {
                if !fields.contains_key(key) {
                    args.remove(key);
                }
            }
            if fields.contains_key("includeTurns") {
                args.set("includeTurns", true.into());
            }
        }
        if method == "tools/call" && params.str_at("tool") == Some("send_message_to_thread") {
            let fields = tool_fields(self.catalog(), "send_message_to_thread")?;
            if !fields.contains_key("hostId") {
                params.get_mut("arguments")?.remove("hostId");
            }
        }
        self.fault = "response_shape";
        const MAX: usize = 8 * 1024 * 1024;
        self.sequence += 1;
        let body = Json::object([
            ("id", Json::Int(self.sequence)),
            ("jsonrpc", Json::from("2.0")),
            ("method", Json::from(method)),
            ("params", params),
        ])
        .to_bytes()
        .ok()?;
        if body.len() > MAX {
            return None;
        }
        let mut frame = (body.len() as u32).to_le_bytes().to_vec();
        frame.extend(body);
        let deadline = self.deadline;
        self.fault = "pipe_io";
        self.transfer(&mut frame, true, deadline)?;
        let mut header = [0; 4];
        self.transfer(&mut header, false, deadline)?;
        let len = u32::from_le_bytes(header) as usize;
        if !(1..=MAX).contains(&len) {
            return None;
        }
        let mut reply = vec![0; len];
        self.transfer(&mut reply, false, deadline)?;
        self.fault = "response_shape";
        let doc = nx_vault::json::parse_unique_keys(&reply).ok()?;
        if Instant::now() >= deadline
            || doc.int_at("id") != Some(self.sequence)
            || doc.str_at("jsonrpc") != Some("2.0")
            || doc.contains_key("error")
        {
            return None;
        }
        self.check_processes()?;
        doc.get("result").cloned()
    }
}
