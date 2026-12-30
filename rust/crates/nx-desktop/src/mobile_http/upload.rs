use super::{fields, token, Desktop, Dispatch, Mode, Response};
use nx_vault::{atomic::assert_safe_path, json::Json};
use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub(crate) const PATH: &str = "/v2/files/upload";
pub(crate) const BODY_LIMIT: usize = 34 * 1024;
const CHUNK: usize = 24 * 1024;
const MAX_FILE: u64 = 25 * 1024 * 1024;
const MAX_ACTIVE: usize = 4;
const IDLE: u64 = 120;
const RECEIPT_TTL: u64 = 120;
const MAX_RECEIPTS: usize = 64;

#[derive(Default)]
pub(super) struct Uploads {
    active: BTreeMap<[u8; 32], Upload>,
    completed: VecDeque<Receipt>,
}

// Keep the actual collision-resolved name, never the file or its contents.
// Reading a receipt must not republish the file or extend its lifetime.
struct Receipt {
    owner: [u8; 32],
    id: String,
    mode: Mode,
    scope: String,
    committed: u64,
    result: Json,
}

struct Upload {
    id: String,
    mode: Mode,
    scope: String,
    root: PathBuf,
    filename: String,
    path: PathBuf,
    file: Option<File>,
    size: u64,
    received: u64,
    touched: u64,
}

impl Drop for Upload {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = fs::remove_file(&self.path);
    }
}

// A reference is a single line of editable text. Preserve ordinary spaces and
// emoji joiners, but reject line breaks and invisible direction overrides.
fn unsafe_text(c: char) -> bool {
    c.is_control()
        || (c.is_whitespace() && c != ' ')
        || matches!(
            c,
            '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}'
        )
}

