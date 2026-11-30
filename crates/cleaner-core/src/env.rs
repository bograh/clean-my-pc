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
    /// Program Files roots (64-bit and x86). Protected from deletion.
    pub program_files: Vec<PathBuf>,
    /// `<Windows>\System32`; elevated code runs system tools from here by absolute path.
    pub system32: PathBuf,
    /// Parent of all user profiles (normally `C:\Users`).
    pub user_profiles: PathBuf,
}

fn var_or(key: &str, fallback: PathBuf) -> PathBuf {
    std::env::var_os(key).map(PathBuf::from).unwrap_or(fallback)
}

impl Env {
    pub fn from_process() -> Self {
        let user_profile = var_or("USERPROFILE", PathBuf::from(r"C:\Users\Default"));
        let local_app_data = var_or("LOCALAPPDATA", user_profile.join(r"AppData\Local"));
        let windows_dir = var_or("WINDIR", PathBuf::from(r"C:\Windows"));
        let program_files = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
            .iter()
            .filter_map(|v| std::env::var_os(v).map(PathBuf::from))
            .collect();
        Env {
            app_data: var_or("APPDATA", user_profile.join(r"AppData\Roaming")),
            temp: var_or("TEMP", local_app_data.join("Temp")),
            system32: windows_dir.join("System32"),
            windows_dir,
            program_data: var_or("ProgramData", PathBuf::from(r"C:\ProgramData")),
            program_files,
            user_profiles: user_profile.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(r"C:\Users")),
            local_app_data,
            user_profile,
        }
    }

    /// Folders from the OS (known folders, GetSystemDirectoryW), never from environment variables,
    /// which a same-user process can override (HKCU\Environment). Used by the elevated helper.
    #[cfg(windows)]
    pub fn from_system() -> Result<Self, String> {
        use windows_sys::Win32::UI::Shell::{
            FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86,
            FOLDERID_RoamingAppData, FOLDERID_UserProfiles, FOLDERID_Windows,
        };
        let local_app_data = known_folder(&FOLDERID_LocalAppData)?;
        let mut program_files = vec![known_folder(&FOLDERID_ProgramFiles)?];
        if let Ok(x86) = known_folder(&FOLDERID_ProgramFilesX86) {
            if !program_files.contains(&x86) {
                program_files.push(x86);
            }
        }
        Ok(Env {
            user_profile: known_folder(&FOLDERID_Profile)?,
            app_data: known_folder(&FOLDERID_RoamingAppData)?,
            temp: local_app_data.join("Temp"),
            local_app_data,
            windows_dir: known_folder(&FOLDERID_Windows)?,
            program_data: known_folder(&FOLDERID_ProgramData)?,
            program_files,
            system32: system_directory()?,
            user_profiles: known_folder(&FOLDERID_UserProfiles)?,
        })
    }

    /// Non-Windows builds (tests, tooling) have no known folders; fall back to the process environment.
    #[cfg(not(windows))]
    pub fn from_system() -> Result<Self, String> {
        Ok(Self::from_process())
    }

    /// Test layout: everything lives under `root` (directories are not created).
    pub fn rooted(root: &Path) -> Self {
        let user = root.join("user");
        Env {
            local_app_data: user.join("AppData").join("Local"),
            app_data: user.join("AppData").join("Roaming"),
            temp: user.join("AppData").join("Local").join("Temp"),
            windows_dir: root.join("Windows"),
            system32: root.join("Windows").join("System32"),
            program_data: root.join("ProgramData"),
            program_files: vec![root.join("Program Files")],
            user_profiles: root.to_path_buf(),
            user_profile: user,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooted_layout_includes_system_folders() {
        let root = Path::new("/r");
        let env = Env::rooted(root);
        assert_eq!(env.system32, root.join("Windows").join("System32"));
        assert_eq!(env.user_profiles, root.to_path_buf());
        assert_eq!(env.program_files, vec![root.join("Program Files")]);
        assert_eq!(env.user_profile.parent(), Some(root));
    }

    #[cfg(windows)]
    #[test]
    fn from_system_returns_existing_absolute_dirs() {
        let env = Env::from_system().unwrap();
        let mut dirs = vec![&env.user_profile, &env.local_app_data, &env.app_data, &env.windows_dir, &env.program_data, &env.system32, &env.user_profiles];
        dirs.extend(env.program_files.iter());
        assert!(!env.program_files.is_empty());
        for d in dirs {
            assert!(d.is_absolute() && d.is_dir(), "{}", d.display());
        }
        assert!(env.windows_dir.file_name().unwrap().eq_ignore_ascii_case("Windows"), "{}", env.windows_dir.display());
        assert!(env.system32.file_name().unwrap().eq_ignore_ascii_case("System32"), "{}", env.system32.display());
        assert!(env.system32.join("diskpart.exe").is_file());
        assert!(env.system32.join("sc.exe").is_file());
    }
}

#[cfg(windows)]
fn known_folder(id: &windows_sys::core::GUID) -> Result<PathBuf, String> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;
    let mut raw: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: valid GUID pointer and out-pointer; the returned buffer is NUL-terminated and must be
    // freed with CoTaskMemFree whether or not the call succeeded.
    let hr = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw) };
    let result = if hr >= 0 && !raw.is_null() {
        // SAFETY: raw points to a NUL-terminated UTF-16 string owned by us until freed below.
        let len = unsafe { (0..).take_while(|&i| *raw.add(i) != 0).count() };
        let wide = unsafe { std::slice::from_raw_parts(raw, len) };
        Ok(PathBuf::from(std::ffi::OsString::from_wide(wide)))
    } else {
        Err(format!("SHGetKnownFolderPath failed: 0x{:08x}", hr as u32))
    };
    unsafe { CoTaskMemFree(raw as *const core::ffi::c_void) };
    result
}

#[cfg(windows)]
fn system_directory() -> Result<PathBuf, String> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = vec![0u16; 512];
    // SAFETY: buffer pointer and length match.
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return Err("GetSystemDirectoryW failed".into());
    }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&buf[..len])))
}
