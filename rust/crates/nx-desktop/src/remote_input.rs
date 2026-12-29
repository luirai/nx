use std::io;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use nx_win::WindowId;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Held {
    Key(u16),
    Mouse(u8),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Event {
    Move { x: u16, y: u16 },
    Down(Held),
    Up(Held),
    Click(u8),
    Drag { x: u16, y: u16, button: u8 },
    Wheel(i16),
    HorizontalWheel(i16),
    Text(String),
}

/// Bound one acknowledged segment, not the entire draft. The phone
/// normalizes CRLF to LF before splitting on Unicode scalar boundaries.
pub(crate) fn valid_text_segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 1024
        && value.chars().count() <= 256
        && value.chars().all(|ch| {
            matches!(ch, '\n' | '\t')
                || (!ch.is_control() && !matches!(ch, '\u{2028}' | '\u{2029}'))
        })
}

pub trait InputController: Send {
    fn acquire(&mut self, _target: WindowId, _automatic: bool) -> io::Result<()> {
        Ok(())
    }

    fn select_frame(&mut self, _target: WindowId, _proof: nx_proto::Proof) -> io::Result<()> {
        Ok(())
    }

    // Native SendInput uses a single packet per Down. Fixture backends may
    // fail after a partial press and therefore need conservative cleanup.
    fn atomic_press(&self) -> bool {
        false
    }

    // A display Down rejected with WouldBlock is a pre-injection refusal.
    // For any other error cleanup conservatively assumes a partial press.
    fn execute(&mut self, target: WindowId, event: &Event) -> io::Result<()>;
    fn release(&mut self, held: Held) -> io::Result<()>;
}

struct Pending {
    controller: Box<dyn InputController>,
    held: Vec<Held>,
}

#[derive(Default)]
struct CleanupState {
    owner: Option<Arc<()>>,
    pending: Option<Pending>,
    shutting_down: bool,
}

type Cleanup = Arc<Mutex<CleanupState>>;

fn retry_orphans(cleanup: &Cleanup) -> io::Result<MutexGuard<'_, CleanupState>> {
    let mut state = cleanup
        .lock()
        .map_err(|_| io::ErrorKind::PermissionDenied)?;
    if state.shutting_down {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    retry_pending(&mut state)?;
    Ok(state)
}

fn retain_unreleased(held: &mut Vec<Held>, mut failed: impl FnMut(Held) -> bool) {
    // Unwind exactly in reverse press order, including mixed drags and chords.
    held.reverse();
    held.retain(|held| failed(*held));
    held.reverse();
}

fn retry_pending(state: &mut CleanupState) -> io::Result<()> {
    if let Some(entry) = &mut state.pending {
        retain_unreleased(&mut entry.held, |held| {
            entry.controller.release(held).is_err()
        });
        if !entry.held.is_empty() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        state.pending = None;
        state.owner = None;
        eprintln!("Remote input cleanup completed");
    }
    Ok(())
}

fn park_cleanup(cleanup: &Cleanup, pending: Pending) {
    // Retain ownership even if a retry thread cannot start or a controller panics.
    static PARKED: OnceLock<Mutex<Vec<Cleanup>>> = OnceLock::new();
    let parked = PARKED.get_or_init(Mutex::default);
    let mut list = parked.lock().unwrap_or_else(|error| error.into_inner());
    cleanup
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .pending = Some(pending);
    if list.iter().any(|domain| Arc::ptr_eq(domain, cleanup)) {
        return;
    }
    list.push(cleanup.clone());
    let retry_domain = cleanup.clone();
    if let Err(error) = std::thread::Builder::new()
        .name("nx-input-cleanup".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_millis(250));
            let mut list = parked.lock().unwrap_or_else(|error| error.into_inner());
            let mut state = retry_domain
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if state.shutting_down || retry_pending(&mut state).is_ok() {
                list.retain(|domain| !Arc::ptr_eq(domain, &retry_domain));
                break;
            }
        })
    {
        eprintln!("Remote input cleanup retry unavailable: {error}");
        // Later cleanup and acquisition still retry the retained records.
    }
}

pub struct InputGuard {
    controller: Option<Box<dyn InputController>>,
    domain: Cleanup,
    token: Arc<()>,
    held: Vec<Held>,
    cleanup: bool,
    owner: Option<WindowId>,
}

impl InputGuard {
    pub fn new(controller: impl InputController + 'static) -> Self {
        Self {
            controller: Some(Box::new(controller)),
            domain: Cleanup::default(),
            token: Arc::new(()),
            held: Vec::new(),
            cleanup: false,
            owner: None,
        }
    }

