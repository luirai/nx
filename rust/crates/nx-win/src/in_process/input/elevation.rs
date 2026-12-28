//! One local, same-user input channel from the ordinary desktop process to a
//! short-lived runas child. No capture, networking, paths or shell commands.
use super::{Input, Point, foreground, key, mouse, physical, send_local, verify_window};
use crate::WindowId;
use std::{
    cell::RefCell,
    io::{self, ErrorKind},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    ptr::{null, null_mut},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const IDLE: Duration = Duration::from_secs(30);
const STARTUP: Duration = Duration::from_secs(20);
const ROUND_TRIP: Duration = Duration::from_millis(65);
const RECORD: usize = 76;
const INVALID: RawHandle = (-1isize) as RawHandle;

#[repr(C)]
struct Security {
    size: u32,
    descriptor: RawHandle,
    inherit: i32,
}

#[repr(C)]
struct ShellExecute {
    size: u32,
    mask: u32,
    hwnd: isize,
    verb: *const u16,
    file: *const u16,
    parameters: *const u16,
    directory: *const u16,
    show: i32,
    instance: isize,
    id_list: RawHandle,
    class: *const u16,
    class_key: RawHandle,
    hotkey: u32,
    icon: RawHandle,
    process: RawHandle,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> RawHandle;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> RawHandle;
    fn GetProcessId(process: RawHandle) -> u32;
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    fn QueryFullProcessImageNameW(
        process: RawHandle,
        flags: u32,
        output: *mut u16,
        size: *mut u32,
    ) -> i32;
    fn GetLastError() -> u32;
    fn LocalFree(memory: RawHandle) -> RawHandle;
    fn CreateNamedPipeW(
        name: *const u16,
        access: u32,
        mode: u32,
        instances: u32,
        outbound: u32,
        inbound: u32,
        timeout: u32,
        security: *const Security,
    ) -> RawHandle;
    fn ConnectNamedPipe(pipe: RawHandle, overlapped: RawHandle) -> i32;
    fn GetNamedPipeClientProcessId(pipe: RawHandle, pid: *mut u32) -> i32;
    fn GetNamedPipeServerProcessId(pipe: RawHandle, pid: *mut u32) -> i32;
    fn SetNamedPipeHandleState(
        pipe: RawHandle,
        mode: *const u32,
        count: *const u32,
        timeout: *const u32,
    ) -> i32;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: RawHandle,
        disposition: u32,
        flags: u32,
        template: RawHandle,
    ) -> RawHandle;
    fn ReadFile(
        file: RawHandle,
        buffer: *mut u8,
        len: u32,
        read: *mut u32,
        overlapped: RawHandle,
    ) -> i32;
    fn WriteFile(
        file: RawHandle,
        buffer: *const u8,
        len: u32,
        written: *mut u32,
        overlapped: RawHandle,
    ) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(
        key: isize,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: RawHandle,
        size: *mut u32,
    ) -> i32;
    fn OpenProcessToken(process: RawHandle, access: u32, token: *mut RawHandle) -> i32;
    fn GetTokenInformation(
        token: RawHandle,
        class: u32,
        data: RawHandle,
        len: u32,
        needed: *mut u32,
    ) -> i32;
    fn ConvertSidToStringSidW(sid: RawHandle, output: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        sddl: *const u16,
        version: u32,
        descriptor: *mut RawHandle,
        size: *mut u32,
    ) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteExW(info: *mut ShellExecute) -> i32;
}

#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptGenRandom(algorithm: RawHandle, buffer: *mut u8, size: u32, flags: u32) -> i32;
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

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn permission() -> io::Error {
    ErrorKind::PermissionDenied.into()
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

fn token_information(process: RawHandle, class: u32) -> io::Result<Vec<usize>> {
    let mut raw = null_mut();
    if unsafe { OpenProcessToken(process, 0x0008, &mut raw) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = handle(raw)?;
    let mut size = 0;
    unsafe { GetTokenInformation(token.as_raw_handle(), class, null_mut(), 0, &mut size) };
    if !(4..=65536).contains(&size) {
        return Err(permission());
    }
    let mut data = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            data.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(data)
}

fn elevated(process: RawHandle) -> bool {
    token_information(process, 20).is_ok_and(|data| data[0] as u32 != 0)
}

fn sid(process: RawHandle) -> io::Result<String> {
    let user = token_information(process, 1)?;
    let mut string = null_mut();
    if unsafe { ConvertSidToStringSidW(user[0] as RawHandle, &mut string) } == 0 || string.is_null()
    {
        return Err(io::Error::last_os_error());
    }
    let mut size = 0;
    while size < 192 && unsafe { *string.add(size) } != 0 {
        size += 1;
    }
    let value = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(string, size) });
    unsafe { LocalFree(string.cast()) };
    Ok(value)
}

