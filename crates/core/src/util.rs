//! Small filesystem and concurrency helpers shared by the core modules.

use crate::error::CoreError;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Directory that contains `path`, treating a bare file name as living in `.`.
pub(crate) fn parent_dir_of(path: &Path) -> PathBuf {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
}

/// Create a temporary file next to `dest`, so that persisting it is an atomic
/// same-filesystem rename. Missing parent directories are created.
///
/// `tempfile` defaults to mode `0600` on Unix, which would make every exported
/// archive unreadable to other users; `0666` lets the process umask decide,
/// exactly like `File::create`.
pub(crate) fn temp_file_beside(
    dest: &Path,
    suffix: &str,
) -> Result<tempfile::NamedTempFile, CoreError> {
    if dest.is_dir() {
        return Err(CoreError::Pipeline(format!(
            "output path '{}' is a directory; give a file name",
            dest.display()
        )));
    }
    let parent = parent_dir_of(dest);
    std::fs::create_dir_all(&parent)?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(".bootanimix-").suffix(suffix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    Ok(builder.tempfile_in(parent)?)
}

/// Atomically move a finished temporary file over `dest`.
///
/// The rename either fully succeeds or leaves the previous `dest` untouched.
pub(crate) fn persist_over(
    temp_file: tempfile::NamedTempFile,
    dest: &Path,
) -> Result<(), CoreError> {
    temp_file
        .persist(dest)
        .map(|_| ())
        .map_err(|e| CoreError::Io(e.error))
}

/// Write `bytes` to `dest` so that a crash never leaves a half-written file.
pub(crate) fn atomic_write(dest: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let mut temp = temp_file_beside(dest, ".tmp")?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    persist_over(temp, dest)
}

/// Apply `f` to every item on all available cores, preserving input order.
///
/// Image decoding dominates every validate/build call, and frames are
/// independent, so a plain work-stealing index is all that is needed.
pub(crate) fn parallel_map<T, R, F>(items: &[T], f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(usize, &T) -> R + Sync,
{
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8)
        .min(items.len());
    if workers <= 1 {
        return items.iter().enumerate().map(|(i, t)| f(i, t)).collect();
    }

    let next = AtomicUsize::new(0);
    let collected: Mutex<Vec<(usize, R)>> = Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(index) else { break };
                let result = f(index, item);
                collected
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push((index, result));
            });
        }
    });

    let mut results = collected
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_map_preserves_order() {
        let input: Vec<usize> = (0..500).collect();
        let doubled = parallel_map(&input, |_, v| v * 2);
        assert_eq!(doubled, (0..500).map(|v| v * 2).collect::<Vec<_>>());
        assert!(parallel_map(&Vec::<usize>::new(), |_, v| *v).is_empty());
    }

    #[test]
    fn atomic_write_replaces_content_and_refuses_directories() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nested").join("file.txt");
        atomic_write(&target, b"one").unwrap();
        atomic_write(&target, b"two").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"two");
        assert!(atomic_write(dir.path(), b"x").is_err());
        // No temporary files are left behind.
        assert_eq!(
            std::fs::read_dir(target.parent().unwrap()).unwrap().count(),
            1
        );
    }
}
