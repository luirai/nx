//! Low-level hooks observe physical input without suppressing delivery.
use crate::monotonic_qpc_us;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc, OnceLock,
    },
    time::Duration,
};

pub(super) const MARKER: usize = 0x4e58_494e;
static OBSERVER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static WATCHERS: AtomicUsize = AtomicUsize::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);
static LAST: AtomicU64 = AtomicU64::new(0);
static ACTIVITY: AtomicU64 = AtomicU64::new(0);
// Only non-injected hooks own HELD. An initial asynchronous key sample
// has no provenance and can be retired by polling, never the other way round.
static INITIAL: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];
static HELD: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];

#[repr(C)]
struct Mouse {
    point: [i32; 2],
    data: u32,
    flags: u32,
    time: u32,
    extra: usize,
}

#[repr(C)]
struct Keyboard {
    vk: u32,
    scan: u32,
    flags: u32,
    time: u32,
    extra: usize,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowsHookExW(
        kind: i32,
        hook: unsafe extern "system" fn(i32, usize, isize) -> isize,
        module: isize,
        thread: u32,
    ) -> isize;
    fn CallNextHookEx(hook: isize, code: i32, msg: usize, data: isize) -> isize;
    fn UnhookWindowsHookEx(hook: isize) -> i32;
    fn GetMessageW(message: *mut usize, hwnd: isize, min: u32, max: u32) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut std::ffi::c_void;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Press,
    Motion,
    Wheel,
    Release,
}

type Listener = dyn Fn(Event, bool) + Send + Sync;
static LISTENERS: std::sync::Mutex<Vec<std::sync::Weak<Listener>>> =
    std::sync::Mutex::new(Vec::new());

pub fn observe(callback: &std::sync::Arc<Listener>) -> bool {
    if !RUNNING.load(Ordering::Acquire) {
        return false;
    }
    let Ok(mut listeners) = LISTENERS.lock() else {
        return false;
    };
    listeners.retain(|f| f.strong_count() != 0);
    listeners.push(std::sync::Arc::downgrade(callback));
    true
}
fn initial_down(initial: &AtomicBool, down: impl FnOnce() -> bool) -> bool {
    if !initial.load(Ordering::Acquire) {
        return false;
    }
    if down() {
        return true;
    }
    initial.store(false, Ordering::Release);
    false
}

fn sampled(vk: usize) -> bool {
    initial_down(
        &INITIAL[vk],
        || unsafe { super::GetAsyncKeyState(vk as i32) } < 0,
    )
}

pub fn any_held() -> bool {
    (0..256).any(|vk| HELD[vk].load(Ordering::Acquire) || sampled(vk))
}
pub fn available() -> bool {
    RUNNING.load(Ordering::Acquire)
}

fn activity(key: Option<(usize, bool)>, wheel: bool) {
    ACTIVITY.fetch_add(1, Ordering::AcqRel);
    LAST.store(monotonic_qpc_us(), Ordering::Release);
    if let Some((key, down)) = key {
        if let Some(held) = HELD.get(key) {
            held.store(down, Ordering::Release);
            INITIAL[key].store(false, Ordering::Release);
        }
    }
    let event = match key {
        Some((_, true)) => Event::Press,
        Some((_, false)) => Event::Release,
        None if wheel => Event::Wheel,
        None => Event::Motion,
    };
    if let Ok(callbacks) = LISTENERS.lock() {
        for f in callbacks.iter().filter_map(std::sync::Weak::upgrade) {
            f(event, any_held());
        }
    }
}

pub(super) fn generation() -> u64 {
    ACTIVITY.load(Ordering::Acquire)
}

unsafe extern "system" fn keyboard(code: i32, msg: usize, data: isize) -> isize {
    if code == 0 && WATCHERS.load(Ordering::Acquire) != 0 {
        // The OS supplies KBDLLHOOKSTRUCT for HC_ACTION.
        let key = unsafe { &*(data as *const Keyboard) };
        let vk = key.vk as usize;
        let up = key.flags & 0x80 != 0;
        if key.extra == MARKER && up && held(vk) {
            return 1;
        }
        if key.extra != MARKER && key.flags & 0x10 == 0 {
            activity(Some((vk, !up)), false);
        }
    }
    unsafe { CallNextHookEx(0, code, msg, data) }
}