    #[cfg(windows)]
    pub(crate) fn native(controller: impl InputController + 'static) -> Self {
        static NATIVE_CLEANUP: OnceLock<Cleanup> = OnceLock::new();
        let mut guard = Self::new(controller);
        guard.domain = NATIVE_CLEANUP.get_or_init(Cleanup::default).clone();
        guard
    }

    pub fn acquire(&mut self, target: WindowId, automatic: bool) -> io::Result<()> {
        self.acquire_checked(target, automatic, || Ok(()))
    }

    pub(crate) fn acquire_checked(
        &mut self,
        target: WindowId,
        automatic: bool,
        check: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        if self.cleanup || self.owner.is_some_and(|owner| owner != target) {
            self.release_all()?;
        }
        let _authority = self.authorization(&self.domain)?;
        check()?;
        self.controller.as_mut().unwrap().acquire(target, automatic)
    }

    pub(crate) fn select_frame(
        &mut self,
        target: WindowId,
        proof: nx_proto::Proof,
    ) -> io::Result<()> {
        self.controller
            .as_mut()
            .unwrap()
            .select_frame(target, proof)
    }

    pub fn execute(&mut self, target: WindowId, event: Event) -> io::Result<()> {
        self.execute_checked(target, event, || Ok(()))
    }

    pub(crate) fn execute_checked(
        &mut self,
        target: WindowId,
        event: Event,
        check: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        if self.cleanup || self.owner.is_some_and(|owner| owner != target) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        // Applies to the legacy text route as well as the mobile parser.
        if matches!(&event, Event::Text(value) if !valid_text_segment(value)) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let domain = self.domain.clone();
        let mut authority = self.authorization(&domain)?;
        check()?;
        let result = self.execute_owned(target, event);
        authority.owner = (!self.held.is_empty()).then(|| self.token.clone());
        result
    }

