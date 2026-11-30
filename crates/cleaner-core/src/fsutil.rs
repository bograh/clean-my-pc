use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn mtime_ms(meta: &Metadata) -> Option<i64> {
    let t = meta.modified().ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64)
}

/// True for symlinks and, on Windows, any reparse point (junctions, mount points, ...).
pub fn is_link_or_reparse(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

/// Human-friendly path text: strips the Windows verbatim prefix (`\\?\`, `\\?\UNC\` -> `\\`).
pub fn display_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s.into_owned()
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = path.symlink_metadata() else { return 0 };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    let Ok(entries) = fs::read_dir(path) else { return 0 };
    entries.flatten().map(|e| dir_size(&e.path())).sum()
}

pub fn newest_mtime_ms(path: &Path) -> Option<i64> {
    let meta = path.symlink_metadata().ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    let own = mtime_ms(&meta);
    if !meta.is_dir() {
        return own;
    }
    let children = fs::read_dir(path).ok()?.flatten().filter_map(|e| newest_mtime_ms(&e.path()));
    children.chain(own).max()
}

pub fn entries_older_than(dir: &Path, min_age: Duration) -> Vec<PathBuf> {
    let cutoff = now_ms() - min_age.as_millis() as i64;
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| newest_mtime_ms(p).is_some_and(|m| m < cutoff))
        .collect();
    out.sort();
    out
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct RemoveStats {
    pub bytes_freed: u64,
    pub files_removed: usize,
    pub skipped: usize,
    pub first_error: Option<String>,
}

pub fn remove_tree(path: &Path, dry_run: bool) -> RemoveStats {
    let mut stats = RemoveStats::default();
    remove_inner(path, dry_run, &mut stats);
    stats
}

impl RemoveStats {
    fn skip(&mut self, path: &Path, err: std::io::Error) {
        self.skipped += 1;
        if self.first_error.is_none() {
            self.first_error = Some(format!("{}: {err}", path.display()));
        }
    }
}

fn remove_inner(path: &Path, dry_run: bool, stats: &mut RemoveStats) {
    let meta = match path.symlink_metadata() {
        Ok(m) => m,
        Err(e) => return stats.skip(path, e),
    };
    if meta.file_type().is_symlink() {
        // Remove the link itself, never its target. Directory links/junctions need remove_dir on Windows.
        if !dry_run {
            // Keep the first error if both attempts fail.
            let removed = fs::remove_file(path).or_else(|first| fs::remove_dir(path).map_err(|_| first));
            if let Err(e) = removed {
                return stats.skip(path, e);
            }
        }
        stats.files_removed += 1;
        return;
    }
    if meta.is_dir() {
        let skipped_before = stats.skipped;
        match fs::read_dir(path) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    remove_inner(&entry.path(), dry_run, stats);
                }
            }
            Err(e) => return stats.skip(path, e),
        }
        if !dry_run {
            // A failure is expected when a child was skipped; only report it when nothing else explains it.
            if let Err(e) = fs::remove_dir(path) {
                if stats.skipped == skipped_before {
                    stats.skip(path, e);
                }
            }
        }
        return;
    }
    let len = meta.len();
    if !dry_run {
        if let Err(first) = fs::remove_file(path) {
            let mut perm = meta.permissions();
            if !perm.readonly() {
                return stats.skip(path, first);
            }
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            if let Err(e) = fs::set_permissions(path, perm).and_then(|_| fs::remove_file(path)) {
                return stats.skip(path, e);
            }
        }
    }
    stats.bytes_freed += len;
    stats.files_removed += 1;
}

#[cfg(test)]
mod tests {

    use super::*;
    #[allow(deprecated)] // filetime's set_file_mtime is deprecated upstream; kept for brevity
    use filetime::{set_file_mtime, FileTime};

    #[test]
    fn display_path_strips_verbatim_prefixes() {
        assert_eq!(display_path(Path::new(r"\\?\C:\Users\me\proj")), r"C:\Users\me\proj");
        assert_eq!(display_path(Path::new(r"\\?\UNC\srv\share\proj")), r"\\srv\share\proj");
        assert_eq!(display_path(Path::new(r"C:\plain")), r"C:\plain");
        assert_eq!(display_path(Path::new("/home/me")), "/home/me");
    }

