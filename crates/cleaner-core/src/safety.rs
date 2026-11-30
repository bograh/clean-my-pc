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

impl Safety {
    pub fn new(env: &Env, excluded: &[PathBuf]) -> Self {
        let mut raw: Vec<PathBuf> = vec![
            env.user_profile.clone(),
            env.local_app_data.clone(),
            env.app_data.clone(),
            env.windows_dir.clone(),
            env.program_data.clone(),
        ];
        for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Some(p) = std::env::var_os(var) {
                raw.push(PathBuf::from(p));
            }
        }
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
        path.symlink_metadata().map_err(|_| SafetyError::Unresolvable(shown()))?;
        let resolved = parent.join(name);

        let root = canon(allowed_root).ok_or_else(|| SafetyError::Unresolvable(allowed_root.display().to_string()))?;
        if resolved == root || !resolved.starts_with(&root) {
            return Err(SafetyError::OutsideRoot { path: shown(), root: root.display().to_string() });
        }
        if resolved.parent().is_none() || self.protected.iter().any(|p| p.starts_with(&resolved)) {
            return Err(SafetyError::Protected(shown()));
        }
        if self.excluded.iter().any(|e| resolved.starts_with(e)) {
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
        let sneaky = f.env.temp.join("..").join("..");
        let s = Safety::new(&f.env, &[]);
        assert!(s.check(&sneaky, &f.env.temp).is_err());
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