    fn authorization<'a>(&self, domain: &'a Cleanup) -> io::Result<MutexGuard<'a, CleanupState>> {
        let state = retry_orphans(domain)?;
        if state
            .owner
            .as_ref()
            .is_some_and(|owner| !Arc::ptr_eq(owner, &self.token))
        {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(state)
    }

    fn execute_owned(&mut self, target: WindowId, event: Event) -> io::Result<()> {
        let controller = self.controller.as_mut().unwrap();
        match event {
            Event::Down(held) => {
                if !self.held.contains(&held) {
                    // Track before calling the backend in case injection fails partway.
                    self.owner = Some(target);
                    self.held.push(held);
                    if let Err(error) = controller.execute(target, &event) {
                        if controller.atomic_press()
                            || (target.is_display() && error.kind() == io::ErrorKind::WouldBlock)
                        {
                            // No press reached Windows. A synthetic release
                            // here could interrupt a local click or shortcut.
                            self.held.retain(|key| *key != held);
                            if self.held.is_empty() {
                                self.owner = None;
                            }
                        }
                        return Err(error);
                    }
                }
            }
            Event::Up(held) => {
                if self.held.contains(&held) {
                    controller.execute(target, &event)?;
                    self.held.retain(|key| *key != held);
                    if self.held.is_empty() {
                        self.owner = None;
                    }
                }
            }
            Event::Click(button) => {
                let held = Held::Mouse(button);
                if self.held.contains(&held) {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                self.execute_owned(target, Event::Down(held))?;
                self.execute_owned(target, Event::Up(held))?;
            }
            Event::Drag { x, y, button } => {
                if !self.held.contains(&Held::Mouse(button)) {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                controller.execute(target, &Event::Move { x, y })?;
            }
            _ => controller.execute(target, &event)?,
        }
        Ok(())
    }

    pub(crate) fn has_held_input(&self) -> bool {
        !self.held.is_empty()
    }

    pub(crate) fn cleanup_remaining(&self) -> usize {
        let local = if self.cleanup { self.held.len() } else { 0 };
        match self.domain.try_lock() {
            Ok(state) => local + state.pending.as_ref().map_or(0, |p| p.held.len()),
            Err(_) => local.max(1),
        }
    }

    pub fn retry_cleanup(&mut self) -> io::Result<()> {
        if self.cleanup {
            self.release_all()?;
        }
        let _authority = retry_orphans(&self.domain)?;
        Ok(())
    }

    pub(crate) fn shutdown(&mut self, deadline: Instant) -> io::Result<()> {
        {
            // A running retry owns this lock until its release call returns.
            // The normal-exit worker then becomes the sole cleanup owner.
            let mut state = self
                .domain
                .lock()
                .map_err(|_| io::ErrorKind::PermissionDenied)?;
            state.shutting_down = true;
            if !self.held.is_empty() {
                debug_assert!(state.pending.is_none());
                state.pending = Some(Pending {
                    controller: self.controller.take().ok_or(io::ErrorKind::NotConnected)?,
                    held: std::mem::take(&mut self.held),
                });
            }
            self.cleanup = false;
            self.owner = None;
        }
        loop {
            {
                let mut state = self
                    .domain
                    .lock()
                    .map_err(|_| io::ErrorKind::PermissionDenied)?;
                if state.pending.is_none() {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                if retry_pending(&mut state).is_ok() {
                    return Ok(());
                }
            }
            std::thread::sleep(
                Duration::from_millis(25).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }

    pub fn release_all(&mut self) -> io::Result<()> {
        if self.held.is_empty() {
            return Ok(());
        }
        let mut gate = self
            .domain
            .lock()
            .map_err(|_| io::ErrorKind::PermissionDenied)?;
        let controller = self.controller.as_mut().unwrap();
        let mut failure = None;
        let was_pending = self.cleanup;
        retain_unreleased(&mut self.held, |held| match controller.release(held) {
            Ok(()) => false,
            Err(error) => {
                failure = Some(error);
                true
            }
        });
        self.cleanup = !self.held.is_empty();
        if !self.cleanup {
            self.owner = None;
            if gate
                .owner
                .as_ref()
                .is_some_and(|owner| Arc::ptr_eq(owner, &self.token))
            {
                gate.owner = None;
            }
        }
        if !was_pending {
            if let Some(error) = &failure {
                eprintln!("Remote input release pending: {error}");
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

impl Drop for InputGuard {
    fn drop(&mut self) {
        if self.release_all().is_err() && !self.held.is_empty() {
            if let Some(controller) = self.controller.take() {
                park_cleanup(
                    &self.domain,
                    Pending {
                        controller,
                        held: std::mem::take(&mut self.held),
                    },
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Backend {
        allow_release: Arc<AtomicBool>,
        released: std::sync::mpsc::Sender<Held>,
    }

    impl InputController for Backend {
        fn execute(&mut self, _: WindowId, _: &Event) -> io::Result<()> {
            Ok(())
        }

        fn release(&mut self, held: Held) -> io::Result<()> {
            if !self.allow_release.load(Ordering::Acquire) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            self.released.send(held).unwrap();
            Ok(())
        }
    }

    #[test]
    fn display_preflight_refusal_releases_only_real_presses() {
        struct Preflight(Arc<Mutex<Vec<Held>>>);
        impl InputController for Preflight {
            fn execute(&mut self, _: WindowId, event: &Event) -> io::Result<()> {
                if event == &Event::Down(Held::Key(17)) {
                    Ok(())
                } else {
                    Err(io::ErrorKind::WouldBlock.into())
                }
            }
            fn release(&mut self, held: Held) -> io::Result<()> {
                self.0.lock().unwrap().push(held);
                Ok(())
            }
        }
        let monitor = WindowId {
            hwnd: 42,
            pid: 0,
            created_filetime: 77,
        };
        let released = Arc::new(Mutex::new(Vec::new()));
        let mut guard = InputGuard::new(Preflight(released.clone()));
        assert!(guard.execute(monitor, Event::Click(0)).is_err());
        assert!(guard.owner.is_none());
        guard.execute(monitor, Event::Down(Held::Key(17))).unwrap();
        assert!(guard.execute(monitor, Event::Down(Held::Key(67))).is_err());
        assert_eq!(guard.owner, Some(monitor));
        guard.release_all().unwrap();
        assert_eq!(*released.lock().unwrap(), [Held::Key(17)]);
    }

    #[test]
    fn failed_final_drop_retains_cleanup_and_blocks_replacement() {
        let (released, releases) = std::sync::mpsc::channel();
        let allow_release = Arc::new(AtomicBool::new(false));
        let backend = || Backend {
            allow_release: allow_release.clone(),
            released: released.clone(),
        };
        let mut guard = InputGuard::new(backend());
        let domain = guard.domain.clone();
        let held = Held::Key(17);
        let target = WindowId {
            hwnd: 1,
            pid: 2,
            created_filetime: 3,
        };
        guard.execute(target, Event::Down(held)).unwrap();
        drop(guard);
        let mut next = InputGuard::new(backend());
        next.domain = domain;
        assert!(next.acquire(target, false).is_err());
        assert!(next.execute(target, Event::Down(held)).is_err());
        allow_release.store(true, Ordering::Release);
        assert_eq!(releases.recv_timeout(Duration::from_secs(2)).unwrap(), held);
        next.acquire(target, false).unwrap();
        next.execute(target, Event::Down(held)).unwrap();
        assert!(
            releases.try_recv().is_err(),
            "retired cleanup released a new hold"
        );
    }
}