fn session(pid: u32) -> Option<u32> {
    let mut session = 0;
    (unsafe { ProcessIdToSessionId(pid, &mut session) } != 0).then_some(session)
}

fn image(process: RawHandle) -> Option<Vec<u16>> {
    let mut name = vec![0u16; 32768];
    let mut size = name.len() as u32;
    (unsafe { QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut size) } != 0).then(
        || {
            name.truncate(size as usize);
            name
        },
    )
}

fn peer(pid: u32, process: RawHandle) -> bool {
    let current = unsafe { GetCurrentProcess() };
    session(pid).is_some_and(|id| session(std::process::id()) == Some(id))
        && sid(current).is_ok_and(|user| sid(process).is_ok_and(|peer| peer == user))
        && image(current).is_some_and(|path| image(process) == Some(path))
}

pub(super) fn ordinary_process(pid: u32) -> bool {
    process(pid).is_ok_and(|p| !elevated(p.as_raw_handle()))
}

pub fn is_elevated_window(target: WindowId) -> bool {
    !target.is_display()
        && verify_window(target).is_ok()
        && process(target.pid).is_ok_and(|p| elevated(p.as_raw_handle()))
}

fn default_desktop() -> bool {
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

fn token() -> io::Result<String> {
    let mut bytes = [0u8; 24];
    if unsafe { BCryptGenRandom(null_mut(), bytes.as_mut_ptr(), bytes.len() as u32, 2) } < 0 {
        return Err(permission());
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn token_valid(token: &str) -> bool {
    token.len() == 48
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn uac_available() -> bool {
    let policies = wide(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System");
    let read = |name: &str| {
        let name = wide(name);
        let mut value = 0u32;
        let mut size = size_of::<u32>() as u32;
        let result = unsafe {
            RegGetValueW(
                0x80000002u32 as i32 as isize,
                policies.as_ptr(),
                name.as_ptr(),
                0x10,
                null_mut(),
                (&mut value as *mut u32).cast(),
                &mut size,
            )
        };
        (result == 0 && size == size_of::<u32>() as u32).then_some(value)
    };
    uac_policy_allows_runas(read("EnableLUA"), read("ConsentPromptBehaviorAdmin"))
}

fn uac_policy_allows_runas(enabled: Option<u32>, admin_prompt: Option<u32>) -> bool {
    enabled == Some(1) && matches!(admin_prompt, Some(0..=5))
}

fn pipe_name(token: &str) -> Vec<u16> {
    wide(&format!(r"\\.\pipe\ChatGPTnx.Input.{token}"))
}

fn server(token: &str) -> io::Result<OwnedHandle> {
    let user = sid(unsafe { GetCurrentProcess() })?;
    let sddl = wide(&format!("D:P(A;;0x0012019B;;;{user})"));
    let mut descriptor = null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let security = Security {
        size: size_of::<Security>() as u32,
        descriptor,
        inherit: 0,
    };
    let name = pipe_name(token);
    let raw = unsafe {
        // Duplex + first instance. Message records, nonblocking reads, local clients only.
        let raw = CreateNamedPipeW(name.as_ptr(), 0x80003, 0x0f, 1, 1024, 1024, 0, &security);
        LocalFree(descriptor);
        raw
    };
    handle(raw)
}

fn open_client(token: &str) -> io::Result<OwnedHandle> {
    let name = pipe_name(token);
    // SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION denies server impersonation.
    let pipe = handle(unsafe {
        CreateFileW(
            name.as_ptr(),
            0x00100183,
            0,
            null_mut(),
            3,
            0x0011_0000,
            null_mut(),
        )
    })?;
    if unsafe { SetNamedPipeHandleState(pipe.as_raw_handle(), &3, null(), null()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pipe)
}

fn launch(token: &str) -> io::Result<OwnedHandle> {
    use std::os::windows::ffi::OsStrExt;
    let _apartment = crate::in_process::Apartment::open()?;
    let exe: Vec<u16> = std::env::current_exe()?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let verb = wide("runas");
    let args = wide(&format!(
        "--elevated-input-helper {token} {}",
        std::process::id()
    ));
    let mut info: ShellExecute = unsafe { std::mem::zeroed() };
    info.size = size_of::<ShellExecute>() as u32;
    info.mask = 0x0000_0540; // NOCLOSEPROCESS, NOASYNC, FLAG_NO_UI.
    info.verb = verb.as_ptr();
    info.file = exe.as_ptr();
    info.parameters = args.as_ptr();
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    handle(info.process)
}

fn write(pipe: RawHandle, bytes: &[u8]) -> io::Result<()> {
    let mut sent = 0;
    let ok = unsafe {
        WriteFile(
            pipe,
            bytes.as_ptr(),
            bytes.len() as u32,
            &mut sent,
            null_mut(),
        )
    };
    if ok == 0 || sent as usize != bytes.len() {
        return Err(ErrorKind::BrokenPipe.into());
    }
    Ok(())
}

fn read(pipe: RawHandle, bytes: &mut [u8], deadline: Instant) -> io::Result<()> {
    loop {
        let mut count = 0;
        let ok = unsafe {
            ReadFile(
                pipe,
                bytes.as_mut_ptr(),
                bytes.len() as u32,
                &mut count,
                null_mut(),
            )
        };
        if ok != 0 && count as usize == bytes.len() {
            return Ok(());
        }
        if ok != 0 || unsafe { GetLastError() } != 232 {
            return Err(ErrorKind::BrokenPipe.into());
        }
        if Instant::now() >= deadline {
            return Err(ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn authenticate(pipe: RawHandle, pid: u32, nonce: &str, deadline: Instant) -> io::Result<()> {
    let mut actual = 0;
    if unsafe { GetNamedPipeClientProcessId(pipe, &mut actual) } == 0 || actual != pid {
        return Err(permission());
    }
    let mut hello = [0u8; 48];
    read(pipe, &mut hello, deadline)?;
    if hello.as_slice() != nonce.as_bytes() {
        return Err(permission());
    }
    Ok(())
}

struct Ready {
    pipe: OwnedHandle,
    last: Instant,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Pending,
    Ready(Ready),
    Denied,
    Unavailable,
}

#[derive(Default)]
pub struct Client {
    state: Arc<Mutex<(u64, State)>>,
}

impl Client {
    pub fn disable(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.0 = state.0.wrapping_add(1);
            state.1 = State::Idle;
        }
    }

    pub fn status(&self) -> &'static str {
        self.state.lock().map_or("idle", |state| match &state.1 {
            State::Ready(ready) if ready.last.elapsed() < IDLE => "ready",
            State::Pending => "pending",
            State::Denied => "denied",
            State::Unavailable => "unavailable",
            _ => "idle",
        })
    }

    pub fn request(&self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if !matches!(&state.1, State::Idle | State::Unavailable)
            && !matches!(&state.1, State::Ready(ready) if ready.last.elapsed() >= IDLE)
        {
            return;
        }
        if elevated(unsafe { GetCurrentProcess() }) || !uac_available() {
            state.1 = State::Unavailable;
            return;
        }
        state.0 = state.0.wrapping_add(1);
        state.1 = State::Pending;
        let generation = state.0;
        let shared = self.state.clone();
        if std::thread::Builder::new()
            .name("nx-input-runas".into())
            .spawn(move || {
                let live = || shared.lock().is_ok_and(|state| state.0 == generation);
                let result = connect(&live);
                if let Ok(mut state) = shared.lock() {
                    if state.0 == generation {
                        state.1 = result.map_or(State::Denied, State::Ready);
                    }
                }
            })
            .is_err()
        {
            state.1 = State::Denied;
        }
    }

    fn send(&self, target: WindowId, inputs: &[Input]) -> io::Result<()> {
        let record = encode(target, inputs)?;
        let mut state = self.state.lock().map_err(|_| permission())?;
        let State::Ready(ready) = &mut state.1 else {
            return Err(permission());
        };
        let pipe = ready.pipe.as_raw_handle();
        let mut ack = [0u8];
        if write(pipe, &record)
            .and_then(|_| read(pipe, &mut ack, Instant::now() + ROUND_TRIP))
            .is_err()
        {
            state.1 = State::Idle;
            return Err(ErrorKind::BrokenPipe.into());
        }
        ready.last = Instant::now();
        (ack == [1]).then_some(()).ok_or_else(permission)
    }
}

fn connect(live: impl Fn() -> bool) -> io::Result<Ready> {
    if !live() || !default_desktop() {
        return Err(permission());
    }
    let nonce = token()?;
    let pipe = server(&nonce)?;
    if !live() || !uac_available() {
        return Err(permission());
    }
    let launched = launch(&nonce)?;
    let launched_pid = unsafe { GetProcessId(launched.as_raw_handle()) };
    let deadline = Instant::now() + STARTUP;
    while live() && Instant::now() < deadline {
        if unsafe { ConnectNamedPipe(pipe.as_raw_handle(), null_mut()) } != 0
            || unsafe { GetLastError() } == 535
        {
            if !peer(launched_pid, launched.as_raw_handle()) || !elevated(launched.as_raw_handle())
            {
                return Err(permission());
            }
            authenticate(pipe.as_raw_handle(), launched_pid, &nonce, deadline)?;
            while live() && Instant::now() < deadline && !default_desktop() {
                std::thread::sleep(Duration::from_millis(15));
            }
            if !live() || !default_desktop() {
                return Err(permission());
            }
            write(pipe.as_raw_handle(), &[1])?;
            return Ok(Ready {
                pipe,
                last: Instant::now(),
            });
        }
        if unsafe { GetLastError() } != 536 {
            return Err(io::Error::last_os_error());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err(ErrorKind::TimedOut.into())
}

thread_local! {
    static DESTINATION: RefCell<Option<(Arc<Client>, WindowId)>> = const { RefCell::new(None) };
}

pub fn for_target<T>(client: Arc<Client>, target: WindowId, operation: impl FnOnce() -> T) -> T {
    struct Reset(Option<(Arc<Client>, WindowId)>);
    impl Drop for Reset {
        fn drop(&mut self) {
            DESTINATION.with(|slot| slot.replace(self.0.take()));
        }
    }
    let _reset = Reset(DESTINATION.with(|slot| slot.replace(Some((client, target)))));
    operation()
}

pub(super) fn route(inputs: &[Input]) -> Option<io::Result<()>> {
    DESTINATION.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|(client, target)| client.send(*target, inputs))
    })
}

fn put(bytes: &mut [u8], value: u32) {
    bytes.copy_from_slice(&value.to_le_bytes());
}

fn get(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("four-byte record field"))
}

fn encode(target: WindowId, inputs: &[Input]) -> io::Result<[u8; RECORD]> {
    if !(1..=4).contains(&inputs.len()) {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut record = [0; RECORD];
    record[0] = inputs.len() as u8;
    record[4..12].copy_from_slice(&(target.hwnd as i64).to_le_bytes());
    put(&mut record[12..16], target.pid);
    record[16..24].copy_from_slice(&target.created_filetime.to_le_bytes());
    for (input, row) in inputs.iter().zip(record[24..].chunks_exact_mut(13)) {
        row[0] = input.kind as u8;
        if input.kind == 0 {
            let m = unsafe { input.payload.mouse };
            put(&mut row[1..5], m.dx as u32 | (m.dy as u32) << 16);
            put(&mut row[5..9], m.flags);
            put(&mut row[9..13], m.data);
        } else {
            let k = unsafe { input.payload.key };
            put(&mut row[1..5], u32::from(k.vk) | u32::from(k.scan) << 16);
            put(&mut row[5..9], k.flags);
        }
    }
    Ok(record)
}

fn decode(record: &[u8; RECORD]) -> Option<(WindowId, Vec<Input>)> {
    let count = record[0] as usize;
    if !(1..=4).contains(&count) || record[1..4] != [0; 3] {
        return None;
    }
    let target = WindowId {
        hwnd: i64::from_le_bytes(record[4..12].try_into().ok()?) as isize,
        pid: get(&record[12..16]),
        created_filetime: u64::from_le_bytes(record[16..24].try_into().ok()?),
    };
    if target.hwnd == 0 || target.pid == 0 || target.created_filetime == 0 {
        return None;
    }
    let mut inputs = Vec::with_capacity(count);
    for row in record[24..].chunks_exact(13).take(count) {
        let axes = get(&row[1..5]);
        let flags = get(&row[5..9]);
        let data = get(&row[9..13]);
        let lo = axes as u16;
        let hi = (axes >> 16) as u16;
        inputs.push(match row[0] {
            0 if count == 1
                && match flags {
                    0xc001 => data == 0,
                    2 | 4 | 8 | 16 | 32 | 64 => axes == 0 && data == 0,
                    128 | 256 => axes == 0 && matches!(data, 1 | 2),
                    0x800 | 0x1000 => axes == 0 && i16::try_from(data as i32).is_ok(),
                    _ => false,
                } =>
            {
                mouse(i32::from(lo), i32::from(hi), flags, data)
            }
            1 if data == 0
                && ((count == 1
                    && flags <= 3
                    && hi == 0
                    && (8..=254).contains(&lo)
                    && !matches!(lo, 0x5b | 0x5c))
                    || (lo == 0 && hi != 0 && matches!(flags, 4 | 6))) =>
            {
                key(lo, hi, flags)
            }
            _ => return None,
        });
    }
    if count > 1
        && (count % 2 != 0
            || !inputs.chunks_exact(2).all(|pair| {
                let (down, up) = unsafe { (pair[0].payload.key, pair[1].payload.key) };
                down.flags == 4 && up.flags == 6 && down.scan == up.scan
            }))
    {
        return None;
    }
    Some((target, inputs))
}

fn held(input: &Input) -> Option<(u16, bool)> {
    if input.kind == 1 {
        let k = unsafe { input.payload.key };
        return (k.vk != 0).then_some((k.vk, k.flags & 2 == 0));
    }
    let m = unsafe { input.payload.mouse };
    match m.flags {
        2 | 4 => Some((1, m.flags == 2)),
        8 | 16 => Some((2, m.flags == 8)),
        32 | 64 => Some((4, m.flags == 32)),
        128 | 256 => Some((4 + m.data as u16, m.flags == 128)),
        _ => None,
    }
}

fn mouse_target(target: WindowId, input: &Input) -> bool {
    let m = unsafe { input.payload.mouse };
    let mut point = Point { x: 0, y: 0 };
    unsafe {
        if m.flags == 0xc001 {
            point.x = super::GetSystemMetrics(76)
                + ((m.dx as i64 * super::GetSystemMetrics(78) as i64) / 65536) as i32;
            point.y = super::GetSystemMetrics(77)
                + ((m.dy as i64 * super::GetSystemMetrics(79) as i64) / 65536) as i32;
        } else if super::GetCursorPos(&mut point) == 0 {
            return false;
        }
        let hit = super::WindowFromPoint(point);
        let mut pid = 0;
        let root = super::GetAncestor(hit, 2);
        super::GetWindowThreadProcessId(root, &mut pid);
        pid == target.pid && (root == target.hwnd || super::GetAncestor(root, 3) == target.hwnd)
    }
}

fn dispatch(target: WindowId, inputs: Vec<Input>, held_keys: &mut Vec<(u16, Input)>) -> bool {
    let first = &inputs[0];
    let action = held(first);
    if let Some((vk, false)) = action {
        if let Some(index) = held_keys.iter().position(|(key, _)| *key == vk) {
            if physical::held(vk as usize) || send_local(&inputs).is_ok() {
                held_keys.remove(index);
                return true;
            }
        }
        return false;
    }
    if physical::blocked()
        || !is_elevated_window(target)
        || foreground(target).is_err()
        || !session(target.pid).is_some_and(|id| session(std::process::id()) == Some(id))
        || !process(target.pid).is_ok_and(|process| {
            sid(unsafe { GetCurrentProcess() }).is_ok_and(|user| {
                sid(process.as_raw_handle()).is_ok_and(|target_user| target_user == user)
            })
        })
        || (first.kind == 0 && !mouse_target(target, first))
    {
        return false;
    }
    let ok = send_local(&inputs).is_ok();
    if ok {
        if let Some((vk, true)) = action {
            if !held_keys.iter().any(|(key, _)| *key == vk) {
                let up = if first.kind == 1 {
                    let k = unsafe { first.payload.key };
                    key(k.vk, k.scan, k.flags | 2)
                } else {
                    let m = unsafe { first.payload.mouse };
                    mouse(0, 0, m.flags << 1, m.data)
                };
                held_keys.push((vk, up));
            }
        }
    }
    ok
}

fn release(held: &mut Vec<(u16, Input)>) {
    for (vk, input) in held.drain(..).rev() {
        if !physical::held(vk as usize) {
            let _ = send_local(&[input]);
        }
    }
}

pub fn run_helper(args: &[String]) -> io::Result<()> {
    let [nonce, parent] = args else {
        return Err(permission());
    };
    let parent = parent.parse::<u32>().map_err(|_| permission())?;
    let process = process(parent)?;
    if !token_valid(nonce)
        || !elevated(unsafe { GetCurrentProcess() })
        || !peer(parent, process.as_raw_handle())
        || elevated(process.as_raw_handle())
    {
        return Err(permission());
    }
    let connected = open_client(nonce)?;
    let pipe = connected.as_raw_handle();
    let mut actual = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe, &mut actual) } == 0 || parent != actual {
        return Err(permission());
    }
    write(pipe, nonce.as_bytes())?;
    let mut ack = [0; 1];
    read(pipe, &mut ack, Instant::now() + STARTUP)?;
    if ack != [1] {
        return Err(permission());
    }
    let _observer = physical::Observer::start();
    let mut deadline = Instant::now() + IDLE;
    let mut held = Vec::new();
    loop {
        if !default_desktop() || Instant::now() >= deadline {
            break;
        }
        if !held.is_empty() && physical::blocked() {
            release(&mut held);
        }
        let mut record = [0; RECORD];
        match read(
            pipe,
            &mut record,
            Instant::now() + Duration::from_millis(20),
        ) {
            Ok(()) if default_desktop() => {
                let Some((target, inputs)) = decode(&record) else {
                    break;
                };
                let ok = dispatch(target, inputs, &mut held);
                if write(pipe, &[u8::from(ok)]).is_err() {
                    break;
                }
                if ok {
                    deadline = Instant::now() + IDLE;
                }
            }
            Err(error) if error.kind() == ErrorKind::TimedOut => (),
            _ => break,
        }
    }
    if default_desktop() {
        release(&mut held);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uac_policy_accepts_silent_and_prompted_admin_modes() {
        for mode in 0..=5 {
            assert!(uac_policy_allows_runas(Some(1), Some(mode)));
        }
        assert!(!uac_policy_allows_runas(Some(0), Some(0)));
        assert!(!uac_policy_allows_runas(Some(1), None));
    }

    #[test]
    fn private_pipe_rejects_wrong_peer_and_token_without_starting_runas() {
        let secret = token().unwrap();
        assert!(token_valid(&secret));
        let listener = server(&secret).unwrap();
        assert!(
            server(&secret).is_err(),
            "pipe namespace must have exactly one writer"
        );
        let client = open_client(&secret).unwrap();
        let mut owner = 0;
        assert_ne!(
            unsafe { GetNamedPipeServerProcessId(client.as_raw_handle(), &mut owner) },
            0
        );
        assert_eq!(owner, std::process::id());
        let until = Instant::now() + ROUND_TRIP;
        assert!(authenticate(listener.as_raw_handle(), 0, &secret, until).is_err());
        write(client.as_raw_handle(), &[b'x'; 48]).unwrap();
        assert!(authenticate(listener.as_raw_handle(), owner, &secret, until).is_err());
        write(client.as_raw_handle(), secret.as_bytes()).unwrap();
        authenticate(listener.as_raw_handle(), owner, &secret, until).unwrap();
    }

    #[test]
    fn protocol_allows_bounded_input_and_rejects_display_or_unsupported_packets() {
        let target = WindowId {
            hwnd: 42,
            pid: 11,
            created_filetime: 123,
        };
        let record = encode(target, &[mouse(120, 65535, 0xc001, 0)]).unwrap();
        let (parsed, inputs) = decode(&record).unwrap();
        assert_eq!(parsed, target);
        assert_eq!(unsafe { inputs[0].payload.mouse }.dy, 65535);
        assert!(decode(&encode(target, &[key(0x5b, 0, 0)]).unwrap()).is_none());
        assert!(decode(&encode(target, &[mouse(0, 0, 1, 0)]).unwrap()).is_none());
        assert!(decode(&encode(target, &[key(0, 31, 4), key(0, 32, 6)]).unwrap()).is_none());
        let display = WindowId { pid: 0, ..target };
        assert!(decode(&encode(display, &[key(8, 0, 0)]).unwrap()).is_none());
    }
}
