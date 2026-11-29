//! Hashing with a size+mtime cache and a small parallel work runner for downloads.
//!
//! Every "Graj" used to re-read and re-hash the whole pack, every library and the Java runtime
//! (hundreds of MB). A file whose size and modification time have not changed since we last hashed
//! it keeps its hash; anything rewritten, truncated or replaced gets hashed again.
use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Algo {
    Sha1,
    Sha256,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Entry {
    size: u64,
    mtime_ns: u128,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
}

#[derive(Default)]
struct Cache {
    file: Option<PathBuf>,
    entries: HashMap<String, Entry>,
    dirty: bool,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(Cache::default()));

/// Loads the persisted cache. Without a call the cache only lives in memory (tests, one-off tools).
pub fn load(file: &Path) {
    let entries = std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<HashMap<String, Entry>>(&t).ok())
        .unwrap_or_default();
    if let Ok(mut c) = CACHE.lock() {
        c.file = Some(file.to_path_buf());
        c.entries = entries;
        c.dirty = false;
    }
}

/// Writes the cache back if anything changed. Entries for files that no longer exist are dropped.
pub fn flush() {
    let Ok(mut c) = CACHE.lock() else { return };
    if !c.dirty {
        return;
    }
    let Some(file) = c.file.clone() else { return };
    c.entries.retain(|k, _| Path::new(k).is_file());
    if let Ok(text) = serde_json::to_string(&c.entries) {
        let tmp = file.with_extension("tmp");
        if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &file).is_ok() {
            c.dirty = false;
        }
    }
}

fn stamp(path: &Path) -> Option<(u64, u128)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos();
    Some((meta.len(), mtime))
}

fn key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn lookup(path: &Path, algo: Algo, size: u64, mtime: u128) -> Option<String> {
    let c = CACHE.lock().ok()?;
    let e = c.entries.get(&key(path))?;
    if e.size != size || e.mtime_ns != mtime {
        return None;
    }
    match algo {
        Algo::Sha1 => e.sha1.clone(),
        Algo::Sha256 => e.sha256.clone(),
    }
}

fn store(path: &Path, algo: Algo, size: u64, mtime: u128, hex: &str) {
    let Ok(mut c) = CACHE.lock() else { return };
    let e = c.entries.entry(key(path)).or_default();
    if e.size != size || e.mtime_ns != mtime {
        *e = Entry { size, mtime_ns: mtime, ..Default::default() };
    }
    match algo {
        Algo::Sha1 => e.sha1 = Some(hex.to_string()),
        Algo::Sha256 => e.sha256 = Some(hex.to_string()),
    }
    c.dirty = true;
}

/// Streaming hash of a file, no full read into memory.
pub fn hash_file_uncached(path: &Path, algo: Algo) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut sha1 = sha1_smol::Sha1::new();
    let mut sha256 = Sha256::new();
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        match algo {
            Algo::Sha1 => sha1.update(&buf[..n]),
            Algo::Sha256 => sha256.update(&buf[..n]),
        }
    }
    Ok(match algo {
        Algo::Sha1 => sha1.digest().to_string(),
        Algo::Sha256 => format!("{:x}", sha256.finalize()),
    })
}

/// Lower-case hex hash of `path`, from the cache when the file is unchanged.
pub fn file_hash(path: &Path, algo: Algo) -> std::io::Result<String> {
    let Some((size, mtime)) = stamp(path) else {
        return hash_file_uncached(path, algo);
    };
    if let Some(hex) = lookup(path, algo, size, mtime) {
        return Ok(hex);
    }
    let hex = hash_file_uncached(path, algo)?;
    // Re-stat: if the file changed while we read it, do not cache a hash of a mix of versions.
    if stamp(path) == Some((size, mtime)) {
        store(path, algo, size, mtime, &hex);
    }
    Ok(hex)
}

/// Records the hash of a file we have just written and verified ourselves.
pub fn remember(path: &Path, algo: Algo, hex: &str) {
    if let Some((size, mtime)) = stamp(path) {
        store(path, algo, size, mtime, &hex.to_ascii_lowercase());
    }
}

/// Like [`matches`], but always reads the file. Used where the answer decides what the game may
/// load (mods, repair): the cache file is user-writable and a size+mtime match can be forged.
pub fn matches_uncached(path: &Path, algo: Algo, expected: &str) -> bool {
    path.is_file()
        && hash_file_uncached(path, algo)
            .map(|h| h.eq_ignore_ascii_case(expected))
            .unwrap_or(false)
}

/// Whether the file exists with the expected hash (case-insensitive hex).
pub fn matches(path: &Path, algo: Algo, expected: &str) -> bool {
    path.is_file()
        && file_hash(path, algo)
            .map(|h| h.eq_ignore_ascii_case(expected))
            .unwrap_or(false)
}

/// Runs `work` for every item on `threads` worker threads and stops at the first error.
/// `progress(done, total)` is called on the calling thread, so it may be a non-Send UI callback.
pub fn parallel_try<T, W, P>(items: &[T], threads: usize, mut progress: P, work: W) -> Result<()>
where
    T: Sync,
    W: Fn(&T) -> Result<()> + Sync,
    P: FnMut(usize, usize),
{
    let total = items.len();
    if total == 0 {
        return Ok(());
    }
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let first_error: Mutex<Option<anyhow::Error>> = Mutex::new(None);
    let workers = threads.clamp(1, total);

    // Each worker holds a sender: a message per finished item, and the channel closes when the last
    // worker exits, so the caller wakes up at once instead of polling.
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let tx = tx.clone();
            let (next, done, stop, first_error, work) = (&next, &done, &stop, &first_error, &work);
            scope.spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= total {
                        break;
                    }
                    if let Err(e) = work(&items[i]) {
                        stop.store(true, Ordering::SeqCst);
                        if let Ok(mut slot) = first_error.lock() {
                            slot.get_or_insert(e);
                        }
                        break;
                    }
                    done.fetch_add(1, Ordering::SeqCst);
                    let _ = tx.send(());
                }
            });
        }
        drop(tx);
        let mut reported = usize::MAX;
        loop {
            let finished = match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => false,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => true,
            };
            let d = done.load(Ordering::SeqCst);
            if d != reported {
                progress(d, total);
                reported = d;
            }
            if finished {
                break;
            }
        }
    });

    match first_error.into_inner() {
        Ok(Some(e)) => Err(e),
        Ok(None) => Ok(()),
        Err(_) => Err(anyhow!("Wątek pobierania przerwał pracę.")),
    }
}

/// Worker count for network downloads: enough to hide latency, few enough not to look like abuse.
pub const DOWNLOAD_THREADS: usize = 8;
