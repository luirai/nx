//! Release validation and the single-binary update transaction.
mod health;
mod install;
mod transaction;
pub mod v2;
#[cfg(windows)]
pub(crate) mod windows;
use crate::ports::{HttpPort, HttpRequest, HttpResponse};
pub use health::Health;
pub use install::{default_name, enroll, installed_path, InstallIdentity};
use nx_vault::{atomic, json::Json, sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Error, Read, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
pub(crate) use transaction::uninstall_files;
pub use transaction::{cold_ready, recover, startup};

pub(crate) const REPO: &str = "luirai/nx";
const LEGACY_REPO: &str = "luirai/ChatGPTnx";
const API: &str = "https://api.github.com/repositories/1390625230/releases/latest";
pub const METADATA_LIMIT: usize = 1024 * 1024;
pub const BINARY_LIMIT: usize = 150 * 1024 * 1024;
pub const EXIT_TIMEOUT: Duration = Duration::from_secs(45);
const NAME: &str = "ChatGPTnx.exe";

pub(crate) fn err(message: impl Into<String>) -> Error {
    Error::other(message.into())
}
pub(crate) fn safe(path: &Path) -> Result<PathBuf> {
    // Reject traversal before checking the components.
    if path
        .components()
        .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err(err("path traversal"));
    }
    atomic::assert_safe_path(path).map_err(|e| err(e.to_string()))
}
pub(crate) fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let file = File::open(safe(path)?)?;
    atomic::checked_metadata(&file).map_err(|e| err(e.to_string()))?;
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(err("file exceeds size limit"));
    }
    Ok(bytes)
}
pub(crate) fn document(path: &Path) -> Result<Json> {
    Json::parse_bytes(&read(path, METADATA_LIMIT)?).map_err(|e| err(e.to_string()))
}
pub(crate) fn write(path: &Path, data: &[u8]) -> Result<()> {
    atomic::atomic_replace(&safe(path)?, data, false).map_err(|e| err(e.to_string()))
}
pub(crate) fn write_doc(path: &Path, value: &Json) -> Result<()> {
    write(
        path,
        value
            .to_compact()
            .map_err(|e| err(e.to_string()))?
            .as_bytes(),
    )
}
pub(crate) fn valid_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
pub fn valid_token(s: &str) -> bool {
    valid_hex(s, 32)
}
pub(crate) fn random_token() -> Result<String> {
    #[cfg(windows)]
    {
        let mut buffer = [0; 16];
        crate::vault_store::maintenance_random_bytes(&mut buffer)?;
        Ok(sha256::hex(&buffer))
    }
    #[cfg(not(windows))]
    Ok(nx_vault::random_hex(16))
}
pub(crate) fn text(value: &Json, field: &str) -> Result<String> {
    value
        .str_at(field)
        .map(str::to_owned)
        .ok_or_else(|| err(format!("missing {field}")))
}
pub(crate) fn integer(value: &Json, field: &str) -> Result<i64> {
    value
        .get(field)
        .and_then(Json::as_i64)
        .ok_or_else(|| err(format!("missing {field}")))
}
pub(crate) fn fresh_batch(base: &Path, token: &str) -> Result<PathBuf> {
    if !valid_token(token) {
        return Err(err("invalid batch token"));
    }
    fs::create_dir_all(safe(base)?)?;
    let batch = safe(&base.join(token))?;
    fs::create_dir(&batch)?;
    Ok(batch)
}
pub struct InstallLock {
    _legacy: File,
    _identity: File,
}
pub fn lock(install_root: &Path) -> Result<InstallLock> {
    let root = safe(install_root)?;
    let key = sha256::digest_hex(root.to_string_lossy().to_lowercase().as_bytes());
    // Keep the v1 lock for bridge startup. Aliases of the same directory also
    // contend on a volume/file-ID lock during update, recovery and uninstall.
    let [volume, index] = install::file_id(&root)?;
    Ok(InstallLock {
        _legacy: lock_file(&key)?,
        _identity: lock_file(&format!("{volume:016x}-{index:016x}"))?,
    })
}
fn lock_file(key: &str) -> Result<File> {
    let path = safe(&std::env::temp_dir().join(format!("chatgptnx-maintenance-{key}.lock")))?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock().map_err(|e| err(e.to_string()))?;
    Ok(file)
}

