use crate::command::CommandRunner;
use serde::{Deserialize, Serialize};
use std::time::Duration;

const DISKS_PS: &str = "ConvertTo-Json -Compress -InputObject @(Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3' | Select-Object DeviceID,Size,FreeSpace)";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Drive {
    #[serde(rename(deserialize = "DeviceID", serialize = "deviceId"))]
    pub device_id: String,
    #[serde(rename(deserialize = "Size", serialize = "size"))]
    pub size: u64,
    #[serde(rename(deserialize = "FreeSpace", serialize = "freeSpace"))]
    pub free_space: u64,
}

pub fn disk_info(runner: &dyn CommandRunner) -> Vec<Drive> {
    runner
        .run_powershell(DISKS_PS, Duration::from_secs(60))
        .ok()
        .filter(|o| o.success())
        .and_then(|o| serde_json::from_str(o.stdout.trim()).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeRunner;

    #[test]
    fn parses_drives() {
        let r = FakeRunner::new()
            .installed(&["powershell"])
            .on("Win32_LogicalDisk", 0, r#"[{"DeviceID":"C:","Size":510919700480,"FreeSpace":68721274880}]"#);
        let drives = disk_info(&r);
        assert_eq!(drives, vec![Drive { device_id: "C:".into(), size: 510_919_700_480, free_space: 68_721_274_880 }]);
        let json = serde_json::to_value(&drives[0]).unwrap();
        assert_eq!(json["deviceId"], "C:");
        assert_eq!(json["freeSpace"], 68_721_274_880u64);
    }

    #[test]
    fn failure_gives_empty_list() {
        assert!(disk_info(&FakeRunner::new()).is_empty());
    }
}
