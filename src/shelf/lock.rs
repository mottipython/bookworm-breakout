//! One worker at a time across the window, the watcher and the command line.
use std::{fs, path::Path};

/// Holds an exclusive advisory lock so two of them don't race on downloads, conversions,
/// `library.json`, or ledgers.
pub struct WorkerLock {
    _file: fs::File,
}

impl WorkerLock {
    pub fn acquire() -> Option<Self> {
        Self::acquire_at(&crate::platform::config_dir().join("worker.lock"))
    }

    fn acquire_at(path: &Path) -> Option<Self> {
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .ok()?;
        file.try_lock().ok().map(|()| Self { _file: file })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_lock_blocks_concurrent_acquisition() {
        let dir = std::env::temp_dir().join(format!("bookworm-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("worker.lock");
        let first = WorkerLock::acquire_at(&path);
        assert!(first.is_some());
        assert!(WorkerLock::acquire_at(&path).is_none());
        drop(first);
        assert!(WorkerLock::acquire_at(&path).is_some());
        let _ = fs::remove_dir_all(&dir);
    }
}
