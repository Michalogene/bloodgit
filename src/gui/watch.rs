//! Tells the window when something in the working tree changed.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::CancelSynchronousIo;

pub struct Watcher {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Watcher {
    pub fn new(root: &Path, notify: impl Fn() + Send + 'static) -> Option<Watcher> {
        let wide: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
        let h = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )
        }
        .ok()?;
        let handle = h.0 as usize;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(move || {
                let h = HANDLE(handle as *mut _);
                let mut buf = vec![0u32; 4096]; // the records need DWORD alignment
                while !stopped.load(Ordering::SeqCst) {
                    let mut n = 0;
                    let ok = unsafe {
                        ReadDirectoryChangesW(
                            h,
                            buf.as_mut_ptr().cast(),
                            (buf.len() * 4) as u32,
                            true,
                            FILE_NOTIFY_CHANGE_FILE_NAME
                                | FILE_NOTIFY_CHANGE_DIR_NAME
                                | FILE_NOTIFY_CHANGE_LAST_WRITE
                                | FILE_NOTIFY_CHANGE_SIZE,
                            Some(&mut n),
                            None,
                            None,
                        )
                    };
                    if ok.is_err() || stopped.load(Ordering::SeqCst) {
                        break;
                    }
                    // n == 0 means the buffer overflowed: something changed, details lost.
                    if n == 0 || relevant(&buf, n as usize) {
                        notify();
                    }
                }
                unsafe {
                    let _ = CloseHandle(h);
                }
            })
            .ok()?;
        Some(Watcher { stop, thread: Some(thread) })
    }
}

/// Ignores Git's own bookkeeping except for what the window shows.
fn relevant(buf: &[u32], len: usize) -> bool {
    let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), len.min(buf.len() * 4)) };
    let word = |o: usize| bytes.get(o..o + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let mut at = 0;
    loop {
        let (next, size) = (word(at), word(at + 8));
        let name: Vec<u16> = bytes
            .get(at + 12..at + 12 + size)
            .unwrap_or_default()
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let name = String::from_utf16_lossy(&name).to_ascii_lowercase();
        let shown = match name.strip_prefix(".git\\") {
            None => name != ".git",
            Some(rest) => {
                !rest.ends_with(".lock")
                    && (["index", "head", "packed-refs", "merge_head", "cherry_pick_head", "revert_head"]
                        .contains(&rest)
                        || rest.starts_with("refs\\")
                        || rest.starts_with("rebase-"))
            }
        };
        if shown {
            return true;
        }
        if next == 0 {
            return false;
        }
        at += next;
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let Some(t) = self.thread.take() else { return };
        // The thread may be just outside the blocking call, so ask more than once.
        for _ in 0..50 {
            if t.is_finished() {
                let _ = t.join();
                return;
            }
            unsafe {
                let _ = CancelSynchronousIo(HANDLE(t.as_raw_handle()));
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
}
