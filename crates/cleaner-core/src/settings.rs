use crate::env::Env;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub scan_roots: Vec<PathBuf>,
    pub stale_days: u64,
    pub temp_min_age_hours: u64,
    pub excluded_paths: Vec<PathBuf>,
    pub disabled_cleaners: Vec<String>,
    pub show_advanced: bool,
    pub dry_run: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            scan_roots: Vec::new(),
            stale_days: 30,
            temp_min_age_hours: 24,
            excluded_paths: Vec::new(),
            disabled_cleaners: Vec::new(),
            show_advanced: false,
            dry_run: false,
        }
    }
}

impl Settings {
    pub fn path(env: &Env) -> PathBuf {
        env.app_data.join("clean-my-pc").join("settings.json")
    }
    pub fn load(path: &Path) -> Settings {
        Self::load_checked(path).0
    }

    /// Loads settings. A missing file gives defaults with no warning. An unreadable or
    /// unparsable file is renamed to `*.json.bak` so it is not overwritten by the next save,
    /// and defaults are returned with a warning message.
    pub fn load_checked(path: &Path) -> (Settings, Option<String>) {
        let reason = match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(settings) => return (settings, None),
                Err(e) => e.to_string(),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Settings::default(), None),
            Err(e) => e.to_string(),
        };
        (Settings::default(), Some(Self::back_up_corrupt(path, &reason)))
    }

    fn back_up_corrupt(path: &Path, reason: &str) -> String {
        let name = path.file_name().map_or_else(|| "settings.json".into(), |n| n.to_string_lossy().into_owned());
        let bak = path.with_extension("json.bak");
        match std::fs::rename(path, &bak) {
            Ok(()) => format!(
                "{name} was unreadable ({reason}); reset to defaults, backup saved to {}",
                bak.display()
            ),
            Err(e) => format!(
                "{name} was unreadable ({reason}); reset to defaults, and backing it up to {} failed ({e})",
                bak.display()
            ),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }

    pub fn is_enabled(&self, cleaner_id: &str) -> bool {
        !self.disabled_cleaners.iter().any(|d| d == cleaner_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let s = Settings::default();
        assert_eq!(s.stale_days, 30);
        assert_eq!(s.temp_min_age_hours, 24);
        assert!(!s.dry_run && !s.show_advanced);
        assert!(s.scan_roots.is_empty());
    }

    #[test]
    fn missing_file_gives_defaults_without_warning() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        assert_eq!(Settings::load_checked(&p), (Settings::default(), None));
    }

    #[test]
    fn corrupt_file_is_backed_up_and_warned() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        let bak = dir.path().join("settings.json.bak");
        std::fs::write(&p, "{not json").unwrap();
        let (loaded, warning) = Settings::load_checked(&p);
        assert_eq!(loaded, Settings::default());
        let msg = warning.expect("corrupt file must produce a warning");
        assert!(msg.contains("settings.json.bak"), "message: {msg}");
        assert!(!p.exists(), "corrupt original should have been moved away");
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "{not json");
    }

    #[test]
    fn corrupt_file_overwrites_old_backup() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        let bak = dir.path().join("settings.json.bak");
        std::fs::write(&bak, "old backup").unwrap();
        std::fs::write(&p, "{second corrupt").unwrap();
        let (_, warning) = Settings::load_checked(&p);
        assert!(warning.is_some());
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "{second corrupt");
    }

    #[test]
    fn roundtrip_and_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("nested").join("settings.json");
        let s = Settings { stale_days: 7, disabled_cleaners: vec!["go-modcache".into()], ..Default::default() };
        s.save(&p).unwrap();
        assert!(!dir.path().join("nested").join("settings.json.tmp").exists());
        assert_eq!(Settings::load(&p), s);
        std::fs::write(&p, r#"{"dryRun": true}"#).unwrap();
        let loaded = Settings::load(&p);
        assert!(loaded.dry_run);
        assert_eq!(loaded.stale_days, 30);
    }

    #[test]
    fn enabled_check() {
        let s = Settings { disabled_cleaners: vec!["pip".into()], ..Default::default() };
        assert!(!s.is_enabled("pip"));
        assert!(s.is_enabled("npm"));
    }
}
