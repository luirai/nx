use super::*;
use std::cell::Cell;
use v2::ReleaseIdentity;

thread_local! {static BREAK:Cell<usize>=const{Cell::new(usize::MAX)};}
pub(super) fn checkpoint() {
    let left = BREAK.get();
    if left == 0 {
        BREAK.set(usize::MAX);
        std::panic::resume_unwind(Box::new("simulated power loss"))
    }
    BREAK.set(left - 1);
}
fn text_value(value: &str) -> Value {
    Value {
        kind: 1,
        data: value.into(),
    }
}
#[derive(Default)]
struct Fake {
    run: Option<Value>,
    once: Option<Value>,
    fail: bool,
    early_exit: bool,
    probe_timeout: bool,
    denied: bool,
    stop_failed: bool,
    edit: bool,
    timeout: bool,
    restarts: usize,
    stops: usize,
}
impl Desktop for Fake {
    fn check_security(&self, path: &Path) -> Result<()> {
        require(path.is_file())
    }
    fn read(&self, key: &Entry) -> Result<Option<Value>> {
        Ok(if matches!(key, Entry::Once(_)) {
            self.once.clone()
        } else {
            self.run.clone()
        })
    }
    fn compare_write(&mut self, c: &Change, undo: bool) -> Result<()> {
        let item = match c.key {
            Entry::Once(_) => &mut self.once,
            _ if self.denied => return Err(err("registry denied")),
            _ => &mut self.run,
        };
        *item = if undo {
            c.before.clone()
        } else {
            Some(c.after.clone())
        };
        Ok(())
    }
    fn probe(&mut self, _: &Path, _: &Journal) -> Result<()> {
        if self.edit {
            self.run = Some(text_value("user edit"))
        }
        if self.probe_timeout {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        require(!self.fail)
    }
    fn alive(&mut self) -> Result<()> {
        require(!self.early_exit)
    }
    fn stop(&mut self) -> Result<()> {
        self.stops += 1;
        require(!self.stop_failed)
    }
    fn restart(&mut self, root: &Path, j: &Journal) -> Result<()> {
        j.old.verify(root)?;
        self.restarts += 1;
        if self.timeout {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}
fn image(n: u8) -> Vec<u8> {
    let mut bytes = vec![n; 1024];
    bytes[..2].copy_from_slice(b"MZ");
    bytes
}

#[cfg(windows)]
#[test]
fn cache_zone_never_reaches_the_new_file_or_replacement() {
    let fixture = Fixture::new();
    let root = &fixture.root;
    let cached = root.join("candidate.exe");
    let stream = format!("{}:Zone.Identifier", cached.display());
    let payload = image(2);
    let descriptor = Image::measure(&payload);
    fs::write(&cached, &payload).unwrap();
    fs::write(&stream, b"[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
    assert!(windows::no_zone(&cached).is_err());
    let transaction = Transaction {
        executable: root.join(NAME),
        batch: root.clone(),
        old: Image::measure(&image(1)),
        new: descriptor.clone(),
        current: "0.0.1".into(),
        target: "0.1.0".into(),
    };
    assert!(transaction.candidate().is_err());
    let destination = root.join("nx.exe");
    for overwrite in [false, true] {
        let staged = root.join("staged.tmp");
        create(&staged, &descriptor.load(&cached).unwrap(), &descriptor).unwrap();
        windows::no_zone(&staged).unwrap();
        publish(&staged, &destination, overwrite).unwrap();
        windows::no_zone(&destination).unwrap();
        descriptor.load(&destination).unwrap();
        assert_eq!(
            fs::read(&stream).unwrap(),
            b"[ZoneTransfer]\r\nZoneId=3\r\n"
        );
    }
}
fn identity(version: &str, epoch: u64, build: u64) -> ReleaseIdentity {
    ReleaseIdentity {
        display_version: version.into(),
        release_epoch: epoch,
        build_number: build,
    }
}
struct Fixture {
    root: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("更新 测试 {}", random_token().unwrap()));
        fs::create_dir(&root).unwrap();
        for name in ["_data", "snapshots"] {
            fs::create_dir(root.join(name)).unwrap();
            fs::write(root.join(name).join("proof"), b"keep").unwrap();
        }
        fs::write(root.join("accounts.txt"), b"keep").unwrap();
        fs::write(root.join(NAME), image(1)).unwrap();
        let old = InstallIdentity {
            product_id: install::PRODUCT.into(),
            install_id: random_token().unwrap(),
            root_id: file_id(&root).unwrap(),
            name: NAME.into(),
            build: identity("2.4.6", 1, 246),
            image: Image::measure(&image(1)),
            transaction: random_token().unwrap(),
        };
        persist(&root.join(ACTIVE), &old).unwrap();
        Self { root }
    }
    fn prepare(&self, name: &str, ver: ReleaseIdentity, n: u8) -> (Journal, Fake) {
        let root = &self.root;
        let old = active(root).unwrap();
        let target = InstallIdentity {
            build: ver,
            image: Image::measure(&image(n)),
            transaction: random_token().unwrap(),
            name: name.into(),
            ..old.clone()
        };
        let before = Some(text_value("original"));
        let j = Journal {
            original: file_id(&root.join(&old.name)).unwrap(),
            old,
            next: target,
            challenge: random_token().unwrap(),
            phase: Phase::Prepared,
            entries: vec![Change {
                key: Entry::Run("ChatGPTnx".into()),
                before: before.clone(),
                after: text_value("updated"),
            }],
            touched: 0,
            undo_failed: false,
            restart_attempts: 0,
            staged: None,
        };
        private_write(&j.rescue(root), &fs::read(root.join(&j.old.name)).unwrap()).unwrap();
        (
            j,
            Fake {
                run: before,
                ..Default::default()
            },
        )
    }
    fn verify(&self, d: &Fake, j: &Journal) {
        let root = &self.root;
        let committed = j.committed(root).unwrap();
        let expected = if committed { &j.next } else { &j.old };
        assert_eq!(
            installed_path(root).unwrap(),
            expected.verify(root).unwrap()
        );
        assert!(d.once.is_none());
        assert_eq!(
            d.run,
            Some(text_value(if d.edit {
                "user edit"
            } else if committed {
                "updated"
            } else {
                "original"
            }))
        );
        assert_eq!(
            fs::read_dir(root)
                .unwrap()
                .flatten()
                .filter(|p| p.path().extension().is_some_and(|s| s == "exe"))
                .count(),
            1
        );
        for path in ["_data/proof", "snapshots/proof", "accounts.txt"] {
            assert_eq!(fs::read(root.join(path)).unwrap(), b"keep");
        }
    }
}

#[test]
fn b1_three_timeouts_do_not_bar_a_healthy_fourth_launch() {
    let f = Fixture::new();
    let root = &f.root;
    let (mut j, mut d) = f.prepare("nx.exe", identity("0.1.0", 2, 1), 2);
    d.fail = true;
    assert!(forward(root, &mut j, &image(2), |_| Ok(()), &mut d).is_err());
    d.timeout = true;
    for attempt in 1..=3 {
        assert_eq!(
            finish(root, &mut j, &mut d).unwrap(),
            Outcome::RestartPending
        );
        j = Journal::read(root).unwrap();
        assert_eq!(d.restarts, attempt);
        assert_eq!(j.touched, 0);
        j.old.verify(root).unwrap();
        assert_ne!(j.phase, Phase::RecoveryNeeded, "timeout {attempt}");
    }
    d.timeout = false;
    assert_eq!(finish(root, &mut j, &mut d).unwrap(), Outcome::RolledBack);
    assert_eq!(d.restarts, 4);
    f.verify(&d, &j);
}

#[test]
fn b1_restart_timeout_does_not_authorize_replacing_changed_entries() {
    let f = Fixture::new();
    let root = &f.root;
    let (mut j, mut d) = f.prepare("nx.exe", identity("0.1.0", 2, 1), 2);
    d.fail = true;
    assert!(forward(root, &mut j, &image(2), |_| Ok(()), &mut d).is_err());
    d.timeout = true;
    assert_eq!(
        finish(root, &mut j, &mut d).unwrap(),
        Outcome::RestartPending
    );
    d.run = Some(text_value("external edit"));
    d.timeout = false;
    assert_eq!(
        finish(root, &mut j, &mut d).unwrap(),
        Outcome::RecoveryNeeded
    );
    assert_eq!(d.restarts, 1);
    assert_eq!(d.run, Some(text_value("external edit")));
}

#[test]
fn b1_rollback_timeout_retries_and_undo_keeps_debt() {
    for denied in [false, true] {
        let f = Fixture::new();
        let root = &f.root;
        let (mut j, mut d) = f.prepare("nx.exe", identity("0.1.0", 2, 1), 2);
        d.fail = true;
        assert!(forward(root, &mut j, &image(2), |_| Ok(()), &mut d).is_err());
        d.denied = denied;
        d.timeout = true;
        finish(root, &mut j, &mut d).unwrap();
        let mut j = Journal::read(root).unwrap();
        if denied {
            assert_eq!(j.touched, 1);
            continue;
        }
        assert_ne!(j.phase, Phase::RecoveryNeeded);
        d.timeout = false;
        assert_eq!(finish(root, &mut j, &mut d).unwrap(), Outcome::RolledBack);
        assert_eq!(d.restarts, 2);
        f.verify(&d, &j);
    }
}

#[test]
fn every_journal_boundary_recovers_idempotently() {
    for name in ["nx.exe", NAME] {
        for fail in [false, true] {
            let mut complete = false;
            for at in 0..64 {
                let f = Fixture::new();
                let root = &f.root;
                let (mut j, mut d) = f.prepare(name, identity("0.1.0", 2, 1), 2);
                d.fail = fail;
                BREAK.set(at);
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    j.step(root, Phase::Prepared).unwrap();
                    let forward = forward(root, &mut j, &image(2), |_| Ok(()), &mut d);
                    assert_eq!(forward.is_err(), fail);
                    finish(root, &mut j, &mut d).unwrap()
                }));
                BREAK.set(usize::MAX);
                if let Err(panic) = result.as_ref() {
                    assert_eq!(panic.downcast_ref::<&str>(), Some(&"simulated power loss"))
                }
                let mut j = Journal::read(root).unwrap();
                let installed = j.committed(root).unwrap();
                for _ in 0..2 {
                    let expected = if installed {
                        Outcome::Installed
                    } else {
                        Outcome::RolledBack
                    };
                    assert_eq!(finish(root, &mut j, &mut d).unwrap(), expected);
                    f.verify(&d, &j);
                    j = Journal::read(root).unwrap();
                }
                assert_eq!(blocked(root, &j.next.image.hash).unwrap(), !installed);
                if result.is_ok() {
                    assert_eq!(installed, !fail);
                    complete = true;
                    break;
                }
            }
            assert!(complete);
        }
    }
}

