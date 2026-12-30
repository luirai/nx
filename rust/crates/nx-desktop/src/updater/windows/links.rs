//! IShellLinkW and IPersistFile on a private STA. Never call Resolve, which can
//! search the network, show UI, or silently retarget a broken shortcut.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};

type Ptr = *mut c_void;
struct Com(Ptr);
struct Sta;
impl Sta {
    fn new() -> Result<Self> {
        hr(unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) })?;
        Ok(Self)
    }
}
impl Drop for Sta {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
fn hr(code: i32) -> Result<()> {
    if code < 0 {
        Err(err(format!("Shell link HRESULT {code:#x}")))
    } else {
        Ok(())
    }
}
// SAFETY: COM pointers stay on their creating STA. Each invocation uses the
// corresponding documented IUnknown, IShellLinkW or IPersistFile ABI slot.
macro_rules! call{
    ($obj:expr,$slot:expr,$ret:ty $(,$ty:ty=>$arg:expr)*)=>{
        {
            let p:Ptr=$obj;
            let f:unsafe extern "system" fn(Ptr,$($ty),*)->$ret=unsafe{std::mem::transmute(*(*(p as *const *const Ptr)).add($slot))};
            unsafe{f(p,$($arg),*)}
        }
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        call!(self.0, 2, u32);
    }
}
struct Link {
    link: Com,
    file: Com,
}
fn text16(buf: &[u16]) -> Result<String> {
    let len = buf
        .iter()
        .position(|c| *c == 0)
        .ok_or_else(|| err("link field truncated"))?;
    String::from_utf16(&buf[..len]).map_err(|_| err("invalid shortcut"))
}
impl Link {
    fn open(path: &Path) -> Result<Self> {
        safe(path)?;
        let item = Self::create()?;
        hr(call!(item.file.0,5,i32,*const u16=>wide(path).as_ptr(),u32=>0))?;
        Ok(item)
    }
    fn create() -> Result<Self> {
        let mut p = null_mut();
        let iid = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
        hr(unsafe {
            CoCreateInstance(&ShellLink, null_mut(), CLSCTX_INPROC_SERVER, &iid, &mut p)
        })?;
        let link = Com(p);
        let persist = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);
        let mut file = null_mut();
        hr(call!(p,0,i32,*const GUID=>&persist,*mut Ptr=>&mut file))?;
        let file = Com(file);
        Ok(Self { link, file })
    }
    fn target(&self) -> Result<String> {
        let mut buf = vec![0; 32768];
        hr(call!(self.link.0,3,i32,*mut u16=>buf.as_mut_ptr(),i32=>32768,Ptr=>null_mut(),u32=>4))?;
        text16(&buf)
    }
    fn field(&self, slot: usize) -> Result<String> {
        let mut buf = vec![0; 32768];
        hr(call!(self.link.0,slot,i32,*mut u16=>buf.as_mut_ptr(),i32=>32768))?;
        text16(&buf)
    }
    fn icon(&self) -> Result<(String, i32)> {
        let mut buf = vec![0; 32768];
        let mut index = 0;
        hr(call!(self.link.0,16,i32,*mut u16=>buf.as_mut_ptr(),i32=>32768,*mut i32=>&mut index))?;
        Ok((text16(&buf)?, index))
    }
    fn rewrite(&self, old: &Path, new: &Path, temp: &Path) -> Result<()> {
        let work = self.field(8)?;
        let args = self.field(10)?;
        let (mut icon, index) = self.icon()?;
        hr(call!(self.link.0,20,i32,*const u16=>wide(new).as_ptr()))?;
        if icon.eq_ignore_ascii_case(&old.to_string_lossy()) {
            icon = new.to_string_lossy().into_owned();
            hr(call!(self.link.0,17,i32,*const u16=>wide(new).as_ptr(),i32=>index))?;
        }
        // Saving the original COM object preserves the AppID property store.
        hr(call!(self.file.0,6,i32,*const u16=>wide(temp).as_ptr(),i32=>0))?;
        let saved = Self::open(temp)?;
        require(
            saved.target()?.eq_ignore_ascii_case(&new.to_string_lossy())
                && saved.field(8)? == work
                && saved.field(10)? == args
                && saved.icon()? == (icon, index),
        )
    }
}
fn folder(id: &GUID) -> Result<PathBuf> {
    let mut p = null_mut();
    // SAFETY: shell32 returns a CoTaskMem-allocated, terminated UTF-16 path.
    unsafe {
        hr(SHGetKnownFolderPath(
            id,
            KF_FLAG_DONT_VERIFY as u32,
            null_mut(),
            &mut p,
        ))?;
        let mut len = 0;
        while *p.add(len) != 0 {
            len += 1
        }
        let text = String::from_utf16(std::slice::from_raw_parts(p, len));
        CoTaskMemFree(p.cast());
        safe(Path::new(&text.map_err(|_| err("invalid shell folder"))?))
    }
}
fn permitted(path: &Path) -> Result<()> {
    let path = safe(path)?;
    require(
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
            && (path.parent() == Some(folder(&FOLDERID_Desktop)?.as_path())
                || path.starts_with(folder(&FOLDERID_StartMenu)?))
            && !path.components().any(|s| {
                ["_data", "snapshots", ".nx-update", "_wip"]
                    .iter()
                    .any(|name| s.as_os_str().eq_ignore_ascii_case(name))
            }),
    )
}
fn bytes(path: &Path) -> Result<Value> {
    Ok(Value {
        kind: 0,
        data: STANDARD.encode(read(path, METADATA_LIMIT)?),
    })
}
pub(super) fn read_link(path: &Path) -> Result<Option<Value>> {
    permitted(path)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    Ok(Some(bytes(path)?))
}
pub(super) fn replace(path: &Path, before: &Value, after: &Value) -> Result<()> {
    permitted(path)?;
    let raw = STANDARD
        .decode(&after.data)
        .map_err(|_| err("invalid link backup"))?;
    require(after.kind == 0 && raw.len() <= METADATA_LIMIT)?;
    atomic::atomic_replace_guarded(path, &raw, || {
        if bytes(path).ok().as_ref() != Some(before) {
            return Err(nx_vault::Error::Io(err("shortcut changed")));
        }
        Ok(())
    })
    .map_err(|e| err(e.to_string()))?;
    let _sta = Sta::new()?;
    Link::open(path)?.target()?;
    require(bytes(path)? == *after)
}
pub(super) fn register(exe: &Path) -> Result<()> {
    let _sta = Sta::new()?;
    let dir = folder(&FOLDERID_Programs)?;
    register_in(&dir, exe)
}

