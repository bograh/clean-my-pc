use crate::env::Env;
use crate::fsutil::{remove_tree, RemoveStats};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum SafetyError {
    #[error("cannot resolve {0}")]
    Unresolvable(String),
    #[error("{path} is not inside {root}")]
    OutsideRoot { path: String, root: String },
    #[error("{0} is a protected location")]
    Protected(String),
    #[error("{0} is excluded in settings")]
    Excluded(String),
}

pub struct Safety {
    protected: Vec<PathBuf>,
    excluded: Vec<PathBuf>,
}

fn canon(p: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(p).ok()
}

/// Case-insensitive on Windows, exact elsewhere.
fn names_eq(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

pub(crate) fn starts_with_ci(a: &Path, b: &Path) -> bool {
    if !cfg!(windows) {
        return a.starts_with(b);
    }
    let mut ac = a.components();
    b.components().all(|bc| ac.next().is_some_and(|x| names_eq(x.as_os_str(), bc.as_os_str())))
}

fn eq_ci(a: &Path, b: &Path) -> bool {
    starts_with_ci(a, b) && starts_with_ci(b, a)
}

/// The real on-disk name of `path`'s final component inside `canon_parent`.
/// Non-links: one canonicalize call yields the real name (case, 8.3, trailing dots).
/// Links are never followed: they must match a directory entry by name.
fn on_disk_name(canon_parent: &Path, path: &Path, name: &std::ffi::OsStr) -> Option<std::ffi::OsString> {
    let is_link = path.symlink_metadata().ok()?.file_type().is_symlink();
    if !is_link {
        let full = canon(path)?;
        if !eq_ci(full.parent()?, canon_parent) {
            return None;
        }
        return full.file_name().map(|n| n.to_os_string());
    }
    // Exact name first (cheap, and right for case-sensitive directories).
    if canon_parent.join(name).symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
        return Some(name.to_os_string());
    }
    // Links only: scan for a case-insensitive match, preferring an exact one.
    let mut ci = None;
    for entry in std::fs::read_dir(canon_parent).ok()?.flatten() {
        let n = entry.file_name();
        if n == name {
            return Some(n);
        }
        if ci.is_none() && names_eq(&n, name) {
            ci = Some(n);
        }
    }
    ci
}

impl Safety {
    pub fn new(env: &Env, excluded: &[PathBuf]) -> Self {
        let mut raw: Vec<PathBuf> = vec![
            env.user_profile.clone(),
            env.local_app_data.clone(),
            env.app_data.clone(),
            env.windows_dir.clone(),
            env.program_data.clone(),
        ];
        raw.extend(env.program_files.iter().cloned());
        Safety {
            protected: raw.iter().filter_map(|p| canon(p)).collect(),
            excluded: excluded.iter().filter_map(|p| canon(p)).collect(),
        }
    }

    pub fn check(&self, path: &Path, allowed_root: &Path) -> Result<PathBuf, SafetyError> {
        let shown = || path.display().to_string();
        // file_name() is None for "..", "/" and "C:\" — rejects traversal tails and roots.
        let name = path.file_name().ok_or_else(|| SafetyError::Unresolvable(shown()))?;
        let parent = path.parent().and_then(canon).ok_or_else(|| SafetyError::Unresolvable(shown()))?;
        let real_name = on_disk_name(&parent, path, name).ok_or_else(|| SafetyError::Unresolvable(shown()))?;
        let resolved = parent.join(real_name);

        let root = canon(allowed_root).ok_or_else(|| SafetyError::Unresolvable(allowed_root.display().to_string()))?;
        if eq_ci(&resolved, &root) || !starts_with_ci(&resolved, &root) {
            return Err(SafetyError::OutsideRoot { path: shown(), root: root.display().to_string() });
        }
        if self.protected.iter().any(|p| starts_with_ci(p, &resolved)) {
            return Err(SafetyError::Protected(shown()));
        }
        if self.excluded.iter().any(|e| starts_with_ci(&resolved, e) || starts_with_ci(e, &resolved)) {
            return Err(SafetyError::Excluded(shown()));
        }
        Ok(resolved)
    }
}

