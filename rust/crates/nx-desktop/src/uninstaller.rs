//! Two-phase uninstall using an external copy of the installed image.
use crate::maintenance::{self, Parent};
use crate::shell::RegistryPort;
#[cfg(windows)]
use crate::shell::Win32Registry;
use crate::updater::{self, err, install_image, integer, safe, Image, BINARY_LIMIT};
#[cfg(windows)]
use crate::updater::{text, EXIT_TIMEOUT};
use nx_vault::json::Json;
use std::fs;
use std::io::{ErrorKind, Result};
use std::path::{Path, PathBuf};

pub const CONFIRM_PROMPT: &str =
    "卸载 nx？\n\n是：保留账号与数据。\n否：删除此设备保存的账号与数据。\n取消：返回。";

pub trait UninstallFiles {
    fn validate_tree(&self, path: &Path) -> Result<()>;
    fn remove_tree(&self, path: &Path) -> Result<()>;
    fn remove_empty(&self, path: &Path) -> Result<()>;
}
pub struct SystemFiles;
impl UninstallFiles for SystemFiles {
    fn validate_tree(&self, path: &Path) -> Result<()> {
        match fs::symlink_metadata(safe(path)?) {
            Ok(metadata) if metadata.is_dir() => {
                for item in fs::read_dir(path)? {
                    self.validate_tree(&item?.path())?;
                }
            }
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(err("unsupported uninstall target")),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }
    fn remove_tree(&self, path: &Path) -> Result<()> {
        self.validate_tree(path)?;
        let path = safe(path)?;
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
            Ok(_) => fs::remove_file(path),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
    fn remove_empty(&self, path: &Path) -> Result<()> {
        match fs::remove_dir(safe(path)?) {
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::NotFound | ErrorKind::DirectoryNotEmpty
                ) =>
            {
                Ok(())
            }
            result => result,
        }
    }
}

fn targets(exe: &Path, keep: bool) -> Result<Vec<PathBuf>> {
    let root = exe.parent().unwrap();
    let mut targets = vec![
        root.join("_wip/runtime"),
        root.join("_wip/run"),
        root.join("_wip/update"),
    ];
    targets.extend(updater::uninstall_files(exe)?);
    if !keep {
        targets.extend(
            ["snapshots", "_data", "accounts.txt", ".chatgptnx-location"]
                .map(|name| root.join(name)),
        );
    }
    targets.push(exe.to_owned());
    Ok(targets)
}

fn validate(files: &impl UninstallFiles, exe: &Path, keep: bool) -> Result<()> {
    for target in targets(exe, keep)? {
        files.validate_tree(&target)?;
    }
    Ok(())
}

fn base(exe: &Path) -> PathBuf {
    exe.parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(".chatgptnx-uninstall")
}

pub fn prepare<F>(exe: &Path, keep: bool, quit: F) -> Result<()>
where
    F: FnOnce() -> Result<()>,
{
    let exe = install_image(exe)?;
    validate(&SystemFiles, &exe, keep)?;
    let parent = Parent::current()?;
    let bytes = updater::read(&exe, BINARY_LIMIT)?;
    let image = Image::measure(&bytes);
    image.load(&exe)?;
    let (batch, token) = maintenance::helper_batch(&base(&exe), &bytes)?;
    let plan = Json::object([
        ("schema", Json::Int(1)),
        ("token", Json::from(token)),
        ("parent", parent.encode()),
        ("image", image.encode()),
        ("keep", Json::Bool(keep)),
        ("executable", Json::from(exe.to_string_lossy().into_owned())),
    ]);
    maintenance::handoff(&batch, "--uninstall-helper", &plan, quit)
}

#[cfg(windows)]
pub fn helper(batch: &Path, digest: &str, worker: &Path) -> Result<()> {
    let batch = maintenance::layout(batch, worker)?;
    let plan = maintenance::load_plan(&batch, digest)?;
    let token = text(&plan, "token")?;
    let exe = install_image(Path::new(&text(&plan, "executable")?))?;
    if integer(&plan, "schema")? != 1
        || batch.parent() != Some(base(&exe).as_path())
        || batch.file_name().and_then(|n| n.to_str()) != Some(&token)
    {
        return Err(err("invalid uninstall plan"));
    }
    let keep = plan
        .get("keep")
        .and_then(Json::as_bool)
        .ok_or_else(|| err("missing keep choice"))?;
    let image = Image::decode(plan.get("image").unwrap_or(&Json::Null))?;
    let _lock = updater::lock(exe.parent().unwrap())?;
    let parent = Parent::decode(plan.get("parent").unwrap_or(&Json::Null))?.verify(&exe)?;
    image.load(&exe)?;
    image.load(worker)?;
    validate(&SystemFiles, &exe, keep)?;
    maintenance::await_commit(&batch, &token, &parent)?;
    if !parent.exited(EXIT_TIMEOUT)? {
        return Err(err("parent exit timed out"));
    }
    image.load(&exe)?;
    apply_committed(
        &SystemFiles,
        &mut Win32Registry,
        &exe,
        keep,
        &batch,
        &token,
        std::process::id(),
    )
}

#[cfg(not(windows))]
pub fn helper(_: &Path, _: &str, _: &Path) -> Result<()> {
    Err(err("Windows uninstall helper unavailable"))
}

pub fn apply_committed(
    files: &impl UninstallFiles,
    registry: &mut dyn RegistryPort,
    exe: &Path,
    keep: bool,
    batch: &Path,
    token: &str,
    worker_pid: u32,
) -> Result<()> {
    if !updater::valid_token(token) || worker_pid == 0 {
        return Err(err("invalid uninstall handshake identity"));
    }
    let exe = install_image(exe)?;
    let batch = safe(batch)?;
    if batch != base(&exe).join(token) {
        return Err(err("invalid uninstall batch location"));
    }
    let prepared = updater::document(&batch.join("prepared.json"))?;
    let commit = updater::document(&batch.join("commit.json"))?;
    if prepared.str_at("token") != Some(token)
        || integer(&prepared, "pid")? != i64::from(worker_pid)
        || commit.str_at("token") != Some(token)
    {
        return Err(err("uninstall handshake mismatch"));
    }
    validate(files, &exe, keep)?;
    registry
        .remove_install_registration(&exe)
        .map_err(|e| err(e.to_string()))?;
    for path in targets(&exe, keep)? {
        files.remove_tree(&path)?;
    }
    let root = exe.parent().unwrap();
    files.remove_empty(&root.join("_wip"))?;
    files.remove_empty(&root.join(".nx-update"))?;
    if !keep {
        files.remove_empty(root)?;
    }
    maintenance::clean_batch(&batch, true)?;
    Ok(())
}

pub(crate) fn requested_choice(
    root: &Path,
    leases: &crate::panel_focus::BlurLeases,
    ask: impl FnOnce() -> Result<Option<bool>>,
) -> Result<Option<bool>> {
    let path = root.join("_data").join(crate::lifecycle::UNINSTALL_REQUEST);
    // A marker can only ask for a prompt. It never specifies the choice.
    if !path.is_file() || !updater::read(&path, 2).is_ok_and(|b| b == b"{}") {
        return Ok(None);
    }
    let Some(_dialog) = leases.native_dialog() else {
        return Ok(None);
    };
    fs::remove_file(path)?; // Consume once, even on cancellation.

    ask()
}

pub fn confirm_and_prepare(exe: &Path, root: &Path) -> Result<()> {
    let exe = install_image(exe)?;
    if exe.parent() != Some(safe(root)?.as_path()) {
        return Err(err("uninstall root does not match executable"));
    }
    match confirm()? {
        Some(keep) => prepare(&exe, keep, || Ok(())),
        None => Ok(()),
    }
}

#[cfg(windows)]
pub(crate) fn confirm() -> Result<Option<bool>> {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(
            window: *mut std::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            flags: u32,
        ) -> i32;
    }
    let caption: Vec<u16> = "nx".encode_utf16().chain([0]).collect();
    let prompt: Vec<u16> = CONFIRM_PROMPT.encode_utf16().chain([0]).collect();
    // SAFETY: Both strings are NUL-terminated UTF-16 buffers that live through
    // the call. A null window requests an unowned message box.
    match unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            prompt.as_ptr(),
            caption.as_ptr(),
            0x0233,
        )
    } {
        6 => Ok(Some(true)),
        7 => Ok(Some(false)),
        2 => Ok(None),
        _ => Err(std::io::Error::last_os_error()),
    }
}