unsafe extern "system" fn mouse(code: i32, msg: usize, data: isize) -> isize {
    if code == 0 && WATCHERS.load(Ordering::Acquire) != 0 {
        let mouse = unsafe { &*(data as *const Mouse) };
        let key = match msg {
            0x201 | 0x202 => Some((1, msg == 0x201)),
            0x204 | 0x205 => Some((2, msg == 0x204)),
            0x207 | 0x208 => Some((4, msg == 0x207)),
            0x20b | 0x20c => Some((4 + (mouse.data >> 16) as usize, msg == 0x20b)),
            _ => None,
        };
        if mouse.extra == MARKER && key.is_some_and(|(vk, down)| !down && held(vk)) {
            return 1;
        }
        if mouse.extra != MARKER && mouse.flags & 1 == 0 {
            activity(key, matches!(msg, 0x20a | 0x20e));
        }
    }
    unsafe { CallNextHookEx(0, code, msg, data) }
}

pub struct Observer;

impl Observer {
    pub fn start() -> Self {
        static STARTED: OnceLock<()> = OnceLock::new();
        STARTED.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel(1);
            let _ = std::thread::Builder::new()
                .name("nx-physical-input".into())
                .spawn(move || {
                    // LL hooks receive callbacks on this dedicated message loop.
                    unsafe {
                        let module = GetModuleHandleW(std::ptr::null()) as isize;
                        let keys = SetWindowsHookExW(13, keyboard, module, 0);
                        let pointer = SetWindowsHookExW(14, mouse, module, 0);
                        let running = keys != 0 && pointer != 0;
                        RUNNING.store(running, Ordering::Release);
                        let _ = tx.send(());
                        if running {
                            let mut message = [0usize; 12];
                            while GetMessageW(message.as_mut_ptr(), 0, 0, 0) > 0 {}
                        }
                        RUNNING.store(false, Ordering::Release);
                        if keys != 0 {
                            UnhookWindowsHookEx(keys);
                        }
                        if pointer != 0 {
                            UnhookWindowsHookEx(pointer);
                        }
                    }
                });
            let _ = rx.recv_timeout(Duration::from_millis(500));
        });
        let _guard = OBSERVER_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        if WATCHERS.load(Ordering::Acquire) == 0 {
            for held in &HELD {
                held.store(false, Ordering::Release);
            }
        }
        if WATCHERS.fetch_add(1, Ordering::AcqRel) == 0 {
            for (vk, held) in INITIAL.iter().enumerate() {
                held.store(
                    unsafe { super::GetAsyncKeyState(vk as i32) } < 0,
                    Ordering::Release,
                );
            }
            // Aggregate modifier keys are represented by their left/right keys.
            for vk in [0x10, 0x11, 0x12] {
                INITIAL[vk].store(false, Ordering::Release);
            }
        }
        Self
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        let _guard = OBSERVER_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        WATCHERS.fetch_sub(1, Ordering::AcqRel);
    }
}

fn recent(now: u64, last: u64, held: bool) -> bool {
    held || (last != 0 && now.saturating_sub(last) < 2_000_000)
}

pub fn block_reason() -> Option<&'static str> {
    if WATCHERS.load(Ordering::Acquire) == 0 {
        return None;
    }
    let physical = recent(
        monotonic_qpc_us(),
        LAST.load(Ordering::Acquire),
        HELD.iter().any(|held| held.load(Ordering::Acquire)),
    );
    block_for(available(), physical, || (0..256).any(sampled))
}

fn block_for(
    running: bool,
    physical: bool,
    initial: impl FnOnce() -> bool,
) -> Option<&'static str> {
    if !running {
        Some("observer_unavailable")
    } else if physical {
        Some("local_input")
    } else {
        initial().then_some("foreground_busy")
    }
}

pub fn blocked() -> bool {
    block_reason().is_some()
}

pub(super) fn held(vk: usize) -> bool {
    let down = |key: usize| HELD[key].load(Ordering::Acquire) || sampled(key);
    WATCHERS.load(Ordering::Acquire) != 0
        && match vk {
            0x10 => down(0xa0) || down(0xa1),
            0x11 => down(0xa2) || down(0xa3),
            0x12 => down(0xa4) || down(0xa5),
            0..=255 => down(vk),
            _ => false,
        }
}

#[test]
fn physical_input_requires_two_seconds_of_quiet_after_release() {
    assert!(recent(3_000_000, 1_000_001, false));
    assert!(!recent(3_000_000, 1_000_000, false));
    assert!(recent(8_000_000, 1_000_000, true));
}

#[test]
fn r5_initial_key_is_not_latched_after_an_injected_release() {
    assert_eq!(
        block_for(false, false, || false),
        Some("observer_unavailable")
    );
    assert_eq!(block_for(true, true, || false), Some("local_input"));
    assert_eq!(block_for(true, false, || true), Some("foreground_busy"));
    assert_eq!(block_for(true, false, || false), None);
    let initial = AtomicBool::new(true);
    assert!(initial_down(&initial, || true));
    assert!(!initial_down(&initial, || false));
    assert!(!initial_down(&initial, || true));
}
