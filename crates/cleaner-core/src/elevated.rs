use crate::env::Env;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The only things the elevated helper will ever do. No arbitrary paths except validated .vhdx files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ElevatedAction {
    CleanWindowsTemp { min_age_hours: u64 },
    CleanCrashDumps,
    CleanWindowsUpdateCache,
    CompactVhd { path: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionRequest {
    pub cleaner_id: String,
    pub action: ElevatedAction,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionFile {
    pub dry_run: bool,
    pub requests: Vec<ActionRequest>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionResult {
    pub cleaner_id: String,
    pub bytes_freed: u64,
    pub skipped: usize,
    pub errors: Vec<String>,
}

pub fn windows_temp(env: &Env) -> PathBuf {
    env.windows_dir.join("Temp")
}

pub fn wer_dirs(env: &Env) -> Vec<PathBuf> {
    let wer = env.program_data.join("Microsoft").join("Windows").join("WER");
    vec![wer.join("ReportArchive"), wer.join("ReportQueue")]
}

pub fn wu_download(env: &Env) -> PathBuf {
    env.windows_dir.join("SoftwareDistribution").join("Download")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_json_shape() {
        let a = ElevatedAction::CleanWindowsTemp { min_age_hours: 24 };
        assert_eq!(serde_json::to_string(&a).unwrap(), r#"{"kind":"cleanWindowsTemp","minAgeHours":24}"#);
        let v: ElevatedAction = serde_json::from_str(r#"{"kind":"compactVhd","path":"C:\\x\\ext4.vhdx"}"#).unwrap();
        assert_eq!(v, ElevatedAction::CompactVhd { path: PathBuf::from("C:\\x\\ext4.vhdx") });
    }

    #[test]
    fn unknown_action_is_rejected() {
        let r: Result<ElevatedAction, _> = serde_json::from_str(r#"{"kind":"deleteEverything","path":"C:\\"}"#);
        assert!(r.is_err());
    }
}