#[cfg(not(windows))]
pub(crate) fn confirm() -> Result<Option<bool>> {
    Err(err("Windows uninstall confirmation unavailable"))
}

#[test]
fn running_uninstall_asks_once_and_never_infers_consent_from_disk() {
    use crate::{
        lifecycle,
        panel_focus::{BlurLeases, BlurReason},
    };
    let root = std::env::temp_dir().join(updater::random_token().unwrap());
    fs::create_dir_all(root.join("_data")).unwrap();
    let marker = root.join("_data").join(lifecycle::UNINSTALL_REQUEST);
    let leases = BlurLeases::default();
    for choice in [None, Some(true), Some(false)] {
        assert!(lifecycle::write_uninstall_request(&root).unwrap());
        assert_eq!(
            requested_choice(&root, &leases, || {
                assert!(!marker.exists());
                assert!(leases.holds(BlurReason::NativeDialog));
                Ok(choice)
            })
            .unwrap(),
            choice
        );
        assert!(!leases.suppressed());
        assert_eq!(
            requested_choice(&root, &leases, || panic!("duplicate prompt")).unwrap(),
            None
        );
    }
    fs::write(&marker, br#"{"keep":false}"#).unwrap();
    assert_eq!(
        requested_choice(&root, &leases, || panic!("invalid request")).unwrap(),
        None
    );
    fs::remove_dir_all(root).unwrap();
}