pub(crate) fn install_image(exe: &Path) -> Result<PathBuf> {
    let exe = safe(exe)?;
    if exe.parent().and_then(Path::parent).is_none()
        || installed_path(exe.parent().unwrap())? != exe
    {
        return Err(err("not an installed application image"));
    }
    Ok(exe)
}

fn version(s: &str) -> Result<[u32; 3]> {
    let mut key = [0; 3];
    let parts: Vec<_> = s.split('.').collect();
    if parts.len() != 3 {
        return Err(err("invalid version"));
    }
    for (slot, part) in key.iter_mut().zip(parts) {
        if part.is_empty()
            || part.len() > 5
            || !part.bytes().all(|c| c.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return Err(err("invalid version"));
        }
        *slot = part.parse().map_err(|_| err("invalid version"))?;
    }
    Ok(key)
}

pub(crate) fn allow_url(url: &str) -> bool {
    let Some((host, path)) = url.strip_prefix("https://").and_then(|s| s.split_once('/')) else {
        return false;
    };
    matches!(
        host,
        "api.github.com"
            | "github.com"
            | "release-assets.githubusercontent.com"
            | "objects.githubusercontent.com"
    ) && !path
        .bytes()
        .any(|c| c <= b' ' || matches!(c, b'\\' | b'#' | 127))
}

pub type DownloadProgress<'a> = &'a (dyn Fn(usize, Option<usize>) + Sync);

pub trait ReleaseSource: Send + Sync {
    fn check_desktop(&self, _exe: &Path, _cancel: &AtomicBool) -> Result<Release> {
        Err(err("signed desktop update transport unavailable"))
    }

    fn get(&self, request: &HttpRequest, limit: usize, cancel: &AtomicBool)
        -> Result<HttpResponse>;

    fn get_with_progress(
        &self,
        request: &HttpRequest,
        limit: usize,
        cancel: &AtomicBool,
        progress: DownloadProgress<'_>,
    ) -> Result<HttpResponse> {
        let response = self.get(request, limit, cancel)?;
        if response.status == 200 {
            progress(response.body.len(), None);
        }
        Ok(response)
    }
}
pub struct SystemReleaseSource;
impl ReleaseSource for SystemReleaseSource {
    fn check_desktop(&self, exe: &Path, cancel: &AtomicBool) -> Result<Release> {
        v2::check(self, exe, cancel)
    }

    fn get(
        &self,
        request: &HttpRequest,
        limit: usize,
        cancel: &AtomicBool,
    ) -> Result<HttpResponse> {
        #[cfg(windows)]
        let port = crate::quota_net::WinHttpPort;
        #[cfg(not(windows))]
        let port = crate::ports::UnavailableHttp;
        port.send_bounded(request, limit, cancel)
            .map_err(|e| err(format!("{e:?}")))
    }

    fn get_with_progress(
        &self,
        request: &HttpRequest,
        limit: usize,
        cancel: &AtomicBool,
        progress: DownloadProgress<'_>,
    ) -> Result<HttpResponse> {
        #[cfg(windows)]
        {
            crate::quota_net::release_with_progress(request, limit, cancel, progress)
                .map_err(|e| err(format!("{e:?}")))
        }
        #[cfg(not(windows))]
        {
            let _ = progress;
            self.get(request, limit, cancel)
        }
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        return Err(err("cancelled"));
    }
    Ok(())
}

fn fetch(
    source: &dyn ReleaseSource,
    start: &str,
    limit: usize,
    cancel: &AtomicBool,
) -> Result<Vec<u8>> {
    fetch_with_progress(source, start, limit, cancel, &|_, _| {})
}