    fn write(p: &Path, bytes: usize) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, vec![b'x'; bytes]).unwrap();
    }

    #[allow(deprecated)] // filetime's set_file_mtime is deprecated upstream; kept for brevity
    fn age(p: &Path, secs_ago: i64) {
        let t = FileTime::from_unix_time(now_ms() / 1000 - secs_ago, 0);
        set_file_mtime(p, t).unwrap();
    }

    #[test]
    fn sizes_nested_tree() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("a/b/c.bin"), 100);
        write(&d.path().join("a/d.bin"), 50);
        assert_eq!(dir_size(&d.path().join("a")), 150);
        assert_eq!(dir_size(&d.path().join("a/d.bin")), 50);
        assert_eq!(dir_size(&d.path().join("missing")), 0);
    }

    #[cfg(unix)]
    #[test]
    fn size_ignores_symlinks() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("outside/big.bin"), 1000);
        write(&d.path().join("tree/small.bin"), 10);
        std::os::unix::fs::symlink(d.path().join("outside"), d.path().join("tree/link")).unwrap();
        assert_eq!(dir_size(&d.path().join("tree")), 10);
    }

    #[test]
    fn remove_tree_deletes_and_counts() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("t/x/1.bin"), 30);
        write(&d.path().join("t/2.bin"), 20);
        let s = remove_tree(&d.path().join("t"), false);
        assert_eq!(s.bytes_freed, 50);
        assert_eq!(s.files_removed, 2);
        assert_eq!(s.skipped, 0);
        assert!(!d.path().join("t").exists());
    }

    #[test]
    fn remove_tree_dry_run_keeps_files() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("t/1.bin"), 30);
        write(&d.path().join("t/x/2.bin"), 20);
        let s = remove_tree(&d.path().join("t"), true);
        assert_eq!(s.bytes_freed, 50);
        assert_eq!(s.files_removed, 2);
        assert_eq!(s.skipped, 0);
        assert!(d.path().join("t/1.bin").exists());
        assert!(d.path().join("t/x/2.bin").exists());
    }

    #[test]
    fn remove_tree_missing_path_reports_skip_without_panicking() {
        let d = tempfile::tempdir().unwrap();
        let s = remove_tree(&d.path().join("missing"), false);
        assert_eq!(s.bytes_freed, 0);
        assert_eq!(s.files_removed, 0);
        assert_eq!(s.skipped, 1);
        assert!(s.first_error.is_some_and(|e| e.contains("missing")));
    }

    #[cfg(unix)]
    fn set_mode(p: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// Makes `dir` read-only and reports whether writes into it are actually refused.
    /// Returns false (and restores 0o700) when running as root, where mode bits are not enforced.
    #[cfg(unix)]
    fn make_readonly_enforced(dir: &Path) -> bool {
        set_mode(dir, 0o500);
        let probe = dir.join("probe");
        if fs::write(&probe, b"").is_ok() {
            let _ = fs::remove_file(&probe);
            set_mode(dir, 0o700);
            return false;
        }
        true
    }

    #[cfg(unix)]
    #[test]
    fn remove_tree_reports_locked_subdir_contents() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("t/locked/f.bin"), 10);
        let locked = d.path().join("t/locked");
        if !make_readonly_enforced(&locked) {
            return;
        }
        let s = remove_tree(&d.path().join("t"), false);
        set_mode(&locked, 0o700);
        assert!(s.skipped > 0);
        assert!(s.first_error.is_some());
        assert!(locked.join("f.bin").exists());
    }

    #[cfg(unix)]
    #[test]
    fn remove_tree_reports_empty_dir_that_cannot_be_removed() {
        let d = tempfile::tempdir().unwrap();
        let parent = d.path().join("t");
        fs::create_dir_all(parent.join("empty")).unwrap();
        if !make_readonly_enforced(&parent) {
            return;
        }
        let s = remove_tree(&parent.join("empty"), false);
        set_mode(&parent, 0o700);
        assert_eq!(s.skipped, 1);
        assert!(s.first_error.is_some());
        assert!(parent.join("empty").exists());
    }

    #[test]
    fn remove_tree_clears_readonly() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("t/ro.bin");
        write(&f, 5);
        let mut perm = fs::metadata(&f).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&f, perm).unwrap();
        let s = remove_tree(&d.path().join("t"), false);
        assert_eq!(s.bytes_freed, 5);
        assert!(!f.exists());
    }

    #[cfg(unix)]
    #[test]
    fn remove_tree_does_not_follow_links() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("keep/precious.txt"), 7);
        fs::create_dir_all(d.path().join("t")).unwrap();
        std::os::unix::fs::symlink(d.path().join("keep"), d.path().join("t/link")).unwrap();
        remove_tree(&d.path().join("t"), false);
        assert!(d.path().join("keep/precious.txt").exists());
        assert!(!d.path().join("t").exists());
    }

    #[test]
    fn entries_older_than_filters_by_newest_mtime() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("old.tmp"), 1);
        age(&d.path().join("old.tmp"), 3 * 86400);
        write(&d.path().join("new.tmp"), 1);
        write(&d.path().join("olddir/fresh.txt"), 1);
        age(&d.path().join("olddir"), 3 * 86400);
        let found = entries_older_than(d.path(), Duration::from_secs(86400));
        assert_eq!(found, vec![d.path().join("old.tmp")]);
    }

    #[test]
    fn newest_mtime_is_recursive() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("p/a.txt"), 1);
        age(&d.path().join("p/a.txt"), 1000);
        write(&d.path().join("p/sub/b.txt"), 1);
        age(&d.path().join("p/sub/b.txt"), 10);
        age(&d.path().join("p/sub"), 5000);
        age(&d.path().join("p"), 5000);
        let newest = newest_mtime_ms(&d.path().join("p")).unwrap();
        assert!((now_ms() - newest) < 60_000);
    }
}