fn safe_filename(name: &str) -> bool {
    if name.is_empty()
        || name.encode_utf16().count() > 120
        || name.starts_with([' ', '.'])
        || name.ends_with([' ', '.'])
        || name.contains("..")
        || name
            .chars()
            .any(|c| unsafe_text(c) || r#"<>:"/\|?*"#.contains(c))
    {
        return false;
    }
    !reserved_component(name)
}

fn reserved_component(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

// Only the desktop chooses the inbox. Do not turn a device/UNC namespace
// into a link, or silently change the filename through lossy conversion.
fn file_reference(target: &Path) -> Option<&str> {
    let text = target.to_str()?;
    if !target.is_absolute() || text.chars().any(unsafe_text) {
        return None;
    }
    #[cfg(windows)]
    let text = {
        let path = text.strip_prefix(r"\\?\").unwrap_or(text);
        let [drive, b':', b'\\', ..] = path.as_bytes() else {
            return None;
        };
        if !drive.is_ascii_alphabetic()
            || path[3..].split('\\').any(|part| {
                part.is_empty()
                    || part.ends_with([' ', '.'])
                    || part.chars().any(|c| r#"<>:"/|?*"#.contains(c))
                    || reserved_component(part)
            })
        {
            return None;
        }
        path
    };
    Some(text)
}

// Commit the complete file in one same-directory operation without replacing
// an existing entry, even if another process creates it concurrently.
#[cfg(windows)]
fn publish(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let from: Vec<_> = from.as_os_str().encode_wide().chain([0]).collect();
    let to: Vec<_> = to.as_os_str().encode_wide().chain([0]).collect();
    // Both paths are null-terminated, on the same volume, and replacement is disabled.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0x8) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(windows))]
fn publish(from: &Path, to: &Path) -> io::Result<()> {
    // A hard link publishes the finished inode without an overwrite race.
    // The upload guard removes the staging name.
    fs::hard_link(from, to)
}

impl Upload {
    fn progress(&self) -> Json {
        Json::object([
            ("ok", true.into()),
            ("received", (self.received as i64).into()),
        ])
    }

    fn commit(mut self) -> Result<Json, &'static str> {
        if self.received != self.size {
            return Err("upload_incomplete");
        }
        let file = self.file.take().ok_or("upload_storage")?;
        file.sync_all().map_err(|_| "upload_storage")?;
        drop(file);
        assert_safe_path(&self.path).map_err(|_| "upload_storage")?;
        let (stem, extension) = self
            .filename
            .rsplit_once('.')
            .unwrap_or((&self.filename, ""));
        for n in 0..=1000 {
            let name = if n == 0 {
                self.filename.clone()
            } else if extension.is_empty() {
                format!("{stem} ({n})")
            } else {
                format!("{stem} ({n}).{extension}")
            };
            let target = self.root.join(&name);
            let reference = file_reference(&target).ok_or("upload_storage")?;
            match publish(&self.path, &target) {
                Ok(()) => {
                    return Ok(Json::object([
                        ("ok", true.into()),
                        ("name", name.into()),
                        ("reference", reference.into()),
                        ("location", "电脑端数据目录 / 手机收件箱".into()),
                    ]));
                }
                Err(error)
                    if error.kind() == io::ErrorKind::AlreadyExists
                        || fs::symlink_metadata(&target).is_ok() => {}
                Err(_) => return Err("upload_storage"),
            }
        }
        Err("upload_duplicates")
    }
}

impl Uploads {
    pub(super) fn clear(&mut self) {
        self.active.clear();
        self.completed.clear();
    }

    pub(super) fn revoke_route(&mut self, mode: Mode) {
        self.active.retain(|_, upload| upload.mode != mode);
        self.completed.retain(|receipt| receipt.mode != mode);
    }

    pub(super) fn expire(&mut self, now: u64, live: impl Fn(&[u8; 32]) -> bool) {
        self.active
            .retain(|key, upload| live(key) && now.saturating_sub(upload.touched) < IDLE);
        self.completed.retain(|receipt| {
            live(&receipt.owner) && now.saturating_sub(receipt.committed) < RECEIPT_TTL
        });
    }

    pub(super) fn dispatch(
        &mut self,
        desktop: &mut impl Desktop,
        input: Dispatch<'_>,
        owner: [u8; 32],
        now: u64,
    ) -> Response {
        let result = self
            .handle(desktop, input, owner, now)
            .unwrap_or_else(|error| Json::object([("ok", false.into()), ("error", error.into())]));
        Response::json(200, result)
    }

    fn handle(
        &mut self,
        desktop: &mut impl Desktop,
        input: Dispatch<'_>,
        owner: [u8; 32],
        now: u64,
    ) -> Result<Json, &'static str> {
        let root = desktop.file_inbox().ok_or("upload_storage")?;
        let data = input.data;
        let id = data
            .str_at("id")
            .filter(|id| id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or("upload_request")?;
        let matches_upload = |upload: &Upload| {
            upload.id == id && upload.mode == input.mode && upload.scope == input.scope()
        };
        let matches_receipt = |receipt: &Receipt| {
            receipt.owner == owner
                && receipt.id == id
                && receipt.mode == input.mode
                && receipt.scope == input.scope()
        };
        let action = data.str_at("action").ok_or("upload_request")?;
        if action == "progress" && fields(data, 2) {
            if let Some(upload) = self
                .active
                .get(&owner)
                .filter(|upload| matches_upload(upload))
            {
                return Ok(upload.progress());
            }
            return self
                .completed
                .iter()
                .find(|receipt| matches_receipt(receipt))
                .map(|receipt| receipt.result.clone())
                .ok_or("upload_gone");
        } else if action == "start" && fields(data, 4) {
            let name = data
                .str_at("name")
                .filter(|name| safe_filename(name))
                .ok_or("upload_name")?;
            let size = data
                .int_at("size")
                .and_then(|n| u64::try_from(n).ok())
                .filter(|size| *size <= MAX_FILE)
                .ok_or("upload_size")?;
            if self.active.contains_key(&owner)
                || self.active.len() >= MAX_ACTIVE
                || self.completed.iter().any(matches_receipt)
            {
                return Err("upload_busy");
            }
            let root = assert_safe_path(&root).map_err(|_| "upload_storage")?;
            fs::create_dir_all(&root).map_err(|_| "upload_storage")?;
            assert_safe_path(&root).map_err(|_| "upload_storage")?;
            let random = token::<16>().ok_or("upload_storage")?;
            let path = root.join(format!(".nx-upload-{random}.part"));
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(|_| "upload_storage")?;
            self.active.insert(
                owner,
                Upload {
                    id: id.into(),
                    mode: input.mode,
                    scope: input.scope().into(),
                    root,
                    filename: name.into(),
                    path,
                    file: Some(file),
                    size,
                    received: 0,
                    touched: now,
                },
            );
        } else if action == "cancel" && fields(data, 2) {
            if self.active.get(&owner).is_some_and(matches_upload) {
                self.active.remove(&owner);
            }
        } else if action == "finish" && fields(data, 2) {
            self.active
                .get(&owner)
                .filter(|upload| matches_upload(upload))
                .ok_or("upload_gone")?;
            let result = self.active.remove(&owner).unwrap().commit()?;
            let mut receipt = result.clone();
            receipt.set("done", true.into());
            if self.completed.len() == MAX_RECEIPTS {
                self.completed.pop_front();
            }
            self.completed.push_back(Receipt {
                owner,
                id: id.into(),
                mode: input.mode,
                scope: input.scope().into(),
                committed: now,
                result: receipt,
            });
            return Ok(result);
        } else if action == "chunk" && fields(data, 4) {
            let upload = self
                .active
                .get_mut(&owner)
                .filter(|upload| matches_upload(upload))
                .ok_or("upload_gone")?;
            if data.int_at("offset") != Some(upload.received as i64) {
                return Err("upload_offset");
            }
            let bytes = data
                .str_at("bytes")
                .filter(|s| !s.is_empty() && s.len() <= CHUNK / 3 * 4)
                .and_then(|s| crate::relay_client::decode(s).ok())
                .filter(|bytes| {
                    !bytes.is_empty() && upload.received + bytes.len() as u64 <= upload.size
                })
                .ok_or("upload_size")?;
            if upload
                .file
                .as_mut()
                .ok_or("upload_storage")?
                .write_all(&bytes)
                .is_err()
            {
                self.active.remove(&owner);
                return Err("upload_storage");
            }
            upload.received += bytes.len() as u64;
            upload.touched = now;
            return Ok(upload.progress());
        } else {
            return Err("upload_request");
        }
        Ok(Json::object([("ok", true.into())]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mobile_http::{dispatch, Mobile, Session};
    use nx_vault::sha256::sha256;

    const ORIGIN: &str = "http://127.0.0.1:8767";
    const ID: &str = "aaabcd89000000000000000000000001";

    struct Fixture {
        root: PathBuf,
        mobile: Mobile,
        now: u64,
    }

    struct Computer(PathBuf);

    impl Desktop for Computer {
        fn file_inbox(&self) -> Option<PathBuf> {
            Some(self.0.clone())
        }
        fn snapshot(&mut self) -> Json {
            Json::Null
        }
        fn switch(&mut self, _: &str) -> Json {
            unreachable!()
        }
        fn set_resume(&mut self, _: bool) -> Option<bool> {
            unreachable!()
        }
    }

    impl Fixture {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("nx-upload-test-{}", token::<16>().unwrap()));
            fs::create_dir(&root).unwrap();
            let mut mobile = Mobile::new([1; 32]);
            mobile.enabled = true;
            for (secret, write) in [("owner", true), ("other", true), ("readonly", false)] {
                mobile.sessions.insert(
                    sha256(secret.as_bytes()),
                    Session {
                        relay: None,
                        saved_seen: 100,
                        id: secret.into(),
                        device_id: secret.into(),
                        browser: String::new(),
                        name: secret.into(),
                        mode: Mode::Wifi,
                        csrf: "csrf".into(),
                        write,
                        ledger: false,
                        scope: ORIGIN.into(),
                        end: 300,
                        seen: 100,
                        results: Default::default(),
                        channels: Default::default(),
                        competing_control: Default::default(),
                        competing_frames: Default::default(),
                        receipt: None,
                    },
                );
            }
            Self {
                root,
                mobile,
                now: 100,
            }
        }

        fn call(&mut self, secret: Option<&str>, csrf: &str, body: Json) -> Response {
            dispatch(
                &mut self.mobile,
                &mut Computer(self.root.clone()),
                Dispatch {
                    mode: Mode::Wifi,
                    origin: ORIGIN,
                    path: PATH,
                    post: true,
                    data: &body,
                    secret,
                    csrf: Some(csrf),
                    peer: "",
                    ua: "",
                },
                self.now,
            )
        }

        fn send(&mut self, body: Json) -> Json {
            let response = self.call(Some("owner"), "csrf", body);
            assert_eq!(response.code, 200);
            Json::parse_bytes(&response.body).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.mobile.revoke_control();
            for entry in fs::read_dir(&self.root).unwrap() {
                fs::remove_file(entry.unwrap().path()).unwrap();
            }
            fs::remove_dir(&self.root).unwrap();
        }
    }

    fn start(name: &str, size: u64) -> Json {
        Json::object([
            ("id", ID.into()),
            ("action", "start".into()),
            ("name", name.into()),
            ("size", (size as i64).into()),
        ])
    }

    fn action(action: &str) -> Json {
        Json::object([("id", ID.into()), ("action", action.into())])
    }

    fn chunk(bytes: &[u8], offset: i64) -> Json {
        Json::object([
            ("id", ID.into()),
            ("action", "chunk".into()),
            ("bytes", crate::relay_client::encode(bytes).into()),
            ("offset", offset.into()),
        ])
    }

    #[test]
    fn upload_checks_filename_limits_and_original_write_session() {
        let mut fixture = Fixture::new();
        for name in [
            "../escape",
            "..\\escape",
            "/file.txt",
            "C:\\file.txt",
            "C:relative",
            "file.txt:alternate",
            "NUL",
            "con.txt",
            "COM¹.log",
            "LPT² ",
            "bad?",
            "extra..txt",
            ".hidden",
            "trailing.",
            "line\nfeed",
            "line\u{2028}break",
            "photo\u{202e}gpj.exe",
            "hidden\u{200b}.txt",
        ] {
            assert_eq!(
                fixture.send(start(name, 0)).str_at("error"),
                Some("upload_name"),
                "{name}"
            );
        }
        assert_eq!(
            fixture.send(start(&"长".repeat(121), 1)).str_at("error"),
            Some("upload_name")
        );
        assert_eq!(
            fixture
                .send(start("文件.txt", MAX_FILE + 1))
                .str_at("error"),
            Some("upload_size")
        );
        for (user, csrf) in [
            (None, "csrf"),
            (Some("readonly"), "csrf"),
            (Some("owner"), "wrong"),
        ] {
            assert_eq!(fixture.call(user, csrf, start("test.txt", 1)).code, 403);
        }
        fixture.mobile.test_locked = true;
        let locked = fixture.call(Some("owner"), "csrf", start("test.txt", 1));
        assert_eq!(locked.code, 503);
        assert_eq!(
            Json::parse_bytes(&locked.body).unwrap().str_at("reason"),
            Some("screen_locked")
        );
        assert_eq!(
            fixture
                .call(Some("owner"), "wrong", start("test.txt", 1))
                .code,
            403
        );
        assert_eq!(fs::read_dir(&fixture.root).unwrap().count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn local_references_use_plain_drive_paths_only() {
        let plain = r"D:\App Lab\手机收件箱\报告 (1).pdf";
        let extended = format!(r"\\?\{plain}");
        assert_eq!(file_reference(Path::new(plain)), Some(plain));
        assert_eq!(file_reference(Path::new(&extended)), Some(plain));
        for invalid in [
            r"relative\file",
            r"D:relative.txt",
            r"\\server\share\file",
            r"\\?\UNC\server\share\file",
            r"\\.\C:\file",
            r"\\?\GLOBALROOT\Device\file",
            r"\\?\D:\folder.\file",
            r"\\?\D:\folder\..\file",
            r"D:\folder\file:stream",
            r"D:\folder\NUL.txt",
            "D:\\folder\u{2066}\\file",
        ] {
            assert_eq!(file_reference(Path::new(invalid)), None, "{invalid}");
        }
    }

    #[test]
    fn only_the_owner_receives_a_reference_on_successful_finish() {
        let mut fixture = Fixture::new();
        let name = "测试 资料.txt";
        let started = fixture.send(start(name, 3));
        assert_eq!(started.bool_at("ok"), Some(true));
        assert!(started.get("reference").is_none());
        let progress = fixture.send(chunk(b"abc", 0));
        assert_eq!(progress.int_at("received"), Some(3));
        assert!(progress.get("reference").is_none());
        let other = fixture.call(Some("other"), "csrf", action("finish"));
        let denied = Json::parse_bytes(&other.body).unwrap();
        assert_eq!(denied.str_at("error"), Some("upload_gone"));
        assert!(denied.get("reference").is_none());
        let mut forged = action("finish");
        forged.set("reference", r"D:\elsewhere\file".into());
        let invalid = fixture.send(forged);
        assert_eq!(invalid.str_at("error"), Some("upload_request"));
        assert!(invalid.get("reference").is_none());

        let result = fixture.send(action("finish"));
        let reference = result.str_at("reference").unwrap();
        assert_eq!(result.str_at("name"), Some(name));
        assert_eq!(Path::new(reference), fixture.root.join(name));
        assert_eq!(fs::read(reference).unwrap(), b"abc");
        let replay = fixture.send(action("finish"));
        assert_eq!(replay.str_at("error"), Some("upload_gone"));
        assert!(replay.get("reference").is_none());
    }

    #[test]
    fn progress_recovers_lost_chunk_and_finish_replies_without_rewriting() {
        let mut fixture = Fixture::new();
        fs::write(fixture.root.join("data.txt"), b"original").unwrap();
        assert_eq!(
            fixture.send(action("progress")).str_at("error"),
            Some("upload_gone")
        );
        assert_eq!(fixture.send(start("data.txt", 6)).bool_at("ok"), Some(true));
        assert_eq!(fixture.send(action("progress")).int_at("received"), Some(0));
        fixture.send(chunk(b"abc", 0));
        assert_eq!(
            fixture.send(chunk(b"abc", 0)).str_at("error"),
            Some("upload_offset")
        );
        fixture.now += IDLE - 1;
        let epoch = fixture.mobile.epoch();
        fixture.mobile.interrupt_channels();
        assert_ne!(fixture.mobile.epoch(), epoch);
        let pending = fixture.send(action("progress"));
        assert_eq!(pending.int_at("received"), Some(3));
        assert!(pending.get("reference").is_none());
        fixture.send(chunk(b"def", pending.int_at("received").unwrap()));
        fixture.send(action("finish"));

        assert_eq!(
            fixture.send(start("data.txt", 6)).str_at("error"),
            Some("upload_busy")
        );
        let mut next = start("data.txt", 0);
        let next_id = "aaabcd89000000000000000000000002";
        next.set("id", next_id.into());
        assert_eq!(fixture.send(next).bool_at("ok"), Some(true));
        let mut finish = action("finish");
        finish.set("id", next_id.into());
        assert_eq!(fixture.send(finish).str_at("name"), Some("data (2).txt"));
        for _ in 0..2 {
            let receipt = fixture.send(action("progress"));
            assert_eq!(receipt.bool_at("ok"), Some(true));
            assert_eq!(receipt.bool_at("done"), Some(true));
            assert_eq!(receipt.str_at("name"), Some("data (1).txt"));
            let reference = receipt.str_at("reference").unwrap();
            assert_eq!(Path::new(reference), fixture.root.join("data (1).txt"));
            assert_eq!(fs::read(reference).unwrap(), b"abcdef");
        }
        assert_eq!(
            fs::read(fixture.root.join("data.txt")).unwrap(),
            b"original"
        );
        assert_eq!(fs::read_dir(&fixture.root).unwrap().count(), 3);
    }

    #[test]
    fn progress_is_private_to_the_original_writable_session_route_and_id() {
        let mut fixture = Fixture::new();
        fixture.send(start("private.txt", 0));
        for done in [false, true] {
            if done {
                assert_eq!(fixture.send(action("finish")).bool_at("ok"), Some(true));
            }
            for (user, csrf) in [
                (None, "csrf"),
                (Some("readonly"), "csrf"),
                (Some("owner"), "wrong"),
            ] {
                assert_eq!(fixture.call(user, csrf, action("progress")).code, 403);
            }
            let other = fixture.call(Some("other"), "csrf", action("progress"));
            let denied = Json::parse_bytes(&other.body).unwrap();
            assert_eq!(denied.str_at("error"), Some("upload_gone"));
            assert!(denied.get("reference").is_none());
            let mut wrong = action("progress");
            wrong.set("id", "00000000000000000000000000000000".into());
            assert_eq!(fixture.send(wrong).str_at("error"), Some("upload_gone"));
            let mut extra = action("progress");
            extra.set("offset", 0i64.into());
            assert_eq!(fixture.send(extra).str_at("error"), Some("upload_request"));
            for (mode, origin) in [(Mode::Private, ORIGIN), (Mode::Wifi, "http://other")] {
                let result = fixture.mobile.uploads.handle(
                    &mut Computer(fixture.root.clone()),
                    Dispatch {
                        mode,
                        origin,
                        path: PATH,
                        post: true,
                        data: &action("progress"),
                        secret: Some("owner"),
                        csrf: Some("csrf"),
                        peer: "",
                        ua: "",
                    },
                    sha256(b"owner"),
                    100,
                );
                assert_eq!(result.unwrap_err(), "upload_gone");
            }
            assert_eq!(fixture.send(action("progress")).bool_at("ok"), Some(true));
        }
    }

    #[test]
    fn completed_receipts_expire_and_are_revoked_without_deleting_files() {
        for reason in ["ttl", "route", "session", "control"] {
            let mut fixture = Fixture::new();
            fixture.send(start("kept.txt", 0));
            fixture.send(action("finish"));
            fixture.mobile.revoke_route(Mode::Relay);
            fixture.now += RECEIPT_TTL - 1;
            assert_eq!(fixture.send(action("progress")).bool_at("done"), Some(true));
            match reason {
                "ttl" => fixture.now += 1,
                "route" => fixture.mobile.revoke_route(Mode::Wifi),
                "session" => fixture.mobile.uploads.expire(fixture.now, |_| false),
                "control" => fixture.mobile.revoke_control(),
                _ => unreachable!(),
            }
            assert_eq!(
                fixture.send(action("progress")).str_at("error"),
                Some("upload_gone")
            );
            assert!(fixture.root.join("kept.txt").is_file());
        }
    }

    #[test]
    fn upload_commits_verified_bytes_without_overwriting() {
        let mut fixture = Fixture::new();
        fs::write(fixture.root.join("bytes.dat"), b"existing").unwrap();
        fs::write(fixture.root.join("bytes (1).dat"), b"second").unwrap();
        let payload = [0x5a; CHUNK + 9];
        assert_eq!(
            fixture
                .send(start("bytes.dat", payload.len() as u64))
                .bool_at("ok"),
            Some(true)
        );
        let denied = fixture.call(Some("other"), "csrf", chunk(&payload[..CHUNK], 0));
        assert_eq!(
            Json::parse_bytes(&denied.body).unwrap().str_at("error"),
            Some("upload_gone")
        );
        assert_eq!(
            fixture.send(chunk(b"late", 5)).str_at("error"),
            Some("upload_offset")
        );
        assert_eq!(
            fixture.send(chunk(&payload[..CHUNK], 0)).int_at("received"),
            Some(CHUNK as i64)
        );
        assert_eq!(
            fixture
                .send(chunk(&payload[CHUNK..], CHUNK as i64))
                .int_at("received"),
            Some(payload.len() as i64)
        );
        let done = fixture.send(action("finish"));
        assert_eq!(done.str_at("name"), Some("bytes (2).dat"));
        let reference = done.str_at("reference").unwrap();
        assert_eq!(Path::new(reference), fixture.root.join("bytes (2).dat"));
        assert_eq!(sha256(&fs::read(reference).unwrap()), sha256(&payload));
        assert_eq!(
            fs::read(fixture.root.join("bytes.dat")).unwrap(),
            b"existing"
        );
        assert_eq!(
            fs::read(fixture.root.join("bytes (1).dat")).unwrap(),
            b"second"
        );
        assert_eq!(fs::read_dir(&fixture.root).unwrap().count(), 3);
    }

    #[test]
    fn cancelled_expired_or_revoked_uploads_leave_no_partial_files() {
        let mut fixture = Fixture::new();
        for action_name in ["cancel", "idle", "revoke", "finish"] {
            assert_eq!(
                fixture.send(start("partial.dat", 9)).bool_at("ok"),
                Some(true)
            );
            assert_eq!(fixture.send(chunk(b"some", 0)).int_at("received"), Some(4));
            assert_eq!(fs::read_dir(&fixture.root).unwrap().count(), 1);
            match action_name {
                "cancel" => {
                    assert_eq!(fixture.send(action("cancel")).bool_at("ok"), Some(true));
                }
                "idle" => fixture.mobile.expire(100 + IDLE),
                "revoke" => fixture.mobile.revoke_control(),
                "finish" => {
                    let failed = fixture.send(action("finish"));
                    assert_eq!(failed.str_at("error"), Some("upload_incomplete"));
                    assert!(failed.get("reference").is_none());
                }
                _ => unreachable!(),
            }
            assert_eq!(fs::read_dir(&fixture.root).unwrap().count(), 0);
        }
    }
}