fn fetch_with_progress(
    source: &dyn ReleaseSource,
    start: &str,
    limit: usize,
    cancel: &AtomicBool,
    progress: DownloadProgress<'_>,
) -> Result<Vec<u8>> {
    let mut url = start.to_owned();
    for _ in 0..6 {
        check_cancel(cancel)?;
        // Only the repository rename may change a GitHub asset path before the CDN.
        if !allow_url(&url)
            || (url != start
                && (url.starts_with("https://api.github.com/")
                    || (url.starts_with("https://github.com/")
                        && url != start.replacen(LEGACY_REPO, REPO, 1))))
        {
            return Err(err("release redirect rejected"));
        }
        let response = source.get_with_progress(
            &HttpRequest {
                method: "GET".into(),
                url,
                headers: vec![("User-Agent".into(), "ChatGPTnx".into())],
                body: vec![],
            },
            limit,
            cancel,
            progress,
        )?;
        check_cancel(cancel)?;
        if response.body.len() > limit {
            return Err(err("release response exceeds size limit"));
        }
        match response.status {
            200 => return Ok(response.body),
            301 | 302 | 303 | 307 | 308 if start != API => {
                let mut locations = response
                    .headers
                    .iter()
                    .filter(|(name, _)| name.eq_ignore_ascii_case("location"));
                url = locations
                    .next()
                    .filter(|_| locations.next().is_none())
                    .ok_or_else(|| err("invalid release redirect"))?
                    .1
                    .clone();
            }
            _ => return Err(err("release request failed")),
        }
    }
    Err(err("too many release redirects"))
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    pub size: usize,
    pub hash: String,
}
impl Image {
    pub fn measure(bytes: &[u8]) -> Self {
        Self {
            size: bytes.len(),
            hash: sha256::digest_hex(bytes),
        }
    }
    fn valid(&self) -> bool {
        (1024..=BINARY_LIMIT).contains(&self.size) && valid_hex(&self.hash, 64)
    }
    fn verify(&self, bytes: &[u8]) -> Result<()> {
        if !self.valid()
            || bytes.len() != self.size
            || !bytes.starts_with(b"MZ")
            || sha256::digest_hex(bytes) != self.hash
        {
            return Err(err("image verification failed"));
        }
        Ok(())
    }
    pub(crate) fn load(&self, path: &Path) -> Result<Vec<u8>> {
        let bytes = read(path, self.size.min(BINARY_LIMIT))?;
        self.verify(&bytes)?;
        Ok(bytes)
    }
    pub(crate) fn encode(&self) -> Json {
        Json::object([
            ("size", Json::Int(self.size as i64)),
            ("sha256", Json::from(self.hash.clone())),
        ])
    }
    pub(crate) fn decode(value: &Json) -> Result<Self> {
        let image = Self {
            size: usize::try_from(integer(value, "size")?)
                .map_err(|_| err("invalid image size"))?,
            hash: text(value, "sha256")?,
        };
        if !image.valid() {
            return Err(err("invalid image descriptor"));
        }
        Ok(image)
    }
}

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub available: bool,
    pub notes: String,
    pub image: Image,
    url: String,
    verified: Option<v2::Verified>,
}
impl Release {
    pub(crate) fn same_image(&self, other: &Self) -> bool {
        match (&self.verified, &other.verified) {
            (Some(a), Some(b)) => a.same(b),
            (None, None) => self.version == other.version && self.image == other.image,
            _ => false,
        }
    }
}

