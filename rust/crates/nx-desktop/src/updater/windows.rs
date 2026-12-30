//! Windows effects used by the journal. No HKLM, StartupApproved or arbitrary keys.
use super::*;
use install::require;
use std::{
    ffi::c_void,
    os::windows::{
        ffi::OsStrExt,
        io::{FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
};
use transaction::{Change, Desktop, Entry, Journal, Value};
use windows_sys::{
    core::GUID,
    Win32::{
        Foundation::*,
        Security::{Authorization::*, *},
        Storage::FileSystem::*,
        System::{Com::*, Registry::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};
mod links;

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ChatGPTnx";
const ONCE: &str = r"Software\Microsoft\Windows\CurrentVersion\RunOnce";
const RUN: &str = crate::shell::AUTOSTART_KEY;
fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}
fn win(code: u32) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(Error::from_raw_os_error(code as i32))
    }
}
fn succeeded(value: i32) -> Result<()> {
    if value != 0 {
        Ok(())
    } else {
        Err(Error::last_os_error())
    }
}

pub(super) fn space(root: &Path, needed: u64) -> Result<()> {
    let mut free = 0;
    // SAFETY: NUL-terminated path and writable u64 out parameter.
    succeeded(unsafe {
        GetDiskFreeSpaceExW(wide(root).as_ptr(), &mut free, null_mut(), null_mut())
    })?;
    require(free >= needed)
}

pub(super) fn security(path: &Path) -> Result<()> {
    no_zone(path)?;
    require_integrity(integrity(path)?)
}
fn require_integrity(level: u32) -> Result<()> {
    require(level >= 8192)
}

pub(super) fn no_zone(path: &Path) -> Result<()> {
    let mut zone = path.as_os_str().to_owned();
    zone.push(":Zone.Identifier");
    match File::open(zone) {
        Ok(_) => Err(err("zone marked image")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn integrity(path: &Path) -> Result<u32> {
    let (mut dacl, mut sacl, mut descriptor) = (null_mut(), null_mut(), null_mut());
    // SAFETY: ACLs are borrowed from descriptor until LocalFree. GetAce returns
    // a pointer to the ACE header, followed by the mask and inline label SID.
    unsafe {
        win(GetNamedSecurityInfoW(
            wide(path).as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut dacl,
            &mut sacl,
            &mut descriptor,
        ))?;
        let result = (|| {
            require(!dacl.is_null() && IsValidAcl(dacl) != 0 && (*dacl).AceCount > 0)?;
            let mut level = 8192;
            if !sacl.is_null() {
                require(IsValidAcl(sacl) != 0)?;
                for i in 0..(*sacl).AceCount {
                    let mut ace = null_mut();
                    succeeded(GetAce(sacl, i.into(), &mut ace))?;
                    let label = ace.cast::<SYSTEM_MANDATORY_LABEL_ACE>();
                    if (*label).Header.AceType == 17 {
                        let sid = std::ptr::addr_of_mut!((*label).SidStart).cast();
                        require(IsValidSid(sid) != 0 && *GetSidSubAuthorityCount(sid) == 1)?;
                        level = level.min(*GetSidSubAuthority(sid, 0));
                    }
                }
            }
            Ok(level)
        })();
        LocalFree(descriptor);
        result
    }
}

pub(super) fn publish(source: &Path, dest: &Path, replace: bool) -> Result<()> {
    let flags = MOVEFILE_WRITE_THROUGH
        | if replace {
            MOVEFILE_REPLACE_EXISTING
        } else {
            0
        };
    // No MOVEFILE_COPY_ALLOWED. A different volume or a foreign target must fail.
    succeeded(unsafe { MoveFileExW(wide(source).as_ptr(), wide(dest).as_ptr(), flags) })
}

pub(super) fn check_window(hwnd: isize, pid: u32, deadline: Instant) -> Result<()> {
    let mut class = [0; 128];
    let mut owner = 0;
    let window = hwnd as HWND;
    // SAFETY: user32 validates borrowed HWNDs, output buffers remain live throughout.
    unsafe {
        require(GetWindowThreadProcessId(window, &mut owner) != 0 && owner == pid)?;
        let n = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32);
        require(
            n > 0
                && class[..n as usize]
                    .iter()
                    .copied()
                    .eq(crate::shell::TRAY_WINDOW_CLASS.encode_utf16()),
        )?;
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(250) as u32;
        if timeout == 0
            || SendMessageTimeoutW(
                window,
                WM_NULL,
                0,
                0,
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                timeout,
                null_mut(),
            ) == 0
        {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct System {
    child: Option<health::Probe>,
}

impl Desktop for System {
    fn check_security(&self, path: &Path) -> Result<()> {
        security(path)
    }
    fn read(&self, key: &Entry) -> Result<Option<Value>> {
        match key {
            Entry::Link(p) => links::read_link(p),
            _ => reg(key),
        }
    }
    fn compare_write(&mut self, c: &Change, undo: bool) -> Result<()> {
        let (before, after) = if undo {
            (Some(&c.after), c.before.as_ref())
        } else {
            (c.before.as_ref(), Some(&c.after))
        };
        if let Entry::Link(path) = &c.key {
            return links::replace(
                path,
                before.ok_or_else(|| err("missing link backup"))?,
                after.ok_or_else(|| err("missing link target"))?,
            );
        }
        set(&c.key, before, after)
    }
    fn probe(&mut self, root: &Path, j: &Journal) -> Result<()> {
        self.child = Some(health::Probe::launch(root, j)?);
        self.child.as_mut().unwrap().wait(root, j)
    }
    fn alive(&mut self) -> Result<()> {
        self.child.as_mut().ok_or_else(|| err("no child"))?.check()
    }
    fn stop(&mut self) -> Result<()> {
        if let Some(child) = self.child.as_mut() {
            child.stop()?
        }
        Ok(())
    }
    fn restart(&mut self, root: &Path, j: &Journal) -> Result<()> {
        let token = random_token()?;
        let launch = Launch {
            executable: j.old.verify(root)?,
            batch: fresh_batch(&root.join("_wip/update"), &token)?,
            version: j.old.build.display_version.clone(),
            image: j.old.image.clone(),
            token,
        };
        let result = start_checked(&mut SystemApply, &launch, true);
        let _ = maintenance::clean_batch(&launch.batch, false);
        require(result?)
    }
}

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}
fn key_name(item: &Entry) -> Result<(&str, &str)> {
    let (key, name) = match item {
        Entry::Run(name) => (RUN, name),
        Entry::Once(name) if name.strip_prefix("!nx-").is_some_and(valid_token) => (ONCE, name),
        Entry::Uninstall(name) | Entry::OwnedField { name, .. }
            if matches!(
                name.as_str(),
                "DisplayName"
                    | "DisplayVersion"
                    | "DisplayIcon"
                    | "InstallLocation"
                    | "UninstallString"
                    | "QuietUninstallString"
            ) =>
        {
            (UNINSTALL, name)
        }
        _ => return Err(err("unrecognized registry item")),
    };
    require(!name.contains('\0'))?;
    Ok((key, name))
}
fn open(path: &str) -> Result<Option<Key>> {
    let mut key = null_mut();
    // SAFETY: only the fixed HKCU paths above are opened and the handle is owned.
    match unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            wide(path).as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut key,
        )
    } {
        2 | 3 => Ok(None),
        code => {
            win(code)?;
            Ok(Some(Key(key)))
        }
    }
}
fn query(k: &Key, name: &str) -> Result<Option<Value>> {
    let mut kind = 0;
    let mut bytes = 65536;
    let mut buf = vec![0u16; 32768];
    // SAFETY: byte count covers the UTF-16 buffer, never decoded on failure.
    match unsafe {
        RegQueryValueExW(
            k.0,
            wide(name).as_ptr(),
            null(),
            &mut kind,
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    } {
        2 => return Ok(None),
        code => win(code)?,
    }
    require(matches!(kind, REG_SZ | REG_EXPAND_SZ) && bytes >= 2 && bytes % 2 == 0)?;
    buf.truncate(bytes as usize / 2);
    require(buf.pop() == Some(0) && !buf.contains(&0))?;
    Ok(Some(Value {
        kind,
        data: String::from_utf16(&buf).map_err(|_| err("invalid registry text"))?,
    }))
}
// UninstallString is written last and undone first. Other fields can only
// be mutated while the original command still owns this registration.
fn owner_matches(
    item: &Entry,
    location: Option<&Value>,
    command: Option<&Value>,
    writing: bool,
) -> bool {
    let Entry::OwnedField {
        name,
        location: expected,
        command: original,
        updated,
    } = item
    else {
        return false;
    };
    location == Some(expected)
        && (command == Some(original)
            || ((!writing || name == "UninstallString") && command == Some(updated)))
}

fn check_owner(key: &Key, item: &Entry, writing: bool) -> Result<bool> {
    if !matches!(item, Entry::OwnedField { .. }) {
        return Ok(!writing || !matches!(item, Entry::Uninstall(_)));
    }
    Ok(owner_matches(
        item,
        query(key, "InstallLocation")?.as_ref(),
        query(key, "UninstallString")?.as_ref(),
        writing,
    ))
}

fn reg(item: &Entry) -> Result<Option<Value>> {
    let (path, name) = key_name(item)?;
    match open(path)? {
        Some(k) if check_owner(&k, item, false)? => query(&k, name),
        Some(_) => Ok(None),
        None => Ok(None),
    }
}
fn set(item: &Entry, before: Option<&Value>, after: Option<&Value>) -> Result<()> {
    let (path, name) = key_name(item)?;
    edit_key(
        path,
        matches!(item, Entry::Once(_)) && before.is_none(),
        |key, _| {
            require(check_owner(key, item, true)? && query(key, name)?.as_ref() == before)?;
            write_value(key, name, after)
        },
    )
}

fn edit_key(path: &str, create: bool, edit: impl FnOnce(&Key, bool) -> Result<()>) -> Result<()> {
    let access = KEY_QUERY_VALUE | KEY_SET_VALUE;
    // The comparison and mutation use the same KTM transaction. Never fall back
    // to a blind write if transactions are disabled or another writer wins.
    unsafe {
        let tx = CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 5000, null());
        if tx == INVALID_HANDLE_VALUE {
            return Err(Error::last_os_error());
        }
        let _tx = OwnedHandle::from_raw_handle(tx);
        let mut h = null_mut();
        let mut disposition = 0;
        if create {
            win(RegCreateKeyTransactedW(
                HKEY_CURRENT_USER,
                wide(path).as_ptr(),
                0,
                null(),
                0,
                access,
                null(),
                &mut h,
                &mut disposition,
                tx,
                null(),
            ))?;
        } else {
            win(RegOpenKeyTransactedW(
                HKEY_CURRENT_USER,
                wide(path).as_ptr(),
                0,
                access,
                &mut h,
                tx,
                null(),
            ))?;
        }
        let key = Key(h);
        edit(&key, disposition == REG_CREATED_NEW_KEY)?;
        drop(key);
        succeeded(CommitTransaction(tx))
    }
}

fn write_value(key: &Key, name: &str, after: Option<&Value>) -> Result<()> {
    let h = key.0;
    unsafe {
        if let Some(v) = after {
            require(matches!(v.kind, REG_SZ | REG_EXPAND_SZ) && !v.data.contains('\0'))?;
            let raw = wide(&v.data);
            win(RegSetValueExW(
                h,
                wide(name).as_ptr(),
                0,
                v.kind,
                raw.as_ptr().cast(),
                (raw.len() * 2) as u32,
            ))?;
        } else {
            win(RegDeleteValueW(h, wide(name).as_ptr()))?;
        }
        Ok(())
    }
}

fn run_values() -> Result<Vec<(String, Value)>> {
    let mut result = vec![];
    if let Some(k) = open(RUN)? {
        let mut buf = vec![0; 16384];
        for i in 0.. {
            let mut len = buf.len() as u32;
            // SAFETY: RegEnumValueW bounds the name in UTF-16 units.
            match unsafe {
                RegEnumValueW(
                    k.0,
                    i,
                    buf.as_mut_ptr(),
                    &mut len,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            } {
                ERROR_NO_MORE_ITEMS => break,
                code => win(code)?,
            }
            let Ok(name) = String::from_utf16(&buf[..len as usize]) else {
                continue;
            };
            if let Ok(Some(value)) = query(&k, &name) {
                result.push((name, value));
            }
        }
    }
    Ok(result)
}

fn arguments<'a>(s: &'a str, exe: &Path) -> Option<&'a str> {
    let s = s.trim();
    let path = exe.to_str()?;
    let (file, args) = if let Some(rest) = s.strip_prefix('"') {
        rest.split_once('"')?
    } else {
        if path.contains(char::is_whitespace) && !s.eq_ignore_ascii_case(path) {
            return None;
        }
        s.split_at_checked(path.len())?
    };
    (file.eq_ignore_ascii_case(path) && (args.is_empty() || args.starts_with([' ', '\t'])))
        .then_some(args)
}

fn safe_args(args: &str, exe: &Path) -> bool {
    let args = args.trim();
    args.is_empty()
        || args.eq_ignore_ascii_case(&format!("--home \"{}\"", exe.parent().unwrap().display()))
}
fn owned_uninstall(exe: &Path) -> Result<bool> {
    let read = |k: &str| reg(&Entry::Uninstall(k.into()));
    Ok(owns(
        exe,
        read("InstallLocation")?,
        read("UninstallString")?,
    ))
}
fn owns(exe: &Path, location: Option<Value>, command: Option<Value>) -> bool {
    location.is_some_and(|v| {
        v.data
            .trim_end_matches(['\\', '/'])
            .eq_ignore_ascii_case(&exe.parent().unwrap().to_string_lossy())
    }) && command
        .is_some_and(|v| arguments(&v.data, exe).is_some_and(|args| args.trim() == "--uninstall"))
}

fn delete_uninstall(exe: &Path) -> Result<()> {
    // Re-check both owner fields through the transacted handle. A replacement
    // registration must survive even when it races an uninstall.
    unsafe {
        let tx = CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 5000, null());
        if tx == INVALID_HANDLE_VALUE {
            return Err(Error::last_os_error());
        }
        let _tx = OwnedHandle::from_raw_handle(tx);
        let mut h = null_mut();
        let path = wide(UNINSTALL);
        win(RegOpenKeyTransactedW(
            HKEY_CURRENT_USER,
            path.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut h,
            tx,
            null(),
        ))?;
        let key = Key(h);
        require(owns(
            exe,
            query(&key, "InstallLocation")?,
            query(&key, "UninstallString")?,
        ))?;
        drop(key);
        win(RegDeleteKeyTransactedW(
            HKEY_CURRENT_USER,
            path.as_ptr(),
            0,
            0,
            tx,
            null(),
        ))?;
        succeeded(CommitTransaction(tx))
    }
}

pub(super) fn changes(
    root: &Path,
    old: &InstallIdentity,
    next: &InstallIdentity,
) -> Result<Vec<Change>> {
    let exe = root.join(&old.name);
    let target = root.join(&next.name);
    let quoted = crate::shell::autostart_command(&target);
    let mut list = Vec::new();
    if exe != target {
        for (name, before) in run_values()? {
            if let Some(args) = arguments(&before.data, &exe) {
                require(safe_args(args, &exe))?;
                let after = Value {
                    kind: before.kind,
                    data: format!("{quoted}{args}"),
                };
                list.push(Change {
                    key: Entry::Run(name),
                    before: Some(before),
                    after,
                });
            }
        }
        list.extend(links::collect(&exe, Some(&target))?);
    }
    let location = reg(&Entry::Uninstall("InstallLocation".into()))?;
    let command = reg(&Entry::Uninstall("UninstallString".into()))?;
    if owns(&exe, location.clone(), command.clone()) {
        let location = location.unwrap();
        let command = command.unwrap();
        let updated = Value {
            kind: command.kind,
            data: format!("{quoted} --uninstall"),
        };
        for (name, data) in [
            ("DisplayName", "nx".into()),
            ("DisplayVersion", next.build.display_version.clone()),
            ("DisplayIcon", format!("{quoted},0")),
            ("QuietUninstallString", format!("{quoted} --uninstall")),
            ("UninstallString", format!("{quoted} --uninstall")),
        ] {
            let key = Entry::OwnedField {
                name: name.into(),
                location: location.clone(),
                command: command.clone(),
                updated: updated.clone(),
            };
            let before = reg(&key)?;
            if before.is_none() {
                continue;
            }
            if name.ends_with("UninstallString") {
                require(
                    before
                        .as_ref()
                        .and_then(|v| arguments(&v.data, &exe))
                        .is_some_and(|s| s.trim() == "--uninstall"),
                )?;
            }
            let after = Value {
                kind: before.as_ref().map_or(REG_SZ, |v| v.kind),
                data,
            };
            if before.as_ref() != Some(&after) {
                list.push(Change { key, before, after })
            }
        }
    }
    Ok(list)
}

fn string_value(data: String) -> Value {
    Value { kind: REG_SZ, data }
}

fn run_owned(value: &Value, exe: &Path) -> bool {
    arguments(&value.data, exe).is_some_and(|a| safe_args(a, exe))
}

// None migrates an existing opt-in only. Both names are modified atomically,
// and a different program's "nx" or a second installation is never replaced.
pub(crate) fn autostart(exe: &Path, enable: Option<bool>) -> Result<()> {
    const LEGACY: &str = "ChatGPTnx";
    let name = crate::shell::AUTOSTART_VALUE;
    if enable.is_none() && !reg(&Entry::Run(LEGACY.into()))?.is_some_and(|v| run_owned(&v, exe)) {
        return Ok(());
    }
    edit_key(RUN, true, |key, _| {
        let old = query(key, LEGACY)?.filter(|v| run_owned(v, exe));
        let current = query(key, name)?;
        if enable == Some(false) {
            if current.is_some_and(|v| run_owned(&v, exe)) {
                write_value(key, name, None)?;
            }
        } else if enable == Some(true) || old.is_some() {
            if let Some(v) = current {
                require(run_owned(&v, exe))?;
            } else {
                let command = old
                    .clone()
                    .unwrap_or_else(|| string_value(crate::shell::autostart_command(exe)));
                write_value(key, name, Some(&command))?;
            }
        }
        if old.is_some() {
            write_value(key, LEGACY, None)?;
        }
        Ok(())
    })
}

fn registration(exe: &Path) -> [(&'static str, String); 5] {
    let quoted = crate::shell::autostart_command(exe);
    [
        ("DisplayName", "nx".into()),
        ("DisplayVersion", crate::assets::PRODUCT_VERSION.into()),
        (
            "InstallLocation",
            exe.parent().unwrap().to_string_lossy().into_owned(),
        ),
        ("DisplayIcon", format!("{quoted},0")),
        ("UninstallString", format!("{quoted} --uninstall")),
    ]
}

pub(crate) fn register_installation(exe: &Path) {
    // Retain the legacy subkey so existing uninstallers and upgrade journals
    // still identify this installation. Failed optional integrations retry on startup.
    let _ = edit_key(UNINSTALL, true, |key, fresh| {
        require(
            fresh
                || owns(
                    exe,
                    query(key, "InstallLocation")?,
                    query(key, "UninstallString")?,
                ),
        )?;
        for (name, text) in registration(exe) {
            let value = string_value(text);
            if query(key, name)?.as_ref() != Some(&value) {
                write_value(key, name, Some(&value))?;
            }
        }
        Ok(())
    });
    let _ = autostart(exe, None);
    let _ = links::register(exe);
}

#[test]
fn nx_registration_keeps_installation_and_command_ownership() {
    let exe = Path::new(r"D:\Tools\ChatGPTnx\ChatGPTnx.exe");
    let values = registration(exe);
    let read = |name| {
        values
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| string_value(v.clone()))
    };
    assert_eq!(read("DisplayName").unwrap().data, "nx");
    assert_eq!(crate::shell::AUTOSTART_VALUE, "nx");
    assert!(owns(exe, read("InstallLocation"), read("UninstallString")));
    assert!(run_owned(
        &string_value(crate::shell::autostart_command(exe)),
        exe
    ));
    assert!(!run_owned(
        &string_value(r#""D:\Other\nx.exe""#.into()),
        exe
    ));
    assert!(!run_owned(&read("UninstallString").unwrap(), exe));
}

pub(crate) fn remove_owned(exe: &Path) -> Result<()> {
    for (name, value) in run_values()? {
        if arguments(&value.data, exe).is_some_and(|a| safe_args(a, exe)) {
            set(&Entry::Run(name), Some(&value), None)?;
        }
    }
    for link in links::collect(exe, None)? {
        if let Entry::Link(path) = link.key {
            if links::read_link(&path)? == link.before {
                fs::remove_file(safe(&path)?)?
            }
        }
    }
    if owned_uninstall(exe)? {
        delete_uninstall(exe)?;
    }
    Ok(())
}

#[test]
fn rejects_zone_and_low_integrity_and_leaves_zone_intact() {
    let path = std::env::temp_dir().join(format!("{}.tmp", random_token().unwrap()));
    fs::write(&path, b"test").unwrap();
    assert!(require_integrity(4096).is_err());
    assert!(require_integrity(8192).is_ok());
    let level = integrity(&path).unwrap();
    assert_eq!(security(&path).is_ok(), level >= 8192);
    let stream = format!("{}:Zone.Identifier", path.display());
    fs::write(&stream, b"[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
    assert!(no_zone(&path).is_err());
    assert_eq!(fs::read(stream).unwrap(), b"[ZoneTransfer]\r\nZoneId=3\r\n");
    fs::remove_file(path).unwrap();
}

#[test]
fn exact_autostart_and_uninstall_command_ownership() {
    let exe = Path::new(r"D:\应用 路径\ChatGPTnx.exe");
    let quoted = crate::shell::autostart_command(exe);
    let cmd = format!("{quoted} --home \"D:\\应用 路径\"");
    assert!(safe_args(arguments(&cmd, exe).unwrap(), exe));
    assert!(arguments(&format!("{quoted}suffix"), exe).is_none());
    assert!(
        arguments(&format!("{quoted} --uninstall"), exe).is_some_and(|a| a.trim() == "--uninstall")
    );
    assert!(arguments(r#""D:\other\ChatGPTnx.exe" --uninstall"#, exe).is_none());
    assert!(!safe_args(" --apply-update spoof", exe));
    let location = Some(Value {
        kind: REG_SZ,
        data: exe.parent().unwrap().display().to_string(),
    });
    let command = Some(Value {
        kind: REG_SZ,
        data: format!("{quoted} --uninstall"),
    });
    assert!(owns(exe, location.clone(), command.clone()));
    assert!(!owns(exe, None, command));
    assert!(!owns(exe, location.clone(), None));
    assert!(!owns(
        &exe.with_file_name("nx.exe"),
        location,
        Some(Value {
            kind: REG_SZ,
            data: format!("{quoted} --uninstall")
        })
    ));
}

#[test]
fn concurrent_uninstall_takeover_blocks_write_and_undo() {
    let value = |s: &str| Value {
        kind: REG_SZ,
        data: s.into(),
    };
    let location = value("original root");
    let command = value("original command");
    let updated = value("new command");
    let other = value("foreign");
    let field = Entry::OwnedField {
        name: "DisplayVersion".into(),
        location: location.clone(),
        command: command.clone(),
        updated: updated.clone(),
    };
    assert!(owner_matches(&field, Some(&location), Some(&command), true));
    for writing in [false, true] {
        assert!(!owner_matches(
            &field,
            Some(&other),
            Some(&command),
            writing
        ));
        assert!(!owner_matches(
            &field,
            Some(&location),
            Some(&other),
            writing
        ));
    }
    assert!(!owner_matches(
        &field,
        Some(&location),
        Some(&updated),
        true
    ));
}
