mod elevator;

use cleaner_core::cleaner::Ctx;
use cleaner_core::cleaners::wsl::default_home;
use cleaner_core::command::{CommandRunner, RealRunner};
use cleaner_core::engine::{self, CleanSummary, CleanerScan};
use cleaner_core::env::Env;
use cleaner_core::model::Item;
use cleaner_core::settings::Settings;
use cleaner_core::system::{disk_info as read_disks, Drive};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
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

    fn load_settings(&self) -> Settings {
        let (mut settings, warning) = Settings::load_checked(&Settings::path(&self.env));
        if warning.is_some() {
            *self.settings_warning.lock().unwrap() = warning;
        }
        if settings.scan_roots.is_empty() {
            settings.scan_roots = self
                .default_roots
                .get_or_init(|| {
                    let mut roots = Vec::new();
                    let code = self.env.user_profile.join("Code");
                    if code.is_dir() {
                        roots.push(code);
                    }
                    roots.extend(default_home(self.runner.as_ref()));
                    roots
                })
                .clone();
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

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Settings {
    state.load_settings()
}

/// Returns the pending settings-load warning once; it is cleared after being read.
#[tauri::command]
fn settings_warning(state: State<'_, AppState>) -> Option<String> {
    state.settings_warning.lock().unwrap().take()
}

#[tauri::command]
fn save_settings(state: State<'_, AppState>, settings: Settings) -> Result<(), String> {
    settings.save(&Settings::path(&state.env)).map_err(|e| e.to_string())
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
        let ctx = state.ctx();
        let elevator = elevator::UacElevator::new(state.runner.clone(), state.env.clone());
        let data_dir = state.data_dir();
        let summary = engine::clean_selected(&engine::registry(), &ctx, &selected, &elevator, Some(&data_dir.join("logs")), &|event| {
            let _ = app.emit("clean-event", &event);
        });
        let _ = std::fs::create_dir_all(&data_dir);
        let _ = std::fs::write(data_dir.join("last-clean.json"), serde_json::to_string(&summary).unwrap_or_default());
        state.last_scan.lock().unwrap().clear();
        Ok(summary)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn disk_info(app: AppHandle) -> Vec<Drive> {
    tauri::async_runtime::spawn_blocking(move || read_disks(app.state::<AppState>().runner.as_ref()))
        .await
        .unwrap_or_default()
}

#[tauri::command]
fn last_summary(state: State<'_, AppState>) -> Option<CleanSummary> {
    let text = std::fs::read_to_string(state.data_dir().join("last-clean.json")).ok()?;
    serde_json::from_str(&text).ok()
}

#[tauri::command]
fn reveal_log(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let path = Path::new(&path);
    if !path.starts_with(state.data_dir()) || !path.is_file() {
        return Err("Not a Clean My PC log file".into());
    }
    std::process::Command::new("explorer.exe")
        .arg(format!("/select,{}", path.display()))
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub fn run() {
    let state = AppState {
        env: Env::from_process(),
        runner: Arc::new(RealRunner),
        last_scan: Mutex::new(Vec::new()),
        cancel: AtomicBool::new(false),
        busy: AtomicBool::new(false),
        default_roots: OnceLock::new(),
        settings_warning: Mutex::new(None),
    };
    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![get_settings, settings_warning, save_settings, scan, cancel_scan, clean, disk_info, last_summary, reveal_log])
        .run(tauri::generate_context!())
        .expect("error while running Clean My PC");
}