/// Frozen v1 compatibility parser. Never used as fallback by the desktop.
pub fn check(source: &dyn ReleaseSource, current: &str, cancel: &AtomicBool) -> Result<Release> {
    let bytes = fetch(source, API, METADATA_LIMIT, cancel)?;
    let release = Json::parse_bytes(&bytes).map_err(|e| err(e.to_string()))?;
    for field in ["draft", "prerelease"] {
        if release.get(field).and_then(Json::as_bool) != Some(false) {
            return Err(err("not a stable release"));
        }
    }
    let tag = text(&release, "tag_name")?;
    let release_version = tag.strip_prefix('v').unwrap_or(&tag);
    let available = version(release_version)? > version(current)?;
    let assets = release
        .get("assets")
        .and_then(Json::as_array)
        .ok_or_else(|| err("missing assets"))?;
    let mut matches = assets.iter().filter(|a| a.str_at("name") == Some(NAME));
    let asset = matches
        .next()
        .filter(|a| a.str_at("state") == Some("uploaded"))
        .ok_or_else(|| err("missing release asset"))?;
    if matches.next().is_some() {
        return Err(err("duplicate release asset"));
    }
    let url = text(asset, "browser_download_url")?;
    // The numeric endpoint pins repository identity. Never infer the owner from the asset.
    let (repo, id) = release
        .str_at("url")
        .and_then(|s| s.strip_prefix("https://api.github.com/repos/"))
        .and_then(|s| s.split_once("/releases/"))
        .ok_or_else(|| err("invalid release origin"))?;
    if !matches!(repo, REPO | LEGACY_REPO)
        || (release.get("repository_id").is_some()
            && integer(&release, "repository_id")? != 1390625230)
        || id.is_empty()
        || id.starts_with('0')
        || !id.bytes().all(|b| b.is_ascii_digit())
        || url != format!("https://github.com/{repo}/releases/download/{tag}/{NAME}")
    {
        return Err(err("unexpected release asset URL"));
    }
    let size = usize::try_from(integer(asset, "size")?).map_err(|_| err("invalid asset size"))?;
    let digest = text(asset, "digest")?;
    let hash = digest
        .strip_prefix("sha256:")
        .ok_or_else(|| err("missing release SHA-256"))?
        .to_ascii_lowercase();
    let image = Image { size, hash };
    if !image.valid() {
        return Err(err("invalid release asset"));
    }
    Ok(Release {
        verified: None,
        version: release_version.to_owned(),
        available,
        image,
        url,
        notes: release
            .str_at("body")
            .unwrap_or("")
            .chars()
            .filter(|&c| c != '\0')
            .take(4000)
            .collect(),
    })
}
pub fn download(
    source: &dyn ReleaseSource,
    release: &Release,
    cancel: &AtomicBool,
) -> Result<Vec<u8>> {
    download_with_progress(source, release, cancel, &|_, _| {})
}

pub(crate) fn download_with_progress(
    source: &dyn ReleaseSource,
    release: &Release,
    cancel: &AtomicBool,
    progress: DownloadProgress<'_>,
) -> Result<Vec<u8>> {
    if !release.available {
        return Err(err("release is not newer"));
    }
    if let Some(v) = &release.verified {
        return v2::download(&SystemReleaseSource, v, cancel, progress);
    }
    let bytes = fetch_with_progress(source, &release.url, release.image.size, cancel, progress)?;
    release.image.verify(&bytes)?;
    check_cancel(cancel)?;
    Ok(bytes)
}

use crate::maintenance::{self, Parent, POLL};
use std::process::Command;
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct Launch {
    pub executable: PathBuf,
    pub batch: PathBuf,
    pub token: String,
    pub version: String,
    pub image: Image,
}
impl Launch {
    fn manifest(&self) -> Json {
        Json::object([
            (
                "executable",
                Json::from(self.executable.to_string_lossy().into_owned()),
            ),
            ("token", Json::from(self.token.clone())),
            ("version", Json::from(self.version.clone())),
            ("image", self.image.encode()),
        ])
    }

    pub fn load(exe: &Path, ack: &Path, token: &str, product: &str) -> Result<Self> {
        let executable = install_image(exe)?;
        let ack = safe(ack)?;
        let batch = ack.parent().ok_or_else(|| err("missing ACK batch"))?;
        let base = executable.parent().unwrap().join("_wip/update");
        if batch.parent() != Some(base.as_path())
            || ack.file_name().and_then(|n| n.to_str()) != Some("started.json")
            || !valid_token(token)
            || !batch
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(valid_token)
        {
            return Err(err("invalid ACK location or token"));
        }
        let manifest = document(&batch.join("launch.json"))?;
        if Path::new(&text(&manifest, "executable")?) != executable
            || manifest.str_at("token") != Some(token)
            || manifest.str_at("version") != Some(product)
        {
            return Err(err("ACK manifest mismatch"));
        }
        let image = Image::decode(manifest.get("image").unwrap_or(&Json::Null))?;
        image.load(&executable)?;
        let launch = Self {
            executable,
            batch: batch.to_owned(),
            token: token.into(),
            version: product.into(),
            image,
        };
        // A v2 candidate is admitted only through Health::open. Never
        // downgrade an extended launch plan into a normal v1 startup.
        if launch.manifest() != manifest {
            return Err(err("unexpected legacy launch fields"));
        }
        Ok(launch)
    }

