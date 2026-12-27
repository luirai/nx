//! A directory subscription drained by the existing service loop. No polling
//! filesystem calls, worker thread, callback or sleep on the normal idle path.
use super::*;
use std::{cell::UnsafeCell, io, path::Path};

struct Request {
    op: Overlapped,
    buffer: [u32; 4096],
}

pub(crate) struct DirectoryChanges {
    directory: OwnedHandle,
    event: OwnedHandle,
    // Windows owns the contents while a read is outstanding. The allocation
    // stays fixed even when the service moves its scheduler out temporarily.
    request: Box<UnsafeCell<Request>>,
    pending: bool,
    subtree: bool,
}

impl DirectoryChanges {
    pub(crate) fn open(path: &Path, subtree: bool) -> io::Result<Self> {
        let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: NUL-terminated path, share read/write/delete; overlapped directory.
        let raw =
            unsafe { CreateFileW(name.as_ptr(), 1, 7, null_mut(), 3, 0x42000000, null_mut()) };
        if raw as isize == -1 {
            return Err(io::Error::last_os_error());
        }
        let directory = OwnedHandle(raw);
        // SAFETY: unnamed manual reset event, owned for the full request lifetime.
        let event = unsafe { CreateEventW(null_mut(), 1, 0, std::ptr::null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut watch = Self {
            directory,
            event: OwnedHandle(event),
            request: Box::new(UnsafeCell::new(Request {
                op: Overlapped::default(),
                buffer: [0; 4096],
            })),
            pending: false,
            subtree,
        };
        watch.arm()?;
        Ok(watch)
    }

    fn arm(&mut self) -> io::Result<()> {
        debug_assert!(!self.pending);
        // SAFETY: one read at a time, DWORD-aligned storage. ReadDirectoryChangesW
        // resets the event on submission. No buffer access until completion.
        let queued = unsafe {
            let request = &mut *self.request.get();
            request.op = Overlapped {
                event: self.event.0,
                ..Overlapped::default()
            };
            ReadDirectoryChangesW(
                self.directory.0,
                request.buffer.as_mut_ptr().cast(),
                std::mem::size_of_val(&request.buffer) as u32,
                self.subtree.into(),
                0x1b,
                null_mut(),
                &mut request.op,
                null_mut(),
            )
        };
        if queued == 0 {
            return Err(io::Error::last_os_error());
        }
        self.pending = true;
        Ok(())
    }

    pub(crate) fn changed(&mut self, matches: fn(&str, u32) -> bool) -> io::Result<bool> {
        let mut changed = false;
        // More changes can already be buffered on the handle when rearmed.
        // Bound work under unrelated bursts. Remaining events stay queued.
        for _ in 0..4 {
            // SAFETY: the event stays open throughout this nonblocking check.
            match unsafe { WaitForSingleObject(self.event.0, 0) } {
                258 => break,
                0 => {}
                _ => return Err(io::Error::last_os_error()),
            }
            let mut bytes = 0;
            // SAFETY: the dedicated event signals completion of this request.
            let ok = unsafe {
                GetOverlappedResult(
                    self.directory.0,
                    &raw mut (*self.request.get()).op,
                    &mut bytes,
                    0,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            self.pending = false;
            // SAFETY: the operation has completed and reported initialized bytes.
            let data = unsafe {
                let buffer = &(*self.request.get()).buffer;
                std::slice::from_raw_parts(buffer.as_ptr().cast(), bytes as usize)
            };
            changed |= relevant(data, matches);
            self.arm()?;
        }
        Ok(changed)
    }
}

impl Drop for DirectoryChanges {
    fn drop(&mut self) {
        if self.pending {
            // SAFETY: cancellation alone is asynchronous. Drain completion before
            // releasing the event, directory, OVERLAPPED and its output buffer.
            unsafe {
                let op = &raw mut (*self.request.get()).op;
                CancelIoEx(self.directory.0, op);
                GetOverlappedResult(self.directory.0, op, &mut 0, 1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_subscription_filters_rearms_and_drains_before_drop() {
        let dir = std::env::temp_dir().join(format!("nx-directory-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("fixture.txt");
        let mut watch = DirectoryChanges::open(&dir, false).unwrap();
        let matches = |name: &str, _| name.eq_ignore_ascii_case("fixture.txt");
        assert!(!watch.changed(matches).unwrap());
        let temp = dir.join("scratch.tmp");
        std::fs::write(&temp, b"one").unwrap();
        assert!(!watch.changed(matches).unwrap());
        for step in 0..3 {
            match step {
                0 => std::fs::rename(&temp, &file).unwrap(),
                1 => std::fs::write(&file, b"longer").unwrap(),
                _ => std::fs::remove_file(&file).unwrap(),
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while !watch.changed(matches).unwrap() {
                assert!(Instant::now() < deadline, "missed change {step}");
                thread::sleep(Duration::from_millis(2));
            }
        }
        drop(watch);
        std::fs::remove_dir(&dir).unwrap();
        assert!(DirectoryChanges::open(&dir, false).is_err());
        assert!(relevant(&[], |_, _| false));
    }
}
