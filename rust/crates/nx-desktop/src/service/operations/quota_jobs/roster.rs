//! Invalidate the local scheduling roster only. Transport, identity checks,
//! UI requests and the network refresh cadence are not cached here.
use super::*;
use crate::service::auto_limit::db_watch::changes::DirectoryChanges;

const RECONCILE_MS: u64 = 30_000;
const RETRY_MS: u64 = 250;
const RESUBSCRIBE_MS: u64 = 5_000;

struct Sources {
    store: Store,
    accounts: DirectoryChanges,
    login: DirectoryChanges,
}

impl Sources {
    fn attach(store: &Store) -> std::io::Result<Self> {
        Ok(Self {
            store: store.clone(),
            accounts: DirectoryChanges::open(store.root(), true)?,
            login: DirectoryChanges::open(store.codex_home(), false)?,
        })
    }

    fn changed(&mut self) -> std::io::Result<(bool, bool)> {
        // Drain both even when the first subscription has already fired.
        let accounts = self.accounts.changed(account_file)?;
        let login = self
            .login
            .changed(|name, _| name.eq_ignore_ascii_case("auth.json"))?;
        Ok((accounts, login))
    }
}

fn account_file(name: &str, action: u32) -> bool {
    // FILE_ACTION_MODIFIED on a parent also fires when unrelated logs or
    // temporary files appear. Keep parent creation, renames and deletion.
    const MODIFIED: u32 = 3;
    name.eq_ignore_ascii_case("accounts.txt")
        || (action != MODIFIED
            && (name.eq_ignore_ascii_case("_data") || name.eq_ignore_ascii_case("snapshots")))
        || name.eq_ignore_ascii_case(r"_data\state.json")
        || name.split_once('\\').is_some_and(|(dir, file)| {
            dir.eq_ignore_ascii_case("snapshots")
                && !file.contains('\\')
                && file
                    .rsplit_once('.')
                    .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("json"))
        })
}

#[derive(Default)]
pub(super) struct Roster {
    sources: Option<Sources>,
    revision: Option<u64>,
    unix_due: Option<i64>,
    reconcile_at: u64,
    retry_at: Option<u64>,
    pub(super) accounts_unreadable: bool,
    reattach_at: u64,
    #[cfg(test)]
    pub(super) builds: usize,
}

impl Roster {
    // Subscribe before the first read. Periodically rebind by path in case a
    // parent was moved underneath the handle. If notifications are unavailable
    // retry at the old cadence until both subscriptions are healthy.
    pub(super) fn arm(&mut self, store: &Store, now: u64) -> u64 {
        if now >= self.reconcile_at || self.sources.as_ref().is_some_and(|s| &s.store != store) {
            if self.sources.is_some() || now >= self.reattach_at {
                self.sources = Sources::attach(store).ok();
                self.reattach_at = now.saturating_add(RESUBSCRIBE_MS);
            }
            // Keep the old fallback latency without churning handles four
            // times a second if an external directory remains unavailable.
            let delay = if self.sources.is_some() {
                RECONCILE_MS
            } else {
                RETRY_MS
            };
            self.reconcile_at = now.saturating_add(delay);
        }
        self.reconcile_at
    }

    pub(super) fn changed(&mut self, store: &Store, revision: u64, now: u64, unix: i64) -> bool {
        let mut changed = false;
        if let Some(sources) = &mut self.sources {
            match sources.changed() {
                Ok((accounts, login)) if accounts || login => {
                    // A writer can still have the file locked. Recheck once,
                    // coalescing the tail of an atomic replacement or burst.
                    // The first event runs immediately. During a burst keep
                    // the existing deadline, so writers cannot starve a check.
                    // Never postpone a new login behind a snapshot burst.
                    changed = login;
                    if self.retry_at.is_none_or(|due| now >= due) {
                        self.retry_at = Some(now.saturating_add(RETRY_MS));
                        changed = true;
                    }
                }
                Ok(_) => changed = &sources.store != store,
                Err(_) => {
                    self.sources = None;
                    self.reconcile_at = 0;
                    changed = true;
                }
            }
        }
        if self.retry_at.is_some_and(|due| now >= due) {
            self.retry_at = None;
            changed = true;
        }
        changed
            || self.revision.is_some_and(|v| v != revision)
            || self.unix_due.is_some_and(|due| unix >= due)
    }

    pub(super) fn retry(&mut self, now: u64) {
        let due = now.saturating_add(RETRY_MS);
        self.retry_at = Some(self.retry_at.map_or(due, |old| old.min(due)));
    }

    pub(super) fn defer_accounts(&mut self, revision: u64, now: u64) {
        self.accounts_unreadable = true;
        self.revision = Some(revision);
        self.unix_due = None;
        self.retry(now);
    }

    pub(super) fn built(&mut self, accounts: &Json, revision: u64, unix: i64) {
        self.accounts_unreadable = false;
        #[cfg(test)]
        {
            self.builds += 1;
        }
        self.revision = Some(revision);
        self.unix_due = next_boundary(accounts, unix);
    }
}

// Match AccountQuota::fresh_windows and relay_ineligible on the integer
// wall clock. Freshness includes both endpoints. Expiry and retry do not.
fn next_boundary(accounts: &Json, unix: i64) -> Option<i64> {
    let mut next = None;
    let mut consider = |time: f64| {
        if time.is_finite() && time > unix as f64 && time < i64::MAX as f64 {
            let at = time.ceil() as i64;
            next = Some(next.map_or(at, |old: i64| old.min(at)));
        }
    };
    for row in accounts.as_array().unwrap_or_default() {
        if let Some(stamp) = row.number_at("fetched_at") {
            consider(stamp - 60.0);
            consider((stamp + 600.0).floor() + 1.0);
        }
        if let Some(retry) = row.number_at("retry_at") {
            consider(retry);
        }
        for window in row
            .get("windows")
            .and_then(Json::as_array)
            .unwrap_or_default()
        {
            if let Some(reset) = window.number_at("resets_at") {
                consider(reset);
            }
        }
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranking_clock_tracks_each_inclusive_and_exclusive_boundary() {
        let accounts = Json::Array(vec![Json::object([
            ("fetched_at", Json::Float(200.5)),
            ("retry_at", Json::Float(260.1)),
            (
                "windows",
                Json::Array(vec![Json::object([("resets_at", 300.into())])]),
            ),
        ])]);
        for (now, due) in [(140, 141), (141, 261), (261, 300), (300, 801)] {
            assert_eq!(next_boundary(&accounts, now), Some(due));
        }
        assert_eq!(next_boundary(&accounts, 801), None);
    }

    #[test]
    fn unavailable_directory_keeps_the_previous_cadence_until_rebound() {
        let root = std::env::temp_dir().join(format!("nx-rebind-{}", std::process::id()));
        let store = Store::new(root.join("fixture"), root.join("login")).unwrap();
        let mut roster = Roster::default();
        assert_eq!(roster.arm(&store, 0), RETRY_MS);
        std::fs::create_dir_all(store.root()).unwrap();
        std::fs::create_dir_all(store.codex_home()).unwrap();
        assert_eq!(roster.arm(&store, RETRY_MS), 2 * RETRY_MS);
        assert_eq!(
            roster.arm(&store, RESUBSCRIBE_MS),
            RESUBSCRIBE_MS + RECONCILE_MS
        );
        drop(roster);
        std::fs::remove_dir(store.codex_home()).unwrap();
        std::fs::remove_dir(store.root()).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