fn register_in(dir: &Path, exe: &Path) -> Result<()> {
    let path = safe(&dir.join("nx.lnk"))?;
    let legacy = safe(&dir.join("ChatGPTnx.lnk"))?;
    let owned = |p: &Path| -> Result<bool> {
        if !p.try_exists()? {
            return Ok(false);
        }
        let link = Link::open(p)?;
        let work = link.field(8)?;
        Ok(link.target()?.eq_ignore_ascii_case(&exe.to_string_lossy())
            && safe_args(&link.field(10)?, exe)
            && (work.is_empty()
                || work
                    .trim_end_matches('\\')
                    .eq_ignore_ascii_case(&exe.parent().unwrap().to_string_lossy())))
    };
    // MoveFileW fails if a different shortcut appeared in the meantime.
    let publish =
        |from: &Path| succeeded(unsafe { MoveFileW(wide(from).as_ptr(), wide(&path).as_ptr()) });
    if path.try_exists()? {
        require(owned(&path)?)?;
        if owned(&legacy)? {
            let before = bytes(&legacy)?;
            require(owned(&legacy)? && bytes(&legacy)? == before)?;
            fs::remove_file(legacy)?;
        }
        return Ok(());
    }
    if owned(&legacy)? {
        return publish(&legacy);
    }
    let temp = safe(&dir.join(format!(".nx-{}.lnk", random_token()?)))?;
    require(!temp.try_exists()?)?;
    let link = Link::create()?;
    hr(call!(link.link.0,20,i32,*const u16=>wide(exe).as_ptr()))?;
    hr(call!(link.link.0,9,i32,*const u16=>wide(exe.parent().unwrap()).as_ptr()))?;
    let result = (|| {
        hr(call!(link.file.0,6,i32,*const u16=>wide(&temp).as_ptr(),i32=>0))?;
        require(owned(&temp)?)?;
        publish(&temp)
    })();
    if result.is_err() && safe(&temp)?.try_exists()? {
        fs::remove_file(temp)?;
    }
    result
}