#[test]
fn reliability_timeout_allows_retry() {
    let f = Fixture::new();
    let (mut j, mut d) = f.prepare("nx.exe", identity("0.1.0", 2, 1), 2);
    d.probe_timeout = true;
    assert!(forward(&f.root, &mut j, &image(2), |_| Ok(()), &mut d).is_err());
    assert_eq!(
        finish(&f.root, &mut j, &mut d).unwrap(),
        Outcome::RolledBack
    );
    assert!(!f.root.join(".nx-update/rejected.json").exists());
}
#[test]
fn bridge_then_renamed_then_same_name_commit_and_reject_collision() {
    let f = Fixture::new();
    let root = &f.root;
    for (n, version) in [(2, "0.1.0"), (3, "0.1.1")] {
        let (mut j, mut d) = f.prepare("nx.exe", identity(version, 2, n as u64 - 1), n);
        if n == 2 {
            let dest = root.join("nx.exe");
            fs::write(&dest, b"foreign").unwrap();
            assert!(preflight(&root.join(NAME), &j.old, "nx.exe", &j.next.image).is_err());
            assert!(forward(root, &mut j, &image(n), |_| Ok(()), &mut d).is_err());
            assert_eq!(finish(root, &mut j, &mut d).unwrap(), Outcome::RolledBack);
            assert_eq!(fs::read(&dest).unwrap(), b"foreign");
            fs::remove_file(dest).unwrap();
            fs::remove_file(root.join(".nx-update/rejected.json")).unwrap();
            (j, d) = f.prepare("nx.exe", identity(version, 2, 1), n);
        }
        forward(root, &mut j, &image(n), |_| Ok(()), &mut d).unwrap();
        assert_eq!(finish(root, &mut j, &mut d).unwrap(), Outcome::Installed);
        f.verify(&d, &j);
        assert_eq!(active(root).unwrap().build.display_version, version);
        assert_eq!(fs::read(root.join("nx.exe")).unwrap(), image(n));
        fs::remove_file(root.join(JOURNAL)).unwrap();
    }
}
#[test]
fn registry_denial_concurrent_user_edit_early_exit_and_stop_failure() {
    for mode in 0..5 {
        let f = Fixture::new();
        let (mut j, mut d) = f.prepare("nx.exe", identity("0.1.0", 2, 1), 2);
        d.denied = mode == 0;
        d.edit = mode == 1;
        d.early_exit = mode == 2;
        d.stop_failed = mode == 3;
        d.fail = mode == 3;
        let root = &f.root;
        assert!(forward(root, &mut j, &image(2), |_| require(mode != 4), &mut d).is_err());
        let result = finish(root, &mut j, &mut d).unwrap();
        assert_eq!(d.stops, 1);
        if mode == 3 || mode == 1 {
            if mode == 1 {
                assert_eq!(d.run, Some(text_value("user edit")));
                assert_eq!(j.touched, 1);
            }
            assert_eq!(result, Outcome::RecoveryNeeded);
            assert_eq!(Journal::read(root).unwrap().phase, Phase::RecoveryNeeded);
            assert!(j.rescue(root).is_file());
            assert_eq!(d.restarts, 0);
        } else {
            assert_eq!(result, Outcome::RolledBack);
            assert_eq!(d.restarts, 1);
            f.verify(&d, &j);
        }
    }
}
#[test]
fn exact_legacy_ack_and_health_proof_are_not_interchangeable() {
    let f = Fixture::new();
    let (j, _) = f.prepare("nx.exe", identity("0.1.0", 2, 1), 2);
    let launch = Launch {
        executable: f.root.join(NAME),
        batch: f.root.clone(),
        token: j.challenge.clone(),
        version: "2.4.6".into(),
        image: j.old.image.clone(),
    };
    let legacy = launch.ack(91);
    let json: serde_json::Value = serde_json::from_str(&legacy.to_compact().unwrap()).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"ready":true,"version":"2.4.6","token":j.challenge,"pid":91,"launcher_pid":0,"payload_id":""})
    );
    health::test_proof(&j);
}

