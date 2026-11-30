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
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, text)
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
    fn missing_or_corrupt_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        assert_eq!(Settings::load(&p), Settings::default());
        std::fs::write(&p, "{not json").unwrap();
        assert_eq!(Settings::load(&p), Settings::default());
    }

    #[test]
    fn roundtrip_and_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("nested").join("settings.json");
        let s = Settings { stale_days: 7, disabled_cleaners: vec!["go-modcache".into()], ..Default::default() };
        s.save(&p).unwrap();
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
