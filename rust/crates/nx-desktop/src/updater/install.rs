//! The only durable mapping from an installation to a business executable.
use super::*;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use v2::ReleaseIdentity;

pub(super) const PRODUCT: &str = "nx.desktop.windows";
pub(super) const ACTIVE: &str = ".nx-update/active.json";
pub(super) const JOURNAL: &str = ".nx-update/journal.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallIdentity {
    pub product_id: String,
    pub install_id: String,
    pub root_id: [u64; 2],
    pub name: String,
    pub build: ReleaseIdentity,
    pub image: Image,
    pub transaction: String,
}

#[track_caller]
pub(super) fn require(ok: bool) -> Result<()> {
    #[cfg(test)]
    if !ok {
        return Err(err(format!(
            "identity check: {}",
            std::panic::Location::caller()
        )));
    }
    if ok {
        Ok(())
    } else {
        Err(err("installation identity or transaction mismatch"))
    }
}

pub(super) fn file_id(path: &Path) -> Result<[u64; 2]> {
    let path = safe(path)?;
    #[cfg(windows)]
    {
        use crate::lifecycle::{FileIdentitySource, SystemFileIdentity};
        let id = SystemFileIdentity
            .file_id(&path)
            .ok_or_else(|| err("file identity unavailable"))?;
        Ok([id.volume, id.index])
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = fs::metadata(path)?;
        Ok([m.dev(), m.ino()])
    }
}

pub(super) fn business_root(root: &Path) -> Result<()> {
    require(
        root.parent().is_some()
            && !root.components().any(|c| {
                ["_data", "snapshots", "accounts.txt", ".nx-update"]
                    .iter()
                    .any(|name| c.as_os_str().eq_ignore_ascii_case(name))
            }),
    )
}

pub fn default_name() -> &'static str {
    if env!("NX_RELEASE_EPOCH") == "1" {
        NAME
    } else {
        "nx.exe"
    }
}

impl InstallIdentity {
    pub(super) fn check(&self, root: &Path) -> Result<()> {
        business_root(root)?;
        self.build.compare(&self.build)?;
        require(
            self.product_id == PRODUCT
                && valid_token(&self.install_id)
                && valid_token(&self.transaction)
                && self.root_id == file_id(root)?
                && v2::basename(&self.name)
                && self.image.valid(),
        )
    }

    pub(super) fn verify(&self, root: &Path) -> Result<PathBuf> {
        self.check(root)?;
        let path = safe(&root.join(&self.name))?;
        self.image.load(&path)?;
        require(file_id(&path)?[0] == self.root_id[0])?;
        Ok(path)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record<T> {
    schema: u8,
    sha256: String,
    value: T,
}

// A checksum catches torn or accidentally edited state. ACLs, constrained paths
// and re-measuring the files are still required before any recovery operation.
pub(super) fn persist(path: &Path, value: &impl Serialize) -> Result<()> {
    let data = serde_json::to_vec(value)?;
    require(data.len() <= 16 * METADATA_LIMIT)?;
    let record = serde_json::to_vec(&Record {
        schema: 2,
        sha256: sha256::digest_hex(&data),
        value,
    })?;
    atomic::atomic_replace(&safe(path)?, &record, true).map_err(err_io)
}
fn err_io(e: impl std::fmt::Display) -> Error {
    err(e.to_string())
}
pub(super) fn load<T: DeserializeOwned + Serialize>(path: &Path) -> Result<T> {
    let raw = read(path, 16 * METADATA_LIMIT + 256)?;
    let record: Record<T> = serde_json::from_slice(&raw)?;
    require(
        record.schema == 2
            && record.sha256 == sha256::digest_hex(&serde_json::to_vec(&record.value)?),
    )?;
    Ok(record.value)
}
pub(super) fn active(root: &Path) -> Result<InstallIdentity> {
    let id: InstallIdentity = load(&root.join(ACTIVE))?;
    id.check(root)?;
    Ok(id)
}

pub fn installed_path(root: &Path) -> Result<PathBuf> {
    let root = safe(root)?;
    business_root(&root)?;
    if safe(&root.join(ACTIVE))?.try_exists()? {
        return active(&root)?.verify(&root);
    }
    // Pre-v2 installs have no active record. Never guess between two images.
    let old = safe(&root.join(NAME))?;
    let new = safe(&root.join("nx.exe"))?;
    match (old.is_file(), new.is_file()) {
        (true, false) => Ok(old),
        (false, true) if std::env::current_exe().ok().as_ref() == Some(&new) => Ok(new),
        _ => Err(err("missing or ambiguous installation")),
    }
}

// Only a running nx image can enroll a fresh installation. In particular, an
// old location marker cannot redirect into a random, unregistered nx.exe.
pub fn enroll(exe: &Path) -> Result<()> {
    if exe.file_name().is_some_and(|s| s == "nx.exe") && default_name() == "nx.exe" {
        let root = exe
            .parent()
            .ok_or_else(|| err("installation root missing"))?;
        if !safe(&root.join(ACTIVE))?.try_exists()? {
            adopt(exe, &Image::measure(&read(exe, BINARY_LIMIT)?))?;
        }
    }
    Ok(())
}

pub(super) fn adopt(exe: &Path, image: &Image) -> Result<InstallIdentity> {
    let root = exe
        .parent()
        .ok_or_else(|| err("installation root missing"))?;
    let _lock = lock(root)?;
    require(install_image(exe)? == exe && safe(&std::env::current_exe()?)? == exe)?;
    image.load(exe)?;
    let build = ReleaseIdentity::local();
    if root.join(ACTIVE).try_exists()? {
        let id = active(root)?;
        require(id.build == build && &id.image == image)?;
        return Ok(id);
    }
    let name = exe
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| err("invalid executable"))?;
    require(name == NAME || name == default_name())?;
    let id = InstallIdentity {
        product_id: PRODUCT.into(),
        install_id: random_token()?,
        root_id: file_id(root)?,
        name: name.into(),
        build,
        image: image.clone(),
        transaction: random_token()?,
    };
    id.verify(root)?;
    persist(&root.join(ACTIVE), &id)?;
    Ok(id)
}

pub(super) fn private_write(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic::atomic_replace(&safe(path)?, bytes, true).map_err(err_io)
}