struct Bridge;
impl Candidate for Bridge {
    fn pid(&self) -> u32 {
        91
    }
    fn alive(&mut self) -> Result<bool> {
        Ok(true)
    }
    fn stop(&mut self) -> Result<()> {
        panic!("unexpected restart")
    }
}
impl ApplyPort for Bridge {
    fn launch(&mut self, launch: &Launch) -> Result<Box<dyn Candidate>> {
        let path = launch.batch.join("started.json");
        let legacy = Launch::load(&launch.executable, &path, &launch.token, "2.4.6")?;
        write_doc(&path, &legacy.ack(91))?;
        require(legacy.verify_ack(91)? && !legacy.verify_ack(92)?)?;
        Ok(Box::new(Self))
    }
}
#[test]
fn v245_legacy_helper_to_v246_then_signed_nx_010_and_011() {
    let f = Fixture::new();
    let root = &f.root;
    let exe = root.join(NAME);
    let bridge = active(root).unwrap();
    fs::remove_file(root.join(ACTIVE)).unwrap();
    fs::write(&exe, image(9)).unwrap();
    let batch = fresh_batch(&root.join("_wip/update"), &random_token().unwrap()).unwrap();
    fs::write(batch.join("candidate.exe"), image(1)).unwrap();
    let first = Transaction {
        executable: exe.clone(),
        batch,
        current: "2.4.5".into(),
        target: "2.4.6".into(),
        old: Image::measure(&image(9)),
        new: bridge.image.clone(),
    };
    assert_eq!(first.apply(&mut Bridge).unwrap(), Outcome::Installed);
    bridge.verify(root).unwrap();
    persist(&root.join(ACTIVE), &bridge).unwrap();
    for (n, version) in [(1, "0.1.0"), (2, "0.1.1")] {
        let (mut j, mut d) = f.prepare("nx.exe", identity(version, 2, n), n as u8 + 1);
        let (bytes, verify) = v2::tests::signed_candidate("nx.exe", &j.next.build, n as u8);
        j.next.image = Image::measure(&bytes);
        preflight(&root.join(&j.old.name), &j.old, &j.next.name, &j.next.image).unwrap();
        forward(root, &mut j, &bytes, verify, &mut d).unwrap();
        assert_eq!(finish(root, &mut j, &mut d).unwrap(), Outcome::Installed);
        f.verify(&d, &j);
        let active_exe = installed_path(root).unwrap();
        assert!(uninstall_files(&active_exe)
            .unwrap()
            .contains(&j.rescue(root)));
        assert_eq!(fs::read(&active_exe).unwrap(), bytes);
        cold_ready(&active_exe).unwrap();
        assert!(!root.join(JOURNAL).exists() && !j.rescue(root).exists());
    }
}

