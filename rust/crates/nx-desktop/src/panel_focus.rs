use std::sync::{
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst},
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
    counts: [AtomicUsize; BlurReason::Update as usize + 1],
    revision: AtomicU64,
    exiting: AtomicBool,
    session_ended: AtomicBool,
}

/// The STA checks these counters without waiting for the service or taking a lock.
#[derive(Clone, Default)]
pub struct BlurLeases(Arc<State>);

#[must_use]
pub struct BlurLease {
    leases: BlurLeases,
    reason: BlurReason,
}

impl BlurLeases {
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
        self.0.counts[reason as usize].load(SeqCst) != 0
    }

    pub fn suppressed(&self) -> bool {
        self.0.counts.iter().any(|count| count.load(SeqCst) != 0)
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