    fn ack(&self, pid: u32) -> Json {
        Json::object([
            ("ready", Json::Bool(true)),
            ("version", Json::from(self.version.clone())),
            ("token", Json::from(self.token.clone())),
            ("pid", Json::Int(pid.into())),
            ("launcher_pid", Json::Int(0)),
            ("payload_id", Json::from("")),
        ])
    }

    pub fn verify_ack(&self, pid: u32) -> Result<bool> {
        Ok(document(&self.batch.join("started.json"))? == self.ack(pid))
    }

    pub fn acknowledge(&self, readiness: &mut impl Readiness) -> Result<()> {
        let timeout = Duration::from_secs(15);
        if !readiness.window_ready(timeout)? || !readiness.bridge_and_app_ready(timeout)? {
            return Err(err("update window or bridge is not ready"));
        }
        let launch = Self::load(
            &std::env::current_exe()?,
            &self.batch.join("started.json"),
            &self.token,
            crate::assets::PRODUCT_VERSION,
        )?;
        if launch.image != self.image {
            return Err(err("ACK image changed"));
        }
        write_doc(
            &self.batch.join("started.json"),
            &self.ack(std::process::id()),
        )
    }
}

pub trait Readiness {
    fn window_ready(&mut self, timeout: Duration) -> Result<bool>;
    fn bridge_and_app_ready(&mut self, timeout: Duration) -> Result<bool>;
}

pub trait Candidate {
    fn pid(&self) -> u32;
    fn alive(&mut self) -> Result<bool>;
    fn exited_successfully(&mut self) -> Result<bool> {
        Ok(false)
    }
    fn stop(&mut self) -> Result<()>;
}
impl Candidate for std::process::Child {
    fn pid(&self) -> u32 {
        self.id()
    }
    fn alive(&mut self) -> Result<bool> {
        Ok(self.try_wait()?.is_none())
    }
    fn exited_successfully(&mut self) -> Result<bool> {
        Ok(self.try_wait()?.is_some_and(|status| status.success()))
    }
    fn stop(&mut self) -> Result<()> {
        maintenance::stop(self)
    }
}

pub trait ApplyPort {
    fn launch(&mut self, launch: &Launch) -> Result<Box<dyn Candidate>>;
    fn replace(&mut self, path: &Path, bytes: &[u8]) -> Result<()> {
        write(path, bytes)
    }
    fn ack_timeout(&self) -> Duration {
        EXIT_TIMEOUT
    }
}
pub struct SystemApply;
impl ApplyPort for SystemApply {
    fn launch(&mut self, launch: &Launch) -> Result<Box<dyn Candidate>> {
        let process = Command::new(&launch.executable)
            .arg("--update-ack")
            .arg(launch.batch.join("started.json"))
            .arg("--update-token")
            .arg(&launch.token)
            .arg("--home")
            .arg(launch.executable.parent().unwrap())
            .current_dir(launch.executable.parent().unwrap())
            .spawn()?;
        Ok(Box::new(process))
    }
}