#[test]
fn start_menu_creates_migrates_and_preserves_foreign_shortcuts() {
    let _sta = Sta::new().unwrap();
    let dir = std::env::temp_dir().join(random_token().unwrap());
    fs::create_dir(&dir).unwrap();
    let exe = dir.join(NAME);
    fs::write(&exe, b"fixture").unwrap();
    let path = dir.join("nx.lnk");
    let legacy = dir.join("ChatGPTnx.lnk");
    register_in(&dir, &exe).unwrap();
    let before = bytes(&path).unwrap();
    fs::rename(&path, &legacy).unwrap();
    register_in(&dir, &exe).unwrap();
    assert!(!legacy.exists());
    assert_eq!(bytes(&path).unwrap(), before);
    fs::copy(&path, &legacy).unwrap();
    assert!(register_in(&dir, &dir.join("other.exe")).is_err());
    assert!(legacy.is_file());
    register_in(&dir, &exe).unwrap();
    assert!(!legacy.exists());
    fs::remove_dir_all(dir).unwrap();
}

fn scan(dir: &Path, depth: usize, list: &mut Vec<PathBuf>) -> Result<()> {
    if !dir.try_exists()? {
        return Ok(());
    }
    for item in fs::read_dir(dir)? {
        let path = item?.path();
        if safe(&path).is_err() {
            continue;
        }
        if path.is_dir() && depth > 0 {
            if !["_data", "snapshots", "_wip", ".nx-update"]
                .iter()
                .any(|n| path.file_name().unwrap().eq_ignore_ascii_case(n))
            {
                scan(&path, depth - 1, list)?;
            }
        } else if path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("lnk"))
            && path.is_file()
        {
            list.push(path);
        }
    }
    Ok(())
}
pub(super) fn collect(old: &Path, new: Option<&Path>) -> Result<Vec<Change>> {
    let _sta = Sta::new()?;
    let mut files = vec![];
    scan(&folder(&FOLDERID_Desktop)?, 0, &mut files)?;
    scan(&folder(&FOLDERID_StartMenu)?, 12, &mut files)?;
    let mut result = vec![];
    for path in files {
        let Ok(before) = bytes(&path) else { continue };
        let Ok(link) = Link::open(&path) else {
            continue;
        };
        if !link
            .target()
            .is_ok_and(|target| target.eq_ignore_ascii_case(&old.to_string_lossy()))
        {
            continue;
        }
        let work = link.field(8)?;
        if !work.is_empty()
            && !work
                .trim_end_matches('\\')
                .eq_ignore_ascii_case(&old.parent().unwrap().to_string_lossy())
        {
            continue;
        }
        permitted(&path)?;
        require(bytes(&path)? == before)?;
        let after = if let Some(new) = new {
            let temp = safe(&path.with_file_name(format!(".nx-{}.lnk", random_token()?)))?;
            require(!temp.try_exists()?)?;
            let saved = link.rewrite(old, new, &temp).and_then(|()| bytes(&temp));
            if safe(&temp)?.try_exists()? {
                fs::remove_file(&temp)?
            }
            saved?
        } else {
            before.clone()
        };
        result.push(Change {
            key: Entry::Link(path),
            before: Some(before),
            after,
        });
    }
    Ok(result)
}

#[test]
fn private_shell_link_round_trip_keeps_arguments_working_directory_and_icon() {
    let _sta = Sta::new().unwrap();
    let root = std::env::temp_dir().join(format!("链接 {}", random_token().unwrap()));
    fs::create_dir(&root).unwrap();
    let old = root.join(NAME);
    let new = root.join("nx.exe");
    let link = root.join("before.lnk");
    let temp = root.join("after.lnk");
    fs::write(&old, b"fixture").unwrap();
    let source = Link::create().unwrap();
    hr(call!(source.link.0,20,i32,*const u16=>wide(&old).as_ptr())).unwrap();
    hr(call!(source.link.0,9,i32,*const u16=>wide(&root).as_ptr())).unwrap();
    hr(call!(source.link.0,11,i32,*const u16=>wide("--home \"test\"").as_ptr())).unwrap();
    hr(call!(source.link.0,17,i32,*const u16=>wide(&old).as_ptr(),i32=>1)).unwrap();
    hr(call!(source.file.0,6,i32,*const u16=>wide(&link).as_ptr(),i32=>0)).unwrap();
    drop(source);
    let backup = bytes(&link).unwrap();
    Link::open(&link)
        .unwrap()
        .rewrite(&old, &new, &temp)
        .unwrap();
    assert_eq!(backup, bytes(&link).unwrap());
    let migrated = Link::open(&temp).unwrap();
    assert_eq!(migrated.target().unwrap(), new.to_string_lossy());
    assert_eq!(migrated.field(10).unwrap(), "--home \"test\"");
    assert_eq!(
        migrated.icon().unwrap(),
        (new.to_string_lossy().into_owned(), 1)
    );
    drop(migrated);
    fs::remove_dir_all(root).unwrap();
}