pub fn safe_remove(safety: &Safety, path: &Path, allowed_root: &Path, dry_run: bool) -> Result<RemoveStats, SafetyError> {
    let resolved = safety.check(path, allowed_root)?;
    Ok(remove_tree(&resolved, dry_run))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
        env: Env,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let env = Env::rooted(&root);
        for p in [&env.user_profile, &env.local_app_data, &env.app_data, &env.temp, &env.windows_dir, &env.program_data] {
            fs::create_dir_all(p).unwrap();
        }
        Fixture { _dir: dir, root, env }
    }

    #[test]
    fn allows_path_inside_root() {
        let f = fixture();
        let target = f.env.temp.join("junk.tmp");
        fs::write(&target, "x").unwrap();
        let s = Safety::new(&f.env, &[]);
        assert_eq!(s.check(&target, &f.env.temp).unwrap(), target);
    }

    #[test]
    fn rejects_outside_root_and_root_itself() {
        let f = fixture();
        let other = f.root.join("elsewhere");
        fs::create_dir_all(&other).unwrap();
        let s = Safety::new(&f.env, &[]);
        assert!(matches!(s.check(&other, &f.env.temp), Err(SafetyError::OutsideRoot { .. })));
        assert!(matches!(s.check(&f.env.temp, &f.env.temp), Err(SafetyError::OutsideRoot { .. })));
    }

    #[test]
    fn rejects_dotdot_escape() {
        let f = fixture();
        let elsewhere = f.env.temp.join("..").join("..").join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        let s = Safety::new(&f.env, &[]);
        assert!(matches!(s.check(&elsewhere, &f.env.temp), Err(SafetyError::OutsideRoot { .. })));
    }

    #[test]
    fn protects_program_files_from_env() {
        let f = fixture();
        let pf = f.root.join("PF");
        fs::create_dir_all(&pf).unwrap();
        let mut env = f.env.clone();
        env.program_files = vec![pf.clone()];
        let s = Safety::new(&env, &[]);
        assert!(matches!(s.check(&pf, &f.root), Err(SafetyError::Protected(_))));
    }

    #[test]
    fn rejects_protected_and_their_ancestors() {
        let f = fixture();
        let s = Safety::new(&f.env, &[]);
        // AppData (ancestor of LocalAppData) inside the user profile root
        let appdata = f.env.user_profile.join("AppData");
        assert!(matches!(s.check(&appdata, &f.env.user_profile), Err(SafetyError::Protected(_))));
        // the user profile itself, with the fixture root as allowed root
        assert!(matches!(s.check(&f.env.user_profile, &f.root), Err(SafetyError::Protected(_))));
    }

    #[test]
    fn rejects_excluded() {
        let f = fixture();
        let keep = f.env.temp.join("keep-me");
        fs::create_dir_all(&keep).unwrap();
        let s = Safety::new(&f.env, &[keep.clone()]);
        assert!(matches!(s.check(&keep.join("..").join("keep-me"), &f.env.temp), Err(SafetyError::Excluded(_))));
    }

    #[test]
    fn missing_path_is_unresolvable() {
        let f = fixture();
        let s = Safety::new(&f.env, &[]);
        assert!(matches!(s.check(&f.env.temp.join("nope"), &f.env.temp), Err(SafetyError::Unresolvable(_))));
    }

    #[test]
    fn rejects_ancestor_of_excluded() {
        let f = fixture();
        let data = f.env.temp.join("proj").join("data");
        fs::create_dir_all(&data).unwrap();
        let s = Safety::new(&f.env, &[data]);
        assert!(matches!(s.check(&f.env.temp.join("proj"), &f.env.temp), Err(SafetyError::Excluded(_))));
    }

    /// Strip the `\\?\` verbatim prefix so Win32 path normalization applies.
    #[cfg(windows)]
    fn non_verbatim(p: &Path) -> PathBuf {
        let s = p.to_string_lossy();
        assert!(!s.starts_with(r"\\?\UNC\"), "UNC fixture not supported");
        PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
    }

    #[cfg(windows)]
    #[test]
    fn rejects_case_variant_of_excluded() {
        let f = fixture();
        let keep = f.env.temp.join("KeepMe");
        fs::create_dir_all(&keep).unwrap();
        let s = Safety::new(&f.env, &[keep]);
        let alias = non_verbatim(&f.env.temp.join("keepme"));
        assert!(matches!(s.check(&alias, &f.env.temp), Err(SafetyError::Excluded(_))));
    }

    #[cfg(windows)]
    #[test]
    fn rejects_case_variant_of_protected() {
        let f = fixture();
        let s = Safety::new(&f.env, &[]);
        let appdata = non_verbatim(&f.env.user_profile.join("appdata"));
        assert!(matches!(s.check(&appdata, &f.env.user_profile), Err(SafetyError::Protected(_))));
    }

    #[cfg(windows)]
    #[test]
    fn rejects_trailing_dot_variant_of_excluded() {
        let f = fixture();
        let keep = f.env.temp.join("KeepMe");
        fs::create_dir_all(&keep).unwrap();
        let s = Safety::new(&f.env, &[keep]);
        let alias = non_verbatim(&f.env.temp.join("KeepMe."));
        assert!(alias.to_string_lossy().ends_with("KeepMe."));
        assert!(matches!(s.check(&alias, &f.env.temp), Err(SafetyError::Excluded(_))));
    }

    #[cfg(windows)]
    #[test]
    fn rejects_short_name_variant_of_excluded() {
        use std::os::windows::process::CommandExt;
        let f = fixture();
        let keep = f.env.temp.join("LongExcludedDirectory");
        fs::create_dir_all(&keep).unwrap();
        let out = std::process::Command::new("cmd")
            .arg("/C")
            .raw_arg(format!("for %I in (\"{}\") do @echo %~sI", non_verbatim(&keep).display()))
            .output()
            .unwrap();
        let short = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim().to_string());
        if short.file_name() == keep.file_name() || !short.exists() {
            return; // 8.3 name generation is disabled on this volume
        }
        let s = Safety::new(&f.env, &[keep]);
        assert!(matches!(s.check(&short, &f.env.temp), Err(SafetyError::Excluded(_))));
    }

    #[cfg(windows)]
    #[test]
    fn junction_judged_by_location_and_target_survives() {
        let f = fixture();
        let target = f.env.user_profile.clone();
        fs::write(target.join("precious.txt"), "x").unwrap();
        let link = f.env.temp.join("link");
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink failed: {:?}", out);
        let s = Safety::new(&f.env, &[]);
        assert_eq!(s.check(&link, &f.env.temp).unwrap(), link);
        safe_remove(&s, &link, &f.env.temp, false).unwrap();
        assert!(!link.exists());
        assert!(target.join("precious.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_judged_by_location_not_target() {
        let f = fixture();
        let link = f.env.temp.join("link-to-profile");
        std::os::unix::fs::symlink(&f.env.user_profile, &link).unwrap();
        let s = Safety::new(&f.env, &[]);
        assert_eq!(s.check(&link, &f.env.temp).unwrap(), link);
        safe_remove(&s, &link, &f.env.temp, false).unwrap();
        assert!(f.env.user_profile.exists());
        assert!(!link.exists());
    }
}
