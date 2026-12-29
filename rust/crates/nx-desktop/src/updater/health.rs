//! Health-only launch has no startup route to a persistent Service.
use super::*;
use crate::maintenance::PlatformProcess;
use install::{active, load, persist, require};
use serde::{Deserialize, Serialize};
use transaction::{Journal, Phase};

const BUDGET: Duration = Duration::from_secs(40);
const SURVIVE: Duration = Duration::from_secs(3);

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Ack {
    challenge: String,
    pid: u32,
    created: i64,
    candidate: InstallIdentity,
    hwnd: isize,
    tray_added: bool,
    panel_ready: bool,
    pong: bool,
}
impl Ack {
    fn valid(&self, j: &Journal, pid: u32, created: i64) -> bool {
        self.challenge == j.challenge
            && self.pid == pid
            && self.created == created
            && self.candidate == j.next
            && self.hwnd != 0
            && self.tray_added
            && self.panel_ready
            && self.pong
    }
}
fn ack_path(root: &Path, j: &Journal) -> PathBuf {
    root.join(".nx-update")
        .join(format!("health-{}.json", j.next.transaction))
}
pub struct Health {
    root: PathBuf,
    journal: Journal,
    parent: PlatformProcess,
    deadline: Instant,
}
impl Health {
    pub fn open(root: &Path, token: &str, pid: u32, created: i64) -> Result<Self> {
        let deadline = Instant::now() + BUDGET;
        let root = safe(root)?;
        let j = Journal::read(&root)?;
        require(
            j.phase == Phase::Health
                && j.challenge == token
                && active(&root)? == j.old
                && j.next.verify(&root)? == safe(&std::env::current_exe()?)?
                && j.next.build == v2::ReleaseIdentity::local()
                && !ack_path(&root, &j).try_exists()?,
        )?;
        let helper = root
            .join("_wip/update")
            .join(&j.next.transaction)
            .join("helper.exe");
        j.old.image.load(&helper)?;
        let parent = Parent { pid, created }.verify(&helper)?;
        Ok(Self {
            root,
            journal: j,
            parent,
            deadline,
        })
    }
    pub fn challenge(&self) -> &str {
        &self.journal.challenge
    }
    pub fn pending(&self) -> Result<bool> {
        let current = active(&self.root)?;
        if current == self.journal.next {
            return Ok(false);
        }
        require(
            current == self.journal.old
                && Instant::now() < self.deadline
                && !self.parent.exited(Duration::ZERO)?,
        )?;
        Ok(true)
    }
    pub fn acknowledge(&self, hwnd: isize) -> Result<()> {
        require(self.pending()? && hwnd != 0)?;
        let p = Parent::current()?;
        let ack = Ack {
            challenge: self.challenge().into(),
            pid: p.pid,
            created: p.created,
            candidate: self.journal.next.clone(),
            hwnd,
            tray_added: true,
            panel_ready: true,
            pong: true,
        };
        let path = ack_path(&self.root, &self.journal);
        require(!safe(&path)?.try_exists()?)?;
        persist(&path, &ack)
    }
}

#[cfg(windows)]
pub(super) struct Probe {
    child: std::process::Child,
    deadline: Instant,
    hwnd: isize,
}
#[cfg(windows)]
impl Probe {
    pub fn launch(root: &Path, j: &Journal) -> Result<Self> {
        let parent = Parent::current()?;
        let path = j.next.verify(root)?;
        let ack = ack_path(root, j);
        require(!safe(&ack)?.try_exists()?)?;
        windows::security(&path)?;
        let deadline = Instant::now() + BUDGET;
        let child = Command::new(path)
            .arg("--health-only")
            .arg(&j.challenge)
            .arg("--home")
            .arg(root)
            .arg(parent.pid.to_string())
            .arg(parent.created.to_string())
            .current_dir(root)
            .spawn()?;
        Ok(Self {
            child,
            deadline,
            hwnd: 0,
        })
    }
    pub fn wait(&mut self, root: &Path, j: &Journal) -> Result<()> {
        let pid = self.child.id();
        let process = PlatformProcess::open(pid)?;
        let (path, created) = process.identity()?;
        require(safe(&path)? == root.join(&j.next.name))?;
        let ack = ack_path(root, j);
        while !ack.try_exists()? {
            if Instant::now() + SURVIVE >= self.deadline {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            require(self.child.alive()?)?;
            std::thread::sleep(POLL);
        }
        let value: Ack = load(&ack)?;
        require(value.valid(j, pid, created))?;
        self.hwnd = value.hwnd;
        let end = Instant::now() + SURVIVE;
        loop {
            self.check()?;
            if Instant::now() >= end {
                return Ok(());
            }
            std::thread::sleep(POLL);
        }
    }
    pub fn check(&mut self) -> Result<()> {
        if Instant::now() >= self.deadline {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        require(self.child.alive()?)?;
        let checked = windows::check_window(self.hwnd, self.child.id(), self.deadline);
        if Instant::now() >= self.deadline {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        checked?;
        require(self.child.alive()?)
    }
    pub fn stop(&mut self) -> Result<()> {
        maintenance::stop(&mut self.child)
    }
}

pub(super) fn discard(root: &Path, j: &Journal) -> Result<()> {
    let path = safe(&ack_path(root, j))?;
    if path.try_exists()? {
        fs::remove_file(path)?
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn test_proof(j: &Journal) {
    let proof = || Ack {
        challenge: j.challenge.clone(),
        pid: 91,
        created: 123,
        candidate: j.next.clone(),
        hwnd: 1,
        tray_added: true,
        panel_ready: true,
        pong: true,
    };
    assert!(proof().valid(j, 91, 123));
    assert!(!proof().valid(j, 92, 123));
    assert!(!proof().valid(j, 91, 124));
    for invalid in [
        Ack {
            tray_added: false,
            ..proof()
        },
        Ack {
            panel_ready: false,
            ..proof()
        },
        Ack {
            pong: false,
            ..proof()
        },
        Ack { hwnd: 0, ..proof() },
        Ack {
            candidate: j.old.clone(),
            ..proof()
        },
        Ack {
            challenge: String::new(),
            ..proof()
        },
    ] {
        assert!(!invalid.valid(j, 91, 123))
    }
}

#[test]
fn reliability_health_budget() {
    assert!(BUDGET >= Duration::from_secs(40));
}