fn try_start(port: &mut impl ApplyPort, launch: &Launch) -> Result<bool> {
    start_checked(port, launch, false)
}
fn start_checked(
    port: &mut impl ApplyPort,
    launch: &Launch,
    distinguish_timeout: bool,
) -> Result<bool> {
    match fs::remove_file(safe(&launch.batch.join("started.json"))?) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    write_doc(&launch.batch.join("launch.json"), &launch.manifest())?;
    let Ok(mut child) = port.launch(launch) else {
        return Ok(false);
    };
    let deadline = Instant::now() + port.ack_timeout();
    let check: Result<bool> = (|| loop {
        let alive = child.alive()?;
        if launch.verify_ack(child.pid()).unwrap_or(false) {
            launch.image.load(&launch.executable)?;
            return child.alive();
        }
        if alive && distinguish_timeout && Instant::now() >= deadline {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        if !alive || Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(POLL.min(deadline.saturating_duration_since(Instant::now())));
    })();
    if matches!(check, Ok(true)) {
        return Ok(true);
    }
    child.stop()?;
    if distinguish_timeout {
        check?;
    }
    Ok(false)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Installed,
    RolledBack,
    RestartPending,
    RecoveryNeeded,
}
impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::RolledBack => "rolled_back",
            Self::RestartPending => "restart_pending",
            Self::RecoveryNeeded => "recovery_needed",
        }
    }
}

pub struct Transaction {
    pub executable: PathBuf,
    pub batch: PathBuf,
    pub old: Image,
    pub new: Image,
    pub current: String,
    pub target: String,
}
impl Transaction {
    fn candidate(&self) -> Result<Vec<u8>> {
        let path = safe(&self.batch.join("candidate.exe"))?;
        #[cfg(windows)]
        windows::security(&path)?;
        self.new.load(&path)
    }

    fn validate(&self, envelope: Option<&[u8]>) -> Result<()> {
        let exe = install_image(&self.executable)?;
        let base = exe.parent().unwrap().join("_wip/update");
        let batch = safe(&self.batch)?;
        if batch.parent() != Some(base.as_path())
            || !batch
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(valid_token)
        {
            return Err(err("invalid update transaction"));
        }
        if let Some(raw) = envelope {
            let bytes = self.candidate()?;
            v2::revalidate(&exe, raw, &self.new, &self.target, &bytes)?;
        } else if version(&self.target)? <= version(&self.current)? {
            return Err(err("invalid legacy update transaction"));
        }
        Ok(())
    }

    pub fn apply(&self, port: &mut impl ApplyPort) -> Result<Outcome> {
        self.apply_inner(port, None)
    }
    fn apply_inner(&self, port: &mut impl ApplyPort, envelope: Option<&[u8]>) -> Result<Outcome> {
        self.validate(envelope)?;
        let previous = self.batch.join("previous.exe");
        let failed = self.batch.join("failed.exe");
        let old = self.old.load(&self.executable)?;
        let new = self.candidate()?;
        let marker = safe(&self.batch.join("applying"))?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(marker)?;
        write(&previous, &old)?;
        let mut launch = Launch {
            executable: self.executable.clone(),
            batch: self.batch.clone(),
            token: random_token()?,
            version: self.target.clone(),
            image: self.new.clone(),
        };
        if port.replace(&self.executable, &new).is_ok() {
            for _ in 0..2 {
                launch.token = random_token()?;
                match try_start(port, &launch) {
                    Ok(true) => return self.finish(Outcome::Installed),
                    Ok(false) => {}
                    Err(_) => {
                        write(&failed, &new)?;
                        return self.finish(Outcome::RecoveryNeeded);
                    }
                }
            }
        }
        let recover = (|| {
            write(&failed, &new)?;
            let old = self.old.load(&previous)?;
            if self.old.load(&self.executable).is_err() {
                port.replace(&self.executable, &old)?;
            }
            let token = random_token()?;
            let recovery = fresh_batch(self.batch.parent().unwrap(), &token)?;
            let launch = Launch {
                executable: self.executable.clone(),
                batch: recovery,
                token,
                version: self.current.clone(),
                image: self.old.clone(),
            };
            let started = try_start(port, &launch);
            maintenance::clean_batch(&launch.batch, false)?;
            started
        })();
        self.finish(if matches!(recover, Ok(true)) {
            Outcome::RolledBack
        } else {
            Outcome::RecoveryNeeded
        })
    }

