//! Only for the 150 ms CLI observer. Action-time checks still use Toolhelp.
//! SystemBasicProcessInformation omits thread and timing data on recent Windows 11.
//! https://learn.microsoft.com/windows/win32/api/winternl/nf-winternl-ntquerysysteminformation

use super::{
    cli_in_session, current_session_id, toolhelp_processes_in_session, PortError, CLI_NAMES,
};
use std::ffi::{c_char, c_void};
use std::mem::{size_of, size_of_val};

type Query = unsafe extern "system" fn(u32, *mut c_void, u32, *mut u32) -> i32;
type FarProc = Option<unsafe extern "system" fn() -> isize>;
const MAX_SNAPSHOT_BYTES: usize = 4 * 1024 * 1024;

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> FarProc;
}

fn resolve() -> Option<Query> {
    let name: Vec<_> = "ntdll.dll\0".encode_utf16().collect();
    // SAFETY: ntdll stays loaded for the process lifetime. Both names are
    // terminated and Query matches the signature in winternl.h.
    unsafe {
        let module = GetModuleHandleW(name.as_ptr());
        if module.is_null() {
            return None;
        }
        let proc = GetProcAddress(module, c"NtQuerySystemInformation".as_ptr())?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            Query,
        >(proc))
    }
}

pub(crate) struct CliObserver {
    query: Option<Query>,
    storage: Vec<u64>,
}

impl Default for CliObserver {
    fn default() -> Self {
        Self {
            query: resolve(),
            storage: Vec::new(),
        }
    }
}

impl CliObserver {
    pub(crate) fn scan(&mut self) -> Result<Vec<u32>, PortError> {
        self.scan_named(CLI_NAMES)
    }

    fn scan_named(&mut self, names: &[&str]) -> Result<Vec<u32>, PortError> {
        let session = current_session_id()?;
        match self.candidates(names) {
            Some(pids) => cli_in_session(session, pids),
            None => toolhelp_processes_in_session(names, session),
        }
    }

    fn candidates(&mut self, names: &[&str]) -> Option<Vec<u32>> {
        const BASIC: u32 = 252;
        const LENGTH_MISMATCH: i32 = 0xc0000004u32 as i32;
        const INVALID_CLASS: i32 = 0xc0000003u32 as i32;
        let query = self.query?;
        if self.storage.is_empty() {
            self.grow_storage(65_536)?;
        }
        loop {
            let buffer_size = size_of_val(self.storage.as_slice());
            let mut used = 0u32;
            // SAFETY: initialized, aligned, exclusively owned buffer, bounded by MAX_SNAPSHOT_BYTES.
            let status = unsafe {
                query(
                    BASIC,
                    self.storage.as_mut_ptr().cast(),
                    buffer_size as u32,
                    &mut used,
                )
            };
            let used = used as usize;
            match status {
                0 if used <= buffer_size => {
                    // SAFETY: only inspect initialized bytes within this allocation.
                    let bytes = unsafe {
                        std::slice::from_raw_parts(self.storage.as_ptr().cast::<u8>(), used)
                    };
                    return parse(bytes, names);
                }
                LENGTH_MISMATCH
                    if buffer_size < MAX_SNAPSHOT_BYTES && used <= MAX_SNAPSHOT_BYTES =>
                {
                    self.grow_storage((2 * buffer_size).max(used).min(MAX_SNAPSHOT_BYTES))?;
                }
                INVALID_CLASS => {
                    self.query = None;
                    return None;
                }
                _ => return None,
            }
        }
    }

    fn grow_storage(&mut self, bytes: usize) -> Option<()> {
        let word_bytes = size_of::<u64>();
        let len = bytes.div_ceil(word_bytes);
        self.storage
            .try_reserve_exact(len - self.storage.len())
            .ok()?;
        if self.storage.capacity() > MAX_SNAPSHOT_BYTES / word_bytes {
            self.storage = Vec::new();
            return None;
        }
        self.storage.resize(len, 0);
        Some(())
    }
}

// SYSTEM_BASICPROCESS_INFORMATION with the embedded UNICODE_STRING.
// Store the returned address as an integer. Never dereference an OS-provided pointer.
#[repr(C)]
struct Entry {
    next: u32,
    pid: usize,
    parent: usize,
    sequence: u64,
    length: u16,
    maximum: u16,
    address: usize,
}

