use std::path::{Path, PathBuf};

/// Well-known Windows folders. Injected everywhere so tests can point them at temp dirs.
#[derive(Debug, Clone, PartialEq)]
pub struct Env {
    pub user_profile: PathBuf,
    pub local_app_data: PathBuf,
    pub app_data: PathBuf,
    pub temp: PathBuf,
    pub windows_dir: PathBuf,
    pub program_data: PathBuf,
}

fn var_or(key: &str, fallback: PathBuf) -> PathBuf {
    std::env::var_os(key).map(PathBuf::from).unwrap_or(fallback)
}

impl Env {
    pub fn from_process() -> Self {
        let user_profile = var_or("USERPROFILE", PathBuf::from(r"C:\Users\Default"));
        let local_app_data = var_or("LOCALAPPDATA", user_profile.join(r"AppData\Local"));
        Env {
            app_data: var_or("APPDATA", user_profile.join(r"AppData\Roaming")),
            temp: var_or("TEMP", local_app_data.join("Temp")),
            windows_dir: var_or("WINDIR", PathBuf::from(r"C:\Windows")),
            program_data: var_or("ProgramData", PathBuf::from(r"C:\ProgramData")),
            local_app_data,
            user_profile,
        }
    }

    /// Test layout: everything lives under `root` (directories are not created).
    pub fn rooted(root: &Path) -> Self {
        let user = root.join("user");
        Env {
            local_app_data: user.join("AppData").join("Local"),
            app_data: user.join("AppData").join("Roaming"),
            temp: user.join("AppData").join("Local").join("Temp"),
            windows_dir: root.join("Windows"),
            program_data: root.join("ProgramData"),
            user_profile: user,
        }
    }
}
