use std::sync::{
    atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering::SeqCst},
    Arc,
};

#[derive(Clone, Copy)]
pub enum BlurReason {
    Switch,
    Login,
    NativeDialog,
    Setup,
    AddAccount,
    Credentials,
    Remote,
    Modal,
    BrowserDialog,
    Update,
}

#[derive(Default)]
struct State {
    display: AtomicU64,
    view: AtomicUsize,
    focus_revision: AtomicI64,
    counts: [AtomicUsize; BlurReason::Update as usize + 1],
    revision: AtomicU64,
    exiting: AtomicBool,
    session_ended: AtomicBool,
}

/// The STA checks these counters without waiting for the service or taking a lock.
#[derive(Clone, Default)]
pub struct PanelLifecycle(Arc<State>);
pub type BlurLeases = PanelLifecycle;

// One atomic publication for the five WebView protections and visibility.
// A native hide clears only these flags, never a login, switch or dialog lease.
const HIDDEN: usize = 1 << 16;
const VIEW_REASONS: [BlurReason; 5] = [
    BlurReason::AddAccount,
    BlurReason::Credentials,
    BlurReason::Remote,
    BlurReason::Modal,
    BlurReason::BrowserDialog,
];

#[must_use]
pub struct BlurLease {
    leases: BlurLeases,
    reason: BlurReason,
}

impl PanelLifecycle {
    pub(crate) fn generation(&self) -> u64 {
        self.0.display.load(SeqCst)
    }
    #[cfg(windows)]
    pub(crate) fn inherit_generation(&self, previous: &Self) {
        self.0.display.store(previous.generation(), SeqCst);
    }
    pub(crate) fn visible(&self) -> bool {
        self.0.view.load(SeqCst) != HIDDEN
    }
    pub(crate) fn set_visible(&self, visible: bool) {
        self.0.display.fetch_add(1, SeqCst);
        if visible {
            let _ = self.0.view.compare_exchange(HIDDEN, 0, SeqCst, SeqCst);
        } else if self.0.view.swap(HIDDEN, SeqCst) != HIDDEN {
            self.advance();
        }
    }
    pub(crate) fn focus(&self) -> crate::FocusGuard {
        let flags = self.0.view.load(SeqCst);
        let active = |reason: BlurReason| flags & (1 << reason as usize) != 0;
        crate::FocusGuard {
            add_account_open: active(BlurReason::AddAccount),
            credentials_expanded: active(BlurReason::Credentials),
            remote_open: active(BlurReason::Remote),
            revision: self.0.focus_revision.load(SeqCst),
        }
    }
    pub(crate) fn publish_focus(&self, revision: i64, flags: [bool; 5]) {
        self.0.focus_revision.store(revision, SeqCst);
        let mask = VIEW_REASONS
            .into_iter()
            .zip(flags)
            .fold(0, |bits, (reason, on)| {
                bits | ((on as usize) << reason as usize)
            });
        if let Ok(old) = self
            .0
            .view
            .try_update(SeqCst, SeqCst, |old| (old != HIDDEN).then_some(mask))
        {
            if old != mask {
                self.advance();
            }
        }
    }

    pub fn acquire(&self, reason: BlurReason) -> BlurLease {
        let count = &self.0.counts[reason as usize];
        count.fetch_add(1, SeqCst);
        self.advance();
        BlurLease {
            leases: self.clone(),
            reason,
        }
    }

    // Publish before checking the other side. Either the STA sees the open
    // dialog, or the service sees the exit and never enters its modal loop.
    pub(crate) fn native_dialog(&self) -> Option<BlurLease> {
        let lease = self.acquire(BlurReason::NativeDialog);
        (!self.0.exiting.load(SeqCst) && !self.session_ended()).then_some(lease)
    }

    // Unlike a user exit, a committed session end cannot be vetoed by an
    // existing modal lease or rolled back when that lease is released.
    #[cfg(windows)]
    pub(crate) fn end_session(&self) -> bool {
        !self.0.session_ended.swap(true, SeqCst)
    }

    pub(crate) fn session_ended(&self) -> bool {
        self.0.session_ended.load(SeqCst)
    }

    #[cfg(windows)]
    pub(crate) fn begin_exit(&self) -> bool {
        self.0.exiting.store(true, SeqCst);
        if self.holds(BlurReason::NativeDialog) {
            self.0.exiting.store(false, SeqCst);
            return false;
        }
        true
    }

    pub fn holds(&self, reason: BlurReason) -> bool {
        self.0.view.load(SeqCst) & (1 << reason as usize) != 0
            || self.0.counts[reason as usize].load(SeqCst) != 0
    }

    pub fn suppressed(&self) -> bool {
        self.0.view.load(SeqCst) & !HIDDEN != 0
            || self.0.counts.iter().any(|count| count.load(SeqCst) != 0)
    }

    pub(crate) fn revision(&self) -> u64 {
        self.0.revision.load(SeqCst)
    }

    fn advance(&self) {
        self.0.revision.fetch_add(1, SeqCst);
    }

    pub(crate) fn sync(&self, slot: &mut Option<BlurLease>, reason: BlurReason, active: bool) {
        if active {
            if slot.is_none() {
                *slot = Some(self.acquire(reason));
            }
        } else {
            *slot = None;
        }
    }
}

impl Drop for BlurLease {
    fn drop(&mut self) {
        let count = &self.leases.0.counts[self.reason as usize];
        count.fetch_sub(1, SeqCst);
        self.leases.advance();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_hide_clears_only_the_view_and_rejects_hidden_focus() {
        let panel = PanelLifecycle::default();
        let mut window = crate::FocusGuardController::with_blur_leases(panel.clone());
        window.show();
        let login = panel.acquire(BlurReason::Login);
        panel.publish_focus(1, [true; 5]);
        assert!(panel.focus().remote_open);
        window.hide();
        panel.publish_focus(2, [true; 5]);
        assert!(!panel.focus().remote_open);
        assert!(window.is_protected());
        drop(login);
        window.show();
        assert!(!window.is_protected());
        assert_eq!(panel.focus().revision, 2);
    }

    #[test]
    fn blur_leases_stack_by_reason_and_by_owner() {
        let leases = BlurLeases::default();
        let remote = leases.acquire(BlurReason::Remote);
        let switch = leases.acquire(BlurReason::Switch);
        let other_switch = leases.acquire(BlurReason::Switch);
        drop(switch);
        assert!(leases.holds(BlurReason::Switch));
        drop(other_switch);
        assert!(!leases.holds(BlurReason::Switch));
        assert!(leases.suppressed());
        drop(remote);
        assert!(!leases.suppressed());
    }

    #[test]
    fn blur_lease_releases_after_error_and_unwind() {
        let leases = BlurLeases::default();
        let error = (|| -> Result<(), ()> {
            let _dialog = leases.acquire(BlurReason::NativeDialog);
            Err(())?;
            Ok(())
        })();
        assert!(error.is_err());
        assert!(!leases.suppressed());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _switch = leases.acquire(BlurReason::Switch);
            panic!("aborted switch");
        }));
        assert!(result.is_err());
        assert!(!leases.suppressed());
    }
}