    fn finish(&self, outcome: Outcome) -> Result<Outcome> {
        let backups = self.batch.parent().unwrap().join("backups");
        let token = self.batch.file_name().unwrap().to_str().unwrap();
        let backups = fresh_batch(&backups, token)?;
        for name in ["previous.exe", "failed.exe"] {
            let source = safe(&self.batch.join(name))?;
            match fs::rename(source, safe(&backups.join(name))?) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        maintenance::clean_batch(&self.batch, false)?;
        Ok(outcome)
    }
}

pub fn prepare_update<F>(
    exe: &Path,
    current: &str,
    release: &Release,
    bytes: &[u8],
    quit: F,
) -> Result<()>
where
    F: FnOnce() -> Result<()>,
{
    let exe = install_image(exe)?;
    release.image.verify(bytes)?;
    let envelope = v2::plan_envelope(release)?;
    let (name, build) = v2::revalidate(
        &exe,
        &v2::unpack(&envelope)?,
        &release.image,
        &release.version,
        bytes,
    )?;
    if current != crate::PRODUCT_VERSION {
        return Err(err("release is not newer"));
    }
    let parent = Parent::current()?;
    let old = read(&exe, BINARY_LIMIT)?;
    let old_image = Image::measure(&old);
    old_image.verify(&old)?;
    let identity = install::adopt(&exe, &old_image)?;
    transaction::preflight(&exe, &identity, &name, &release.image)?;
    let (batch, token) =
        maintenance::helper_batch(&exe.parent().unwrap().join("_wip/update"), &old)?;
    #[cfg(windows)]
    {
        let helper = batch.join("helper.exe");
        old_image.load(&helper)?;
        windows::security(&helper)?;
    }
    write(&batch.join("candidate.exe"), bytes)?;
    let plan = Json::object([
        ("schema", Json::Int(2)),
        (
            "installation",
            Json::from(serde_json::to_string(&identity)?),
        ),
        ("target_name", Json::from(name)),
        ("build", Json::from(serde_json::to_string(&build)?)),
        ("challenge", Json::from(random_token()?)),
        ("envelope", Json::from(envelope)),
        ("token", Json::from(token)),
        ("parent", parent.encode()),
        ("executable", Json::from(exe.to_string_lossy().into_owned())),
        ("current", Json::from(current)),
        ("target", Json::from(release.version.clone())),
        ("old", old_image.encode()),
        ("new", release.image.encode()),
    ]);
    maintenance::handoff(&batch, "--apply-update", &plan, quit)
}

pub fn apply_helper(batch: &Path, digest: &str, worker: &Path) -> Result<Outcome> {
    let batch = maintenance::layout(batch, worker)?;
    let plan = maintenance::load_plan(&batch, digest)?;
    let token = text(&plan, "token")?;
    if integer(&plan, "schema")? != 2 || batch.file_name().and_then(|n| n.to_str()) != Some(&token)
    {
        return Err(err("invalid update plan"));
    }
    let transaction = Transaction {
        executable: PathBuf::from(text(&plan, "executable")?),
        batch,
        old: Image::decode(plan.get("old").unwrap_or(&Json::Null))?,
        new: Image::decode(plan.get("new").unwrap_or(&Json::Null))?,
        current: text(&plan, "current")?,
        target: text(&plan, "target")?,
    };
    let raw = v2::unpack(&text(&plan, "envelope")?)?;
    transaction.validate(Some(&raw))?;
    if transaction.current != crate::assets::PRODUCT_VERSION {
        return Err(err("helper version mismatch"));
    }
    let _lock = lock(transaction.executable.parent().unwrap())?;
    let parent = Parent::decode(plan.get("parent").unwrap_or(&Json::Null))?
        .verify(&transaction.executable)?;
    transaction.old.load(worker)?;
    transaction.old.load(&transaction.executable)?;
    transaction.candidate()?;
    let journal = transaction::verify_plan(&transaction, &plan, &raw)?;
    maintenance::await_commit(&transaction.batch, &token, &parent)?;
    if !parent.exited(EXIT_TIMEOUT)? {
        return Err(err("parent exit timed out"));
    }
    transaction::apply(&transaction, &raw, journal)
}