fn parse(mut bytes: &[u8], names: &[&str]) -> Option<Vec<u32>> {
    let mut pids = Vec::new();
    loop {
        let header = bytes.get(..size_of::<Entry>())?;
        // SAFETY: Entry contains only integers, the whole header is in bounds.
        let row = unsafe { header.as_ptr().cast::<Entry>().read_unaligned() };
        let size = if row.next == 0 {
            bytes.len()
        } else {
            row.next as usize
        };
        if size < header.len()
            || size > bytes.len()
            || row.length > row.maximum
            || row.length % 2 != 0
        {
            return None;
        }
        if row.length != 0 {
            let start = row.address.checked_sub(bytes.as_ptr() as usize)?;
            if start < header.len() || start % 2 != 0 {
                return None;
            }
            let name = bytes[..size].get(start..start.checked_add(row.length as usize)?)?;
            if names.iter().any(|expected| {
                expected.len() * 2 == name.len()
                    && name
                        .chunks_exact(2)
                        .zip(expected.bytes())
                        .all(|(unit, ascii)| unit[1] == 0 && unit[0].eq_ignore_ascii_case(&ascii))
            }) {
                pids.push(u32::try_from(row.pid).ok()?);
            }
        }
        if row.next == 0 {
            return Some(pids);
        }
        bytes = &bytes[size..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    fn entry(buffer: &mut [u8], pid: usize, text: &str, next: u32) {
        let len = (text.encode_utf16().count() * 2) as u16;
        let addr = buffer.as_ptr() as usize + size_of::<Entry>();
        let mut set = |at: usize, value: &[u8]| buffer[at..at + value.len()].copy_from_slice(value);
        set(0, &next.to_ne_bytes());
        set(offset_of!(Entry, pid), &pid.to_ne_bytes());
        set(offset_of!(Entry, length), &len.to_ne_bytes());
        set(offset_of!(Entry, maximum), &len.to_ne_bytes());
        set(offset_of!(Entry, address), &addr.to_ne_bytes());
        for (i, unit) in text.encode_utf16().enumerate() {
            set(size_of::<Entry>() + 2 * i, &unit.to_le_bytes());
        }
    }

    #[test]
    fn filters_exact_cli_names_including_last_record() {
        let mut data = [0; 6 * 128];
        for (i, name) in [
            "",
            "codex.exe.bak",
            "cōdex.exe",
            "CoDeX.EXE",
            CLI_NAMES[1],
            CLI_NAMES[2],
        ]
        .iter()
        .enumerate()
        {
            entry(&mut data[i * 128..], i, name, if i == 5 { 0 } else { 128 });
        }
        assert_eq!(parse(&data, CLI_NAMES), Some(vec![3, 4, 5]));
    }

    #[test]
    fn malformed_snapshot_never_returns_partial_results() {
        let mut data = [0; 256];
        entry(&mut data, 1, "codex.exe", 128);
        for bad in [1, 127, 128, 260] {
            entry(&mut data[128..], 2, "codex.exe", bad);
            assert_eq!(parse(&data, CLI_NAMES), None);
        }
        entry(&mut data[128..], 2, "codex.exe", 0);
        data[128 + offset_of!(Entry, length)] = 3;
        assert!(parse(&data, CLI_NAMES).is_none());
        entry(&mut data[128..], 2, "codex.exe", 0);
        data[128 + offset_of!(Entry, address)..][..size_of::<usize>()].fill(0xff);
        assert!(parse(&data, CLI_NAMES).is_none());
        assert!(parse(&data[..127], CLI_NAMES).is_none());
        assert!(parse(&[], CLI_NAMES).is_none());
    }

    #[test]
    fn unsupported_class_is_remembered() {
        unsafe extern "system" fn unsupported(_: u32, _: *mut c_void, _: u32, _: *mut u32) -> i32 {
            0xc0000003u32 as i32
        }
        let mut observer = CliObserver {
            query: Some(unsupported),
            storage: Vec::new(),
        };
        assert!(observer.candidates(CLI_NAMES).is_none());
        assert!(observer.query.is_none());
    }

    #[test]
    fn retries_small_buffer_and_does_not_reuse_previous_snapshot() {
        unsafe extern "system" fn emulate(
            _: u32,
            ptr: *mut c_void,
            size: u32,
            used: *mut u32,
        ) -> i32 {
            // SAFETY: called only by candidates with live, writable storage.
            unsafe {
                if size < 131072 {
                    *used = 131072;
                    return 0xc0000004u32 as i32;
                }
                let data = std::slice::from_raw_parts_mut(ptr.cast::<u8>(), 128);
                let prev = data[offset_of!(Entry, pid)];
                entry(data, prev as usize + 1, "codex.exe", 0);
                *used = 128;
            }
            0
        }
        let mut observer = CliObserver {
            query: Some(emulate),
            storage: Vec::new(),
        };
        assert_eq!(observer.candidates(CLI_NAMES), Some(vec![1]));
        assert_eq!(observer.candidates(CLI_NAMES), Some(vec![2]));
    }

    #[test]
    fn snapshot_buffer_cannot_grow_past_its_limit() {
        const THREE_MIB: usize = 3 * 1024 * 1024;
        const FOUR_MIB: usize = 4 * 1024 * 1024;
        unsafe extern "system" fn needs_more(
            _: u32,
            ptr: *mut c_void,
            size: u32,
            used: *mut u32,
        ) -> i32 {
            // SAFETY: candidates passes a writable size slot and buffer of size bytes.
            unsafe {
                match size as usize {
                    65_536 => *used = THREE_MIB as u32,
                    THREE_MIB => *used = FOUR_MIB as u32,
                    FOUR_MIB => {
                        let data = std::slice::from_raw_parts_mut(ptr.cast::<u8>(), 128);
                        entry(data, 17, "codex.exe", 0);
                        *used = 128;
                        return 0;
                    }
                    _ => return 0xc0000001u32 as i32,
                }
            }
            0xc0000004u32 as i32
        }
        let mut observer = CliObserver {
            query: Some(needs_more),
            storage: Vec::new(),
        };
        assert_eq!(observer.candidates(CLI_NAMES), Some(vec![17]));
        assert_eq!(size_of_val(observer.storage.as_slice()), FOUR_MIB);
        let capacity = observer.storage.capacity() * size_of::<u64>();
        assert!(
            capacity <= FOUR_MIB,
            "retained {capacity} bytes above the limit"
        );
    }

    #[test]
    fn unsupported_failed_and_malformed_queries_use_real_toolhelp() {
        unsafe extern "system" fn unsupported(_: u32, _: *mut c_void, _: u32, _: *mut u32) -> i32 {
            0xc0000003u32 as i32
        }
        unsafe extern "system" fn failed(_: u32, _: *mut c_void, _: u32, _: *mut u32) -> i32 {
            0xc0000001u32 as i32
        }
        unsafe extern "system" fn malformed(_: u32, _: *mut c_void, _: u32, used: *mut u32) -> i32 {
            // SAFETY: candidates passes a writable length slot.
            unsafe { *used = 1 };
            0
        }
        let path = std::env::current_exe().unwrap();
        let names = [path.file_name().unwrap().to_str().unwrap()];
        let pid = std::process::id();
        for query in [
            None,
            Some(unsupported as Query),
            Some(failed),
            Some(malformed),
        ] {
            let mut observer = CliObserver {
                query,
                storage: Vec::new(),
            };
            assert!(observer.scan_named(&names).unwrap().contains(&pid));
        }
    }

    #[test]
    fn observer_session_filter_excludes_a_live_pid_from_a_different_session() {
        let session = current_session_id().unwrap();
        let pid = std::process::id();
        assert_eq!(cli_in_session(session, [pid]).unwrap(), [pid]);
        assert!(cli_in_session(session ^ 1, [pid]).unwrap().is_empty());
    }

    #[test]
    fn short_lived_process_is_seen_and_then_disappears_from_the_next_scan() {
        use std::{
            os::windows::process::CommandExt,
            process::{Command, Stdio},
        };

        // The child is this test binary, with a pipe controlling its lifetime.
        const CHILD: &str = "NX_CLI_OBSERVER_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink()).unwrap();
            return;
        }
        let path = std::env::current_exe().unwrap();
        let names = [path.file_name().unwrap().to_str().unwrap()];
        let (_, module) = module_path!().split_once("::").unwrap();
        let test =
            format!("{module}::short_lived_process_is_seen_and_then_disappears_from_the_next_scan");
        let mut child = Command::new(&path)
            .args(["--exact", &test])
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000)
            .spawn()
            .unwrap();
        let pid = child.id();
        let mut observer = CliObserver::default();
        let before = observer.scan_named(&names);
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        assert!(before.unwrap().contains(&pid));
        assert!(!observer.scan_named(&names).unwrap().contains(&pid));
    }

    #[test]
    fn live_snapshot_includes_test_process_when_supported() {
        let mut observer = CliObserver::default();
        let path = std::env::current_exe().unwrap();
        let name = path.file_name().unwrap().to_str().unwrap();
        let pid = std::process::id();
        assert!(super::super::named_processes(&[name])
            .unwrap()
            .iter()
            .any(|(_, found)| *found == pid));
        if let Some(candidates) = observer.candidates(&[name]) {
            assert!(candidates.contains(&pid));
            eprintln!("SystemBasicProcessInformation returned the current process");
        }
    }
}