#[cfg(windows)]
#[test]
fn shortcut_retry_preserves_concurrent_edit() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new();
    let path = f.root.join("test.lnk");
    fs::write(&path, b"original").unwrap();
    let lock = OpenOptions::new()
        .write(true)
        .share_mode(3)
        .open(&path)
        .unwrap();
    let mut writer = Some(lock);
    let mut checks = 0;
    let result = atomic::atomic_replace_guarded(&path, b"replacement", || {
        checks += 1;
        if fs::read(&path)? != b"original" {
            return Err(nx_vault::Error::Io(err("shortcut changed")));
        }
        // Finish the edit and release the handle after the first read but
        // before rename. A stale check must never authorize that attempt.
        if let Some(mut file) = writer.take() {
            std::thread::spawn(move || file.write_all(b"useredit"))
                .join()
                .unwrap()?;
        }
        Ok(())
    });
    assert_eq!(fs::read(&path).unwrap(), b"useredit");
    assert_eq!(checks, 2);
    assert_eq!(result.unwrap_err().to_string(), "shortcut changed");
}

#[cfg(windows)]
#[test]
fn shortcut_guard_excludes_new_writers_until_replace() {
    let f = Fixture::new();
    let path = f.root.join("test.lnk");
    fs::write(&path, b"original").unwrap();
    atomic::atomic_replace_guarded(&path, b"replacement", || {
        assert_eq!(fs::read(&path)?, b"original");
        let denied = OpenOptions::new().write(true).open(&path).unwrap_err();
        assert_eq!(denied.raw_os_error(), Some(32)); // ERROR_SHARING_VIOLATION
        Ok(())
    })
    .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"replacement");
}

#[test]
fn partial_writes_recover_once() {
    for name in [NAME, "nx.exe"] {
        for published in [false, true] {
            let f = Fixture::new();
            let root = &f.root;
            let (mut j, mut d) = f.prepare(name, identity("0.1.0", 2, 1), 2);
            let temp = j.temp(root);
            fs::write(&temp, &image(2)[..512]).unwrap();
            j.step(root, Phase::Stage).unwrap();
            if published {
                j.staged = Some(file_id(&temp).unwrap());
                j.step(root, Phase::Publish).unwrap();
                publish(&temp, &root.join(name), name == NAME).unwrap();
                if name == NAME {
                    fs::write(
                        root.join(format!(".nx-restore-{}.tmp", j.next.transaction)),
                        b"MZ",
                    )
                    .unwrap();
                }
            }
            for _ in 0..2 {
                let mut recovered = Journal::read(root).unwrap();
                assert_eq!(
                    finish(root, &mut recovered, &mut d).unwrap(),
                    Outcome::RolledBack
                );
            }
            assert!(!temp.exists());
            assert_eq!(d.restarts, 1);
            f.verify(&d, &j);
        }
    }
}
