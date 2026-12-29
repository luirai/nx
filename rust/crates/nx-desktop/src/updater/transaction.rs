//! One commit point. Neither an ACK nor the last journal phase commits a build.
use super::*;
use install::{active, file_id, load, persist, private_write, require, ACTIVE, JOURNAL};
use serde::{Deserialize, Serialize};
use std::io::Write;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Entry {
    Run(String),
    Uninstall(String),
    OwnedField {
        name: String,
        location: Value,
        command: Value,
        updated: Value,
    },
    Link(PathBuf),
    Once(String),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Value {
    pub kind: u32,
    pub data: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Change {
    pub key: Entry,
    pub before: Option<Value>,
    pub after: Value,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    Prepared,
    Arm,
    Armed,
    Stage,
    Staged,
    Publish,
    Published,
    WriteEntry,
    Written,
    Health,
    HealthTimeout,
    Healthy,
    Commit,
    Committed,
    Retire,
    Retired,
    UndoEntry,
    Undone,
    Restore,
    Restored,
    Restart,
    RolledBack,
    Disarm,
    Done,
    RecoveryNeeded,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Journal {
    pub old: InstallIdentity,
    pub next: InstallIdentity,
    pub challenge: String,
    pub phase: Phase,
    entries: Vec<Change>,
    touched: usize,
    undo_failed: bool,
    #[serde(default)]
    restart_attempts: u8,
    staged: Option<[u64; 2]>,
    original: [u64; 2],
}
impl Journal {
    pub fn read(root: &Path) -> Result<Self> {
        let j: Self = load(&root.join(JOURNAL))?;
        j.old.check(root)?;
        j.next.check(root)?;
        require(
            j.old.install_id == j.next.install_id
                && j.next.transaction != j.old.transaction
                && j.next.build.compare(&j.old.build)?.is_gt()
                && valid_token(&j.challenge)
                && j.touched <= j.entries.len()
                && j.entries.len() <= 512
                && (j.old.name == j.next.name || !j.old.name.eq_ignore_ascii_case(&j.next.name)),
        )?;
        Ok(j)
    }
    fn rescue(&self, root: &Path) -> PathBuf {
        root.join(".nx-update")
            .join(format!("rescue-{}.exe", self.next.transaction))
    }
    fn temp(&self, root: &Path) -> PathBuf {
        root.join(format!(".nx-{}.tmp", self.next.transaction))
    }
    fn once(&self, root: &Path) -> Result<Change> {
        let command = format!(
            "\"{}\" --nx-recover {}",
            self.rescue(root).display(),
            self.next.transaction
        );
        require(command.encode_utf16().count() < 260)?;
        Ok(Change {
            key: Entry::Once(format!("!nx-{}", self.next.transaction)),
            before: None,
            after: Value {
                kind: 1,
                data: command,
            },
        })
    }
    fn step(&mut self, root: &Path, phase: Phase) -> Result<()> {
        self.phase = phase;
        persist(&root.join(JOURNAL), self)?;
        #[cfg(test)]
        fault();
        Ok(())
    }
    fn committed(&self, root: &Path) -> Result<bool> {
        let current = active(root)?;
        require(current == self.old || current == self.next)?;
        Ok(current == self.next)
    }
}

pub(super) trait Desktop {
    fn check_security(&self, path: &Path) -> Result<()>;
    fn read(&self, key: &Entry) -> Result<Option<Value>>;
    fn compare_write(&mut self, change: &Change, undo: bool) -> Result<()>;
    fn probe(&mut self, root: &Path, j: &Journal) -> Result<()>;
    fn alive(&mut self) -> Result<()>;
    fn stop(&mut self) -> Result<()>;
    fn restart(&mut self, root: &Path, j: &Journal) -> Result<()>;
}

fn update_entry(d: &mut impl Desktop, c: &Change, undo: bool) -> Result<()> {
    let after = Some(c.after.clone());
    let (expected, wanted) = if undo {
        (&after, &c.before)
    } else {
        (&c.before, &after)
    };
    let observed = d.read(&c.key)?;
    if &observed != expected {
        // A user edit or an already undone entry always wins during compensation.
        return if undo && &observed == wanted {
            Ok(())
        } else {
            Err(err("system entry changed"))
        };
    }
    d.compare_write(c, undo)?;
    #[cfg(test)]
    fault();
    require(&d.read(&c.key)? == wanted)
}

pub(super) fn preflight(exe: &Path, old: &InstallIdentity, name: &str, new: &Image) -> Result<()> {
    let root = exe.parent().unwrap();
    require(old.verify(root)? == exe && v2::basename(name))?;
    if old.name != name {
        require(!name.eq_ignore_ascii_case(&old.name) && !safe(&root.join(name))?.try_exists()?)?;
    }
    if safe(&root.join(JOURNAL))?.try_exists()? {
        return Err(err("pending recovery or cold start validation"));
    }
    require(!blocked(root, &new.hash)?)?;
    #[cfg(windows)]
    windows::space(
        root,
        (old.image.size + new.size) as u64 * 2 + 32 * 1024 * 1024,
    )?;
    Ok(())
}
pub(super) fn blocked(root: &Path, hash: &str) -> Result<bool> {
    let path = safe(&root.join(".nx-update/rejected.json"))?;
    Ok(path.try_exists()? && load::<String>(&path)? == hash)
}

// An uninstall may remove only recognized state, never an arbitrary directory
// with a matching name. The backup must still match this install's journal.
pub(crate) fn uninstall_files(exe: &Path) -> Result<Vec<PathBuf>> {
    let root = exe.parent().ok_or_else(|| err("missing root"))?;
    let mut paths = Vec::new();
    let journal = safe(&root.join(JOURNAL))?;
    if journal.try_exists()? {
        let j = Journal::read(root)?;
        require(j.phase == Phase::Done)?;
        j.committed(root)?;
        let rescue = safe(&j.rescue(root))?;
        if rescue.try_exists()? {
            j.old.image.load(&rescue)?;
            paths.push(rescue);
        }
        paths.push(journal);
    }
    if safe(&root.join(ACTIVE))?.try_exists()? {
        require(active(root)?.verify(root)? == exe)?;
        paths.push(root.join(ACTIVE));
        paths.push(root.join(".nx-update/rejected.json"));
    }
    paths.push(root.join(".nx-update/stable-windows-x86_64.json"));
    for path in &paths {
        require(!safe(path)?.try_exists()? || path.is_file())?
    }
    Ok(paths)
}

pub(super) fn verify_plan(t: &Transaction, plan: &Json, raw: &[u8]) -> Result<Journal> {
    let root = t.executable.parent().unwrap();
    let old: InstallIdentity = serde_json::from_str(&text(plan, "installation")?)?;
    require(
        old == active(root)? && old.build == v2::ReleaseIdentity::local() && old.image == t.old,
    )?;
    let bytes = t.candidate()?;
    let (name, build) = v2::revalidate(&t.executable, raw, &t.new, &t.target, &bytes)?;
    let challenge = text(plan, "challenge")?;
    require(
        name == text(plan, "target_name")?
            && build == serde_json::from_str(&text(plan, "build")?)?
            && valid_token(&challenge),
    )?;
    preflight(&t.executable, &old, &name, &t.new)?;
    let next = InstallIdentity {
        name,
        build,
        image: t.new.clone(),
        transaction: text(plan, "token")?,
        ..old.clone()
    };
    next.check(root)?;
    let journal = Journal {
        old,
        next,
        challenge,
        phase: Phase::Prepared,
        entries: vec![],
        touched: 0,
        undo_failed: false,
        restart_attempts: 0,
        staged: None,
        original: file_id(&t.executable)?,
    };
    // Reject an overlong RunOnce command before asking the parent to quit.
    journal.once(root)?;
    Ok(journal)
}

fn create(path: &Path, bytes: &[u8], image: &Image) -> Result<[u64; 2]> {
    let mut file = File::create_new(safe(path)?)?;
    atomic::checked_metadata(&file).map_err(|e| err(e.to_string()))?;
    let id = file_id(path)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written {
        if file_id(path).ok() == Some(id) {
            let _ = fs::remove_file(path);
        }
        return Err(error);
    }
    image.load(path)?;
    require(file_id(path)? == id)?;
    Ok(id)
}

fn publish(source: &Path, dest: &Path, overwrite: bool) -> Result<()> {
    let source = safe(source)?;
    let dest = safe(dest)?;
    #[cfg(windows)]
    windows::publish(&source, &dest, overwrite)?;
    #[cfg(not(windows))]
    if overwrite {
        fs::rename(source, dest)?
    } else {
        fs::hard_link(&source, &dest)?;
        fs::remove_file(source)?
    }
    #[cfg(test)]
    fault();
    Ok(())
}

fn forward(
    root: &Path,
    j: &mut Journal,
    bytes: &[u8],
    verify: impl FnOnce(&Path) -> Result<()>,
    d: &mut impl Desktop,
) -> Result<()> {
    let old = root.join(&j.old.name);
    let dest = root.join(&j.next.name);
    let staged = j.temp(root);
    j.step(root, Phase::Arm)?;
    update_entry(d, &j.once(root)?, false)?;
    j.step(root, Phase::Armed)?;
    j.step(root, Phase::Stage)?;
    j.staged = Some(create(&staged, bytes, &j.next.image)?);
    d.check_security(&staged)?;
    verify(&staged)?;
    j.step(root, Phase::Staged)?;
    j.step(root, Phase::Publish)?;
    j.old.verify(root)?;
    require(file_id(&old)? == j.original && Some(file_id(&staged)?) == j.staged)?;
    publish(&staged, &dest, old == dest)?;
    require(Some(file_id(&dest)?) == j.staged)?;
    d.check_security(&dest)?;
    j.next.verify(root)?;
    j.step(root, Phase::Published)?;
    for i in 0..j.entries.len() {
        j.touched = i + 1;
        j.step(root, Phase::WriteEntry)?;
        update_entry(d, &j.entries[i], false)?;
        j.step(root, Phase::Written)?;
    }
    j.step(root, Phase::Health)?;
    if let Err(error) = d.probe(root, j) {
        if error.kind() == std::io::ErrorKind::TimedOut {
            j.step(root, Phase::HealthTimeout)?;
        }
        return Err(error);
    }
    j.step(root, Phase::Healthy)?;
    j.next.verify(root)?;
    j.step(root, Phase::Commit)?;
    for c in &j.entries {
        require(d.read(&c.key)?.as_ref() == Some(&c.after))?
    }
    require(!j.committed(root)?)?;
    d.check_security(&dest)?;
    if let Err(error) = d.alive() {
        if error.kind() == std::io::ErrorKind::TimedOut {
            j.step(root, Phase::HealthTimeout)?;
        }
        return Err(error);
    }
    persist(&root.join(ACTIVE), &j.next)?;
    #[cfg(test)]
    fault();
    j.step(root, Phase::Committed)
}

fn remove_verified(path: &Path, image: &Image) -> Result<()> {
    if safe(path)?.try_exists()? {
        image.load(path)?;
        fs::remove_file(path)?;
    }
    Ok(())
}

fn restored(root: &Path, j: &Journal, d: &impl Desktop) -> Result<()> {
    require(j.touched == 0 && !j.undo_failed)?;
    let exe = j.old.verify(root)?;
    d.check_security(&exe)?;
    for change in &j.entries {
        require(d.read(&change.key)? == change.before)?;
    }
    Ok(())
}

// One bounded launch per invocation. A timeout consumes that attempt, never
// the right to try again after the user starts the verified installation.
fn restart_restored(root: &Path, j: &mut Journal, d: &mut impl Desktop) -> Result<()> {
    restored(root, j, d)?;
    j.restart_attempts = j.restart_attempts.saturating_add(1);
    j.step(root, Phase::Restart)?;
    d.restart(root, j)?;
    j.step(root, Phase::RolledBack)
}

fn settle(root: &Path, j: &mut Journal, d: &mut impl Desktop) -> Result<Outcome> {
    let installed = j.committed(root)?;
    let old = root.join(&j.old.name);
    let new = root.join(&j.next.name);
    let backup = j.rescue(root);
    let once = j.once(root)?;
    if installed {
        j.next.verify(root)?;
        j.step(root, Phase::Retire)?;
        if old != new && safe(&old)?.try_exists()? {
            require(file_id(&old)? == j.original)?;
            remove_verified(&old, &j.old.image)?;
        }
        j.step(root, Phase::Retired)?;
    } else if j.phase == Phase::Restart {
        // No more compensation is owed. Never overwrite a file or entry that
        // changed between launch attempts.
        restart_restored(root, j, d)?;
    } else if !matches!(j.phase, Phase::RolledBack | Phase::Disarm | Phase::Done) {
        d.stop()?;
        // The rejection decision precedes the first undo step. Replaying
        // compensation after a timeout must not change that decision.
        if !matches!(
            j.phase,
            Phase::HealthTimeout
                | Phase::UndoEntry
                | Phase::Undone
                | Phase::Restore
                | Phase::Restored
        ) {
            persist(&root.join(".nx-update/rejected.json"), &j.next.image.hash)?;
        }
        while j.touched > 0 {
            j.step(root, Phase::UndoEntry)?;
            update_entry(d, &j.entries[j.touched - 1], true)?;
            j.touched -= 1;
            j.step(root, Phase::Undone)?;
        }
        j.step(root, Phase::Restore)?;
        let bytes = j.old.image.load(&backup)?;
        if old != new && safe(&new)?.try_exists()? && Some(file_id(&new)?) == j.staged {
            fs::remove_file(&new)?;
        }
        if j.old.verify(root).is_err() {
            let exists = safe(&old)?.try_exists()?;
            if exists {
                require(old == new && Some(file_id(&old)?) == j.staged)?;
            }
            let temp = root.join(format!(".nx-restore-{}.tmp", j.next.transaction));
            // A crash can leave a short write at either token-scoped scratch path.
            if safe(&temp)?.try_exists()? {
                fs::remove_file(&temp)?;
            }
            create(&temp, &bytes, &j.old.image)?;
            d.check_security(&temp)?;
            publish(&temp, &old, exists)?;
        }
        j.old.verify(root)?;
        let temp = j.temp(root);
        if safe(&temp)?.try_exists()? && j.staged.is_none_or(|id| file_id(&temp).ok() == Some(id)) {
            fs::remove_file(&temp)?;
        }
        j.step(root, Phase::Restored)?;
        restart_restored(root, j, d)?;
    }
    health::discard(root, j)?;
    j.step(root, Phase::Disarm)?;
    update_entry(d, &once, true)?;
    j.step(root, Phase::Done)?;
    Ok(if installed {
        Outcome::Installed
    } else {
        Outcome::RolledBack
    })
}

fn finish(root: &Path, j: &mut Journal, d: &mut impl Desktop) -> Result<Outcome> {
    match settle(root, j, d) {
        Ok(result) => Ok(result),
        Err(_) if j.committed(root)? => Ok(Outcome::Installed), // Retry only cleanup.
        Err(e)
            if j.phase == Phase::Restart
                && e.kind() == std::io::ErrorKind::TimedOut
                && restored(root, j, d).is_ok() =>
        {
            // Keep the persisted Restart marker. Startup invokes the locked rescue helper.
            Ok(Outcome::RestartPending)
        }
        Err(_) => {
            j.step(root, Phase::RecoveryNeeded)?;
            Ok(Outcome::RecoveryNeeded)
        }
    }
}

#[cfg(windows)]
pub(super) fn apply(t: &Transaction, raw: &[u8], mut j: Journal) -> Result<Outcome> {
    let root = t.executable.parent().unwrap();
    let mut d = windows::System::default();
    let result = (|| {
        preflight(&t.executable, &j.old, &j.next.name, &j.next.image)?;
        let bytes = t.candidate()?;
        j.entries = windows::changes(root, &j.old, &j.next)?;
        require(j.entries.len() <= 512)?;
        let backup = j.rescue(root);
        require(!safe(&backup)?.try_exists()?)?;
        private_write(&backup, &t.old.load(&t.executable)?)?;
        t.old.load(&backup)?;
        windows::security(&backup)?;
        j.step(root, Phase::Prepared)?;
        forward(
            root,
            &mut j,
            &bytes,
            |path| {
                v2::revalidate(&t.executable, raw, &t.new, &t.target, &t.new.load(path)?)?;
                Ok(())
            },
            &mut d,
        )
    })();
    if result.is_err() && !root.join(JOURNAL).try_exists()? {
        match j.old.verify(root).and_then(|_| d.restart(root, &j)) {
            Ok(()) => {}
            Err(e)
                if e.kind() == std::io::ErrorKind::TimedOut && restored(root, &j, &d).is_ok() =>
            {
                // Nothing was published or armed. The original launch path is intact.
                return Ok(Outcome::RestartPending);
            }
            Err(_) => {
                j.step(root, Phase::RecoveryNeeded)?;
                return Ok(Outcome::RecoveryNeeded);
            }
        }
        let _ = remove_verified(&j.rescue(root), &j.old.image);
        let _ = maintenance::clean_batch(&t.batch, false);
        return Ok(Outcome::RolledBack);
    }
    let outcome = finish(root, &mut j, &mut d)?;
    if matches!(outcome, Outcome::Installed | Outcome::RolledBack) {
        let _ = maintenance::clean_batch(&t.batch, false);
    }
    Ok(outcome)
}

#[cfg(windows)]
fn wait_lock(root: &Path) -> Result<InstallLock> {
    let deadline = Instant::now() + EXIT_TIMEOUT;
    loop {
        match lock(root) {
            Ok(f) => return Ok(f),
            Err(e) if Instant::now() >= deadline => return Err(e),
            _ => std::thread::sleep(POLL),
        }
    }
}

#[cfg(windows)]
pub fn recover(worker: &Path, token: &str) -> Result<()> {
    let worker = safe(worker)?;
    let root = worker
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| err("missing root"))?;
    let _guard = wait_lock(root)?;
    let mut j = Journal::read(root)?;
    require(
        j.next.transaction == token
            && worker == j.rescue(root)
            && j.old.build == v2::ReleaseIdentity::local(),
    )?;
    j.old.image.load(&worker)?;
    require(j.phase != Phase::RecoveryNeeded)?;
    if j.phase == Phase::Done {
        return Ok(());
    }
    let mut d = windows::System::default();
    let committed = j.committed(root)?;
    let result = finish(root, &mut j, &mut d)?;
    require(matches!(result, Outcome::Installed | Outcome::RolledBack))?;
    if committed {
        let exe = j.next.verify(root)?;
        windows::security(&exe)?;
        Command::new(exe)
            .arg("--home")
            .arg(root)
            .current_dir(root)
            .spawn()?;
    }
    Ok(())
}

// false means the recovery helper owns the next launch. Do not open the store.
#[cfg(windows)]
pub fn startup(exe: &Path) -> Result<bool> {
    let exe = safe(exe)?;
    let root = exe.parent().ok_or_else(|| err("missing root"))?;
    require(
        !root
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(".nx-update")),
    )?;
    if exe.file_name().is_some_and(|n| {
        n.eq_ignore_ascii_case("helper.exe") || n.eq_ignore_ascii_case("candidate.exe")
    }) && root.parent().is_some_and(|p| p.ends_with("_wip/update"))
    {
        return Err(err("maintenance image"));
    }
    if !safe(&root.join(".nx-update"))?.try_exists()? {
        return Ok(true);
    }
    let _guard = wait_lock(root)?;
    if root.join(JOURNAL).try_exists()? {
        let mut j = Journal::read(root)?;
        require(j.phase != Phase::RecoveryNeeded)?;
        if j.phase != Phase::Done {
            if j.committed(root)? {
                // Cleanup can be retried here. Re-launching a helper on every
                // failed retirement would create an infinite restart loop.
                require(j.next.verify(root)? == exe)?;
                let _ = settle(root, &mut j, &mut windows::System::default());
            } else {
                let rescue = j.rescue(root);
                j.old.image.load(&rescue)?;
                windows::security(&rescue)?;
                Command::new(rescue)
                    .arg("--nx-recover")
                    .arg(&j.next.transaction)
                    .current_dir(root)
                    .spawn()?;
                return Ok(false);
            }
        }
    }
    if root.join(ACTIVE).try_exists()? {
        let id = active(root)?;
        require(id.verify(root)? == exe && id.build == v2::ReleaseIdentity::local())?;
    }
    Ok(true)
}

#[cfg(windows)]
pub fn cold_ready(exe: &Path) -> Result<()> {
    let root = exe.parent().ok_or_else(|| err("missing root"))?;
    if !safe(&root.join(JOURNAL))?.try_exists()? {
        return Ok(());
    }
    let _guard = lock(root)?;
    let j = Journal::read(root)?;
    require(j.phase == Phase::Done && active(root)?.verify(root)? == exe)?;
    remove_verified(&j.rescue(root), &j.old.image)?;
    fs::remove_file(safe(&root.join(JOURNAL))?)
}

#[cfg(not(windows))]
pub fn startup(_: &Path) -> Result<bool> {
    Ok(true)
}
#[cfg(not(windows))]
pub fn cold_ready(_: &Path) -> Result<()> {
    Ok(())
}
#[cfg(not(windows))]
pub fn recover(_: &Path, _: &str) -> Result<()> {
    Err(err("Windows only"))
}
#[cfg(not(windows))]
pub(super) fn apply(_: &Transaction, _: &[u8], _: Journal) -> Result<Outcome> {
    Err(err("Windows only"))
}

#[cfg(test)]
fn fault() {
    tests::checkpoint()
}
#[cfg(test)]
mod tests;
