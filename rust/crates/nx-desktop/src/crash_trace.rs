//! Never format the panic payload, OS errors, paths, thread names or host data.
use std::fs::{self, File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const LIMIT: u64 = 64 * 1024;

pub enum Failure {
    Shutdown,
    EventLoop,
    WebViewUnavailable,
    Handshake,
    UpdateAck,
    NonzeroExit,
}

impl Failure {
    pub fn runtime(code: &str) -> Self {
        match code {
            "webview2_unavailable" => Self::WebViewUnavailable,
            "bridge_timeout" => Self::Handshake,
            "update_ack_failed" => Self::UpdateAck,
            _ => Self::EventLoop,
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Shutdown => "shutdown_failed",
            Self::EventLoop => "webview_start_or_loop_failed",
            Self::WebViewUnavailable => "webview_unavailable",
            Self::Handshake => "bridge_timeout",
            Self::UpdateAck => "update_ack_failed",
            Self::NonzeroExit => "nonzero_exit",
        }
    }

    pub fn record(self) {
        write_event(self.label());
    }
}

#[cfg(windows)]
fn stack_summary() -> (u16, u32) {
    #[link(name = "kernel32")]
    extern "system" {
        fn RtlCaptureStackBackTrace(
            skip: u32,
            count: u32,
            frames: *mut usize,
            hash: *mut u32,
        ) -> u16;
    }
    let mut frames = [0usize; 16];
    let mut hash = 0;
    // SAFETY: the API writes at most count pointers and one ULONG hash.
    let count =
        unsafe { RtlCaptureStackBackTrace(2, frames.len() as u32, frames.as_mut_ptr(), &mut hash) };
    (count, hash)
}

#[cfg(not(windows))]
fn stack_summary() -> (u16, u32) {
    (0, 0)
}

fn panic_summary(file: &str, line: u32, column: u32, (depth, stack): (u16, u32)) -> String {
    let mut source = DefaultHasher::new();
    file.rsplit(['/', '\\']).next().hash(&mut source);
    format!(
        "panic source={:016x}:{line}:{column} frames={depth} stack={stack:08x}",
        source.finish()
    )
}

pub fn install() {
    std::panic::set_hook(Box::new(|info| {
        let (file, line, column) = info
            .location()
            .map_or(("", 0, 0), |loc| (loc.file(), loc.line(), loc.column()));
        write_event(&panic_summary(file, line, column, stack_summary()));
    }));
}

fn write_event(event: &str) {
    let Some(root) = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    else {
        return;
    };
    let dir = root.join("ChatGPTnx");
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let Ok(file) = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .read(true)
        .open(dir.join("crash-trace.log"))
    else {
        return;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let _ = append(
        file,
        format!("{now} pid={} {event}\n", std::process::id()).as_bytes(),
    );
}

fn append(mut file: File, entry: &[u8]) -> io::Result<()> {
    // Avoid blocking on another panicking thread or another instance.
    if entry.len() as u64 > LIMIT || file.try_lock().is_err() {
        return Ok(());
    }
    if file.metadata()?.len() > LIMIT - entry.len() as u64 {
        file.set_len(0)?;
    }
    file.seek(SeekFrom::End(0))?;
    file.write_all(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_numeric_diagnostics_and_known_labels() {
        let secret = "user@example.invalid/token=private\nCookie: hidden";
        assert_eq!(
            Failure::runtime(secret).label(),
            "webview_start_or_loop_failed"
        );
        let line = panic_summary(secret, 42, 7, (12, 123));
        let id = line
            .strip_prefix("panic source=")
            .unwrap()
            .split(':')
            .next()
            .unwrap();
        assert_eq!(id.len(), 16);
        assert!(id.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(
            line,
            format!("panic source={id}:42:7 frames=12 stack=0000007b")
        );
    }

    #[test]
    fn rolls_only_when_next_record_exceeds_limit() {
        let path = std::env::temp_dir().join(format!("nx-trace-{}", nx_vault::random_hex(8)));
        let open = || {
            OpenOptions::new()
                .write(true)
                .truncate(false)
                .read(true)
                .open(&path)
                .unwrap()
        };
        File::create_new(&path).unwrap().set_len(LIMIT - 2).unwrap();
        append(open(), b"a\n").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().len(), LIMIT);
        append(open(), b"b\n").unwrap();
        append(open(), b"c\n").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"b\nc\n");
        fs::remove_file(path).unwrap();
    }
}
