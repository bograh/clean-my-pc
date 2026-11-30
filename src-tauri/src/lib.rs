mod elevator;

use cleaner_core::cleaner::Ctx;
use cleaner_core::cleaners::wsl::default_home;
use cleaner_core::command::{CommandRunner, RealRunner};
use cleaner_core::engine::{self, CleanSummary, CleanerScan, FreeSpaceChange};
use cleaner_core::env::Env;
use cleaner_core::model::{CleanReport, CleanerInfo, Item};
use cleaner_core::settings::Settings;
use cleaner_core::system::{disk_info as read_disks, Drive};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter, Manager, State};

struct AppState {
    env: Env,
    runner: Arc<dyn CommandRunner>,
    last_scan: Mutex<Vec<Item>>,
    cancel: AtomicBool,
    busy: AtomicBool,
    default_roots: OnceLock<Vec<PathBuf>>,
    settings_warning: Mutex<Option<String>>,
}

impl AppState {
    fn data_dir(&self) -> PathBuf {
        self.env.local_app_data.join("clean-my-pc")
    }

    /// Settings as stored (scan_roots may be empty).
    fn load_raw(&self) -> Settings {
        let (settings, warning) = Settings::load_checked(&Settings::path(&self.env));
        if warning.is_some() {
            *self.settings_warning.lock().unwrap() = warning;
        }
        settings
    }

    fn default_scan_roots(&self) -> Vec<PathBuf> {
        self.default_roots
            .get_or_init(|| {
                let mut roots = Vec::new();
                let code = self.env.user_profile.join("Code");
                if code.is_dir() {
                    roots.push(code);
                }
                roots.extend(default_home(self.runner.as_ref()));
                roots
            })
            .clone()
    }

    /// Settings for the engine: empty scan_roots are replaced by the defaults.
    fn load_settings(&self) -> Settings {
        let mut settings = self.load_raw();
        if settings.scan_roots.is_empty() {
            settings.scan_roots = self.default_scan_roots();
        }
        settings
    }

    fn ctx(&self) -> Ctx {
        Ctx::new(self.env.clone(), self.load_settings(), self.runner.clone())
    }
}

struct BusyGuard<'a>(&'a AtomicBool);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn acquire(flag: &AtomicBool) -> Result<BusyGuard<'_>, String> {
    if flag.swap(true, Ordering::SeqCst) {
        Err("A scan or clean is already running".into())
    } else {
        Ok(BusyGuard(flag))
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsResponse {
    /// As stored; `scan_roots` is empty when the user relies on the defaults.
    settings: Settings,
    /// Roots the engine uses when `settings.scan_roots` is empty.
    default_scan_roots: Vec<PathBuf>,
    /// Set when settings.json was unreadable and reset; reported once, then cleared.
    warning: Option<String>,
}

#[tauri::command]
async fn get_settings(app: AppHandle) -> Result<SettingsResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let settings = state.load_raw();
        let default_scan_roots = state.default_scan_roots();
        let warning = state.settings_warning.lock().unwrap().take();
        SettingsResponse { settings, default_scan_roots, warning }
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_settings(app: AppHandle, settings: Settings) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let mut warnings = Vec::new();
        for p in &settings.excluded_paths {
            if !p.is_absolute() || !p.exists() {
                warnings.push(format!("Excluded path not found: {} (it will not protect anything)", p.display()));
            }
        }
        for p in &settings.scan_roots {
            if !p.is_absolute() || !p.exists() {
                warnings.push(format!("Scan folder not found: {} (it will be skipped)", p.display()));
            }
        }
        settings.save(&Settings::path(&state.env)).map_err(|e| e.to_string())?;
        Ok(warnings)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn list_cleaners() -> Vec<CleanerInfo> {
    engine::registry().iter().map(|c| c.info()).collect()
}

#[tauri::command]
async fn scan(app: AppHandle) -> Result<Vec<CleanerScan>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _guard = acquire(&state.busy)?;
        state.cancel.store(false, Ordering::SeqCst);
        let ctx = state.ctx();
        let scans = engine::scan_all(&engine::registry(), &ctx, &state.cancel, &|event| {
            let _ = app.emit("scan-event", &event);
        });
        *state.last_scan.lock().unwrap() = scans.iter().flat_map(|s| s.items.clone()).collect();
        Ok(scans)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn cancel_scan(state: State<'_, AppState>) {
    state.cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
async fn clean(app: AppHandle, item_ids: Vec<String>) -> Result<CleanSummary, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _guard = acquire(&state.busy)?;
        let wanted: HashSet<String> = item_ids.into_iter().collect();
        let selected: Vec<Item> = state.last_scan.lock().unwrap().iter().filter(|i| wanted.contains(&i.id)).cloned().collect();
        if selected.is_empty() {
            return Err("Nothing selected — run a scan first".into());
        }
        let missing = wanted.len().saturating_sub(selected.len());
        let ctx = state.ctx();
        let elevator = elevator::UacElevator::new(state.runner.clone(), state.env.clone());
        let data_dir = state.data_dir();
        // Measured, not computed: the honest answer to "how much did my drive gain?".
        let system_drive = system_drive(&state.env);
        let free_before = free_space(state.runner.as_ref(), &system_drive);
        let mut summary = engine::clean_selected(&engine::registry(), &ctx, &selected, &elevator, Some(&data_dir.join("logs")), &|event| {
            let _ = app.emit("clean-event", &event);
        });
        if let (Some(before), Some(after)) = (free_before, free_space(state.runner.as_ref(), &system_drive)) {
            summary.free_space = Some(FreeSpaceChange { drive: system_drive, before, after });
        }
        let mut notes = Vec::new();
        if missing > 0 {
            notes.push(format!("{missing} selected items were no longer available; rescan"));
        }
        state.last_scan.lock().unwrap().clear();
        let saved = std::fs::create_dir_all(&data_dir)
            .map_err(|e| e.to_string())
            .and_then(|()| serde_json::to_string(&summary).map_err(|e| e.to_string()))
            .and_then(|json| std::fs::write(data_dir.join("last-clean.json"), json).map_err(|e| e.to_string()));
        if let Err(e) = saved {
            notes.push(format!("Could not save last-clean.json: {e}"));
        }
        if !notes.is_empty() {
            summary.reports.push(CleanReport { errors: notes, ..CleanReport::new("app") });
        }
        Ok(summary)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Drive letter of the Windows install ("C:").
fn system_drive(env: &Env) -> String {
    env.windows_dir.to_string_lossy().chars().take(2).collect::<String>().to_uppercase()
}

fn free_space(runner: &dyn CommandRunner, drive: &str) -> Option<u64> {
    read_disks(runner).into_iter().find(|d| d.device_id.eq_ignore_ascii_case(drive)).map(|d| d.free_space)
}

#[tauri::command]
async fn disk_info(app: AppHandle) -> Vec<Drive> {
    tauri::async_runtime::spawn_blocking(move || read_disks(app.state::<AppState>().runner.as_ref()))
        .await
        .unwrap_or_default()
}

#[tauri::command]
async fn last_summary(app: AppHandle) -> Option<CleanSummary> {
    tauri::async_runtime::spawn_blocking(move || {
        let text = std::fs::read_to_string(app.state::<AppState>().data_dir().join("last-clean.json")).ok()?;
        serde_json::from_str(&text).ok()
    })
    .await
    .ok()
    .flatten()
}

/// Only `last-clean.json` in the data dir or files under `<data dir>\logs` may be revealed.
fn validate_log_path(data_dir: &Path, path: &Path) -> Result<PathBuf, String> {
    let err = || "Not a Clean My PC log file".to_string();
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(err());
    }
    let real = std::fs::canonicalize(path).map_err(|_| err())?;
    let real_dir = std::fs::canonicalize(data_dir).map_err(|_| err())?;
    let ok = real.is_file()
        && (real == real_dir.join("last-clean.json")
            || (real.parent().is_some() && real.starts_with(real_dir.join("logs"))));
    if ok {
        Ok(real)
    } else {
        Err(err())
    }
}

#[tauri::command]
fn reveal_log(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let real = validate_log_path(&state.data_dir(), Path::new(&path))?;
    std::process::Command::new("explorer.exe")
        .arg(format!("/select,{}", real.display()))
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub fn run() {
    let env = Env::from_process();
    // Load once up front so a corrupt-settings warning exists before the UI's first call.
    let (_, initial_warning) = Settings::load_checked(&Settings::path(&env));
    let state = AppState {
        env,
        runner: Arc::new(RealRunner),
        last_scan: Mutex::new(Vec::new()),
        cancel: AtomicBool::new(false),
        busy: AtomicBool::new(false),
        default_roots: OnceLock::new(),
        settings_warning: Mutex::new(initial_warning),
    };
    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![get_settings, save_settings, list_cleaners, scan, cancel_scan, clean, disk_info, last_summary, reveal_log])
        .run(tauri::generate_context!())
        .expect("error while running Clean My PC");
}
