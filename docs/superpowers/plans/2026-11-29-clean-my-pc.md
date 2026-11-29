# Clean My PC Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Windows desktop app (Tauri 2) that scans for and removes developer/system junk — Docker, package-manager caches, stale build artifacts, Windows temp, WSL caches — and compacts WSL virtual disks, with a Scan → Review → Confirm → Clean → Summary flow.

**Architecture:** A platform-neutral Rust library `cleaner-core` holds every cleaner (one `Cleaner` trait impl per target), a safety guard, filesystem helpers, an injectable `CommandRunner`, and an engine that scans in parallel and cleans selected items. Admin-only actions are serialized into a JSON action file and executed by a separate `cleanpc-helper.exe` launched via UAC. A Tauri 2 shell exposes the engine to a React + TypeScript UI. Everything is developed in WSL and cross-compiled to `x86_64-pc-windows-msvc` with `cargo-xwin`.

**Tech Stack:** Rust 1.99 (edition 2021), Tauri 2.13, React 19, TypeScript 5.9, Vite 8, Vitest 5, cargo-xwin, NSIS.

**Spec:** `docs/superpowers/specs/2026-11-29-clean-my-pc-design.md`

## Global Constraints

- Repo: `~/Code/clean-my-pc` in WSL (Ubuntu 24.04). Never move it to the Windows filesystem. Commit with the WSL git identity.
- Ship target: `x86_64-pc-windows-msvc` only. Build with `cargo-xwin`; installer is NSIS.
- Pinned versions: `tauri = "2.13.0"`, `tauri-build = "2.8.0"`, `@tauri-apps/cli` / `@tauri-apps/api` `2.13.0`, `react`/`react-dom` `19.3.1`, `vite` `8.4.0`, `@vitejs/plugin-react` `6.3.0`, `vitest` `5.1.2`, `typescript` `5.9.3`.
- Linux test command (fast loop): `cargo test -p cleaner-core -p cleanpc-helper`. **Never** run `cargo test --workspace` on Linux — `src-tauri` needs WebKitGTK and is only built for Windows.
- Windows test command: `cargo xwin test -p cleaner-core --target x86_64-pc-windows-msvc` (the test `.exe` runs on Windows through WSL interop).
- Frontend tests: `npm test`.
- The GUI process never runs elevated. Only `cleanpc-helper.exe` does, and it accepts only the fixed `ElevatedAction` enum.
- Every filesystem deletion goes through `safety::safe_remove` (canonicalize → inside allowed root → not a protected path or ancestor of one → not excluded). Never call `std::fs::remove_*` on user data anywhere else, except `fsutil::remove_tree` which `safe_remove` calls.
- Never follow symlinks/junctions when sizing or deleting (`symlink_metadata`, `FileType::is_symlink`; std treats junctions as symlinks on Windows).
- PowerShell is only invoked through `CommandRunner::run_powershell` (uses `-EncodedCommand`).
- Scan commands always run; destructive commands go through `Ctx::run_destructive`, which is a no-op in dry-run.
- Serialized structs use `#[serde(rename_all = "camelCase")]`; enums serialize as camelCase strings. TypeScript types in `src/api.ts` mirror them exactly.
- Defaults: `stale_days = 30`, `temp_min_age_hours = 24`, command timeout 600 s, vhdx compaction timeout 3600 s.

## Deviations from the spec (decided while planning)

- **Recycle Bin** size/empty uses PowerShell (`Shell.Application` / `Clear-RecycleBin`) instead of `SHQueryRecycleBinW`/`SHEmptyRecycleBinW` — keeps all Win32 access behind the mockable `CommandRunner`, no FFI.
- **vhdx compaction** uses `diskpart` only. `Optimize-VHD` needs the Hyper-V module, which is absent on the target machine.
- **vhdx paths** are resolved by the non-elevated app (registry `HKCU\...\Lxss` + `%LOCALAPPDATA%\Docker\wsl\disk\docker_data.vhdx`) and passed to the helper, which accepts only existing files named `ext4.vhdx` or `docker_data.vhdx`. (An elevated helper may run as a different user whose HKCU has no distros.)
- **Docker Desktop's data disk** (`docker_data.vhdx`, ~20 GB here) is included alongside distro disks; on this machine the large one is Ubuntu's `ext4.vhdx` (~183 GB).

## File Map

```
Cargo.toml                         workspace
package.json, tsconfig.json, vite.config.ts, index.html
app-icon.svg                       source for generated icons
scripts/build-helper.sh            builds helper and places it as a Tauri sidecar
docs/smoke-test.md                 manual checklist (UAC, vhdx, Docker stopped)
crates/cleaner-core/src/
  lib.rs                           module exports
  model.rs                         Category, Risk, Availability, Item, CleanReport, CleanerInfo
  env.rs                           Env (Windows well-known folders; injectable for tests)
  settings.rs                      Settings load/save
  safety.rs                        Safety guard + safe_remove
  fsutil.rs                        dir_size, remove_tree, entries_older_than, mtimes
  command.rs                       CommandRunner trait, RealRunner, base64 encoder
  testing.rs                       FakeRunner (public, used by tests in this crate and helper)
  cleaner.rs                       Cleaner trait, Ctx
  elevated.rs                      ElevatedAction, ActionFile, ActionResult, execute()
  system.rs                        disk_info()
  engine.rs                        registry(), scan_all(), clean_selected(), Elevator, write_log()
  cleaners/mod.rs                  re-exports
  cleaners/path_cache.rs           cargo, npx, maven, gradle
  cleaners/command_cache.rs        npm, yarn, pnpm, pip, go cache, go modcache
  cleaners/docker.rs               build cache, containers, dangling/unused images, volumes
  cleaners/stale_projects.rs       node_modules/target/... in stale projects
  cleaners/windows_junk.rs         user temp, Windows temp, crash dumps, Windows Update, Recycle Bin
  cleaners/wsl.rs                  distro listing, in-distro caches, vhdx compaction
crates/helper/src/main.rs          cleanpc-helper.exe
src-tauri/                         Tauri shell (Cargo.toml, build.rs, tauri.conf.json, capabilities/, src/main.rs, src/lib.rs, src/elevator.rs)
src/                               React UI
  main.tsx, App.tsx, styles.css
  api.ts                           types + invoke/listen wrappers
  format.ts (+ format.test.ts)
  selection.ts (+ selection.test.ts)
  screens/Dashboard.tsx, Scanning.tsx, Review.tsx, ConfirmDialog.tsx, Cleaning.tsx, Summary.tsx, Settings.tsx
```

---

### Task 1: Toolchain, scaffold, and cross-compile proof

Proves the riskiest assumption first: a Tauri app built in WSL runs on Windows, and the dev loop works.

**Files:**
- Create: `Cargo.toml`, `.gitignore`, `package.json`, `tsconfig.json`, `vite.config.ts`, `index.html`, `app-icon.svg`, `src/main.tsx`, `src/App.tsx`, `src/styles.css`, `src-tauri/Cargo.toml`, `src-tauri/build.rs`, `src-tauri/tauri.conf.json`, `src-tauri/capabilities/default.json`, `src-tauri/src/main.rs`, `src-tauri/src/lib.rs`

**Interfaces:**
- Produces: workspace with member `src-tauri` (package `clean-my-pc`, lib `clean_my_pc_lib` exposing `pub fn run()`); npm scripts `dev`, `build`, `test`, `tauri`.

- [ ] **Step 1: Install cross-compile toolchain**

```bash
sudo apt update && sudo apt install -y clang lld llvm nsis
rustup target add x86_64-pc-windows-msvc
cargo install --locked cargo-xwin
which clang lld-link llvm-rc llvm-lib makensis cargo-xwin
which clang-cl || sudo ln -s "$(readlink -f "$(which clang)")" /usr/local/bin/clang-cl
```
Expected: every `which` prints a path (clang-cl after the symlink fallback).

- [ ] **Step 2: Create workspace and ignore files**

`Cargo.toml`:
```toml
[workspace]
resolver = "2"
members = ["src-tauri"]

[workspace.package]
version = "0.1.0"
edition = "2021"

[workspace.dependencies]
serde = { version = "1.0.229", features = ["derive"] }
serde_json = "1.0.154"
thiserror = "2.0.21"
rayon = "1.12.0"
which = "8.0.6"
wait-timeout = "0.2.1"
tempfile = "3.27.0"
filetime = "0.2.30"

[profile.release]
lto = true
codegen-units = 1
strip = true
```

`.gitignore`:
```
/target
/node_modules
/dist
/src-tauri/gen
/src-tauri/binaries
.xwin-cache
```

- [ ] **Step 3: Create frontend scaffold**

`package.json`:
```json
{
  "name": "clean-my-pc",
  "private": true,
  "version": "0.1.0",
  "type": "module",
  "scripts": {
    "dev": "vite",
    "build": "tsc && vite build",
    "test": "vitest run",
    "tauri": "tauri"
  },
  "dependencies": {
    "@tauri-apps/api": "2.13.0",
    "react": "19.3.1",
    "react-dom": "19.3.1"
  },
  "devDependencies": {
    "@tauri-apps/cli": "2.13.0",
    "@types/react": "19.3.3",
    "@types/react-dom": "19.3.0",
    "@vitejs/plugin-react": "6.3.0",
    "typescript": "5.9.3",
    "vite": "8.4.0",
    "vitest": "5.1.2"
  }
}
```

`tsconfig.json`:
```json
{
  "compilerOptions": {
    "target": "ES2022",
    "lib": ["ES2022", "DOM", "DOM.Iterable"],
    "module": "ESNext",
    "moduleResolution": "bundler",
    "jsx": "react-jsx",
    "strict": true,
    "noEmit": true,
    "skipLibCheck": true,
    "isolatedModules": true,
    "types": ["vite/client"]
  },
  "include": ["src", "vite.config.ts"]
}
```

`vite.config.ts`:
```ts
import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// 127.0.0.1 (not "localhost") so the Windows WebView reaches it via WSL2 localhost forwarding.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { host: "127.0.0.1", port: 5173, strictPort: true },
  test: { environment: "node" },
});
```

`index.html`:
```html
<!doctype html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <title>Clean My PC</title>
  </head>
  <body>
    <div id="root"></div>
    <script type="module" src="/src/main.tsx"></script>
  </body>
</html>
```

`src/main.tsx`:
```tsx
import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import "./styles.css";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
```

`src/App.tsx` (placeholder, replaced in Task 16):
```tsx
export default function App() {
  return <main className="app"><h1>Clean My PC</h1><p>Scaffold OK</p></main>;
}
```

`src/styles.css` (placeholder, replaced in Task 16):
```css
body { margin: 0; font-family: "Segoe UI", system-ui, sans-serif; }
.app { padding: 24px; }
```

`app-icon.svg`:
```svg
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024">
  <rect width="1024" height="1024" rx="220" fill="#0f766e"/>
  <path d="M300 640 L460 420 L560 520 L724 300" stroke="#ecfeff" stroke-width="72" fill="none" stroke-linecap="round" stroke-linejoin="round"/>
  <circle cx="724" cy="300" r="56" fill="#ecfeff"/>
  <rect x="260" y="700" width="504" height="64" rx="32" fill="#99f6e4"/>
</svg>
```

- [ ] **Step 4: Create Tauri shell**

`src-tauri/Cargo.toml`:
```toml
[package]
name = "clean-my-pc"
version.workspace = true
edition.workspace = true

[lib]
name = "clean_my_pc_lib"

[build-dependencies]
tauri-build = { version = "2.8.0", features = [] }

[dependencies]
tauri = { version = "2.13.0", features = [] }
serde.workspace = true
serde_json.workspace = true
```

`src-tauri/build.rs`:
```rust
fn main() {
    tauri_build::build()
}
```

`src-tauri/src/main.rs`:
```rust
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    clean_my_pc_lib::run()
}
```

`src-tauri/src/lib.rs` (replaced in Task 14):
```rust
pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running Clean My PC");
}
```

`src-tauri/tauri.conf.json`:
```json
{
  "$schema": "https://schema.tauri.app/config/2",
  "productName": "Clean My PC",
  "version": "0.1.0",
  "identifier": "dev.ograh.cleanmypc",
  "build": {
    "beforeDevCommand": "npm run dev",
    "devUrl": "http://127.0.0.1:5173",
    "beforeBuildCommand": "npm run build",
    "frontendDist": "../dist"
  },
  "app": {
    "windows": [
      { "title": "Clean My PC", "width": 1100, "height": 760, "minWidth": 900, "minHeight": 600 }
    ],
    "security": { "csp": null }
  },
  "bundle": {
    "active": true,
    "targets": ["nsis"],
    "icon": ["icons/32x32.png", "icons/128x128.png", "icons/128x128@2x.png", "icons/icon.ico"]
  }
}
```

`src-tauri/capabilities/default.json`:
```json
{
  "$schema": "../gen/schemas/desktop-schema.json",
  "identifier": "default",
  "windows": ["main"],
  "permissions": ["core:default"]
}
```

- [ ] **Step 5: Install deps and generate icons**

```bash
npm install
npm run tauri -- icon app-icon.svg
ls src-tauri/icons/icon.ico
```
Expected: `src-tauri/icons/icon.ico` exists.

- [ ] **Step 6: Cross-compile a debug installer and run the exe on Windows**

```bash
npm run tauri -- build --debug --runner cargo-xwin --target x86_64-pc-windows-msvc
ls target/x86_64-pc-windows-msvc/debug/bundle/nsis/
./target/x86_64-pc-windows-msvc/debug/clean-my-pc.exe
```
Expected: an `*-setup.exe` is listed; running the exe from WSL opens a Windows window showing "Scaffold OK". Close it. (First build downloads the MSVC CRT/SDK into the xwin cache — several minutes.)

- [ ] **Step 7: Verify the dev loop**

```bash
npm run tauri -- dev --runner cargo-xwin --target x86_64-pc-windows-msvc
```
Expected: Vite starts on 127.0.0.1:5173, a Windows window opens with "Scaffold OK". Edit `src/App.tsx` text → window hot-reloads. Stop with Ctrl+C.
If the window shows a connection error: run `cat /mnt/c/Users/$(cmd.exe /c 'echo %USERNAME%' 2>/dev/null | tr -d '\r')/.wslconfig` and ensure `localhostForwarding` is not `false`; if it still fails, record in the commit message that the dev loop falls back to `npm run tauri -- build --debug ...` (Step 6) and continue — later tasks don't depend on hot reload.

- [ ] **Step 8: Commit**

```bash
git add -A
git commit -m "chore: scaffold Tauri app with WSL cross-compile to Windows"
```

### Task 2: cleaner-core crate — model, env, settings

**Files:**
- Modify: `Cargo.toml` (workspace members)
- Create: `crates/cleaner-core/Cargo.toml`, `crates/cleaner-core/src/lib.rs`, `crates/cleaner-core/src/model.rs`, `crates/cleaner-core/src/env.rs`, `crates/cleaner-core/src/settings.rs`

**Interfaces:**
- Produces:
  - `model::{Category, Risk, Availability, Item, CleanReport, CleanerInfo}` (fields below)
  - `Item::new(cleaner_id: &str, key: &str, label: impl Into<String>, size_bytes: u64, risk: Risk) -> Item` (id = `"{cleaner_id}:{key}"`), builders `with_path`, `with_modified(Option<i64>)`, `admin()`, `with_meta(k, v)`, getter `meta(k) -> Option<&str>`
  - `CleanReport::new(cleaner_id: &str)`
  - `env::Env { user_profile, local_app_data, app_data, temp, windows_dir, program_data: PathBuf }`, `Env::from_process()`, `Env::rooted(root: &Path)`
  - `settings::Settings { scan_roots: Vec<PathBuf>, stale_days: u64, temp_min_age_hours: u64, excluded_paths: Vec<PathBuf>, disabled_cleaners: Vec<String>, show_advanced: bool, dry_run: bool }`, `Settings::load(&Path) -> Settings`, `save(&self, &Path) -> io::Result<()>`, `Settings::path(&Env) -> PathBuf`, `is_enabled(&self, id: &str) -> bool`

- [ ] **Step 1: Add crate to workspace**

In `Cargo.toml` change members to:
```toml
members = ["crates/cleaner-core", "src-tauri"]
```

`crates/cleaner-core/Cargo.toml`:
```toml
[package]
name = "cleaner-core"
version.workspace = true
edition.workspace = true

[dependencies]
serde.workspace = true
serde_json.workspace = true
thiserror.workspace = true
rayon.workspace = true
which.workspace = true
wait-timeout.workspace = true

[dev-dependencies]
tempfile.workspace = true
filetime.workspace = true
```

`crates/cleaner-core/src/lib.rs` (grows in later tasks):
```rust
pub mod env;
pub mod model;
pub mod settings;
```

- [ ] **Step 2: Write model.rs with serialization tests**

`crates/cleaner-core/src/model.rs`:
```rust
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Category {
    DevCaches,
    Docker,
    StaleProjects,
    Windows,
    Wsl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Risk {
    Safe,
    Review,
    Dangerous,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "reason", rename_all = "camelCase")]
pub enum Availability {
    Available,
    NotInstalled,
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub cleaner_id: String,
    pub label: String,
    pub path: Option<PathBuf>,
    pub size_bytes: u64,
    pub last_modified_ms: Option<i64>,
    pub risk: Risk,
    pub requires_admin: bool,
    #[serde(default)]
    pub meta: BTreeMap<String, String>,
}

impl Item {
    pub fn new(cleaner_id: &str, key: &str, label: impl Into<String>, size_bytes: u64, risk: Risk) -> Self {
        Item {
            id: format!("{cleaner_id}:{key}"),
            cleaner_id: cleaner_id.to_string(),
            label: label.into(),
            path: None,
            size_bytes,
            last_modified_ms: None,
            risk,
            requires_admin: false,
            meta: BTreeMap::new(),
        }
    }
    pub fn with_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.path = Some(path.into());
        self
    }
    pub fn with_modified(mut self, ms: Option<i64>) -> Self {
        self.last_modified_ms = ms;
        self
    }
    pub fn admin(mut self) -> Self {
        self.requires_admin = true;
        self
    }
    pub fn with_meta(mut self, key: &str, value: impl Into<String>) -> Self {
        self.meta.insert(key.to_string(), value.into());
        self
    }
    pub fn meta(&self, key: &str) -> Option<&str> {
        self.meta.get(key).map(String::as_str)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanReport {
    pub cleaner_id: String,
    pub bytes_freed: u64,
    pub items_cleaned: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
}

impl CleanReport {
    pub fn new(cleaner_id: &str) -> Self {
        CleanReport { cleaner_id: cleaner_id.to_string(), ..Default::default() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanerInfo {
    pub id: String,
    pub name: String,
    pub category: Category,
    pub warning: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn item_serializes_camel_case() {
        let item = Item::new("npm", "cache", "npm cache", 42, Risk::Safe)
            .with_path("/tmp/x")
            .with_meta("distro", "Ubuntu")
            .admin();
        let v = serde_json::to_value(&item).unwrap();
        assert_eq!(v["id"], "npm:cache");
        assert_eq!(v["cleanerId"], "npm");
        assert_eq!(v["sizeBytes"], 42);
        assert_eq!(v["risk"], "safe");
        assert_eq!(v["requiresAdmin"], true);
        assert_eq!(v["meta"]["distro"], "Ubuntu");
        assert_eq!(item.meta("distro"), Some("Ubuntu"));
    }

    #[test]
    fn availability_shape() {
        assert_eq!(serde_json::to_value(Availability::Available).unwrap(), json!({"state": "available"}));
        assert_eq!(
            serde_json::to_value(Availability::Unavailable("down".into())).unwrap(),
            json!({"state": "unavailable", "reason": "down"})
        );
    }

    #[test]
    fn category_names() {
        assert_eq!(serde_json::to_value(Category::DevCaches).unwrap(), "devCaches");
        assert_eq!(serde_json::to_value(Category::StaleProjects).unwrap(), "staleProjects");
    }
}
```

- [ ] **Step 3: Write env.rs**

`crates/cleaner-core/src/env.rs`:
```rust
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
```

- [ ] **Step 4: Write the failing settings tests**

`crates/cleaner-core/src/settings.rs`:
```rust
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
        unimplemented!()
    }
}

impl Settings {
    pub fn path(env: &Env) -> PathBuf {
        env.app_data.join("clean-my-pc").join("settings.json")
    }
    pub fn load(path: &Path) -> Settings {
        unimplemented!()
    }
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        unimplemented!()
    }
    pub fn is_enabled(&self, cleaner_id: &str) -> bool {
        unimplemented!()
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
```

- [ ] **Step 5: Run tests — settings fail**

Run: `cargo test -p cleaner-core`
Expected: model tests PASS; settings tests FAIL (panicked at 'not implemented').

- [ ] **Step 6: Implement settings**

Replace the `Default` impl and the three `unimplemented!()` methods:
```rust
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
```
```rust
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
```

- [ ] **Step 7: Run tests — all pass**

Run: `cargo test -p cleaner-core`
Expected: PASS (7 tests).

- [ ] **Step 8: Commit**

```bash
git add -A
git commit -m "feat(core): add model, env and settings"
```

### Task 3: Filesystem helpers (fsutil)

**Files:**
- Create: `crates/cleaner-core/src/fsutil.rs`
- Modify: `crates/cleaner-core/src/lib.rs` (add `pub mod fsutil;`)

**Interfaces:**
- Produces:
  - `fsutil::mtime_ms(meta: &std::fs::Metadata) -> Option<i64>`
  - `fsutil::now_ms() -> i64`
  - `fsutil::dir_size(path: &Path) -> u64` (file → len, dir → recursive sum, symlink → 0, missing → 0)
  - `fsutil::newest_mtime_ms(path: &Path) -> Option<i64>` (recursive, no symlinks)
  - `fsutil::entries_older_than(dir: &Path, min_age: Duration) -> Vec<PathBuf>` (direct children whose newest mtime is older than now − min_age)
  - `fsutil::RemoveStats { bytes_freed: u64, files_removed: usize, skipped: usize, first_error: Option<String> }`
  - `fsutil::remove_tree(path: &Path, dry_run: bool) -> RemoveStats` (best-effort: skips locked files, never follows links)

- [ ] **Step 1: Write the failing tests**

`crates/cleaner-core/src/fsutil.rs`:
```rust
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn mtime_ms(meta: &Metadata) -> Option<i64> {
    unimplemented!()
}

pub fn now_ms() -> i64 {
    unimplemented!()
}

pub fn dir_size(path: &Path) -> u64 {
    unimplemented!()
}

pub fn newest_mtime_ms(path: &Path) -> Option<i64> {
    unimplemented!()
}

pub fn entries_older_than(dir: &Path, min_age: Duration) -> Vec<PathBuf> {
    unimplemented!()
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct RemoveStats {
    pub bytes_freed: u64,
    pub files_removed: usize,
    pub skipped: usize,
    pub first_error: Option<String>,
}

pub fn remove_tree(path: &Path, dry_run: bool) -> RemoveStats {
    unimplemented!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use filetime::{set_file_mtime, FileTime};

    fn write(p: &Path, bytes: usize) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, vec![b'x'; bytes]).unwrap();
    }

    fn age(p: &Path, secs_ago: i64) {
        let t = FileTime::from_unix_time(now_ms() / 1000 - secs_ago, 0);
        set_file_mtime(p, t).unwrap();
    }

    #[test]
    fn sizes_nested_tree() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("a/b/c.bin"), 100);
        write(&d.path().join("a/d.bin"), 50);
        assert_eq!(dir_size(&d.path().join("a")), 150);
        assert_eq!(dir_size(&d.path().join("a/d.bin")), 50);
        assert_eq!(dir_size(&d.path().join("missing")), 0);
    }

    #[cfg(unix)]
    #[test]
    fn size_ignores_symlinks() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("outside/big.bin"), 1000);
        write(&d.path().join("tree/small.bin"), 10);
        std::os::unix::fs::symlink(d.path().join("outside"), d.path().join("tree/link")).unwrap();
        assert_eq!(dir_size(&d.path().join("tree")), 10);
    }

    #[test]
    fn remove_tree_deletes_and_counts() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("t/x/1.bin"), 30);
        write(&d.path().join("t/2.bin"), 20);
        let s = remove_tree(&d.path().join("t"), false);
        assert_eq!(s.bytes_freed, 50);
        assert_eq!(s.files_removed, 2);
        assert_eq!(s.skipped, 0);
        assert!(!d.path().join("t").exists());
    }

    #[test]
    fn remove_tree_dry_run_keeps_files() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("t/1.bin"), 30);
        let s = remove_tree(&d.path().join("t"), true);
        assert_eq!(s.bytes_freed, 30);
        assert!(d.path().join("t/1.bin").exists());
    }

    #[test]
    fn remove_tree_clears_readonly() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("t/ro.bin");
        write(&f, 5);
        let mut perm = fs::metadata(&f).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&f, perm).unwrap();
        let s = remove_tree(&d.path().join("t"), false);
        assert_eq!(s.bytes_freed, 5);
        assert!(!f.exists());
    }

    #[cfg(unix)]
    #[test]
    fn remove_tree_does_not_follow_links() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("keep/precious.txt"), 7);
        fs::create_dir_all(d.path().join("t")).unwrap();
        std::os::unix::fs::symlink(d.path().join("keep"), d.path().join("t/link")).unwrap();
        remove_tree(&d.path().join("t"), false);
        assert!(d.path().join("keep/precious.txt").exists());
        assert!(!d.path().join("t").exists());
    }

    #[test]
    fn entries_older_than_filters_by_newest_mtime() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("old.tmp"), 1);
        age(&d.path().join("old.tmp"), 3 * 86400);
        write(&d.path().join("new.tmp"), 1);
        write(&d.path().join("olddir/fresh.txt"), 1);
        age(&d.path().join("olddir"), 3 * 86400);
        let found = entries_older_than(d.path(), Duration::from_secs(86400));
        assert_eq!(found, vec![d.path().join("old.tmp")]);
    }

    #[test]
    fn newest_mtime_is_recursive() {
        let d = tempfile::tempdir().unwrap();
        write(&d.path().join("p/a.txt"), 1);
        age(&d.path().join("p/a.txt"), 1000);
        write(&d.path().join("p/sub/b.txt"), 1);
        age(&d.path().join("p/sub/b.txt"), 10);
        age(&d.path().join("p/sub"), 5000);
        age(&d.path().join("p"), 5000);
        let newest = newest_mtime_ms(&d.path().join("p")).unwrap();
        assert!((now_ms() - newest) < 60_000);
    }
}
```

- [ ] **Step 2: Run tests — fail**

Run: `cargo test -p cleaner-core fsutil`
Expected: FAIL (not implemented).

- [ ] **Step 3: Implement**

Replace the stub bodies:
```rust
pub fn mtime_ms(meta: &Metadata) -> Option<i64> {
    let t = meta.modified().ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64)
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = path.symlink_metadata() else { return 0 };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    let Ok(entries) = fs::read_dir(path) else { return 0 };
    entries.flatten().map(|e| dir_size(&e.path())).sum()
}

pub fn newest_mtime_ms(path: &Path) -> Option<i64> {
    let meta = path.symlink_metadata().ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    let own = mtime_ms(&meta);
    if !meta.is_dir() {
        return own;
    }
    let children = fs::read_dir(path).ok()?.flatten().filter_map(|e| newest_mtime_ms(&e.path()));
    children.chain(own).max()
}

pub fn entries_older_than(dir: &Path, min_age: Duration) -> Vec<PathBuf> {
    let cutoff = now_ms() - min_age.as_millis() as i64;
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| newest_mtime_ms(p).is_some_and(|m| m < cutoff))
        .collect();
    out.sort();
    out
}
```
```rust
pub fn remove_tree(path: &Path, dry_run: bool) -> RemoveStats {
    let mut stats = RemoveStats::default();
    remove_inner(path, dry_run, &mut stats);
    stats
}

impl RemoveStats {
    fn skip(&mut self, path: &Path, err: std::io::Error) {
        self.skipped += 1;
        if self.first_error.is_none() {
            self.first_error = Some(format!("{}: {err}", path.display()));
        }
    }
}

fn remove_inner(path: &Path, dry_run: bool, stats: &mut RemoveStats) {
    let meta = match path.symlink_metadata() {
        Ok(m) => m,
        Err(e) => return stats.skip(path, e),
    };
    if meta.file_type().is_symlink() {
        // Remove the link itself, never its target. Directory links/junctions need remove_dir on Windows.
        if !dry_run {
            if let Err(e) = fs::remove_file(path).or_else(|_| fs::remove_dir(path)) {
                return stats.skip(path, e);
            }
        }
        stats.files_removed += 1;
        return;
    }
    if meta.is_dir() {
        match fs::read_dir(path) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    remove_inner(&entry.path(), dry_run, stats);
                }
            }
            Err(e) => return stats.skip(path, e),
        }
        if !dry_run {
            let _ = fs::remove_dir(path); // fails harmlessly if something inside was skipped
        }
        return;
    }
    let len = meta.len();
    if !dry_run {
        if let Err(first) = fs::remove_file(path) {
            let mut perm = meta.permissions();
            if !perm.readonly() {
                return stats.skip(path, first);
            }
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            if let Err(e) = fs::set_permissions(path, perm).and_then(|_| fs::remove_file(path)) {
                return stats.skip(path, e);
            }
        }
    }
    stats.bytes_freed += len;
    stats.files_removed += 1;
}
```
Add `pub mod fsutil;` to `lib.rs`.

- [ ] **Step 4: Run tests — pass**

Run: `cargo test -p cleaner-core fsutil`
Expected: PASS (8 tests). Note: on Unix a read-only *file* in a writable dir is deletable anyway; the readonly test still passes and exercises the Windows path when run with `cargo xwin test`.

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "feat(core): add filesystem sizing and best-effort removal helpers"
```

### Task 4: Safety guard

**Files:**
- Create: `crates/cleaner-core/src/safety.rs`
- Modify: `crates/cleaner-core/src/lib.rs` (add `pub mod safety;`)

**Interfaces:**
- Consumes: `env::Env`, `fsutil::{remove_tree, RemoveStats}`
- Produces:
  - `safety::SafetyError` (`Unresolvable(String)`, `OutsideRoot { path, root }`, `Protected(String)`, `Excluded(String)`)
  - `safety::Safety::new(env: &Env, excluded: &[PathBuf]) -> Safety`
  - `Safety::check(&self, path: &Path, allowed_root: &Path) -> Result<PathBuf, SafetyError>` — returns the resolved path (parent canonicalized + file name, so a symlink is judged by where it *is*, not what it points to)
  - `safety::safe_remove(safety: &Safety, path: &Path, allowed_root: &Path, dry_run: bool) -> Result<RemoveStats, SafetyError>`

- [ ] **Step 1: Write the failing tests**

`crates/cleaner-core/src/safety.rs`:
```rust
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

impl Safety {
    pub fn new(env: &Env, excluded: &[PathBuf]) -> Self {
        unimplemented!()
    }

    pub fn check(&self, path: &Path, allowed_root: &Path) -> Result<PathBuf, SafetyError> {
        unimplemented!()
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
```

- [ ] **Step 2: Run tests — fail**

Run: `cargo test -p cleaner-core safety`
Expected: FAIL (not implemented).

- [ ] **Step 3: Implement**

```rust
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
```
Add `pub mod safety;` to `lib.rs`.

- [ ] **Step 4: Run tests — pass**

Run: `cargo test -p cleaner-core safety`
Expected: PASS (7 tests).

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "feat(core): add path safety guard"
```

### Task 5: CommandRunner and FakeRunner

**Files:**
- Create: `crates/cleaner-core/src/command.rs`, `crates/cleaner-core/src/testing.rs`
- Modify: `crates/cleaner-core/src/lib.rs` (add `pub mod command; pub mod testing;`)

**Interfaces:**
- Produces:
  - `command::CommandOutput { code: i32, stdout: String, stderr: String }`, `.success() -> bool`
  - `command::CommandError` (`NotFound(String)`, `Timeout(String, Duration)`, `Io(String, String)`) — `Clone`
  - `command::DEFAULT_TIMEOUT: Duration` (600 s)
  - `trait CommandRunner: Send + Sync { fn exists(&self, program: &str) -> bool; fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<CommandOutput, CommandError>; fn run_powershell(&self, script: &str, timeout: Duration) -> Result<CommandOutput, CommandError> /* default: encoded */ }`
  - `command::RealRunner` (hidden window on Windows, resolves `.cmd`/`.exe` via `which`)
  - `command::base64_utf16le(script: &str) -> String`
  - `testing::FakeRunner::new().installed(&[..]).on(key, code, stdout)`, `.calls() -> Vec<String>`. A call is recorded as `"program arg1 arg2"`; PowerShell calls as `"powershell <script>"`. Response = longest registered key that is a **substring** of the call line; unmatched calls return code 0 with empty output. Calls to programs not in `installed` return `NotFound`; `powershell` and `wsl` count as installed only if listed.

- [ ] **Step 1: Write command.rs with tests for the encoder**

`crates/cleaner-core/src/command.rs`:
```rust
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::Duration;
use wait_timeout::ChildExt;

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CommandOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.code == 0
    }
}

#[derive(Debug, Clone, thiserror::Error, PartialEq)]
pub enum CommandError {
    #[error("{0} is not installed or not on PATH")]
    NotFound(String),
    #[error("{0} timed out after {1:?}")]
    Timeout(String, Duration),
    #[error("failed to run {0}: {1}")]
    Io(String, String),
}

pub trait CommandRunner: Send + Sync {
    fn exists(&self, program: &str) -> bool;
    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<CommandOutput, CommandError>;
    /// Runs a PowerShell script via -EncodedCommand (no command-line quoting issues).
    fn run_powershell(&self, script: &str, timeout: Duration) -> Result<CommandOutput, CommandError> {
        let encoded = base64_utf16le(script);
        self.run("powershell", &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded], timeout)
    }
}

pub fn base64_utf16le(script: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = script.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
    }
    out
}

pub struct RealRunner;

impl CommandRunner for RealRunner {
    fn exists(&self, program: &str) -> bool {
        which::which(program).is_ok()
    }

    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<CommandOutput, CommandError> {
        let exe = which::which(program).map_err(|_| CommandError::NotFound(program.to_string()))?;
        let mut cmd = Command::new(exe);
        cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let io_err = |e: std::io::Error| CommandError::Io(program.to_string(), e.to_string());
        let mut child = cmd.spawn().map_err(io_err)?;
        let mut out = child.stdout.take().expect("piped stdout");
        let mut err = child.stderr.take().expect("piped stderr");
        let out_thread = std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = out.read_to_end(&mut v);
            v
        });
        let err_thread = std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = err.read_to_end(&mut v);
            v
        });
        let status = match child.wait_timeout(timeout).map_err(io_err)? {
            Some(status) => status,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                // Reader threads are abandoned: grandchildren may still hold the pipes.
                return Err(CommandError::Timeout(program.to_string(), timeout));
            }
        };
        let stdout = out_thread.join().unwrap_or_default();
        let stderr = err_thread.join().unwrap_or_default();
        Ok(CommandOutput {
            code: status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_utf16le_base64() {
        // "dir" -> 64 00 69 00 72 00
        assert_eq!(base64_utf16le("dir"), "ZABpAHIA");
        assert_eq!(base64_utf16le("a"), "YQA=");
    }

    #[cfg(unix)]
    #[test]
    fn real_runner_captures_output_and_exit_code() {
        let r = RealRunner.run("sh", &["-c", "echo hi; echo oops >&2; exit 3"], DEFAULT_TIMEOUT).unwrap();
        assert_eq!(r.code, 3);
        assert_eq!(r.stdout.trim(), "hi");
        assert_eq!(r.stderr.trim(), "oops");
    }

    #[cfg(unix)]
    #[test]
    fn real_runner_times_out() {
        let r = RealRunner.run("sleep", &["5"], Duration::from_millis(200));
        assert!(matches!(r, Err(CommandError::Timeout(..))));
    }

    #[test]
    fn real_runner_reports_missing_program() {
        let r = RealRunner.run("definitely-not-a-real-program-xyz", &[], DEFAULT_TIMEOUT);
        assert!(matches!(r, Err(CommandError::NotFound(_))));
    }
}
```

- [ ] **Step 2: Write testing.rs (FakeRunner) with its own tests**

`crates/cleaner-core/src/testing.rs`:
```rust
//! Test double for CommandRunner. Public so the helper crate's tests can use it too.
use crate::command::{CommandError, CommandOutput, CommandRunner};
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default)]
pub struct FakeRunner {
    installed: Mutex<Vec<String>>,
    responses: Mutex<Vec<(String, CommandOutput)>>,
    calls: Mutex<Vec<String>>,
}

impl FakeRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn installed(self, programs: &[&str]) -> Self {
        self.installed.lock().unwrap().extend(programs.iter().map(|p| p.to_string()));
        self
    }

    /// Respond to any call whose line contains `key` (longest matching key wins).
    pub fn on(self, key: &str, code: i32, stdout: &str) -> Self {
        self.responses.lock().unwrap().push((
            key.to_string(),
            CommandOutput { code, stdout: stdout.to_string(), stderr: if code == 0 { String::new() } else { format!("fake failure for {key}") } },
        ));
        self
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn respond(&self, program: &str, line: String) -> Result<CommandOutput, CommandError> {
        if !self.exists(program) {
            return Err(CommandError::NotFound(program.to_string()));
        }
        let response = self
            .responses
            .lock()
            .unwrap()
            .iter()
            .filter(|(key, _)| line.contains(key.as_str()))
            .max_by_key(|(key, _)| key.len())
            .map(|(_, out)| out.clone())
            .unwrap_or_default();
        self.calls.lock().unwrap().push(line);
        Ok(response)
    }
}

impl CommandRunner for FakeRunner {
    fn exists(&self, program: &str) -> bool {
        self.installed.lock().unwrap().iter().any(|p| p == program)
    }

    fn run(&self, program: &str, args: &[&str], _timeout: Duration) -> Result<CommandOutput, CommandError> {
        let line = std::iter::once(program).chain(args.iter().copied()).collect::<Vec<_>>().join(" ");
        self.respond(program, line)
    }

    fn run_powershell(&self, script: &str, _timeout: Duration) -> Result<CommandOutput, CommandError> {
        self.respond("powershell", format!("powershell {script}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::DEFAULT_TIMEOUT;

    #[test]
    fn records_calls_and_matches_longest_key() {
        let f = FakeRunner::new().installed(&["docker"]).on("docker", 0, "short").on("docker system df", 0, "long");
        assert_eq!(f.run("docker", &["system", "df", "-v"], DEFAULT_TIMEOUT).unwrap().stdout, "long");
        assert_eq!(f.run("docker", &["info"], DEFAULT_TIMEOUT).unwrap().stdout, "short");
        assert_eq!(f.calls(), vec!["docker system df -v", "docker info"]);
    }

    #[test]
    fn not_installed_is_not_found() {
        let f = FakeRunner::new();
        assert!(matches!(f.run("npm", &[], DEFAULT_TIMEOUT), Err(CommandError::NotFound(_))));
        assert!(f.calls().is_empty());
    }

    #[test]
    fn powershell_calls_record_script() {
        let f = FakeRunner::new().installed(&["powershell"]).on("Get-CimInstance", 0, "[]");
        let out = f.run_powershell("Get-CimInstance Win32_LogicalDisk", DEFAULT_TIMEOUT).unwrap();
        assert_eq!(out.stdout, "[]");
        assert_eq!(f.calls(), vec!["powershell Get-CimInstance Win32_LogicalDisk"]);
    }
}
```
Add to `lib.rs`:
```rust
pub mod command;
pub mod testing;
```

- [ ] **Step 3: Run tests — pass**

Run: `cargo test -p cleaner-core`
Expected: PASS (all tests so far, including 4 command + 3 testing).

- [ ] **Step 4: Commit**

```bash
git add -A
git commit -m "feat(core): add CommandRunner with real and fake implementations"
```

### Task 6: Cleaner trait, Ctx, elevated action types, path-based cache cleaners

**Files:**
- Create: `crates/cleaner-core/src/cleaner.rs`, `crates/cleaner-core/src/elevated.rs`, `crates/cleaner-core/src/cleaners/mod.rs`, `crates/cleaner-core/src/cleaners/path_cache.rs`
- Modify: `crates/cleaner-core/src/lib.rs`, `crates/cleaner-core/src/testing.rs` (add `ctx()` helper)

**Interfaces:**
- Consumes: `Env`, `Settings`, `Safety`, `safe_remove`, `CommandRunner`, `CommandOutput`, `CommandError`, `DEFAULT_TIMEOUT`, `fsutil::{dir_size, mtime_ms}`, model types
- Produces:
  - `cleaner::Ctx { env: Env, settings: Settings, runner: Arc<dyn CommandRunner>, safety: Safety, dry_run: bool, .. }` with:
    - `Ctx::new(env: Env, settings: Settings, runner: Arc<dyn CommandRunner>) -> Ctx`
    - `note(&self, line: impl Into<String>)`, `take_notes(&self) -> Vec<String>`
    - `run_cached(&self, program: &str, args: &[&str]) -> Result<CommandOutput, CommandError>` (memoized per Ctx; use for scan/detect)
    - `powershell_cached(&self, script: &str) -> Result<CommandOutput, CommandError>`
    - `run_destructive(&self, program: &str, args: &[&str], timeout: Duration) -> Result<CommandOutput, CommandError>` (dry-run → notes and returns `Ok(CommandOutput::default())`)
    - `remove(&self, path: &Path, allowed_root: &Path, report: &mut CleanReport)`
    - `remove_children(&self, dir: &Path, report: &mut CleanReport)`
  - `trait Cleaner: Send + Sync { id, name, category, warning (default None), detect, scan -> Result<Vec<Item>, String>, clean -> CleanReport, elevated_actions(&self, ctx, items) -> Vec<ElevatedAction> (default empty), run_last() -> bool (default false), info() -> CleanerInfo (provided) }`
  - `elevated::{ElevatedAction, ActionRequest, ActionFile, ActionResult}`, `elevated::{windows_temp(&Env), wer_dirs(&Env), wu_download(&Env)}`
  - `cleaners::path_cache::all() -> Vec<Box<dyn Cleaner>>` with ids `cargo`, `npx`, `maven`, `gradle`
  - `testing::ctx(env: Env, runner: impl Into<Arc<FakeRunner>>) -> Ctx` (default settings), `testing::ctx_with(env, runner, settings) -> Ctx`, `testing::materialize(root: &Path) -> Env` (creates Env dirs), `testing::write_file(path: &Path, bytes: usize)`

- [ ] **Step 1: Write elevated.rs (types and well-known admin paths)**

`crates/cleaner-core/src/elevated.rs`:
```rust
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
```

- [ ] **Step 2: Write cleaner.rs (trait + Ctx)**

`crates/cleaner-core/src/cleaner.rs`:
```rust
use crate::command::{CommandError, CommandOutput, CommandRunner, DEFAULT_TIMEOUT};
use crate::elevated::ElevatedAction;
use crate::env::Env;
use crate::model::{Availability, Category, CleanReport, CleanerInfo, Item};
use crate::safety::{safe_remove, Safety};
use crate::settings::Settings;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

type CachedOutput = Arc<OnceLock<Result<CommandOutput, CommandError>>>;

pub struct Ctx {
    pub env: Env,
    pub settings: Settings,
    pub runner: Arc<dyn CommandRunner>,
    pub safety: Safety,
    pub dry_run: bool,
    notes: Mutex<Vec<String>>,
    cache: Mutex<HashMap<String, CachedOutput>>,
}

impl Ctx {
    pub fn new(env: Env, settings: Settings, runner: Arc<dyn CommandRunner>) -> Self {
        let safety = Safety::new(&env, &settings.excluded_paths);
        let dry_run = settings.dry_run;
        Ctx { env, settings, runner, safety, dry_run, notes: Mutex::new(Vec::new()), cache: Mutex::new(HashMap::new()) }
    }

    pub fn note(&self, line: impl Into<String>) {
        self.notes.lock().unwrap().push(line.into());
    }

    pub fn take_notes(&self) -> Vec<String> {
        std::mem::take(&mut *self.notes.lock().unwrap())
    }

    fn cached(&self, key: String, f: impl FnOnce() -> Result<CommandOutput, CommandError>) -> Result<CommandOutput, CommandError> {
        let cell = self.cache.lock().unwrap().entry(key).or_default().clone();
        cell.get_or_init(f).clone()
    }

    /// For detect/scan: memoized so parallel cleaners share one `docker system df` etc.
    pub fn run_cached(&self, program: &str, args: &[&str]) -> Result<CommandOutput, CommandError> {
        let key = format!("{program} {}", args.join(" "));
        self.cached(key, || self.runner.run(program, args, DEFAULT_TIMEOUT))
    }

    pub fn powershell_cached(&self, script: &str) -> Result<CommandOutput, CommandError> {
        self.cached(format!("ps:{script}"), || self.runner.run_powershell(script, DEFAULT_TIMEOUT))
    }

    /// For clean: skipped (and logged) in dry-run.
    pub fn run_destructive(&self, program: &str, args: &[&str], timeout: Duration) -> Result<CommandOutput, CommandError> {
        let line = format!("{program} {}", args.join(" "));
        if self.dry_run {
            self.note(format!("[dry-run] would run: {line}"));
            return Ok(CommandOutput::default());
        }
        let result = self.runner.run(program, args, timeout);
        match &result {
            Ok(out) => self.note(format!("ran: {line} (exit {})", out.code)),
            Err(e) => self.note(format!("failed: {line}: {e}")),
        }
        result
    }

    pub fn remove(&self, path: &Path, allowed_root: &Path, report: &mut CleanReport) {
        let prefix = if self.dry_run { "[dry-run] " } else { "" };
        match safe_remove(&self.safety, path, allowed_root, self.dry_run) {
            Err(e) => {
                report.skipped += 1;
                report.errors.push(e.to_string());
                self.note(format!("refused {}: {e}", path.display()));
            }
            Ok(s) => {
                report.bytes_freed += s.bytes_freed;
                report.skipped += s.skipped;
                if s.skipped == 0 {
                    report.items_cleaned += 1;
                }
                if let Some(e) = s.first_error {
                    report.errors.push(e);
                }
                self.note(format!("{prefix}removed {} ({} bytes, {} skipped)", path.display(), s.bytes_freed, s.skipped));
            }
        }
    }

    /// Removes every direct child of `dir`, keeping `dir` itself.
    pub fn remove_children(&self, dir: &Path, report: &mut CleanReport) {
        match std::fs::read_dir(dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    self.remove(&entry.path(), dir, report);
                }
            }
            Err(e) => report.errors.push(format!("{}: {e}", dir.display())),
        }
    }
}

pub trait Cleaner: Send + Sync {
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn category(&self) -> Category;
    fn warning(&self) -> Option<&'static str> {
        None
    }
    fn detect(&self, ctx: &Ctx) -> Availability;
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String>;
    /// Cleans non-admin items in-process.
    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport;
    /// Admin items are turned into helper actions instead of calling `clean`.
    fn elevated_actions(&self, _ctx: &Ctx, _items: &[Item]) -> Vec<ElevatedAction> {
        Vec::new()
    }
    /// Runs after everything else (vhdx compaction).
    fn run_last(&self) -> bool {
        false
    }
    fn info(&self) -> CleanerInfo {
        CleanerInfo {
            id: self.id().to_string(),
            name: self.name().to_string(),
            category: self.category(),
            warning: self.warning().map(str::to_string),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ctx, ctx_with, FakeRunner};

    #[test]
    fn run_cached_runs_once() {
        let runner = Arc::new(FakeRunner::new().installed(&["docker"]).on("docker info", 0, "29"));
        let c = ctx(Env::rooted(Path::new("/nonexistent")), runner.clone());
        assert_eq!(c.run_cached("docker", &["info"]).unwrap().stdout, "29");
        assert_eq!(c.run_cached("docker", &["info"]).unwrap().stdout, "29");
        assert_eq!(runner.calls().len(), 1);
    }

    #[test]
    fn dry_run_skips_destructive_commands() {
        let settings = Settings { dry_run: true, ..Default::default() };
        let c = ctx_with(Env::rooted(Path::new("/nonexistent")), FakeRunner::new(), settings);
        let out = c.run_destructive("npm", &["cache", "clean", "--force"], DEFAULT_TIMEOUT).unwrap();
        assert!(out.success());
        assert_eq!(c.take_notes(), vec!["[dry-run] would run: npm cache clean --force"]);
    }

    #[test]
    fn remove_children_keeps_dir() {
        let d = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(d.path()).unwrap();
        let target = root.join("cache");
        std::fs::create_dir_all(target.join("sub")).unwrap();
        std::fs::write(target.join("a.bin"), vec![0u8; 10]).unwrap();
        std::fs::write(target.join("sub").join("b.bin"), vec![0u8; 5]).unwrap();
        let c = ctx(Env::rooted(&root.join("env")), FakeRunner::new());
        let mut r = CleanReport::new("x");
        c.remove_children(&target, &mut r);
        assert_eq!(r.bytes_freed, 15);
        assert_eq!(r.items_cleaned, 2);
        assert!(target.exists());
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
    }
}
```

- [ ] **Step 3: Add ctx helpers to testing.rs**

Append to `crates/cleaner-core/src/testing.rs` (above the `#[cfg(test)]` module):
```rust
use crate::cleaner::Ctx;
use crate::env::Env;
use crate::settings::Settings;
use std::sync::Arc;

/// Accepts a `FakeRunner` or an `Arc<FakeRunner>` (keep a clone of the Arc to assert `calls()`).
pub fn ctx(env: Env, runner: impl Into<Arc<FakeRunner>>) -> Ctx {
    ctx_with(env, runner, Settings::default())
}

pub fn ctx_with(env: Env, runner: impl Into<Arc<FakeRunner>>, settings: Settings) -> Ctx {
    let runner: Arc<FakeRunner> = runner.into();
    Ctx::new(env, settings, runner)
}

/// Creates every Env folder on disk and returns the Env (root must already be canonical).
pub fn materialize(root: &std::path::Path) -> Env {
    let env = Env::rooted(root);
    for p in [&env.user_profile, &env.local_app_data, &env.app_data, &env.temp, &env.windows_dir, &env.program_data] {
        std::fs::create_dir_all(p).unwrap();
    }
    env
}

/// Writes a file of `bytes` bytes, creating parents.
pub fn write_file(path: &std::path::Path, bytes: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, vec![b'x'; bytes]).unwrap();
}
```

- [ ] **Step 4: Write the failing path_cache tests**

`crates/cleaner-core/src/cleaners/mod.rs`:
```rust
pub mod path_cache;
```

`crates/cleaner-core/src/cleaners/path_cache.rs`:
```rust
use crate::cleaner::{Cleaner, Ctx};
use crate::env::Env;
use crate::fsutil::{dir_size, mtime_ms};
use crate::model::{Availability, Category, CleanReport, Item, Risk};
use std::path::PathBuf;

/// A cache that is just a set of directories we delete wholesale.
pub struct PathCacheCleaner {
    pub id: &'static str,
    pub name: &'static str,
    pub risk: Risk,
    pub targets: fn(&Env) -> Vec<PathBuf>,
}

impl Cleaner for PathCacheCleaner {
    fn id(&self) -> &'static str {
        self.id
    }
    fn name(&self) -> &'static str {
        self.name
    }
    fn category(&self) -> Category {
        Category::DevCaches
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        unimplemented!()
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        unimplemented!()
    }
    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        unimplemented!()
    }
}

pub fn all() -> Vec<Box<dyn Cleaner>> {
    vec![
        Box::new(PathCacheCleaner {
            id: "cargo",
            name: "Cargo registry & git cache",
            risk: Risk::Safe,
            targets: |e| {
                let c = e.user_profile.join(".cargo");
                vec![c.join("registry").join("cache"), c.join("registry").join("src"), c.join("git").join("checkouts")]
            },
        }),
        Box::new(PathCacheCleaner {
            id: "npx",
            name: "npx package cache",
            risk: Risk::Safe,
            targets: |e| vec![e.local_app_data.join("npm-cache").join("_npx")],
        }),
        Box::new(PathCacheCleaner {
            id: "maven",
            name: "Maven local repository",
            risk: Risk::Review,
            targets: |e| vec![e.user_profile.join(".m2").join("repository")],
        }),
        Box::new(PathCacheCleaner {
            id: "gradle",
            name: "Gradle caches",
            risk: Risk::Review,
            targets: |e| vec![e.user_profile.join(".gradle").join("caches")],
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use crate::testing::{ctx, ctx_with, materialize, write_file, FakeRunner};

    fn cargo() -> Box<dyn Cleaner> {
        all().into_iter().find(|c| c.id() == "cargo").unwrap()
    }

    #[test]
    fn not_installed_when_no_targets_exist() {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&std::fs::canonicalize(d.path()).unwrap());
        assert_eq!(cargo().detect(&ctx(env, FakeRunner::new())), Availability::NotInstalled);
    }

    #[test]
    fn scans_existing_targets_with_sizes() {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&std::fs::canonicalize(d.path()).unwrap());
        write_file(&env.user_profile.join(".cargo/registry/cache/idx/a.crate"), 100);
        write_file(&env.user_profile.join(".cargo/registry/src/idx/a/lib.rs"), 40);
        let c = ctx(env.clone(), FakeRunner::new());
        assert_eq!(cargo().detect(&c), Availability::Available);
        let items = cargo().scan(&c).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].size_bytes, 100);
        assert_eq!(items[0].risk, Risk::Safe);
        assert_eq!(items[1].size_bytes, 40);
        assert!(items[0].id.starts_with("cargo:"));
    }

    #[test]
    fn clean_removes_targets() {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&std::fs::canonicalize(d.path()).unwrap());
        let cache = env.user_profile.join(".cargo/registry/cache");
        write_file(&cache.join("idx/a.crate"), 100);
        let c = ctx(env, FakeRunner::new());
        let items = cargo().scan(&c).unwrap();
        let report = cargo().clean(&c, &items);
        assert_eq!(report.bytes_freed, 100);
        assert_eq!(report.items_cleaned, 1);
        assert!(!cache.exists());
    }

    #[test]
    fn dry_run_reports_without_deleting() {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&std::fs::canonicalize(d.path()).unwrap());
        let cache = env.user_profile.join(".cargo/registry/cache");
        write_file(&cache.join("idx/a.crate"), 100);
        let c = ctx_with(env, FakeRunner::new(), Settings { dry_run: true, ..Default::default() });
        let items = cargo().scan(&c).unwrap();
        assert_eq!(cargo().clean(&c, &items).bytes_freed, 100);
        assert!(cache.exists());
    }
}
```
Update `lib.rs`:
```rust
pub mod cleaner;
pub mod cleaners;
pub mod command;
pub mod elevated;
pub mod env;
pub mod fsutil;
pub mod model;
pub mod safety;
pub mod settings;
pub mod testing;
```

- [ ] **Step 5: Run tests — path_cache fails**

Run: `cargo test -p cleaner-core`
Expected: elevated and cleaner tests PASS; `path_cache` tests FAIL (not implemented).

- [ ] **Step 6: Implement PathCacheCleaner**

```rust
    fn detect(&self, ctx: &Ctx) -> Availability {
        if (self.targets)(&ctx.env).iter().any(|p| p.exists()) {
            Availability::Available
        } else {
            Availability::NotInstalled
        }
    }

    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        Ok((self.targets)(&ctx.env)
            .into_iter()
            .filter(|p| p.exists())
            .map(|p| {
                let modified = p.symlink_metadata().ok().as_ref().and_then(mtime_ms);
                Item::new(self.id, &p.to_string_lossy(), p.display().to_string(), dir_size(&p), self.risk)
                    .with_path(&p)
                    .with_modified(modified)
            })
            .filter(|item| item.size_bytes > 0)
            .collect())
    }

    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut report = CleanReport::new(self.id);
        for item in items {
            let Some(path) = &item.path else { continue };
            let root = path.parent().unwrap_or(path);
            ctx.remove(path, root, &mut report);
        }
        report
    }
```

- [ ] **Step 7: Run tests — pass**

Run: `cargo test -p cleaner-core`
Expected: PASS.

- [ ] **Step 8: Commit**

```bash
git add -A
git commit -m "feat(core): add Cleaner trait, Ctx, elevated action types and path cache cleaners"
```

### Task 7: Command-based cache cleaners (npm, yarn, pnpm, pip, Go)

**Files:**
- Create: `crates/cleaner-core/src/cleaners/command_cache.rs`
- Modify: `crates/cleaner-core/src/cleaners/mod.rs` (add `pub mod command_cache;`)

**Interfaces:**
- Consumes: `Cleaner`, `Ctx::{run_cached, run_destructive}`, `fsutil::dir_size`, `DEFAULT_TIMEOUT`
- Produces: `cleaners::command_cache::all() -> Vec<Box<dyn Cleaner>>` with ids `npm`, `yarn`, `pnpm`, `pip`, `go-cache`, `go-modcache`. Each scans to at most one item with key `cache` (id e.g. `npm:cache`) and `path` = the cache dir.

- [ ] **Step 1: Write the failing tests and stubs**

`crates/cleaner-core/src/cleaners/command_cache.rs`:
```rust
use crate::cleaner::{Cleaner, Ctx};
use crate::command::DEFAULT_TIMEOUT;
use crate::fsutil::dir_size;
use crate::model::{Availability, Category, CleanReport, Item, Risk};
use std::path::PathBuf;

/// A cache whose owning tool has its own clean command; we only measure its directory.
pub struct CommandCacheCleaner {
    pub id: &'static str,
    pub name: &'static str,
    pub risk: Risk,
    pub program: &'static str,
    /// Prints the cache directory on stdout.
    pub locate_args: &'static [&'static str],
    /// Sub-directory of the printed path that the clean command actually empties.
    pub subdir: Option<&'static str>,
    pub clean_args: &'static [&'static str],
}

impl CommandCacheCleaner {
    fn locate(&self, ctx: &Ctx) -> Option<PathBuf> {
        unimplemented!()
    }
}

impl Cleaner for CommandCacheCleaner {
    fn id(&self) -> &'static str {
        self.id
    }
    fn name(&self) -> &'static str {
        self.name
    }
    fn category(&self) -> Category {
        Category::DevCaches
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        unimplemented!()
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        unimplemented!()
    }
    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        unimplemented!()
    }
}

pub fn all() -> Vec<Box<dyn Cleaner>> {
    vec![
        Box::new(CommandCacheCleaner {
            id: "npm",
            name: "npm cache",
            risk: Risk::Safe,
            program: "npm",
            locate_args: &["config", "get", "cache"],
            subdir: Some("_cacache"),
            clean_args: &["cache", "clean", "--force"],
        }),
        Box::new(CommandCacheCleaner {
            id: "yarn",
            name: "Yarn cache",
            risk: Risk::Safe,
            program: "yarn",
            locate_args: &["cache", "dir"],
            subdir: None,
            clean_args: &["cache", "clean"],
        }),
        Box::new(CommandCacheCleaner {
            id: "pnpm",
            name: "pnpm store (unreferenced packages)",
            risk: Risk::Safe,
            program: "pnpm",
            locate_args: &["store", "path"],
            subdir: None,
            clean_args: &["store", "prune"],
        }),
        Box::new(CommandCacheCleaner {
            id: "pip",
            name: "pip cache",
            risk: Risk::Safe,
            program: "pip",
            locate_args: &["cache", "dir"],
            subdir: None,
            clean_args: &["cache", "purge"],
        }),
        Box::new(CommandCacheCleaner {
            id: "go-cache",
            name: "Go build cache",
            risk: Risk::Safe,
            program: "go",
            locate_args: &["env", "GOCACHE"],
            subdir: None,
            clean_args: &["clean", "-cache"],
        }),
        Box::new(CommandCacheCleaner {
            id: "go-modcache",
            name: "Go module cache",
            risk: Risk::Review,
            program: "go",
            locate_args: &["env", "GOMODCACHE"],
            subdir: None,
            clean_args: &["clean", "-modcache"],
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::Env;
    use crate::testing::{ctx, write_file, FakeRunner};
    use std::sync::Arc;

    fn npm() -> Box<dyn Cleaner> {
        all().into_iter().find(|c| c.id() == "npm").unwrap()
    }

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let cache = std::fs::canonicalize(d.path()).unwrap().join("npm-cache");
        write_file(&cache.join("_cacache").join("content").join("blob"), 100);
        write_file(&cache.join("_npx").join("other"), 999); // must not be counted
        (d, cache)
    }

    #[test]
    fn not_installed_without_program() {
        let c = ctx(Env::rooted(std::path::Path::new("/x")), FakeRunner::new());
        assert_eq!(npm().detect(&c), Availability::NotInstalled);
    }

    #[test]
    fn scans_located_subdir() {
        let (_d, cache) = setup();
        let runner = FakeRunner::new().installed(&["npm"]).on("npm config get cache", 0, &format!("{}\n", cache.display()));
        let c = ctx(Env::rooted(std::path::Path::new("/x")), runner);
        assert_eq!(npm().detect(&c), Availability::Available);
        let items = npm().scan(&c).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "npm:cache");
        assert_eq!(items[0].size_bytes, 100);
        assert_eq!(items[0].path.as_deref(), Some(cache.join("_cacache").as_path()));
    }

    #[test]
    fn clean_runs_tool_and_measures_freed() {
        let (_d, cache) = setup();
        let runner = Arc::new(FakeRunner::new().installed(&["npm"]).on("npm config get cache", 0, &cache.display().to_string()));
        let c = ctx(Env::rooted(std::path::Path::new("/x")), runner.clone());
        let items = npm().scan(&c).unwrap();
        std::fs::remove_dir_all(cache.join("_cacache")).unwrap(); // what the real tool would do
        let report = npm().clean(&c, &items);
        assert!(runner.calls().contains(&"npm cache clean --force".to_string()));
        assert_eq!(report.bytes_freed, 100);
        assert_eq!(report.items_cleaned, 1);
        assert!(report.errors.is_empty());
    }

    #[test]
    fn clean_reports_tool_failure() {
        let (_d, cache) = setup();
        let runner = FakeRunner::new()
            .installed(&["npm"])
            .on("npm config get cache", 0, &cache.display().to_string())
            .on("npm cache clean", 1, "");
        let c = ctx(Env::rooted(std::path::Path::new("/x")), runner);
        let items = npm().scan(&c).unwrap();
        let report = npm().clean(&c, &items);
        assert_eq!(report.bytes_freed, 0);
        assert_eq!(report.errors.len(), 1);
    }
}
```
Add `pub mod command_cache;` to `cleaners/mod.rs`.

- [ ] **Step 2: Run tests — fail**

Run: `cargo test -p cleaner-core command_cache`
Expected: FAIL (not implemented).

- [ ] **Step 3: Implement**

```rust
    fn locate(&self, ctx: &Ctx) -> Option<PathBuf> {
        let out = ctx.run_cached(self.program, self.locate_args).ok()?;
        if !out.success() {
            return None;
        }
        let line = out.stdout.lines().map(str::trim).find(|l| !l.is_empty())?;
        let base = PathBuf::from(line);
        Some(match self.subdir {
            Some(sub) => base.join(sub),
            None => base,
        })
    }
```
```rust
    fn detect(&self, ctx: &Ctx) -> Availability {
        if ctx.runner.exists(self.program) {
            Availability::Available
        } else {
            Availability::NotInstalled
        }
    }

    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        let Some(path) = self.locate(ctx) else { return Ok(Vec::new()) };
        let size = dir_size(&path);
        if size == 0 {
            return Ok(Vec::new());
        }
        let label = format!("{} ({})", self.name, path.display());
        Ok(vec![Item::new(self.id, "cache", label, size, self.risk).with_path(path)])
    }

    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut report = CleanReport::new(self.id);
        let before: u64 = items.iter().map(|i| i.size_bytes).sum();
        match ctx.run_destructive(self.program, self.clean_args, DEFAULT_TIMEOUT) {
            Ok(out) if out.success() => {
                let after: u64 = if ctx.dry_run { 0 } else { items.iter().filter_map(|i| i.path.as_deref()).map(dir_size).sum() };
                report.bytes_freed = before.saturating_sub(after);
                report.items_cleaned = items.len();
            }
            Ok(out) => {
                report.skipped = items.len();
                report.errors.push(format!("{} {} exited with {}: {}", self.program, self.clean_args.join(" "), out.code, out.stderr.trim()));
            }
            Err(e) => {
                report.skipped = items.len();
                report.errors.push(e.to_string());
            }
        }
        report
    }
```

- [ ] **Step 4: Run tests — pass**

Run: `cargo test -p cleaner-core command_cache`
Expected: PASS (4 tests).

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "feat(core): add tool-driven cache cleaners (npm, yarn, pnpm, pip, go)"
```

### Task 8: Docker cleaners

**Files:**
- Create: `crates/cleaner-core/src/cleaners/docker.rs`
- Modify: `crates/cleaner-core/src/cleaners/mod.rs` (add `pub mod docker;`)

**Interfaces:**
- Consumes: `Ctx::{run_cached, run_destructive}`
- Produces:
  - `cleaners::docker::parse_size(s: &str) -> u64` (Docker human sizes: `"36.4MB"`, `"666kB"`, `"0B"`, `"N/A"` → 0; decimal units)
  - `cleaners::docker::all() -> Vec<Box<dyn Cleaner>>` with ids `docker-build-cache`, `docker-containers`, `docker-dangling-images`, `docker-unused-images`, `docker-volumes`. Per-object items store the docker reference in `meta["target"]`.
- Data source: one memoized `docker system df -v --format json` per scan (shape verified against Docker 29.1: top-level `Images`, `Containers`, `Volumes`, `BuildCache` arrays with PascalCase string fields).

- [ ] **Step 1: Write the failing tests and stubs**

`crates/cleaner-core/src/cleaners/docker.rs`:
```rust
use crate::cleaner::{Cleaner, Ctx};
use crate::command::DEFAULT_TIMEOUT;
use crate::model::{Availability, Category, CleanReport, Item, Risk};
use serde::Deserialize;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Df {
    images: Vec<DfImage>,
    containers: Vec<DfContainer>,
    volumes: Vec<DfVolume>,
    build_cache: Vec<DfBuildCache>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct DfImage {
    #[serde(rename = "ID")]
    id: String,
    repository: String,
    tag: String,
    containers: String,
    size: String,
    unique_size: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct DfContainer {
    #[serde(rename = "ID")]
    id: String,
    names: String,
    image: String,
    state: String,
    size: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct DfVolume {
    name: String,
    links: String,
    size: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct DfBuildCache {
    in_use: String,
    size: String,
}

pub fn parse_size(s: &str) -> u64 {
    unimplemented!()
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    BuildCache,
    Containers,
    DanglingImages,
    UnusedImages,
    Volumes,
}

pub struct DockerCleaner {
    kind: Kind,
}

fn load_df(ctx: &Ctx) -> Result<Df, String> {
    unimplemented!()
}

impl Cleaner for DockerCleaner {
    fn id(&self) -> &'static str {
        match self.kind {
            Kind::BuildCache => "docker-build-cache",
            Kind::Containers => "docker-containers",
            Kind::DanglingImages => "docker-dangling-images",
            Kind::UnusedImages => "docker-unused-images",
            Kind::Volumes => "docker-volumes",
        }
    }
    fn name(&self) -> &'static str {
        match self.kind {
            Kind::BuildCache => "Docker build cache",
            Kind::Containers => "Stopped containers",
            Kind::DanglingImages => "Dangling images",
            Kind::UnusedImages => "Unused images",
            Kind::Volumes => "Unused volumes",
        }
    }
    fn category(&self) -> Category {
        Category::Docker
    }
    fn warning(&self) -> Option<&'static str> {
        match self.kind {
            Kind::Volumes => Some("Volumes can hold database data. Deleted volumes cannot be recovered."),
            _ => None,
        }
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        unimplemented!()
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        unimplemented!()
    }
    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        unimplemented!()
    }
}

pub fn all() -> Vec<Box<dyn Cleaner>> {
    [Kind::BuildCache, Kind::Containers, Kind::DanglingImages, Kind::UnusedImages, Kind::Volumes]
        .into_iter()
        .map(|kind| Box::new(DockerCleaner { kind }) as Box<dyn Cleaner>)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::Env;
    use crate::testing::{ctx, FakeRunner};
    use std::path::Path;
    use std::sync::Arc;

    const DF: &str = r#"{
      "Images": [
        {"ID":"sha256:aaa111","Repository":"taskforge-api","Tag":"local","Containers":"0","Size":"36.4MB","UniqueSize":"27.39MB"},
        {"ID":"sha256:bbb222","Repository":"<none>","Tag":"<none>","Containers":"0","Size":"23MB","UniqueSize":"5.2MB"},
        {"ID":"sha256:ccc333","Repository":"mysql","Tag":"5.7","Containers":"1","Size":"500MB","UniqueSize":"500MB"}
      ],
      "Containers": [
        {"ID":"c1","Names":"cbs-mysql","Image":"mysql:5.7","State":"exited","Size":"12.3kB"},
        {"ID":"c2","Names":"reaper","Image":"ryuk","State":"running","Size":"1kB"}
      ],
      "Volumes": [
        {"Name":"vol-unused","Links":"0","Size":"50.94MB"},
        {"Name":"vol-used","Links":"1","Size":"1GB"}
      ],
      "BuildCache": [
        {"InUse":"false","Size":"666kB"},
        {"InUse":"false","Size":"1.2GB"},
        {"InUse":"true","Size":"5GB"}
      ]
    }"#;

    fn runner() -> FakeRunner {
        FakeRunner::new()
            .installed(&["docker"])
            .on("docker info", 0, "29.1.3")
            .on("docker system df -v --format json", 0, DF)
    }

    fn cleaner(id: &str) -> Box<dyn Cleaner> {
        all().into_iter().find(|c| c.id() == id).unwrap()
    }

    fn env() -> Env {
        Env::rooted(Path::new("/x"))
    }

    #[test]
    fn parses_docker_sizes() {
        assert_eq!(parse_size("36.4MB"), 36_400_000);
        assert_eq!(parse_size("666kB"), 666_000);
        assert_eq!(parse_size("0B"), 0);
        assert_eq!(parse_size("1.2GB"), 1_200_000_000);
        assert_eq!(parse_size("N/A"), 0);
        assert_eq!(parse_size(" 2TB "), 2_000_000_000_000);
    }

    #[test]
    fn detects_daemon_down() {
        let r = FakeRunner::new().installed(&["docker"]).on("docker info", 1, "");
        assert!(matches!(cleaner("docker-build-cache").detect(&ctx(env(), r)), Availability::Unavailable(_)));
        assert_eq!(cleaner("docker-build-cache").detect(&ctx(env(), FakeRunner::new())), Availability::NotInstalled);
        assert_eq!(cleaner("docker-build-cache").detect(&ctx(env(), runner())), Availability::Available);
    }

    #[test]
    fn build_cache_sums_unused_records() {
        let items = cleaner("docker-build-cache").scan(&ctx(env(), runner())).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].size_bytes, 1_200_666_000);
    }

    #[test]
    fn containers_only_stopped() {
        let items = cleaner("docker-containers").scan(&ctx(env(), runner())).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].meta("target"), Some("c1"));
        assert_eq!(items[0].label, "cbs-mysql (mysql:5.7)");
    }

    #[test]
    fn images_split_dangling_and_unused() {
        let c = ctx(env(), runner());
        let dangling = cleaner("docker-dangling-images").scan(&c).unwrap();
        assert_eq!(dangling.len(), 1);
        assert_eq!(dangling[0].meta("target"), Some("sha256:bbb222"));
        let unused = cleaner("docker-unused-images").scan(&c).unwrap();
        assert_eq!(unused.len(), 1);
        assert_eq!(unused[0].meta("target"), Some("taskforge-api:local"));
        assert_eq!(unused[0].size_bytes, 27_390_000);
        assert_eq!(unused[0].risk, Risk::Review);
    }

    #[test]
    fn volumes_unused_are_dangerous() {
        let items = cleaner("docker-volumes").scan(&ctx(env(), runner())).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].risk, Risk::Dangerous);
        assert_eq!(items[0].meta("target"), Some("vol-unused"));
    }

    #[test]
    fn build_cache_clean_uses_reported_total() {
        let r = Arc::new(runner().on("docker builder prune -af", 0, "ID\tRECLAIMABLE\nabc\t1GB\nTotal:\t1.5GB\n"));
        let c = ctx(env(), r.clone());
        let cl = cleaner("docker-build-cache");
        let items = cl.scan(&c).unwrap();
        let report = cl.clean(&c, &items);
        assert_eq!(report.bytes_freed, 1_500_000_000);
        assert!(r.calls().contains(&"docker builder prune -af".to_string()));
    }

    #[test]
    fn per_object_clean_removes_each_and_reports_failures() {
        let r = Arc::new(runner().on("docker image rm taskforge-api:local", 1, ""));
        let c = ctx(env(), r.clone());
        let cl = cleaner("docker-containers");
        let items = cl.scan(&c).unwrap();
        let report = cl.clean(&c, &items);
        assert_eq!(report.bytes_freed, 12_300);
        assert!(r.calls().contains(&"docker rm c1".to_string()));

        let cl = cleaner("docker-unused-images");
        let items = cl.scan(&c).unwrap();
        let report = cl.clean(&c, &items);
        assert_eq!(report.bytes_freed, 0);
        assert_eq!(report.skipped, 1);
        assert_eq!(report.errors.len(), 1);
    }
}
```
Add `pub mod docker;` to `cleaners/mod.rs`.

- [ ] **Step 2: Run tests — fail**

Run: `cargo test -p cleaner-core docker`
Expected: FAIL (not implemented).

- [ ] **Step 3: Implement**

```rust
pub fn parse_size(s: &str) -> u64 {
    let s = s.trim();
    let split = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let Ok(n) = num.trim().parse::<f64>() else { return 0 };
    let mult = match unit.trim() {
        "" | "B" => 1.0,
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return 0,
    };
    (n * mult).round() as u64
}

fn load_df(ctx: &Ctx) -> Result<Df, String> {
    let out = ctx.run_cached("docker", &["system", "df", "-v", "--format", "json"]).map_err(|e| e.to_string())?;
    if !out.success() {
        return Err(format!("docker system df failed: {}", out.stderr.trim()));
    }
    serde_json::from_str(&out.stdout).map_err(|e| format!("unexpected docker output: {e}"))
}

/// "Total:\t1.5GB" or "Total reclaimed space: 1.5GB" -> bytes
fn parse_reclaimed(stdout: &str) -> Option<u64> {
    let line = stdout.lines().rev().find(|l| l.contains("Total"))?;
    line.split_whitespace().last().map(parse_size)
}
```
```rust
    fn detect(&self, ctx: &Ctx) -> Availability {
        if !ctx.runner.exists("docker") {
            return Availability::NotInstalled;
        }
        match ctx.run_cached("docker", &["info", "--format", "{{.ServerVersion}}"]) {
            Ok(out) if out.success() => Availability::Available,
            _ => Availability::Unavailable("Docker is installed but the Docker engine is not running".into()),
        }
    }

    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        let df = load_df(ctx)?;
        let id = self.id();
        let items = match self.kind {
            Kind::BuildCache => {
                let unused: Vec<&DfBuildCache> = df.build_cache.iter().filter(|b| b.in_use != "true").collect();
                let total: u64 = unused.iter().map(|b| parse_size(&b.size)).sum();
                if total == 0 {
                    vec![]
                } else {
                    vec![Item::new(id, "all", format!("{} unused build cache records", unused.len()), total, Risk::Safe)]
                }
            }
            Kind::Containers => df
                .containers
                .iter()
                .filter(|c| matches!(c.state.as_str(), "exited" | "created" | "dead"))
                .map(|c| {
                    Item::new(id, &c.id, format!("{} ({})", c.names, c.image), parse_size(&c.size), Risk::Safe).with_meta("target", &c.id)
                })
                .collect(),
            Kind::DanglingImages => df
                .images
                .iter()
                .filter(|i| i.repository == "<none>" && i.containers == "0")
                .map(|i| {
                    let short: String = i.id.trim_start_matches("sha256:").chars().take(12).collect();
                    Item::new(id, &i.id, format!("<none> {short}"), parse_size(&i.size), Risk::Safe).with_meta("target", &i.id)
                })
                .collect(),
            Kind::UnusedImages => df
                .images
                .iter()
                .filter(|i| i.repository != "<none>" && i.containers == "0")
                .map(|i| {
                    let reference = if i.tag == "<none>" { i.id.clone() } else { format!("{}:{}", i.repository, i.tag) };
                    let unique = parse_size(&i.unique_size);
                    let size = if unique > 0 { unique } else { parse_size(&i.size) };
                    Item::new(id, &i.id, reference.clone(), size, Risk::Review).with_meta("target", reference)
                })
                .collect(),
            Kind::Volumes => df
                .volumes
                .iter()
                .filter(|v| v.links == "0")
                .map(|v| Item::new(id, &v.name, v.name.clone(), parse_size(&v.size), Risk::Dangerous).with_meta("target", &v.name))
                .collect(),
        };
        Ok(items)
    }

    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut report = CleanReport::new(self.id());
        if self.kind == Kind::BuildCache {
            let expected: u64 = items.iter().map(|i| i.size_bytes).sum();
            match ctx.run_destructive("docker", &["builder", "prune", "-af"], DEFAULT_TIMEOUT) {
                Ok(out) if out.success() => {
                    report.bytes_freed = parse_reclaimed(&out.stdout).unwrap_or(expected);
                    report.items_cleaned = items.len();
                }
                Ok(out) => report.errors.push(format!("docker builder prune failed: {}", out.stderr.trim())),
                Err(e) => report.errors.push(e.to_string()),
            }
            return report;
        }
        for item in items {
            let Some(target) = item.meta("target") else { continue };
            let args: Vec<&str> = match self.kind {
                Kind::Containers => vec!["rm", target],
                Kind::Volumes => vec!["volume", "rm", target],
                _ => vec!["image", "rm", target],
            };
            match ctx.run_destructive("docker", &args, DEFAULT_TIMEOUT) {
                Ok(out) if out.success() => {
                    report.bytes_freed += item.size_bytes;
                    report.items_cleaned += 1;
                }
                Ok(out) => {
                    report.skipped += 1;
                    report.errors.push(format!("{}: {}", item.label, out.stderr.trim()));
                }
                Err(e) => {
                    report.skipped += 1;
                    report.errors.push(format!("{}: {e}", item.label));
                }
            }
        }
        report
    }
```

- [ ] **Step 4: Run tests — pass**

Run: `cargo test -p cleaner-core docker`
Expected: PASS (8 tests).

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "feat(core): add Docker cleaners"
```

### Task 9: Stale project artifacts cleaner

**Files:**
- Create: `crates/cleaner-core/src/cleaners/stale_projects.rs`
- Modify: `crates/cleaner-core/src/cleaners/mod.rs` (add `pub mod stale_projects;`)

**Interfaces:**
- Consumes: `Ctx` (`settings.scan_roots`, `settings.stale_days`, `settings.excluded_paths`, `remove`), `fsutil::{dir_size, mtime_ms, newest_mtime_ms, now_ms}`
- Produces: `cleaners::stale_projects::StaleProjectsCleaner` (id `stale-projects`), `cleaners::stale_projects::all()`. Items: one per artifact dir, `path` = artifact dir, `meta["root"]` = scan root used as allowed root on delete, `last_modified_ms` = project activity.

Rules (spec §4.1): an artifact dir counts only if its parent contains a marker; marker `*.ext` means any file with that extension.

- [ ] **Step 1: Write the failing tests and stubs**

`crates/cleaner-core/src/cleaners/stale_projects.rs`:
```rust
use crate::cleaner::{Cleaner, Ctx};
use crate::fsutil::{dir_size, mtime_ms, newest_mtime_ms, now_ms};
use crate::model::{Availability, Category, CleanReport, Item, Risk};
use rayon::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 10;
const SKIP_DIRS: &[&str] = &[".git", ".hg", ".svn", ".idea", ".vscode"];

struct Rule {
    dir: &'static str,
    markers: &'static [&'static str],
}

const RULES: &[Rule] = &[
    Rule { dir: "node_modules", markers: &["package.json"] },
    Rule { dir: ".next", markers: &["package.json"] },
    Rule { dir: ".turbo", markers: &["package.json"] },
    Rule { dir: "dist", markers: &["package.json"] },
    Rule { dir: "build", markers: &["package.json", "build.gradle", "build.gradle.kts"] },
    Rule { dir: "target", markers: &["Cargo.toml", "pom.xml"] },
    Rule { dir: ".gradle", markers: &["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"] },
    Rule { dir: "__pycache__", markers: &["*.py"] },
    Rule { dir: ".venv", markers: &["pyproject.toml", "requirements.txt", "setup.py"] },
    Rule { dir: "venv", markers: &["pyproject.toml", "requirements.txt", "setup.py"] },
    Rule { dir: "bin", markers: &["*.csproj", "*.fsproj"] },
    Rule { dir: "obj", markers: &["*.csproj", "*.fsproj"] },
];

fn has_marker(files: &HashSet<String>, marker: &str) -> bool {
    match marker.strip_prefix('*') {
        Some(ext) => files.iter().any(|f| f.ends_with(ext)),
        None => files.contains(marker),
    }
}

/// Returns true if `name` is an artifact dir for a project whose files are `files`.
fn is_artifact(name: &str, files: &HashSet<String>) -> bool {
    RULES.iter().any(|r| r.dir == name && r.markers.iter().any(|m| has_marker(files, m)))
}

/// Newest mtime among the project's direct files and everything under `src/`.
fn project_activity(project: &Path, files: &HashSet<String>) -> Option<i64> {
    let direct = files.iter().filter_map(|f| fs::symlink_metadata(project.join(f)).ok()).filter_map(|m| mtime_ms(&m));
    direct.chain(newest_mtime_ms(&project.join("src"))).max()
}

struct Candidate {
    path: PathBuf,
    root: PathBuf,
    activity: Option<i64>,
}

fn walk(dir: &Path, root: &Path, depth: usize, cutoff: i64, excluded: &[PathBuf], out: &mut Vec<Candidate>) {
    unimplemented!()
}

pub struct StaleProjectsCleaner;

impl Cleaner for StaleProjectsCleaner {
    fn id(&self) -> &'static str {
        "stale-projects"
    }
    fn name(&self) -> &'static str {
        "Build artifacts in inactive projects"
    }
    fn category(&self) -> Category {
        Category::StaleProjects
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        unimplemented!()
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        unimplemented!()
    }
    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        unimplemented!()
    }
}

pub fn all() -> Vec<Box<dyn Cleaner>> {
    vec![Box::new(StaleProjectsCleaner)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use crate::testing::{ctx_with, materialize, write_file, FakeRunner};
    use filetime::{set_file_mtime, FileTime};

    fn age_tree(path: &Path, days: i64) {
        let t = FileTime::from_unix_time(now_ms() / 1000 - days * 86400, 0);
        for entry in walk_all(path) {
            set_file_mtime(&entry, t).unwrap();
        }
    }

    fn walk_all(path: &Path) -> Vec<PathBuf> {
        let mut v = vec![path.to_path_buf()];
        if path.is_dir() {
            for e in fs::read_dir(path).unwrap().flatten() {
                v.extend(walk_all(&e.path()));
            }
        }
        v
    }

    struct Fx {
        _d: tempfile::TempDir,
        root: PathBuf,
        ctx: Ctx,
    }

    fn fixture(build: impl FnOnce(&Path)) -> Fx {
        let d = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(d.path()).unwrap();
        let env = materialize(&base.join("env"));
        let root = base.join("Code");
        fs::create_dir_all(&root).unwrap();
        build(&root);
        let settings = Settings { scan_roots: vec![root.clone()], ..Default::default() };
        Fx { _d: d, root: root.clone(), ctx: ctx_with(env, FakeRunner::new(), settings) }
    }

    #[test]
    fn finds_stale_node_modules_and_target() {
        let fx = fixture(|root| {
            write_file(&root.join("old-web/package.json"), 10);
            write_file(&root.join("old-web/node_modules/react/index.js"), 500);
            write_file(&root.join("old-rs/Cargo.toml"), 10);
            write_file(&root.join("old-rs/src/main.rs"), 10);
            write_file(&root.join("old-rs/target/debug/app"), 2000);
            age_tree(&root.join("old-web"), 60);
            age_tree(&root.join("old-rs"), 60);
        });
        let mut items = StaleProjectsCleaner.scan(&fx.ctx).unwrap();
        items.sort_by_key(|i| i.size_bytes);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].path.as_deref(), Some(fx.root.join("old-web/node_modules").as_path()));
        assert_eq!(items[0].size_bytes, 500);
        assert_eq!(items[1].size_bytes, 2000);
        assert_eq!(items[1].meta("root"), Some(fx.root.to_string_lossy().as_ref()));
        assert_eq!(items[1].risk, Risk::Review);
    }

    #[test]
    fn ignores_fresh_projects() {
        let fx = fixture(|root| {
            write_file(&root.join("old/package.json"), 10);
            write_file(&root.join("old/node_modules/x.js"), 5);
            age_tree(&root.join("old"), 60);
            // fresh: source edited today even though package.json is old
            write_file(&root.join("fresh/package.json"), 10);
            write_file(&root.join("fresh/node_modules/x.js"), 5);
            age_tree(&root.join("fresh"), 60);
            write_file(&root.join("fresh/src/app.ts"), 5);
        });
        let items = StaleProjectsCleaner.scan(&fx.ctx).unwrap();
        assert_eq!(items.len(), 1);
        assert!(items[0].path.as_ref().unwrap().starts_with(fx.root.join("old")));
    }

    #[test]
    fn requires_marker() {
        let fx = fixture(|root| {
            write_file(&root.join("docs/build/index.html"), 50); // no package.json / gradle file
            write_file(&root.join("docs/README.md"), 5);
            age_tree(&root.join("docs"), 60);
        });
        assert!(StaleProjectsCleaner.scan(&fx.ctx).unwrap().is_empty());
    }

    #[test]
    fn does_not_descend_into_artifacts_and_finds_nested_projects() {
        let fx = fixture(|root| {
            write_file(&root.join("mono/package.json"), 1);
            write_file(&root.join("mono/node_modules/dep/package.json"), 1);
            write_file(&root.join("mono/node_modules/dep/node_modules/x.js"), 1);
            write_file(&root.join("mono/packages/a/package.json"), 1);
            write_file(&root.join("mono/packages/a/dist/a.js"), 7);
            age_tree(&root.join("mono"), 60);
        });
        let items = StaleProjectsCleaner.scan(&fx.ctx).unwrap();
        let paths: Vec<_> = items.iter().map(|i| i.path.clone().unwrap()).collect();
        assert_eq!(paths.len(), 2, "{paths:?}");
        assert!(paths.contains(&fx.root.join("mono/node_modules")));
        assert!(paths.contains(&fx.root.join("mono/packages/a/dist")));
    }

    #[test]
    fn clean_deletes_selected_artifacts() {
        let fx = fixture(|root| {
            write_file(&root.join("p/Cargo.toml"), 1);
            write_file(&root.join("p/target/x"), 100);
            age_tree(&root.join("p"), 60);
        });
        let items = StaleProjectsCleaner.scan(&fx.ctx).unwrap();
        let report = StaleProjectsCleaner.clean(&fx.ctx, &items);
        assert_eq!(report.bytes_freed, 100);
        assert!(!fx.root.join("p/target").exists());
        assert!(fx.root.join("p/Cargo.toml").exists());
    }

    #[test]
    fn unavailable_without_roots() {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&fs::canonicalize(d.path()).unwrap());
        let c = ctx_with(env, FakeRunner::new(), Settings::default());
        assert!(matches!(StaleProjectsCleaner.detect(&c), Availability::Unavailable(_)));
    }
}
```
Add `pub mod stale_projects;` to `cleaners/mod.rs`.

- [ ] **Step 2: Run tests — fail**

Run: `cargo test -p cleaner-core stale_projects`
Expected: FAIL (not implemented).

- [ ] **Step 3: Implement**

```rust
fn walk(dir: &Path, root: &Path, depth: usize, cutoff: i64, excluded: &[PathBuf], out: &mut Vec<Candidate>) {
    if depth > MAX_DEPTH || excluded.iter().any(|e| dir.starts_with(e)) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut files = HashSet::new();
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if ft.is_symlink() {
            continue;
        } else if ft.is_dir() {
            subdirs.push(name);
        } else {
            files.insert(name);
        }
    }
    let mut activity: Option<Option<i64>> = None; // computed lazily, once per project dir
    for name in subdirs {
        let path = dir.join(&name);
        if is_artifact(&name, &files) {
            let act = *activity.get_or_insert_with(|| project_activity(dir, &files));
            if act.is_some_and(|a| a < cutoff) {
                out.push(Candidate { path, root: root.to_path_buf(), activity: act });
            }
        } else if !SKIP_DIRS.contains(&name.as_str()) && name != "node_modules" {
            walk(&path, root, depth + 1, cutoff, excluded, out);
        }
    }
}
```
```rust
    fn detect(&self, ctx: &Ctx) -> Availability {
        if ctx.settings.scan_roots.iter().any(|r| r.is_dir()) {
            Availability::Available
        } else {
            Availability::Unavailable("No project folders configured (Settings → Scan folders)".into())
        }
    }

    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        let cutoff = now_ms() - (ctx.settings.stale_days as i64) * 86_400_000;
        let mut candidates = Vec::new();
        for root in ctx.settings.scan_roots.iter().filter(|r| r.is_dir()) {
            walk(root, root, 0, cutoff, &ctx.settings.excluded_paths, &mut candidates);
        }
        Ok(candidates
            .into_par_iter()
            .map(|c| {
                let name = c.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let project = c.path.parent().map(|p| p.display().to_string()).unwrap_or_default();
                Item::new(self.id(), &c.path.to_string_lossy(), format!("{name} in {project}"), dir_size(&c.path), Risk::Review)
                    .with_path(&c.path)
                    .with_modified(c.activity)
                    .with_meta("root", c.root.to_string_lossy())
            })
            .filter(|i| i.size_bytes > 0)
            .collect())
    }

    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut report = CleanReport::new(self.id());
        for item in items {
            let (Some(path), Some(root)) = (&item.path, item.meta("root")) else { continue };
            ctx.remove(path, Path::new(root), &mut report);
        }
        report
    }
```
Note: the `node_modules` guard in `walk` stops descent into `node_modules` folders that are not artifacts of their parent (e.g. a stray one without `package.json`), keeping scans fast.

- [ ] **Step 4: Run tests — pass**

Run: `cargo test -p cleaner-core stale_projects`
Expected: PASS (6 tests).

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "feat(core): add stale project artifact cleaner"
```

### Task 10: Windows junk cleaners (temp, crash dumps, Windows Update, Recycle Bin)

**Files:**
- Create: `crates/cleaner-core/src/cleaners/windows_junk.rs`
- Modify: `crates/cleaner-core/src/cleaners/mod.rs` (add `pub mod windows_junk;`), `crates/cleaner-core/src/cleaner.rs` (add `Ctx::powershell_destructive`)

**Interfaces:**
- Consumes: `elevated::{ElevatedAction, windows_temp, wer_dirs, wu_download}`, `fsutil::{entries_older_than, dir_size}`, `Ctx::{remove, remove_children, powershell_cached}`
- Produces:
  - `Ctx::powershell_destructive(&self, script: &str, timeout: Duration) -> Result<CommandOutput, CommandError>` (dry-run aware)
  - `cleaners::windows_junk::all()` with ids `user-temp`, `windows-temp` (admin), `crash-dumps` (user item non-admin, WER items admin), `windows-update` (admin), `recycle-bin`

- [ ] **Step 1: Add `powershell_destructive` to Ctx**

In `crates/cleaner-core/src/cleaner.rs`, inside `impl Ctx` after `run_destructive`:
```rust
    pub fn powershell_destructive(&self, script: &str, timeout: Duration) -> Result<CommandOutput, CommandError> {
        if self.dry_run {
            self.note(format!("[dry-run] would run PowerShell: {script}"));
            return Ok(CommandOutput::default());
        }
        let result = self.runner.run_powershell(script, timeout);
        match &result {
            Ok(out) => self.note(format!("ran PowerShell: {script} (exit {})", out.code)),
            Err(e) => self.note(format!("failed PowerShell: {script}: {e}")),
        }
        result
    }
```

- [ ] **Step 2: Write the failing tests and stubs**

`crates/cleaner-core/src/cleaners/windows_junk.rs`:
```rust
use crate::cleaner::{Cleaner, Ctx};
use crate::command::DEFAULT_TIMEOUT;
use crate::elevated::{wer_dirs, windows_temp, wu_download, ElevatedAction};
use crate::fsutil::{dir_size, entries_older_than};
use crate::model::{Availability, Category, CleanReport, Item, Risk};
use std::path::{Path, PathBuf};
use std::time::Duration;

const RECYCLE_SIZE_PS: &str = "$s = [int64]0; (New-Object -ComObject Shell.Application).NameSpace(10).Items() | ForEach-Object { $s += [int64]$_.ExtendedProperty('Size') }; $s";
const RECYCLE_EMPTY_PS: &str = "Clear-RecycleBin -Force -ErrorAction SilentlyContinue";

fn hours(ctx: &Ctx) -> Duration {
    Duration::from_secs(ctx.settings.temp_min_age_hours * 3600)
}

/// One aggregated item for "entries older than N hours" in `dir`.
fn old_entries_item(cleaner_id: &str, dir: &Path, ctx: &Ctx) -> Option<Item> {
    unimplemented!()
}

fn exists_or_not_installed(path: &Path) -> Availability {
    if path.is_dir() {
        Availability::Available
    } else {
        Availability::NotInstalled
    }
}

fn admin_only_report(id: &str, items: &[Item]) -> CleanReport {
    let mut r = CleanReport::new(id);
    r.skipped = items.len();
    r.errors.push("requires administrator permission".into());
    r
}

pub struct UserTempCleaner;
pub struct WindowsTempCleaner;
pub struct CrashDumpsCleaner;
pub struct WindowsUpdateCleaner;
pub struct RecycleBinCleaner;

impl Cleaner for UserTempCleaner {
    fn id(&self) -> &'static str {
        "user-temp"
    }
    fn name(&self) -> &'static str {
        "Your temporary files"
    }
    fn category(&self) -> Category {
        Category::Windows
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        exists_or_not_installed(&ctx.env.temp)
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        Ok(old_entries_item(self.id(), &ctx.env.temp, ctx).into_iter().collect())
    }
    fn clean(&self, ctx: &Ctx, _items: &[Item]) -> CleanReport {
        unimplemented!()
    }
}

impl Cleaner for WindowsTempCleaner {
    fn id(&self) -> &'static str {
        "windows-temp"
    }
    fn name(&self) -> &'static str {
        "Windows temporary files"
    }
    fn category(&self) -> Category {
        Category::Windows
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        exists_or_not_installed(&windows_temp(&ctx.env))
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        unimplemented!()
    }
    fn clean(&self, _ctx: &Ctx, items: &[Item]) -> CleanReport {
        admin_only_report(self.id(), items)
    }
    fn elevated_actions(&self, ctx: &Ctx, _items: &[Item]) -> Vec<ElevatedAction> {
        unimplemented!()
    }
}

impl Cleaner for CrashDumpsCleaner {
    fn id(&self) -> &'static str {
        "crash-dumps"
    }
    fn name(&self) -> &'static str {
        "Crash dumps & error reports"
    }
    fn category(&self) -> Category {
        Category::Windows
    }
    fn detect(&self, _ctx: &Ctx) -> Availability {
        Availability::Available
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        unimplemented!()
    }
    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        unimplemented!()
    }
    fn elevated_actions(&self, _ctx: &Ctx, items: &[Item]) -> Vec<ElevatedAction> {
        unimplemented!()
    }
}

impl Cleaner for WindowsUpdateCleaner {
    fn id(&self) -> &'static str {
        "windows-update"
    }
    fn name(&self) -> &'static str {
        "Windows Update download cache"
    }
    fn category(&self) -> Category {
        Category::Windows
    }
    fn warning(&self) -> Option<&'static str> {
        Some("Briefly stops the Windows Update service. Pending updates may need to download again.")
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        exists_or_not_installed(&wu_download(&ctx.env))
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        unimplemented!()
    }
    fn clean(&self, _ctx: &Ctx, items: &[Item]) -> CleanReport {
        admin_only_report(self.id(), items)
    }
    fn elevated_actions(&self, _ctx: &Ctx, _items: &[Item]) -> Vec<ElevatedAction> {
        vec![ElevatedAction::CleanWindowsUpdateCache]
    }
}

impl Cleaner for RecycleBinCleaner {
    fn id(&self) -> &'static str {
        "recycle-bin"
    }
    fn name(&self) -> &'static str {
        "Recycle Bin"
    }
    fn category(&self) -> Category {
        Category::Windows
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        if ctx.runner.exists("powershell") {
            Availability::Available
        } else {
            Availability::NotInstalled
        }
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        unimplemented!()
    }
    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        unimplemented!()
    }
}

pub fn all() -> Vec<Box<dyn Cleaner>> {
    vec![
        Box::new(UserTempCleaner),
        Box::new(WindowsTempCleaner),
        Box::new(CrashDumpsCleaner),
        Box::new(WindowsUpdateCleaner),
        Box::new(RecycleBinCleaner),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::Env;
    use crate::fsutil::now_ms;
    use crate::testing::{ctx, materialize, write_file, FakeRunner};
    use filetime::{set_file_mtime, FileTime};
    use std::sync::Arc;

    fn old(path: &Path) {
        set_file_mtime(path, FileTime::from_unix_time(now_ms() / 1000 - 3 * 86400, 0)).unwrap();
    }

    fn setup() -> (tempfile::TempDir, Env) {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&std::fs::canonicalize(d.path()).unwrap());
        (d, env)
    }

    #[test]
    fn user_temp_only_old_entries() {
        let (_d, env) = setup();
        write_file(&env.temp.join("old.tmp"), 100);
        old(&env.temp.join("old.tmp"));
        write_file(&env.temp.join("new.tmp"), 7);
        let c = ctx(env.clone(), FakeRunner::new());
        let items = UserTempCleaner.scan(&c).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].size_bytes, 100);
        let report = UserTempCleaner.clean(&c, &items);
        assert_eq!(report.bytes_freed, 100);
        assert!(env.temp.join("new.tmp").exists());
        assert!(!env.temp.join("old.tmp").exists());
    }

    #[test]
    fn windows_temp_is_admin_and_maps_to_action() {
        let (_d, env) = setup();
        let wt = windows_temp(&env);
        write_file(&wt.join("x.log"), 50);
        old(&wt.join("x.log"));
        let c = ctx(env, FakeRunner::new());
        let items = WindowsTempCleaner.scan(&c).unwrap();
        assert!(items[0].requires_admin);
        assert_eq!(WindowsTempCleaner.elevated_actions(&c, &items), vec![ElevatedAction::CleanWindowsTemp { min_age_hours: 24 }]);
    }

    #[test]
    fn crash_dumps_split_user_and_admin() {
        let (_d, env) = setup();
        write_file(&env.local_app_data.join("CrashDumps/app.dmp"), 30);
        write_file(&wer_dirs(&env)[0].join("r1/Report.wer"), 20);
        let c = ctx(env.clone(), FakeRunner::new());
        let items = CrashDumpsCleaner.scan(&c).unwrap();
        assert_eq!(items.len(), 2);
        let (admin, user): (Vec<Item>, Vec<Item>) = items.into_iter().partition(|i| i.requires_admin);
        assert_eq!(user[0].size_bytes, 30);
        assert_eq!(CrashDumpsCleaner.elevated_actions(&c, &admin), vec![ElevatedAction::CleanCrashDumps]);
        let report = CrashDumpsCleaner.clean(&c, &user);
        assert_eq!(report.bytes_freed, 30);
        assert!(env.local_app_data.join("CrashDumps").exists());
    }

    #[test]
    fn windows_update_scan() {
        let (_d, env) = setup();
        write_file(&wu_download(&env).join("abc/update.cab"), 70);
        let items = WindowsUpdateCleaner.scan(&ctx(env, FakeRunner::new())).unwrap();
        assert_eq!(items[0].size_bytes, 70);
        assert!(items[0].requires_admin);
        assert_eq!(items[0].risk, Risk::Review);
    }

    #[test]
    fn recycle_bin_size_and_empty() {
        let (_d, env) = setup();
        let r = Arc::new(FakeRunner::new().installed(&["powershell"]).on("NameSpace(10)", 0, "12345\r\n"));
        let c = ctx(env, r.clone());
        let items = RecycleBinCleaner.scan(&c).unwrap();
        assert_eq!(items[0].size_bytes, 12345);
        let report = RecycleBinCleaner.clean(&c, &items);
        assert_eq!(report.bytes_freed, 12345);
        assert!(r.calls().iter().any(|l| l.contains("Clear-RecycleBin")));
    }

    #[test]
    fn empty_recycle_bin_has_no_items() {
        let (_d, env) = setup();
        let r = FakeRunner::new().installed(&["powershell"]).on("NameSpace(10)", 0, "0");
        assert!(RecycleBinCleaner.scan(&ctx(env, r)).unwrap().is_empty());
    }
}
```
Add `pub mod windows_junk;` to `cleaners/mod.rs`.

- [ ] **Step 3: Run tests — fail**

Run: `cargo test -p cleaner-core windows_junk`
Expected: FAIL (not implemented).

- [ ] **Step 4: Implement**

```rust
fn old_entries_item(cleaner_id: &str, dir: &Path, ctx: &Ctx) -> Option<Item> {
    let entries = entries_older_than(dir, hours(ctx));
    let size: u64 = entries.iter().map(|p| dir_size(p)).sum();
    if entries.is_empty() || size == 0 {
        return None;
    }
    let label = format!("{} items older than {}h in {}", entries.len(), ctx.settings.temp_min_age_hours, dir.display());
    Some(Item::new(cleaner_id, "old", label, size, Risk::Safe).with_path(dir))
}
```
UserTempCleaner::clean:
```rust
    fn clean(&self, ctx: &Ctx, _items: &[Item]) -> CleanReport {
        let mut report = CleanReport::new(self.id());
        let temp = ctx.env.temp.clone();
        for entry in entries_older_than(&temp, hours(ctx)) {
            ctx.remove(&entry, &temp, &mut report);
        }
        report
    }
```
WindowsTempCleaner:
```rust
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        Ok(old_entries_item(self.id(), &windows_temp(&ctx.env), ctx).map(Item::admin).into_iter().collect())
    }
```
```rust
    fn elevated_actions(&self, ctx: &Ctx, _items: &[Item]) -> Vec<ElevatedAction> {
        vec![ElevatedAction::CleanWindowsTemp { min_age_hours: ctx.settings.temp_min_age_hours }]
    }
```
CrashDumpsCleaner:
```rust
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        let user_dir = ctx.env.local_app_data.join("CrashDumps");
        let mut dirs: Vec<(PathBuf, bool)> = vec![(user_dir, false)];
        dirs.extend(wer_dirs(&ctx.env).into_iter().map(|d| (d, true)));
        Ok(dirs
            .into_iter()
            .filter_map(|(dir, admin)| {
                let size = dir_size(&dir);
                if size == 0 {
                    return None;
                }
                let item = Item::new(self.id(), &dir.to_string_lossy(), dir.display().to_string(), size, Risk::Safe).with_path(&dir);
                Some(if admin { item.admin() } else { item })
            })
            .collect())
    }

    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut report = CleanReport::new(self.id());
        for item in items.iter().filter(|i| !i.requires_admin) {
            if let Some(dir) = &item.path {
                ctx.remove_children(dir, &mut report);
            }
        }
        report
    }

    fn elevated_actions(&self, _ctx: &Ctx, items: &[Item]) -> Vec<ElevatedAction> {
        if items.iter().any(|i| i.requires_admin) {
            vec![ElevatedAction::CleanCrashDumps]
        } else {
            vec![]
        }
    }
```
WindowsUpdateCleaner::scan:
```rust
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        let dir = wu_download(&ctx.env);
        let size = dir_size(&dir);
        if size == 0 {
            return Ok(vec![]);
        }
        Ok(vec![Item::new(self.id(), "download", dir.display().to_string(), size, Risk::Review).with_path(&dir).admin()])
    }
```
RecycleBinCleaner:
```rust
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        let out = ctx.powershell_cached(RECYCLE_SIZE_PS).map_err(|e| e.to_string())?;
        let size: u64 = out.stdout.trim().parse().unwrap_or(0);
        if size == 0 {
            return Ok(vec![]);
        }
        Ok(vec![Item::new(self.id(), "all", "Files in the Recycle Bin (all drives)", size, Risk::Review)])
    }

    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut report = CleanReport::new(self.id());
        match ctx.powershell_destructive(RECYCLE_EMPTY_PS, DEFAULT_TIMEOUT) {
            Ok(out) if out.success() => {
                report.bytes_freed = items.iter().map(|i| i.size_bytes).sum();
                report.items_cleaned = items.len();
            }
            Ok(out) => report.errors.push(format!("Clear-RecycleBin failed: {}", out.stderr.trim())),
            Err(e) => report.errors.push(e.to_string()),
        }
        report
    }
```

- [ ] **Step 5: Run tests — pass**

Run: `cargo test -p cleaner-core windows_junk`
Expected: PASS (6 tests).

- [ ] **Step 6: Commit**

```bash
git add -A
git commit -m "feat(core): add Windows temp, crash dump, update cache and recycle bin cleaners"
```

### Task 11: WSL cleaners (in-distro caches, vhdx compaction)

**Files:**
- Create: `crates/cleaner-core/src/cleaners/wsl.rs`
- Modify: `crates/cleaner-core/src/cleaners/mod.rs` (add `pub mod wsl;`)

**Interfaces:**
- Consumes: `Ctx::{powershell_cached, run_cached, run_destructive}`, `ElevatedAction::CompactVhd`, `CommandRunner`
- Produces:
  - `wsl::Distro { name: String, base_path: String, vhd_file_name: Option<String> }`, `Distro::vhd_path(&self) -> PathBuf` (strips `\\?\`), `Distro::is_docker(&self) -> bool`
  - `wsl::list_distros(ctx: &Ctx) -> Result<Vec<Distro>, String>` (registry `HKCU\...\Lxss` via PowerShell)
  - `wsl::docker_data_vhd(env: &Env) -> PathBuf` (`%LOCALAPPDATA%\Docker\wsl\disk\docker_data.vhdx`)
  - `wsl::default_home(runner: &dyn CommandRunner) -> Option<PathBuf>` → `\\wsl.localhost\<distro>\home\<user>`
  - `wsl::all()` with ids `wsl-caches` (items carry `meta["distro"]`, `meta["target"]`) and `wsl-compact` (admin, `run_last() == true`, `size_bytes = 0`, `meta["fileSize"]`)
- All in-distro commands use `wsl -d <distro> [-u root] -e sh -c <script>` (`-e` = no extra shell re-parsing). Scripts contain no double quotes.

- [ ] **Step 1: Write the failing tests and stubs**

`crates/cleaner-core/src/cleaners/wsl.rs`:
```rust
use crate::cleaner::{Cleaner, Ctx};
use crate::command::{CommandRunner, DEFAULT_TIMEOUT};
use crate::elevated::ElevatedAction;
use crate::env::Env;
use crate::model::{Availability, Category, CleanReport, Item, Risk};
use serde::Deserialize;
use std::path::PathBuf;
use std::time::Duration;

const LIST_DISTROS_PS: &str = r"ConvertTo-Json -Compress -InputObject @(Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Lxss' -ErrorAction SilentlyContinue | ForEach-Object { Get-ItemProperty $_.PSPath } | Select-Object DistributionName,BasePath,VhdFileName)";

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Distro {
    #[serde(rename = "DistributionName")]
    pub name: String,
    #[serde(rename = "BasePath")]
    pub base_path: String,
    #[serde(rename = "VhdFileName", default)]
    pub vhd_file_name: Option<String>,
}

impl Distro {
    pub fn vhd_path(&self) -> PathBuf {
        let base = self.base_path.strip_prefix(r"\\?\").unwrap_or(&self.base_path);
        PathBuf::from(base).join(self.vhd_file_name.as_deref().unwrap_or("ext4.vhdx"))
    }
    pub fn is_docker(&self) -> bool {
        self.name.starts_with("docker-desktop")
    }
}

pub fn list_distros(ctx: &Ctx) -> Result<Vec<Distro>, String> {
    unimplemented!()
}

pub fn docker_data_vhd(env: &Env) -> PathBuf {
    env.local_app_data.join("Docker").join("wsl").join("disk").join("docker_data.vhdx")
}

pub fn default_home(runner: &dyn CommandRunner) -> Option<PathBuf> {
    unimplemented!()
}

struct Target {
    key: &'static str,
    label: &'static str,
    path: &'static str,
    risk: Risk,
    as_root: bool,
    clean: &'static str,
}

const TARGETS: &[Target] = &[
    Target { key: "npm", label: "npm cache", path: "$HOME/.npm/_cacache", risk: Risk::Safe, as_root: false, clean: "rm -rf $HOME/.npm/_cacache" },
    Target { key: "cargo-cache", label: "Cargo registry cache", path: "$HOME/.cargo/registry/cache", risk: Risk::Safe, as_root: false, clean: "rm -rf $HOME/.cargo/registry/cache" },
    Target { key: "cargo-src", label: "Cargo registry sources", path: "$HOME/.cargo/registry/src", risk: Risk::Safe, as_root: false, clean: "rm -rf $HOME/.cargo/registry/src" },
    Target { key: "cache", label: "~/.cache (application caches)", path: "$HOME/.cache", risk: Risk::Review, as_root: false, clean: "rm -rf $HOME/.cache" },
    Target { key: "apt", label: "apt package downloads", path: "/var/cache/apt/archives", risk: Risk::Review, as_root: true, clean: "apt-get clean" },
];

fn tmp_find(ctx: &Ctx) -> String {
    format!("find /tmp -mindepth 1 -maxdepth 1 -mmin +{}", ctx.settings.temp_min_age_hours * 60)
}

fn wsl_args<'a>(distro: &'a str, as_root: bool, script: &'a str) -> Vec<&'a str> {
    let mut args = vec!["-d", distro];
    if as_root {
        args.extend(["-u", "root"]);
    }
    args.extend(["-e", "sh", "-c", script]);
    args
}

fn user_distros(ctx: &Ctx) -> Result<Vec<Distro>, String> {
    Ok(list_distros(ctx)?.into_iter().filter(|d| !d.is_docker()).collect())
}

pub struct WslCachesCleaner;
pub struct WslCompactCleaner;

impl Cleaner for WslCachesCleaner {
    fn id(&self) -> &'static str {
        "wsl-caches"
    }
    fn name(&self) -> &'static str {
        "Caches inside WSL distros"
    }
    fn category(&self) -> Category {
        Category::Wsl
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        if !ctx.runner.exists("wsl") {
            return Availability::NotInstalled;
        }
        match user_distros(ctx) {
            Ok(d) if !d.is_empty() => Availability::Available,
            Ok(_) => Availability::NotInstalled,
            Err(e) => Availability::Unavailable(e),
        }
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        unimplemented!()
    }
    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        unimplemented!()
    }
}

impl Cleaner for WslCompactCleaner {
    fn id(&self) -> &'static str {
        "wsl-compact"
    }
    fn name(&self) -> &'static str {
        "Shrink WSL & Docker virtual disks"
    }
    fn category(&self) -> Category {
        Category::Wsl
    }
    fn warning(&self) -> Option<&'static str> {
        Some("Shuts down all WSL distros and Docker Desktop's engine, then compacts their virtual disks. This can take several minutes and Docker Desktop may need restarting.")
    }
    fn run_last(&self) -> bool {
        true
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        if ctx.runner.exists("wsl") {
            Availability::Available
        } else {
            Availability::NotInstalled
        }
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        unimplemented!()
    }
    fn clean(&self, _ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut r = CleanReport::new(self.id());
        r.skipped = items.len();
        r.errors.push("requires administrator permission".into());
        r
    }
    fn elevated_actions(&self, _ctx: &Ctx, items: &[Item]) -> Vec<ElevatedAction> {
        unimplemented!()
    }
}

pub fn all() -> Vec<Box<dyn Cleaner>> {
    vec![Box::new(WslCachesCleaner), Box::new(WslCompactCleaner)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ctx, materialize, write_file, FakeRunner};
    use std::path::Path;
    use std::sync::Arc;

    const LXSS: &str = r#"[{"DistributionName":"Ubuntu","BasePath":"C:\\Users\\me\\AppData\\Local\\Packages\\Ubuntu\\LocalState","VhdFileName":"ext4.vhdx"},{"DistributionName":"docker-desktop","BasePath":"\\\\?\\C:\\Users\\me\\AppData\\Local\\Docker\\wsl\\main","VhdFileName":"ext4.vhdx"}]"#;

    fn base_runner() -> FakeRunner {
        FakeRunner::new().installed(&["wsl", "powershell"]).on("Lxss", 0, LXSS)
    }

    fn env() -> Env {
        Env::rooted(Path::new("/x"))
    }

    #[test]
    fn parses_distros_and_strips_verbatim_prefix() {
        let c = ctx(env(), base_runner());
        let d = list_distros(&c).unwrap();
        assert_eq!(d.len(), 2);
        assert!(!d[0].is_docker() && d[1].is_docker());
        assert_eq!(d[1].vhd_path(), PathBuf::from(r"C:\Users\me\AppData\Local\Docker\wsl\main").join("ext4.vhdx"));
    }

    #[test]
    fn empty_output_means_no_distros() {
        let r = FakeRunner::new().installed(&["powershell"]).on("Lxss", 0, "");
        assert!(list_distros(&ctx(env(), r)).unwrap().is_empty());
    }

    #[test]
    fn default_home_builds_unc_path() {
        let r = FakeRunner::new().installed(&["wsl"]).on("WSL_DISTRO_NAME", 0, "Ubuntu:/home/bograh\n");
        assert_eq!(default_home(&r), Some(PathBuf::from(r"\\wsl.localhost\Ubuntu\home\bograh")));
        let bad = FakeRunner::new().installed(&["wsl"]).on("WSL_DISTRO_NAME", 1, "");
        assert_eq!(default_home(&bad), None);
    }

    #[test]
    fn scans_caches_per_user_distro() {
        let r = base_runner()
            .on("-d Ubuntu -e sh -c du -sb", 1, "1000\t/home/me/.npm/_cacache\n500\t/home/me/.cache\n300\t/var/cache/apt/archives\n")
            .on("-d Ubuntu -e sh -c find /tmp", 0, "10\t/tmp/a\n20\t/tmp/b\n");
        let items = WslCachesCleaner.scan(&ctx(env(), r)).unwrap();
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["wsl-caches:Ubuntu:npm", "wsl-caches:Ubuntu:cache", "wsl-caches:Ubuntu:apt", "wsl-caches:Ubuntu:tmp"]);
        assert_eq!(items[0].size_bytes, 1000);
        assert_eq!(items[3].size_bytes, 30);
        assert_eq!(items[2].risk, Risk::Review);
        assert_eq!(items[0].meta("distro"), Some("Ubuntu"));
    }

    #[test]
    fn clean_runs_target_commands_with_root_where_needed() {
        let r = Arc::new(
            base_runner()
                .on("du -sb", 0, "1000\t/home/me/.npm/_cacache\n300\t/var/cache/apt/archives\n")
                .on("find /tmp", 0, "5\t/tmp/a\n"),
        );
        let c = ctx(env(), r.clone());
        let items = WslCachesCleaner.scan(&c).unwrap();
        let report = WslCachesCleaner.clean(&c, &items);
        assert_eq!(report.bytes_freed, 1305);
        let calls = r.calls();
        assert!(calls.contains(&"wsl -d Ubuntu -e sh -c rm -rf $HOME/.npm/_cacache".to_string()));
        assert!(calls.contains(&"wsl -d Ubuntu -u root -e sh -c apt-get clean".to_string()));
        assert!(calls.contains(&"wsl -d Ubuntu -u root -e sh -c find /tmp -mindepth 1 -maxdepth 1 -mmin +1440 -exec rm -rf {} +".to_string()));
    }

    #[test]
    fn compact_lists_existing_vhds_including_docker_data() {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&std::fs::canonicalize(d.path()).unwrap());
        let distro_dir = env.local_app_data.join("Packages/Ubuntu/LocalState");
        write_file(&distro_dir.join("ext4.vhdx"), 2048);
        write_file(&docker_data_vhd(&env), 4096);
        let lxss = format!(r#"[{{"DistributionName":"Ubuntu","BasePath":"{}","VhdFileName":"ext4.vhdx"}}]"#, distro_dir.display());
        let r = FakeRunner::new().installed(&["wsl", "powershell"]).on("Lxss", 0, &lxss);
        let c = ctx(env.clone(), r);
        let items = WslCompactCleaner.scan(&c).unwrap();
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|i| i.requires_admin && i.size_bytes == 0));
        assert_eq!(items[0].meta("fileSize"), Some("2048"));
        let actions = WslCompactCleaner.elevated_actions(&c, &items);
        assert_eq!(actions[1], ElevatedAction::CompactVhd { path: docker_data_vhd(&env) });
    }
}
```
Add `pub mod wsl;` to `cleaners/mod.rs`.

- [ ] **Step 2: Run tests — fail**

Run: `cargo test -p cleaner-core wsl`
Expected: FAIL (not implemented).

- [ ] **Step 3: Implement**

```rust
pub fn list_distros(ctx: &Ctx) -> Result<Vec<Distro>, String> {
    let out = ctx.powershell_cached(LIST_DISTROS_PS).map_err(|e| e.to_string())?;
    let text = out.stdout.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(text).map_err(|e| format!("could not read WSL distro list: {e}"))
}

pub fn default_home(runner: &dyn CommandRunner) -> Option<PathBuf> {
    let out = runner.run("wsl", &["-e", "sh", "-c", "echo $WSL_DISTRO_NAME:$HOME"], Duration::from_secs(60)).ok()?;
    if !out.success() {
        return None;
    }
    let (distro, home) = out.stdout.trim().split_once(':')?;
    if distro.is_empty() || !home.starts_with('/') {
        return None;
    }
    Some(PathBuf::from(format!(r"\\wsl.localhost\{distro}{}", home.replace('/', r"\"))))
}
```
WslCachesCleaner:
```rust
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        let du_script = format!("du -sb {} 2>/dev/null", TARGETS.iter().map(|t| t.path).collect::<Vec<_>>().join(" "));
        let tmp_script = format!("{} -exec du -sb {{}} + 2>/dev/null", tmp_find(ctx));
        let mut items = Vec::new();
        for distro in user_distros(ctx)? {
            let name = distro.name.as_str();
            // du exits non-zero when some paths are missing; its stdout is still valid.
            let du = ctx.run_cached("wsl", &wsl_args(name, false, &du_script)).map_err(|e| e.to_string())?;
            let lines: Vec<(u64, &str)> = du
                .stdout
                .lines()
                .filter_map(|l| l.split_once('\t'))
                .filter_map(|(size, path)| Some((size.trim().parse().ok()?, path.trim())))
                .collect();
            for t in TARGETS {
                let suffix = t.path.trim_start_matches("$HOME");
                let Some((size, _)) = lines.iter().find(|(_, p)| p.ends_with(suffix)) else { continue };
                if *size == 0 {
                    continue;
                }
                items.push(
                    Item::new(self.id(), &format!("{name}:{}", t.key), format!("{name} — {}", t.label), *size, t.risk)
                        .with_meta("distro", name)
                        .with_meta("target", t.key),
                );
            }
            let tmp = ctx.run_cached("wsl", &wsl_args(name, false, &tmp_script)).map_err(|e| e.to_string())?;
            let tmp_size: u64 = tmp.stdout.lines().filter_map(|l| l.split('\t').next()?.trim().parse::<u64>().ok()).sum();
            if tmp_size > 0 {
                let label = format!("{name} — /tmp entries older than {}h", ctx.settings.temp_min_age_hours);
                items.push(
                    Item::new(self.id(), &format!("{name}:tmp"), label, tmp_size, Risk::Safe)
                        .with_meta("distro", name)
                        .with_meta("target", "tmp"),
                );
            }
        }
        Ok(items)
    }

    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut report = CleanReport::new(self.id());
        let tmp_clean = format!("{} -exec rm -rf {{}} +", tmp_find(ctx));
        for item in items {
            let (Some(distro), Some(target)) = (item.meta("distro"), item.meta("target")) else { continue };
            let (script, as_root) = match TARGETS.iter().find(|t| t.key == target) {
                Some(t) => (t.clean, t.as_root),
                None if target == "tmp" => (tmp_clean.as_str(), true),
                None => continue,
            };
            match ctx.run_destructive("wsl", &wsl_args(distro, as_root, script), DEFAULT_TIMEOUT) {
                Ok(out) if out.success() => {
                    report.bytes_freed += item.size_bytes;
                    report.items_cleaned += 1;
                }
                Ok(out) => {
                    report.skipped += 1;
                    report.errors.push(format!("{}: {}", item.label, out.stderr.trim()));
                }
                Err(e) => {
                    report.skipped += 1;
                    report.errors.push(format!("{}: {e}", item.label));
                }
            }
        }
        report
    }
```
WslCompactCleaner:
```rust
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        let mut disks: Vec<(String, PathBuf)> = list_distros(ctx)?.into_iter().map(|d| (d.name.clone(), d.vhd_path())).collect();
        disks.push(("Docker Desktop data".to_string(), docker_data_vhd(&ctx.env)));
        Ok(disks
            .into_iter()
            .filter_map(|(name, path)| {
                let size = std::fs::metadata(&path).ok()?.len();
                let label = format!("{name} virtual disk ({:.1} GB on disk)", size as f64 / 1e9);
                Some(
                    Item::new(self.id(), &path.to_string_lossy(), label, 0, Risk::Review)
                        .with_path(&path)
                        .with_meta("fileSize", size.to_string())
                        .admin(),
                )
            })
            .collect())
    }
```
```rust
    fn elevated_actions(&self, _ctx: &Ctx, items: &[Item]) -> Vec<ElevatedAction> {
        items.iter().filter_map(|i| i.path.clone()).map(|path| ElevatedAction::CompactVhd { path }).collect()
    }
```

- [ ] **Step 4: Run tests — pass**

Run: `cargo test -p cleaner-core wsl`
Expected: PASS (6 tests).

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "feat(core): add WSL cache and virtual disk cleaners"
```

### Task 12: Elevated action execution and the helper exe

**Files:**
- Modify: `crates/cleaner-core/src/elevated.rs` (add `validate_vhd`, `diskpart_script`, `execute`), `Cargo.toml` (workspace members)
- Create: `crates/helper/Cargo.toml`, `crates/helper/src/main.rs`

**Interfaces:**
- Consumes: `Safety`, `safe_remove`, `fsutil::{entries_older_than, now_ms}`, `CommandRunner`, `RealRunner`, `Env::from_process`
- Produces:
  - `elevated::VHD_ALLOWED_NAMES: &[&str]` = `["ext4.vhdx", "docker_data.vhdx"]`
  - `elevated::validate_vhd(path: &Path) -> Result<(), String>`
  - `elevated::diskpart_script(path: &Path) -> String`
  - `elevated::execute(req: &ActionRequest, env: &Env, runner: &dyn CommandRunner, dry_run: bool) -> ActionResult`
  - Binary `cleanpc-helper.exe <actions.json> <results.json>`: reads an `ActionFile`, writes `Vec<ActionResult>` JSON. Exit 0 on success, 1 if the action file is unreadable (it still writes a results file with one error entry, `cleanerId: "helper"`).
- Deviation from spec §3 (noted): vhdx paths are resolved by the non-elevated app (the elevated user's HKCU may differ) and passed in; the helper only accepts files named `ext4.vhdx`/`docker_data.vhdx` that exist.

- [ ] **Step 1: Write the failing execute tests**

Append to `crates/cleaner-core/src/elevated.rs` (imports at top of file, functions above the test module, tests inside it):
```rust
use crate::command::CommandRunner;
use crate::fsutil::{entries_older_than, now_ms};
use crate::safety::{safe_remove, Safety};
use std::path::Path;
use std::time::Duration;

pub const VHD_ALLOWED_NAMES: &[&str] = &["ext4.vhdx", "docker_data.vhdx"];

pub fn validate_vhd(path: &Path) -> Result<(), String> {
    unimplemented!()
}

pub fn diskpart_script(path: &Path) -> String {
    format!("select vdisk file=\"{}\"\r\nattach vdisk readonly\r\ncompact vdisk\r\ndetach vdisk\r\nexit\r\n", path.display())
}

pub fn execute(req: &ActionRequest, env: &Env, runner: &dyn CommandRunner, dry_run: bool) -> ActionResult {
    unimplemented!()
}
```
Tests (add inside the existing `mod tests`):
```rust
    use crate::fsutil::now_ms;
    use crate::testing::{materialize, write_file, FakeRunner};
    use filetime::{set_file_mtime, FileTime};

    fn req(action: ElevatedAction) -> ActionRequest {
        ActionRequest { cleaner_id: "c".into(), action }
    }

    fn setup() -> (tempfile::TempDir, Env) {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&std::fs::canonicalize(d.path()).unwrap());
        (d, env)
    }

    #[test]
    fn cleans_old_windows_temp_entries() {
        let (_d, env) = setup();
        let wt = windows_temp(&env);
        write_file(&wt.join("old.log"), 40);
        set_file_mtime(wt.join("old.log"), FileTime::from_unix_time(now_ms() / 1000 - 3 * 86400, 0)).unwrap();
        write_file(&wt.join("new.log"), 5);
        let r = execute(&req(ElevatedAction::CleanWindowsTemp { min_age_hours: 24 }), &env, &FakeRunner::new(), false);
        assert_eq!(r.bytes_freed, 40);
        assert!(wt.join("new.log").exists());
    }

    #[test]
    fn cleans_wer_and_keeps_dirs() {
        let (_d, env) = setup();
        write_file(&wer_dirs(&env)[1].join("q1/Report.wer"), 25);
        let r = execute(&req(ElevatedAction::CleanCrashDumps), &env, &FakeRunner::new(), false);
        assert_eq!(r.bytes_freed, 25);
        assert!(wer_dirs(&env)[1].exists());
    }

    #[test]
    fn windows_update_stops_and_restarts_service() {
        let (_d, env) = setup();
        write_file(&wu_download(&env).join("x/a.cab"), 60);
        let runner = FakeRunner::new().installed(&["net"]);
        let r = execute(&req(ElevatedAction::CleanWindowsUpdateCache), &env, &runner, false);
        assert_eq!(r.bytes_freed, 60);
        assert_eq!(runner.calls(), vec!["net stop wuauserv", "net start wuauserv"]);
        assert!(r.errors.is_empty());
    }

    #[test]
    fn compact_rejects_unexpected_files_without_running_anything() {
        let (_d, env) = setup();
        let evil = env.user_profile.join("important.vhdx");
        write_file(&evil, 10);
        let runner = FakeRunner::new().installed(&["wsl", "diskpart"]);
        let r = execute(&req(ElevatedAction::CompactVhd { path: evil }), &env, &runner, false);
        assert_eq!(r.errors.len(), 1);
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn compact_shuts_down_wsl_then_runs_diskpart() {
        let (_d, env) = setup();
        let disk = env.local_app_data.join("Packages/Ubuntu/LocalState/ext4.vhdx");
        write_file(&disk, 10);
        let runner = FakeRunner::new().installed(&["wsl", "diskpart"]);
        let r = execute(&req(ElevatedAction::CompactVhd { path: disk }), &env, &runner, false);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let calls = runner.calls();
        assert_eq!(calls[0], "wsl --shutdown");
        assert!(calls[1].starts_with("diskpart /s "));
    }

    #[test]
    fn dry_run_runs_no_commands_and_deletes_nothing() {
        let (_d, env) = setup();
        write_file(&wu_download(&env).join("a.cab"), 60);
        let runner = FakeRunner::new().installed(&["net"]);
        let r = execute(&req(ElevatedAction::CleanWindowsUpdateCache), &env, &runner, true);
        assert_eq!(r.bytes_freed, 60);
        assert!(runner.calls().is_empty());
        assert!(wu_download(&env).join("a.cab").exists());
    }

    #[test]
    fn diskpart_script_is_quoted() {
        let s = diskpart_script(Path::new(r"C:\Users\A B\ext4.vhdx"));
        assert!(s.starts_with("select vdisk file=\"C:\\Users\\A B\\ext4.vhdx\"\r\n"));
        assert!(s.contains("compact vdisk"));
    }
```

- [ ] **Step 2: Run tests — fail**

Run: `cargo test -p cleaner-core elevated`
Expected: new tests FAIL (not implemented); the two serialization tests still PASS.

- [ ] **Step 3: Implement**

```rust
pub fn validate_vhd(path: &Path) -> Result<(), String> {
    let name = path.file_name().and_then(|n| n.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if !VHD_ALLOWED_NAMES.contains(&name.as_str()) {
        return Err(format!("refusing to compact {}: not a WSL or Docker disk", path.display()));
    }
    if !path.is_file() {
        return Err(format!("{} does not exist", path.display()));
    }
    Ok(())
}

fn children(dir: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default()
}

fn remove_into(safety: &Safety, path: &Path, root: &Path, dry_run: bool, result: &mut ActionResult) {
    match safe_remove(safety, path, root, dry_run) {
        Ok(s) => {
            result.bytes_freed += s.bytes_freed;
            result.skipped += s.skipped;
            if let Some(e) = s.first_error {
                result.errors.push(e);
            }
        }
        Err(e) => {
            result.skipped += 1;
            result.errors.push(e.to_string());
        }
    }
}

pub fn execute(req: &ActionRequest, env: &Env, runner: &dyn CommandRunner, dry_run: bool) -> ActionResult {
    let safety = Safety::new(env, &[]);
    let mut result = ActionResult { cleaner_id: req.cleaner_id.clone(), ..Default::default() };
    let service_timeout = Duration::from_secs(120);
    match &req.action {
        ElevatedAction::CleanWindowsTemp { min_age_hours } => {
            let root = windows_temp(env);
            for p in entries_older_than(&root, Duration::from_secs(min_age_hours * 3600)) {
                remove_into(&safety, &p, &root, dry_run, &mut result);
            }
        }
        ElevatedAction::CleanCrashDumps => {
            for root in wer_dirs(env) {
                for p in children(&root) {
                    remove_into(&safety, &p, &root, dry_run, &mut result);
                }
            }
        }
        ElevatedAction::CleanWindowsUpdateCache => {
            let root = wu_download(env);
            if !dry_run {
                let _ = runner.run("net", &["stop", "wuauserv"], service_timeout); // fails harmlessly if already stopped
            }
            for p in children(&root) {
                remove_into(&safety, &p, &root, dry_run, &mut result);
            }
            if !dry_run {
                match runner.run("net", &["start", "wuauserv"], service_timeout) {
                    Ok(o) if o.success() => {}
                    Ok(o) => result.errors.push(format!("could not restart Windows Update: {}{}", o.stdout.trim(), o.stderr.trim())),
                    Err(e) => result.errors.push(format!("could not restart Windows Update: {e}")),
                }
            }
        }
        ElevatedAction::CompactVhd { path } => {
            if let Err(e) = validate_vhd(path) {
                result.skipped = 1;
                result.errors.push(e);
                return result;
            }
            if dry_run {
                return result;
            }
            let before = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            match runner.run("wsl", &["--shutdown"], service_timeout) {
                Ok(o) if o.success() => {}
                Ok(o) => {
                    result.errors.push(format!("wsl --shutdown failed: {}", o.stderr.trim()));
                    return result;
                }
                Err(e) => {
                    result.errors.push(e.to_string());
                    return result;
                }
            }
            let script = std::env::temp_dir().join(format!("clean-my-pc-diskpart-{}.txt", now_ms()));
            if let Err(e) = std::fs::write(&script, diskpart_script(path)) {
                result.errors.push(format!("could not write diskpart script: {e}"));
                return result;
            }
            let script_arg = script.to_string_lossy().into_owned();
            match runner.run("diskpart", &["/s", &script_arg], Duration::from_secs(3600)) {
                Ok(o) if o.success() => {}
                Ok(o) => result.errors.push(format!("diskpart failed: {}", o.stdout.trim())),
                Err(e) => result.errors.push(e.to_string()),
            }
            let _ = std::fs::remove_file(&script);
            let after = std::fs::metadata(path).map(|m| m.len()).unwrap_or(before);
            result.bytes_freed = before.saturating_sub(after);
        }
    }
    result
}
```

- [ ] **Step 4: Run tests — pass**

Run: `cargo test -p cleaner-core elevated`
Expected: PASS (9 tests).

- [ ] **Step 5: Create the helper crate with a failing test**

In `Cargo.toml` set:
```toml
members = ["crates/cleaner-core", "crates/helper", "src-tauri"]
```

`crates/helper/Cargo.toml`:
```toml
[package]
name = "cleanpc-helper"
version.workspace = true
edition.workspace = true

[[bin]]
name = "cleanpc-helper"
path = "src/main.rs"

[dependencies]
cleaner-core = { path = "../cleaner-core" }
serde_json.workspace = true

[dev-dependencies]
tempfile.workspace = true
```

`crates/helper/src/main.rs`:
```rust
//! Elevated helper. Launched by Clean My PC via UAC with: cleanpc-helper.exe <actions.json> <results.json>
#![cfg_attr(windows, windows_subsystem = "windows")]

use cleaner_core::command::{CommandRunner, RealRunner};
use cleaner_core::elevated::{execute, ActionFile, ActionResult};
use cleaner_core::env::Env;
use std::path::Path;

fn run_with(input: &Path, output: &Path, env: &Env, runner: &dyn CommandRunner) -> Result<(), String> {
    unimplemented!()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: cleanpc-helper <actions.json> <results.json>");
        std::process::exit(2);
    }
    let code = match run_with(Path::new(&args[1]), Path::new(&args[2]), &Env::from_process(), &RealRunner) {
        Ok(()) => 0,
        Err(_) => 1,
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;
    use cleaner_core::elevated::{ActionRequest, ElevatedAction};
    use cleaner_core::testing::{materialize, FakeRunner};

    #[test]
    fn executes_actions_and_writes_results() {
        let d = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(d.path()).unwrap();
        let env = materialize(&root.join("env"));
        let input = root.join("actions.json");
        let output = root.join("results.json");
        let file = ActionFile {
            dry_run: true,
            requests: vec![
                ActionRequest { cleaner_id: "windows-temp".into(), action: ElevatedAction::CleanWindowsTemp { min_age_hours: 24 } },
                ActionRequest { cleaner_id: "wsl-compact".into(), action: ElevatedAction::CompactVhd { path: root.join("nope.vhdx") } },
            ],
        };
        std::fs::write(&input, serde_json::to_string(&file).unwrap()).unwrap();
        run_with(&input, &output, &env, &FakeRunner::new()).unwrap();
        let results: Vec<ActionResult> = serde_json::from_str(&std::fs::read_to_string(&output).unwrap()).unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].cleaner_id, "windows-temp");
        assert_eq!(results[1].errors.len(), 1);
    }

    #[test]
    fn bad_action_file_writes_error_result() {
        let d = tempfile::tempdir().unwrap();
        let input = d.path().join("actions.json");
        let output = d.path().join("results.json");
        std::fs::write(&input, r#"{"dryRun":false,"requests":[{"cleanerId":"x","action":{"kind":"formatC"}}]}"#).unwrap();
        let env = Env::rooted(d.path());
        assert!(run_with(&input, &output, &env, &FakeRunner::new()).is_err());
        let results: Vec<ActionResult> = serde_json::from_str(&std::fs::read_to_string(&output).unwrap()).unwrap();
        assert_eq!(results[0].cleaner_id, "helper");
    }
}
```

- [ ] **Step 6: Run helper tests — fail**

Run: `cargo test -p cleanpc-helper`
Expected: FAIL (not implemented).

- [ ] **Step 7: Implement run_with**

```rust
fn run_with(input: &Path, output: &Path, env: &Env, runner: &dyn CommandRunner) -> Result<(), String> {
    let parsed: Result<ActionFile, String> = std::fs::read_to_string(input)
        .map_err(|e| e.to_string())
        .and_then(|text| serde_json::from_str(&text).map_err(|e| e.to_string()));
    let (results, outcome) = match parsed {
        Ok(file) => (file.requests.iter().map(|r| execute(r, env, runner, file.dry_run)).collect::<Vec<_>>(), Ok(())),
        Err(e) => (
            vec![ActionResult { cleaner_id: "helper".into(), errors: vec![format!("invalid action file: {e}")], ..Default::default() }],
            Err(e),
        ),
    };
    let json = serde_json::to_string(&results).map_err(|e| e.to_string())?;
    std::fs::write(output, json).map_err(|e| e.to_string())?;
    outcome
}
```

- [ ] **Step 8: Run tests — pass**

Run: `cargo test -p cleaner-core -p cleanpc-helper`
Expected: PASS.

- [ ] **Step 9: Commit**

```bash
git add -A
git commit -m "feat: add elevated action execution and cleanpc-helper binary"
```

### Task 13: Engine — registry, parallel scan, clean orchestration, log

**Files:**
- Create: `crates/cleaner-core/src/engine.rs`
- Modify: `crates/cleaner-core/src/lib.rs` (add `pub mod engine;`)

**Interfaces:**
- Consumes: all `cleaners::*::all()`, `Cleaner`, `Ctx`, `ActionFile`, `ActionRequest`, `ActionResult`, `fsutil::now_ms`
- Produces:
  - `engine::registry() -> Vec<Box<dyn Cleaner>>` (23 cleaners, registry order = display order)
  - `engine::CleanerScan { info: CleanerInfo, availability: Availability, items: Vec<Item>, error: Option<String> }`
  - `engine::ScanEvent` = `{"type":"started","cleanerId"}` | `{"type":"finished","scan":CleanerScan}`
  - `engine::CleanEvent` = `{"type":"started","cleanerId"}` | `{"type":"elevating","count"}` | `{"type":"finished","report":CleanReport}`
  - `engine::CleanSummary { reports: Vec<CleanReport>, total_freed: u64, dry_run: bool, log_path: Option<PathBuf>, finished_at_ms: i64 }` (Serialize + Deserialize)
  - `trait Elevator: Send + Sync { fn run(&self, file: &ActionFile) -> Result<Vec<ActionResult>, String>; }`
  - `engine::scan_all(cleaners: &[Box<dyn Cleaner>], ctx: &Ctx, cancel: &AtomicBool, on_event: &(dyn Fn(ScanEvent) + Sync)) -> Vec<CleanerScan>`
  - `engine::clean_selected(cleaners: &[Box<dyn Cleaner>], ctx: &Ctx, selected: &[Item], elevator: &dyn Elevator, log_dir: Option<&Path>, on_event: &dyn Fn(CleanEvent)) -> CleanSummary`
- Ordering guarantees: in-process cleans run in registry order with `run_last()` cleaners after; then **one** elevator call with non-last admin actions first and `run_last()` actions at the end (so vhdx compaction follows WSL/Docker cleanup).

- [ ] **Step 1: Write the failing tests and stubs**

`crates/cleaner-core/src/engine.rs`:
```rust
use crate::cleaner::{Cleaner, Ctx};
use crate::cleaners::{command_cache, docker, path_cache, stale_projects, windows_junk, wsl};
use crate::elevated::{ActionFile, ActionRequest, ActionResult};
use crate::fsutil::now_ms;
use crate::model::{Availability, CleanReport, CleanerInfo, Item};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub fn registry() -> Vec<Box<dyn Cleaner>> {
    let mut all = Vec::new();
    all.extend(path_cache::all());
    all.extend(command_cache::all());
    all.extend(docker::all());
    all.extend(stale_projects::all());
    all.extend(windows_junk::all());
    all.extend(wsl::all());
    all
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanerScan {
    pub info: CleanerInfo,
    pub availability: Availability,
    pub items: Vec<Item>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ScanEvent {
    Started { cleaner_id: String },
    Finished { scan: CleanerScan },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CleanEvent {
    Started { cleaner_id: String },
    Elevating { count: usize },
    Finished { report: CleanReport },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanSummary {
    pub reports: Vec<CleanReport>,
    pub total_freed: u64,
    pub dry_run: bool,
    pub log_path: Option<PathBuf>,
    pub finished_at_ms: i64,
}

pub trait Elevator: Send + Sync {
    fn run(&self, file: &ActionFile) -> Result<Vec<ActionResult>, String>;
}

pub fn scan_all(cleaners: &[Box<dyn Cleaner>], ctx: &Ctx, cancel: &AtomicBool, on_event: &(dyn Fn(ScanEvent) + Sync)) -> Vec<CleanerScan> {
    unimplemented!()
}

pub fn clean_selected(
    cleaners: &[Box<dyn Cleaner>],
    ctx: &Ctx,
    selected: &[Item],
    elevator: &dyn Elevator,
    log_dir: Option<&Path>,
    on_event: &dyn Fn(CleanEvent),
) -> CleanSummary {
    unimplemented!()
}

fn write_log(dir: &Path, notes: &[String], reports: &[CleanReport], dry_run: bool) -> Option<PathBuf> {
    unimplemented!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elevated::ElevatedAction;
    use crate::env::Env;
    use crate::model::{Category, Risk};
    use crate::settings::Settings;
    use crate::testing::{ctx, ctx_with, FakeRunner};
    use std::collections::HashSet;
    use std::sync::Mutex;

    struct FakeCleaner {
        id: &'static str,
        items: Vec<Item>,
        available: bool,
        panic_scan: bool,
        panic_clean: bool,
        last: bool,
        cleaned: Mutex<Vec<String>>,
    }

    impl FakeCleaner {
        fn new(id: &'static str, n: usize) -> Self {
            let items = (0..n).map(|i| Item::new(id, &i.to_string(), format!("{id} {i}"), 10, Risk::Safe)).collect();
            FakeCleaner { id, items, available: true, panic_scan: false, panic_clean: false, last: false, cleaned: Mutex::new(vec![]) }
        }
        fn admin(mut self) -> Self {
            self.items = self.items.into_iter().map(Item::admin).collect();
            self
        }
    }

    impl Cleaner for FakeCleaner {
        fn id(&self) -> &'static str {
            self.id
        }
        fn name(&self) -> &'static str {
            self.id
        }
        fn category(&self) -> Category {
            Category::DevCaches
        }
        fn detect(&self, _ctx: &Ctx) -> Availability {
            if self.available { Availability::Available } else { Availability::NotInstalled }
        }
        fn scan(&self, _ctx: &Ctx) -> Result<Vec<Item>, String> {
            if self.panic_scan {
                panic!("boom");
            }
            Ok(self.items.clone())
        }
        fn clean(&self, _ctx: &Ctx, items: &[Item]) -> CleanReport {
            if self.panic_clean {
                panic!("boom");
            }
            self.cleaned.lock().unwrap().extend(items.iter().map(|i| i.id.clone()));
            CleanReport { cleaner_id: self.id.into(), bytes_freed: items.iter().map(|i| i.size_bytes).sum(), items_cleaned: items.len(), ..Default::default() }
        }
        fn elevated_actions(&self, _ctx: &Ctx, items: &[Item]) -> Vec<ElevatedAction> {
            items.iter().map(|_| if self.last { ElevatedAction::CompactVhd { path: "x.vhdx".into() } } else { ElevatedAction::CleanCrashDumps }).collect()
        }
        fn run_last(&self) -> bool {
            self.last
        }
    }

    struct FakeElevator {
        result: Result<(), String>,
        seen: Mutex<Vec<ActionFile>>,
    }

    impl Elevator for FakeElevator {
        fn run(&self, file: &ActionFile) -> Result<Vec<ActionResult>, String> {
            self.seen.lock().unwrap().push(file.clone());
            self.result.clone()?;
            Ok(file.requests.iter().map(|r| ActionResult { cleaner_id: r.cleaner_id.clone(), bytes_freed: 100, ..Default::default() }).collect())
        }
    }

    fn elevator(ok: bool) -> FakeElevator {
        FakeElevator { result: if ok { Ok(()) } else { Err("declined".into()) }, seen: Mutex::new(vec![]) }
    }

    fn test_ctx() -> Ctx {
        ctx(Env::rooted(Path::new("/x")), FakeRunner::new())
    }

    fn boxed(v: Vec<FakeCleaner>) -> Vec<Box<dyn Cleaner>> {
        v.into_iter().map(|c| Box::new(c) as Box<dyn Cleaner>).collect()
    }

    #[test]
    fn registry_ids_are_unique() {
        let reg = registry();
        let ids: HashSet<&str> = reg.iter().map(|c| c.id()).collect();
        assert_eq!(ids.len(), reg.len());
        assert_eq!(reg.len(), 23);
    }

    #[test]
    fn scan_keeps_order_isolates_panics_and_skips_unavailable() {
        let mut unavailable = FakeCleaner::new("b", 1);
        unavailable.available = false;
        let mut crashing = FakeCleaner::new("c", 1);
        crashing.panic_scan = true;
        let cleaners = boxed(vec![FakeCleaner::new("a", 2), unavailable, crashing, FakeCleaner::new("d", 1)]);
        let events = Mutex::new(Vec::new());
        let scans = scan_all(&cleaners, &test_ctx(), &AtomicBool::new(false), &|e| events.lock().unwrap().push(e));
        let ids: Vec<&str> = scans.iter().map(|s| s.info.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c", "d"]);
        assert_eq!(scans[0].items.len(), 2);
        assert_eq!(scans[1].availability, Availability::NotInstalled);
        assert!(scans[1].items.is_empty());
        assert!(scans[2].error.is_some());
        assert_eq!(scans[3].items.len(), 1);
        assert_eq!(events.lock().unwrap().len(), 8);
    }

    #[test]
    fn scan_skips_disabled_cleaners() {
        let settings = Settings { disabled_cleaners: vec!["a".into()], ..Default::default() };
        let c = ctx_with(Env::rooted(Path::new("/x")), FakeRunner::new(), settings);
        let scans = scan_all(&boxed(vec![FakeCleaner::new("a", 1), FakeCleaner::new("b", 1)]), &c, &AtomicBool::new(false), &|_| {});
        assert_eq!(scans.len(), 1);
        assert_eq!(scans[0].info.id, "b");
    }

    #[test]
    fn clean_passes_only_selected_items_and_isolates_panics() {
        let mut crashing = FakeCleaner::new("b", 1);
        crashing.panic_clean = true;
        let cleaners = boxed(vec![FakeCleaner::new("a", 3), crashing]);
        let c = test_ctx();
        let scans = scan_all(&cleaners, &c, &AtomicBool::new(false), &|_| {});
        let selected = vec![scans[0].items[0].clone(), scans[0].items[2].clone(), scans[1].items[0].clone()];
        let summary = clean_selected(&cleaners, &c, &selected, &elevator(true), None, &|_| {});
        assert_eq!(summary.reports.len(), 2);
        assert_eq!(summary.reports[0].items_cleaned, 2);
        assert_eq!(summary.reports[1].errors.len(), 1);
        assert_eq!(summary.total_freed, 20);
    }

    #[test]
    fn admin_items_go_to_one_elevator_call_with_last_actions_at_the_end() {
        let mut compact = FakeCleaner::new("compact", 1).admin();
        compact.last = true;
        let cleaners = boxed(vec![compact, FakeCleaner::new("dumps", 1).admin(), FakeCleaner::new("plain", 1)]);
        let c = test_ctx();
        let scans = scan_all(&cleaners, &c, &AtomicBool::new(false), &|_| {});
        let selected: Vec<Item> = scans.iter().flat_map(|s| s.items.clone()).collect();
        let el = elevator(true);
        let summary = clean_selected(&cleaners, &c, &selected, &el, None, &|_| {});
        let seen = el.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let ids: Vec<&str> = seen[0].requests.iter().map(|r| r.cleaner_id.as_str()).collect();
        assert_eq!(ids, vec!["dumps", "compact"]);
        assert_eq!(summary.total_freed, 210);
    }

    #[test]
    fn declined_elevation_is_reported_per_cleaner() {
        let cleaners = boxed(vec![FakeCleaner::new("dumps", 2).admin()]);
        let c = test_ctx();
        let scans = scan_all(&cleaners, &c, &AtomicBool::new(false), &|_| {});
        let summary = clean_selected(&cleaners, &c, &scans[0].items, &elevator(false), None, &|_| {});
        assert_eq!(summary.reports.len(), 1);
        assert_eq!(summary.reports[0].skipped, 2);
        assert!(summary.reports[0].errors[0].contains("declined"));
    }

    #[test]
    fn writes_log_file() {
        let d = tempfile::tempdir().unwrap();
        let cleaners = boxed(vec![FakeCleaner::new("a", 1)]);
        let c = test_ctx();
        c.note("removed something");
        let scans = scan_all(&cleaners, &c, &AtomicBool::new(false), &|_| {});
        let summary = clean_selected(&cleaners, &c, &scans[0].items, &elevator(true), Some(d.path()), &|_| {});
        let log = std::fs::read_to_string(summary.log_path.unwrap()).unwrap();
        assert!(log.contains("removed something"));
        assert!(log.contains("a: freed 10 bytes"));
    }
}
```
Add `pub mod engine;` to `lib.rs`.

- [ ] **Step 2: Run tests — fail**

Run: `cargo test -p cleaner-core engine`
Expected: `registry_ids_are_unique` PASS; others FAIL (not implemented).

- [ ] **Step 3: Implement scan_all**

```rust
pub fn scan_all(cleaners: &[Box<dyn Cleaner>], ctx: &Ctx, cancel: &AtomicBool, on_event: &(dyn Fn(ScanEvent) + Sync)) -> Vec<CleanerScan> {
    cleaners
        .par_iter()
        .filter(|c| ctx.settings.is_enabled(c.id()))
        .map(|c| {
            let info = c.info();
            if cancel.load(Ordering::Relaxed) {
                return CleanerScan { info, availability: Availability::Unavailable("Scan cancelled".into()), items: vec![], error: None };
            }
            on_event(ScanEvent::Started { cleaner_id: info.id.clone() });
            let availability = catch_unwind(AssertUnwindSafe(|| c.detect(ctx)))
                .unwrap_or_else(|_| Availability::Unavailable("Detection crashed".into()));
            let (items, error) = if availability == Availability::Available {
                match catch_unwind(AssertUnwindSafe(|| c.scan(ctx))) {
                    Ok(Ok(items)) => (items, None),
                    Ok(Err(e)) => (vec![], Some(e)),
                    Err(_) => (vec![], Some("Scanner crashed unexpectedly".to_string())),
                }
            } else {
                (vec![], None)
            };
            let scan = CleanerScan { info, availability, items, error };
            on_event(ScanEvent::Finished { scan: scan.clone() });
            scan
        })
        .collect()
}
```

- [ ] **Step 4: Implement clean_selected and write_log**

```rust
fn merge(reports: &mut Vec<CleanReport>, cleaner_id: &str) -> &mut CleanReport {
    if let Some(i) = reports.iter().position(|r| r.cleaner_id == cleaner_id) {
        &mut reports[i]
    } else {
        reports.push(CleanReport::new(cleaner_id));
        reports.last_mut().unwrap()
    }
}

pub fn clean_selected(
    cleaners: &[Box<dyn Cleaner>],
    ctx: &Ctx,
    selected: &[Item],
    elevator: &dyn Elevator,
    log_dir: Option<&Path>,
    on_event: &dyn Fn(CleanEvent),
) -> CleanSummary {
    let mut by_cleaner: HashMap<&str, Vec<Item>> = HashMap::new();
    for item in selected {
        by_cleaner.entry(item.cleaner_id.as_str()).or_default().push(item.clone());
    }
    let ordered = cleaners.iter().filter(|c| !c.run_last()).chain(cleaners.iter().filter(|c| c.run_last()));

    let mut reports: Vec<CleanReport> = Vec::new();
    let mut elevated: Vec<ActionRequest> = Vec::new();
    let mut elevated_last: Vec<ActionRequest> = Vec::new();

    for cleaner in ordered {
        let Some(items) = by_cleaner.get(cleaner.id()) else { continue };
        let (admin, normal): (Vec<Item>, Vec<Item>) = items.iter().cloned().partition(|i| i.requires_admin);
        if !normal.is_empty() {
            on_event(CleanEvent::Started { cleaner_id: cleaner.id().to_string() });
            let report = catch_unwind(AssertUnwindSafe(|| cleaner.clean(ctx, &normal))).unwrap_or_else(|_| {
                let mut r = CleanReport::new(cleaner.id());
                r.skipped = normal.len();
                r.errors.push("Cleaner crashed unexpectedly".into());
                r
            });
            on_event(CleanEvent::Finished { report: report.clone() });
            reports.push(report);
        }
        if !admin.is_empty() {
            let target = if cleaner.run_last() { &mut elevated_last } else { &mut elevated };
            for action in cleaner.elevated_actions(ctx, &admin) {
                target.push(ActionRequest { cleaner_id: cleaner.id().to_string(), action });
            }
        }
    }

    elevated.extend(elevated_last);
    if !elevated.is_empty() {
        on_event(CleanEvent::Elevating { count: elevated.len() });
        for r in &elevated {
            ctx.note(format!("elevated request for {}: {:?}", r.cleaner_id, r.action));
        }
        let file = ActionFile { dry_run: ctx.dry_run, requests: elevated.clone() };
        match elevator.run(&file) {
            Ok(results) => {
                for res in results {
                    let report = merge(&mut reports, &res.cleaner_id);
                    report.bytes_freed += res.bytes_freed;
                    report.skipped += res.skipped;
                    if res.errors.is_empty() {
                        report.items_cleaned += 1;
                    }
                    report.errors.extend(res.errors);
                }
            }
            Err(e) => {
                for req in &elevated {
                    let report = merge(&mut reports, &req.cleaner_id);
                    report.skipped += 1;
                    if !report.errors.contains(&e) {
                        report.errors.push(e.clone());
                    }
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        for req in &elevated {
            if seen.insert(req.cleaner_id.clone()) {
                if let Some(r) = reports.iter().find(|r| r.cleaner_id == req.cleaner_id) {
                    on_event(CleanEvent::Finished { report: r.clone() });
                }
            }
        }
    }

    let notes = ctx.take_notes();
    let log_path = log_dir.and_then(|dir| write_log(dir, &notes, &reports, ctx.dry_run));
    CleanSummary {
        total_freed: reports.iter().map(|r| r.bytes_freed).sum(),
        reports,
        dry_run: ctx.dry_run,
        log_path,
        finished_at_ms: now_ms(),
    }
}

fn write_log(dir: &Path, notes: &[String], reports: &[CleanReport], dry_run: bool) -> Option<PathBuf> {
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join(format!("clean-{}.log", now_ms()));
    let mut f = std::fs::File::create(&path).ok()?;
    writeln!(f, "Clean My PC log{}", if dry_run { " (DRY RUN — nothing was deleted)" } else { "" }).ok()?;
    for line in notes {
        writeln!(f, "{line}").ok()?;
    }
    writeln!(f, "--- summary ---").ok()?;
    for r in reports {
        writeln!(f, "{}: freed {} bytes, cleaned {}, skipped {}", r.cleaner_id, r.bytes_freed, r.items_cleaned, r.skipped).ok()?;
        for e in &r.errors {
            writeln!(f, "  error: {e}").ok()?;
        }
    }
    Some(path)
}
```

- [ ] **Step 5: Run tests — pass**

Run: `cargo test -p cleaner-core`
Expected: PASS (whole crate).

- [ ] **Step 6: Run the core suite on Windows too**

Run: `cargo xwin test -p cleaner-core --target x86_64-pc-windows-msvc`
Expected: PASS (unix-only symlink tests are skipped; the readonly-file test now exercises the Windows path). If a test fails only on Windows, fix the code, not the test.

- [ ] **Step 7: Commit**

```bash
git add -A
git commit -m "feat(core): add engine with parallel scan, ordered clean and logging"
```

### Task 14: Disk info, Tauri commands, UAC elevator, helper sidecar

**Files:**
- Create: `crates/cleaner-core/src/system.rs`, `src-tauri/src/elevator.rs`, `scripts/build-helper.sh`
- Modify: `crates/cleaner-core/src/lib.rs` (add `pub mod system;`), `src-tauri/Cargo.toml`, `src-tauri/src/lib.rs` (replace), `src-tauri/tauri.conf.json`, `package.json` (scripts)

**Interfaces:**
- Consumes: `engine::{registry, scan_all, clean_selected, CleanerScan, CleanSummary, Elevator}`, `Ctx`, `Settings`, `Env`, `RealRunner`, `wsl::default_home`, `ActionFile`, `ActionResult`
- Produces (Tauri commands; JS names are camelCase of Rust args):
  - `get_settings() -> Settings` (empty `scanRoots` replaced with defaults: `%USERPROFILE%\Code` if it exists + WSL home)
  - `save_settings(settings: Settings) -> Result<(), String>`
  - `scan() -> Result<Vec<CleanerScan>, String>`; emits `"scan-event"` with `ScanEvent` payloads
  - `cancel_scan()`
  - `clean(itemIds: string[]) -> Result<CleanSummary, String>`; emits `"clean-event"` with `CleanEvent` payloads; selects from the last scan only
  - `disk_info() -> Vec<Drive>`
  - `last_summary() -> Option<CleanSummary>`
  - `reveal_log(path: String) -> Result<(), String>` (only paths inside `%LOCALAPPDATA%\clean-my-pc`)
  - `system::Drive { device_id, size, free_space }` serialized as `{deviceId, size, freeSpace}`; `system::disk_info(runner: &dyn CommandRunner) -> Vec<Drive>`

- [ ] **Step 1: Write system.rs with a failing test**

`crates/cleaner-core/src/system.rs`:
```rust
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
    unimplemented!()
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
```
Add `pub mod system;` to `lib.rs`.

Run: `cargo test -p cleaner-core system` → Expected: FAIL.

- [ ] **Step 2: Implement disk_info**

```rust
pub fn disk_info(runner: &dyn CommandRunner) -> Vec<Drive> {
    runner
        .run_powershell(DISKS_PS, Duration::from_secs(60))
        .ok()
        .filter(|o| o.success())
        .and_then(|o| serde_json::from_str(o.stdout.trim()).ok())
        .unwrap_or_default()
}
```
Run: `cargo test -p cleaner-core system` → Expected: PASS.

- [ ] **Step 3: Helper sidecar build script**

`scripts/build-helper.sh`:
```bash
#!/usr/bin/env bash
# Builds cleanpc-helper.exe and places it where Tauri expects the sidecar.
set -euo pipefail
PROFILE="${1:-release}"
TARGET=x86_64-pc-windows-msvc
cd "$(dirname "$0")/.."
if [ "$PROFILE" = "release" ]; then
  cargo xwin build -p cleanpc-helper --release --target "$TARGET"
else
  cargo xwin build -p cleanpc-helper --target "$TARGET"
fi
mkdir -p src-tauri/binaries
cp "target/$TARGET/$PROFILE/cleanpc-helper.exe" "src-tauri/binaries/cleanpc-helper-$TARGET.exe"
echo "helper -> src-tauri/binaries/cleanpc-helper-$TARGET.exe"
```
```bash
chmod +x scripts/build-helper.sh
```

In `package.json` `scripts`, add:
```json
    "helper": "bash scripts/build-helper.sh release",
    "helper:debug": "bash scripts/build-helper.sh debug",
```

In `src-tauri/tauri.conf.json`:
- change `"beforeBuildCommand": "npm run build"` to `"beforeBuildCommand": "npm run helper && npm run build"`
- add to `bundle`: `"externalBin": ["binaries/cleanpc-helper"]`

Tauri installs the sidecar next to the app exe as `cleanpc-helper.exe` and also copies it next to dev/debug builds.

- [ ] **Step 4: Write the elevator**

In `src-tauri/Cargo.toml` `[dependencies]` add:
```toml
cleaner-core = { path = "../crates/cleaner-core" }
```

`src-tauri/src/elevator.rs`:
```rust
use cleaner_core::command::CommandRunner;
use cleaner_core::elevated::{ActionFile, ActionResult};
use cleaner_core::engine::Elevator;
use cleaner_core::fsutil::now_ms;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Runs cleanpc-helper.exe through a UAC prompt (Start-Process -Verb RunAs) and reads its results file.
pub struct UacElevator {
    runner: Arc<dyn CommandRunner>,
}

impl UacElevator {
    pub fn new(runner: Arc<dyn CommandRunner>) -> Self {
        UacElevator { runner }
    }
}

fn helper_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let helper = exe.with_file_name("cleanpc-helper.exe");
    if helper.is_file() {
        Ok(helper)
    } else {
        Err(format!("Elevated helper not found at {}", helper.display()))
    }
}

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

impl Elevator for UacElevator {
    fn run(&self, file: &ActionFile) -> Result<Vec<ActionResult>, String> {
        let helper = helper_path()?;
        let dir = std::env::temp_dir().join(format!("clean-my-pc-{}", now_ms()));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let input = dir.join("actions.json");
        let output = dir.join("results.json");
        std::fs::write(&input, serde_json::to_string(file).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        // Inner double quotes keep each path a single argument even if it contains spaces.
        let script = format!(
            "$p = Start-Process -FilePath {} -ArgumentList {},{} -Verb RunAs -Wait -PassThru; exit $p.ExitCode",
            ps_quote(&helper.display().to_string()),
            ps_quote(&format!("\"{}\"", input.display())),
            ps_quote(&format!("\"{}\"", output.display())),
        );
        let outcome = self.runner.run_powershell(&script, Duration::from_secs(4 * 3600));
        let results = std::fs::read_to_string(&output)
            .ok()
            .and_then(|text| serde_json::from_str::<Vec<ActionResult>>(&text).ok());
        let _ = std::fs::remove_dir_all(&dir);
        match (results, outcome) {
            (Some(results), _) => Ok(results),
            (None, Ok(out)) if !out.success() => Err(format!(
                "Administrator permission was declined or the helper failed ({})",
                out.stderr.trim()
            )),
            (None, Ok(_)) => Err("The elevated helper did not report any results".into()),
            (None, Err(e)) => Err(e.to_string()),
        }
    }
}
```

- [ ] **Step 5: Replace src-tauri/src/lib.rs with the command layer**

`src-tauri/src/lib.rs`:
```rust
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
}

impl AppState {
    fn data_dir(&self) -> PathBuf {
        self.env.local_app_data.join("clean-my-pc")
    }

    fn load_settings(&self) -> Settings {
        let mut settings = Settings::load(&Settings::path(&self.env));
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
        let elevator = elevator::UacElevator::new(state.runner.clone());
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
    };
    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![get_settings, save_settings, scan, cancel_scan, clean, disk_info, last_summary, reveal_log])
        .run(tauri::generate_context!())
        .expect("error while running Clean My PC");
}
```

- [ ] **Step 6: Type-check for Windows**

```bash
npm run helper:debug
cargo xwin check -p clean-my-pc --target x86_64-pc-windows-msvc
```
Expected: helper copied; `check` finishes with no errors.

- [ ] **Step 7: Smoke-test the commands from DevTools**

```bash
npm run tauri -- build --debug --runner cargo-xwin --target x86_64-pc-windows-msvc
./target/x86_64-pc-windows-msvc/debug/clean-my-pc.exe
```
In the window: right-click → Inspect → Console, run:
```js
await window.__TAURI_INTERNALS__.invoke("disk_info")
(await window.__TAURI_INTERNALS__.invoke("scan")).map(s => [s.info.id, s.availability.state, s.items.length])
```
Expected: drive list with `C:`; scan returns 23 rows; Docker rows `available` if Docker Desktop is running; `wsl-compact` has items. Do **not** call `clean` yet.

- [ ] **Step 8: Commit**

```bash
git add -A
git commit -m "feat(app): expose engine through Tauri commands with UAC elevator and helper sidecar"
```

### Task 15: Frontend API types, formatting and selection logic

**Files:**
- Create: `src/api.ts`, `src/format.ts`, `src/format.test.ts`, `src/selection.ts`, `src/selection.test.ts`

**Interfaces:**
- Consumes: Tauri commands/events from Task 14 (shapes mirror Rust serde output exactly)
- Produces:
  - `api.ts`: types `Risk`, `Category`, `Availability`, `Item`, `CleanerInfo`, `CleanerScan`, `ScanEvent`, `CleanReport`, `CleanEvent`, `CleanSummary`, `Settings`, `Drive`; functions `getSettings()`, `saveSettings(s)`, `scan()`, `cancelScan()`, `clean(itemIds)`, `diskInfo()`, `lastSummary()`, `revealLog(path)`, `onScanEvent(cb)`, `onCleanEvent(cb)` (return `Promise<UnlistenFn>`)
  - `format.ts`: `formatBytes(n: number): string`, `formatAge(ms: number | null, now?: number): string`
  - `selection.ts`: `CATEGORY_ORDER`, `CATEGORY_LABELS`, `visibleItems(scan, showAdvanced)`, `defaultSelection(scans): Set<string>`, `toggleItem(sel, id): Set<string>`, `setCleaner(sel, scan, on, showAdvanced): Set<string>`, `cleanerState(scan, sel, showAdvanced): "all" | "some" | "none"`, `selectedIds(scans, sel, showAdvanced): string[]`, `selectedTotal(scans, sel, showAdvanced): number`, `groupByCategory(scans): { category: Category; label: string; scans: CleanerScan[] }[]`, `confirmationNotes(scans, sel, showAdvanced): { riskyItems: Item[]; needsAdmin: boolean; warnings: string[] }`

- [ ] **Step 1: Write api.ts**

`src/api.ts`:
```ts
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Risk = "safe" | "review" | "dangerous";
export type Category = "devCaches" | "docker" | "staleProjects" | "windows" | "wsl";
export type Availability =
  | { state: "available" }
  | { state: "notInstalled" }
  | { state: "unavailable"; reason: string };

export interface Item {
  id: string;
  cleanerId: string;
  label: string;
  path: string | null;
  sizeBytes: number;
  lastModifiedMs: number | null;
  risk: Risk;
  requiresAdmin: boolean;
  meta: Record<string, string>;
}

export interface CleanerInfo {
  id: string;
  name: string;
  category: Category;
  warning: string | null;
}

export interface CleanerScan {
  info: CleanerInfo;
  availability: Availability;
  items: Item[];
  error: string | null;
}

export type ScanEvent =
  | { type: "started"; cleanerId: string }
  | { type: "finished"; scan: CleanerScan };

export interface CleanReport {
  cleanerId: string;
  bytesFreed: number;
  itemsCleaned: number;
  skipped: number;
  errors: string[];
}

export type CleanEvent =
  | { type: "started"; cleanerId: string }
  | { type: "elevating"; count: number }
  | { type: "finished"; report: CleanReport };

export interface CleanSummary {
  reports: CleanReport[];
  totalFreed: number;
  dryRun: boolean;
  logPath: string | null;
  finishedAtMs: number;
}

export interface Settings {
  scanRoots: string[];
  staleDays: number;
  tempMinAgeHours: number;
  excludedPaths: string[];
  disabledCleaners: string[];
  showAdvanced: boolean;
  dryRun: boolean;
}

export interface Drive {
  deviceId: string;
  size: number;
  freeSpace: number;
}

export const getSettings = () => invoke<Settings>("get_settings");
export const saveSettings = (settings: Settings) => invoke<void>("save_settings", { settings });
export const scan = () => invoke<CleanerScan[]>("scan");
export const cancelScan = () => invoke<void>("cancel_scan");
export const clean = (itemIds: string[]) => invoke<CleanSummary>("clean", { itemIds });
export const diskInfo = () => invoke<Drive[]>("disk_info");
export const lastSummary = () => invoke<CleanSummary | null>("last_summary");
export const revealLog = (path: string) => invoke<void>("reveal_log", { path });

export const onScanEvent = (cb: (e: ScanEvent) => void): Promise<UnlistenFn> =>
  listen<ScanEvent>("scan-event", (e) => cb(e.payload));
export const onCleanEvent = (cb: (e: CleanEvent) => void): Promise<UnlistenFn> =>
  listen<CleanEvent>("clean-event", (e) => cb(e.payload));
```

- [ ] **Step 2: Write failing format tests**

`src/format.test.ts`:
```ts
import { describe, expect, it } from "vitest";
import { formatAge, formatBytes } from "./format";

describe("formatBytes", () => {
  it("uses binary units with one decimal above KB", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(5 * 1024 ** 3)).toBe("5.0 GB");
    expect(formatBytes(2.25 * 1024 ** 4)).toBe("2.3 TB");
  });
});

describe("formatAge", () => {
  const now = Date.UTC(2026, 10, 29);
  it("describes elapsed time", () => {
    expect(formatAge(null, now)).toBe("—");
    expect(formatAge(now - 30 * 60_000, now)).toBe("today");
    expect(formatAge(now - 86_400_000, now)).toBe("1 day ago");
    expect(formatAge(now - 45 * 86_400_000, now)).toBe("45 days ago");
    expect(formatAge(now - 400 * 86_400_000, now)).toBe("1 year ago");
  });
});
```
`src/format.ts` (stub):
```ts
export function formatBytes(_n: number): string {
  throw new Error("not implemented");
}
export function formatAge(_ms: number | null, _now: number = Date.now()): string {
  throw new Error("not implemented");
}
```
Run: `npm test` → Expected: FAIL.

- [ ] **Step 3: Implement format.ts**

```ts
const UNITS = ["B", "KB", "MB", "GB", "TB"];

export function formatBytes(n: number): string {
  if (n < 1024) return `${Math.max(0, Math.round(n))} B`;
  let value = n;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit++;
  }
  return `${value.toFixed(1)} ${UNITS[unit]}`;
}

export function formatAge(ms: number | null, now: number = Date.now()): string {
  if (ms === null) return "—";
  const days = Math.floor((now - ms) / 86_400_000);
  if (days < 1) return "today";
  if (days < 365) return days === 1 ? "1 day ago" : `${days} days ago`;
  const years = Math.floor(days / 365);
  return years === 1 ? "1 year ago" : `${years} years ago`;
}
```
Run: `npm test` → Expected: PASS.

- [ ] **Step 4: Write failing selection tests**

`src/selection.test.ts`:
```ts
import { describe, expect, it } from "vitest";
import type { CleanerScan, Item, Risk } from "./api";
import {
  cleanerState,
  confirmationNotes,
  defaultSelection,
  groupByCategory,
  selectedIds,
  selectedTotal,
  setCleaner,
  toggleItem,
} from "./selection";

const item = (cleanerId: string, key: string, risk: Risk, size = 10, admin = false): Item => ({
  id: `${cleanerId}:${key}`,
  cleanerId,
  label: key,
  path: null,
  sizeBytes: size,
  lastModifiedMs: null,
  risk,
  requiresAdmin: admin,
  meta: {},
});

const scans: CleanerScan[] = [
  {
    info: { id: "npm", name: "npm cache", category: "devCaches", warning: null },
    availability: { state: "available" },
    items: [item("npm", "cache", "safe", 100)],
    error: null,
  },
  {
    info: { id: "docker-volumes", name: "Unused volumes", category: "docker", warning: "careful" },
    availability: { state: "available" },
    items: [item("docker-volumes", "v1", "dangerous", 1000)],
    error: null,
  },
  {
    info: { id: "stale-projects", name: "Stale", category: "staleProjects", warning: null },
    availability: { state: "available" },
    items: [item("stale-projects", "a", "review", 20), item("stale-projects", "b", "review", 30)],
    error: null,
  },
  {
    info: { id: "wsl-compact", name: "Shrink", category: "wsl", warning: "shuts down WSL" },
    availability: { state: "available" },
    items: [item("wsl-compact", "ubuntu", "review", 0, true)],
    error: null,
  },
];

describe("selection", () => {
  it("pre-selects only safe items", () => {
    expect([...defaultSelection(scans)]).toEqual(["npm:cache"]);
  });

  it("hides dangerous items unless advanced", () => {
    const all = new Set(["npm:cache", "docker-volumes:v1"]);
    expect(selectedTotal(scans, all, false)).toBe(100);
    expect(selectedTotal(scans, all, true)).toBe(1100);
    expect(selectedIds(scans, all, false)).toEqual(["npm:cache"]);
  });

  it("toggles items and whole cleaners", () => {
    let sel = toggleItem(new Set(), "stale-projects:a");
    expect(cleanerState(scans[2], sel, false)).toBe("some");
    sel = setCleaner(sel, scans[2], true, false);
    expect(cleanerState(scans[2], sel, false)).toBe("all");
    sel = setCleaner(sel, scans[2], false, false);
    expect(cleanerState(scans[2], sel, false)).toBe("none");
    sel = toggleItem(toggleItem(sel, "npm:cache"), "npm:cache");
    expect(sel.has("npm:cache")).toBe(false);
  });

  it("groups by category in fixed order", () => {
    expect(groupByCategory(scans).map((g) => g.category)).toEqual(["devCaches", "docker", "staleProjects", "wsl"]);
  });

  it("collects confirmation notes", () => {
    const sel = new Set(["npm:cache", "stale-projects:a", "wsl-compact:ubuntu"]);
    const notes = confirmationNotes(scans, sel, false);
    expect(notes.riskyItems.map((i) => i.id)).toEqual(["stale-projects:a", "wsl-compact:ubuntu"]);
    expect(notes.needsAdmin).toBe(true);
    expect(notes.warnings).toEqual(["shuts down WSL"]);
  });
});
```
`src/selection.ts` (stub):
```ts
import type { Category, CleanerScan, Item } from "./api";

export const CATEGORY_ORDER: Category[] = ["devCaches", "docker", "staleProjects", "windows", "wsl"];
export const CATEGORY_LABELS: Record<Category, string> = {
  devCaches: "Developer caches",
  docker: "Docker",
  staleProjects: "Inactive projects",
  windows: "Windows",
  wsl: "WSL",
};

const todo = (): never => {
  throw new Error("not implemented");
};
export const visibleItems = (_scan: CleanerScan, _showAdvanced: boolean): Item[] => todo();
export const defaultSelection = (_scans: CleanerScan[]): Set<string> => todo();
export const toggleItem = (_sel: Set<string>, _id: string): Set<string> => todo();
export const setCleaner = (_sel: Set<string>, _scan: CleanerScan, _on: boolean, _adv: boolean): Set<string> => todo();
export const cleanerState = (_scan: CleanerScan, _sel: Set<string>, _adv: boolean): "all" | "some" | "none" => todo();
export const selectedIds = (_scans: CleanerScan[], _sel: Set<string>, _adv: boolean): string[] => todo();
export const selectedTotal = (_scans: CleanerScan[], _sel: Set<string>, _adv: boolean): number => todo();
export const groupByCategory = (_scans: CleanerScan[]): { category: Category; label: string; scans: CleanerScan[] }[] => todo();
export const confirmationNotes = (
  _scans: CleanerScan[],
  _sel: Set<string>,
  _adv: boolean,
): { riskyItems: Item[]; needsAdmin: boolean; warnings: string[] } => todo();
```
Run: `npm test` → Expected: selection tests FAIL.

- [ ] **Step 5: Implement selection.ts**

Replace everything below `CATEGORY_LABELS` with:
```ts
export function visibleItems(scan: CleanerScan, showAdvanced: boolean): Item[] {
  return scan.items.filter((i) => showAdvanced || i.risk !== "dangerous");
}

export function defaultSelection(scans: CleanerScan[]): Set<string> {
  return new Set(scans.flatMap((s) => s.items.filter((i) => i.risk === "safe").map((i) => i.id)));
}

export function toggleItem(sel: Set<string>, id: string): Set<string> {
  const next = new Set(sel);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  return next;
}

export function setCleaner(sel: Set<string>, scan: CleanerScan, on: boolean, showAdvanced: boolean): Set<string> {
  const next = new Set(sel);
  for (const i of visibleItems(scan, showAdvanced)) {
    if (on) next.add(i.id);
    else next.delete(i.id);
  }
  return next;
}

export function cleanerState(scan: CleanerScan, sel: Set<string>, showAdvanced: boolean): "all" | "some" | "none" {
  const items = visibleItems(scan, showAdvanced);
  const n = items.filter((i) => sel.has(i.id)).length;
  if (n === 0) return "none";
  return n === items.length ? "all" : "some";
}

function selectedItems(scans: CleanerScan[], sel: Set<string>, showAdvanced: boolean): Item[] {
  return scans.flatMap((s) => visibleItems(s, showAdvanced)).filter((i) => sel.has(i.id));
}

export function selectedIds(scans: CleanerScan[], sel: Set<string>, showAdvanced: boolean): string[] {
  return selectedItems(scans, sel, showAdvanced).map((i) => i.id);
}

export function selectedTotal(scans: CleanerScan[], sel: Set<string>, showAdvanced: boolean): number {
  return selectedItems(scans, sel, showAdvanced).reduce((sum, i) => sum + i.sizeBytes, 0);
}

export function groupByCategory(scans: CleanerScan[]) {
  return CATEGORY_ORDER.map((category) => ({
    category,
    label: CATEGORY_LABELS[category],
    scans: scans.filter((s) => s.info.category === category),
  })).filter((g) => g.scans.length > 0);
}

export function confirmationNotes(scans: CleanerScan[], sel: Set<string>, showAdvanced: boolean) {
  const items = selectedItems(scans, sel, showAdvanced);
  const cleanerIds = new Set(items.map((i) => i.cleanerId));
  return {
    riskyItems: items.filter((i) => i.risk !== "safe"),
    needsAdmin: items.some((i) => i.requiresAdmin),
    warnings: scans
      .filter((s) => cleanerIds.has(s.info.id) && s.info.warning)
      .map((s) => s.info.warning as string),
  };
}
```
Run: `npm test` → Expected: PASS (7 tests).

- [ ] **Step 6: Type-check and commit**

```bash
npx tsc
git add -A
git commit -m "feat(ui): add API bindings, formatting and selection logic"
```
Expected: `tsc` prints nothing.

### Task 16: UI screens — Dashboard, Scanning, Review, Confirm, Cleaning, Summary

**Files:**
- Create: `src/screens/Dashboard.tsx`, `src/screens/Scanning.tsx`, `src/screens/Review.tsx`, `src/screens/ConfirmDialog.tsx`, `src/screens/Cleaning.tsx`, `src/screens/Summary.tsx`
- Modify: `src/App.tsx` (replace), `src/styles.css` (replace)

**Interfaces:**
- Consumes: everything in `src/api.ts`, `src/format.ts`, `src/selection.ts` (Task 15)
- Produces: `Review.tsx` exports `RISK_LABEL: Record<Risk, string>` (used by ConfirmDialog). `Dashboard` takes an optional `onSettings` prop (wired in Task 17).

- [ ] **Step 1: Write styles.css**

`src/styles.css`:
```css
:root {
  --bg: #f6f7f9;
  --surface: #ffffff;
  --text: #16181d;
  --muted: #5d6470;
  --border: #e2e5ea;
  --accent: #0f766e;
  --accent-text: #ffffff;
  --danger: #b42318;
  --warn-bg: #fff6e5;
  --warn-text: #7a4b00;
  --safe: #067647;
  --review: #9a6700;
  --admin: #3538cd;
  color-scheme: light;
}
@media (prefers-color-scheme: dark) {
  :root {
    --bg: #111317;
    --surface: #1a1d23;
    --text: #e8eaee;
    --muted: #9aa1ad;
    --border: #2b3038;
    --accent: #2dd4bf;
    --accent-text: #062a26;
    --danger: #f97066;
    --warn-bg: #2e2412;
    --warn-text: #f5c26b;
    --safe: #47cd89;
    --review: #f5c26b;
    --admin: #8098f9;
    color-scheme: dark;
  }
}
* { box-sizing: border-box; }
body { margin: 0; background: var(--bg); color: var(--text); font: 14px/1.45 "Segoe UI", system-ui, sans-serif; }
button { font: inherit; cursor: pointer; border-radius: 8px; border: 1px solid var(--border); background: var(--surface); color: var(--text); padding: 8px 14px; }
button:disabled { opacity: 0.5; cursor: default; }
button.primary { background: var(--accent); color: var(--accent-text); border-color: transparent; font-weight: 600; }
button.primary.danger { background: var(--danger); color: #fff; }
button.big { padding: 14px 40px; font-size: 18px; }
button.ghost { background: transparent; }
button.link { border: none; background: none; padding: 0; text-align: left; font-weight: 600; }
.app { max-width: 1040px; margin: 0 auto; padding: 24px 24px 96px; }
.screen h2 { margin: 0 0 8px; }
.muted { color: var(--muted); }
.banner { padding: 10px 14px; border-radius: 8px; background: var(--warn-bg); color: var(--warn-text); margin: 12px 0; }
.banner.error { color: var(--danger); }
.warning { margin: 6px 0 0 30px; color: var(--warn-text); background: var(--warn-bg); padding: 6px 10px; border-radius: 6px; font-size: 13px; }
.modal .warning { margin-left: 0; }
.hero h1 { margin: 0; font-size: 28px; }
.drives { display: grid; gap: 12px; margin: 24px 0; }
.drive { background: var(--surface); border: 1px solid var(--border); border-radius: 10px; padding: 12px 16px; }
.drive-head { display: flex; justify-content: space-between; margin-bottom: 8px; }
.bar { height: 10px; background: var(--border); border-radius: 5px; overflow: hidden; }
.bar-fill { height: 100%; background: var(--accent); }
.bar-fill.danger { background: var(--danger); }
.actions { display: flex; gap: 12px; align-items: center; margin: 20px 0; }
.progress-list { list-style: none; padding: 0; margin: 16px 0; background: var(--surface); border: 1px solid var(--border); border-radius: 10px; }
.progress-list li { display: grid; grid-template-columns: 28px 1fr auto; gap: 8px; padding: 8px 14px; border-bottom: 1px solid var(--border); }
.progress-list li:last-child { border-bottom: none; }
.progress-list .size { color: var(--muted); font-variant-numeric: tabular-nums; }
.spinner { display: inline-block; width: 14px; height: 14px; border: 2px solid var(--border); border-top-color: var(--accent); border-radius: 50%; animation: spin 0.8s linear infinite; }
@keyframes spin { to { transform: rotate(360deg); } }
.review-head { display: flex; justify-content: space-between; align-items: center; }
.category h3 { margin: 24px 0 8px; font-size: 13px; text-transform: uppercase; letter-spacing: 0.04em; color: var(--muted); }
.cleaner { background: var(--surface); border: 1px solid var(--border); border-radius: 10px; padding: 10px 14px; margin-bottom: 8px; }
.cleaner.disabled { opacity: 0.6; }
.cleaner-head { display: grid; grid-template-columns: 22px minmax(0, 1fr) auto 90px; gap: 10px; align-items: center; }
.cleaner-head .note { font-size: 13px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 360px; }
.num { text-align: right; font-variant-numeric: tabular-nums; white-space: nowrap; }
table.items { width: 100%; border-collapse: collapse; margin-top: 10px; font-size: 13px; }
table.items td, table.items th { padding: 6px 8px; border-top: 1px solid var(--border); text-align: left; }
table.items td.label { max-width: 520px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.badge { display: inline-block; font-size: 11px; font-weight: 600; padding: 1px 8px; border-radius: 999px; border: 1px solid currentColor; margin-right: 4px; }
.badge.safe { color: var(--safe); }
.badge.review { color: var(--review); }
.badge.dangerous { color: var(--danger); }
.badge.admin { color: var(--admin); }
.footer { position: fixed; left: 0; right: 0; bottom: 0; display: flex; justify-content: flex-end; align-items: center; gap: 16px; padding: 14px 24px; background: var(--surface); border-top: 1px solid var(--border); }
.modal-backdrop { position: fixed; inset: 0; background: rgb(0 0 0 / 0.45); display: grid; place-items: center; padding: 16px; }
.modal { background: var(--surface); border-radius: 12px; padding: 24px; width: min(620px, 100%); max-height: 85vh; overflow: auto; }
.modal ul.risky { padding-left: 0; list-style: none; font-size: 13px; }
.modal ul.risky li { padding: 3px 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.freed { font-size: 44px; font-weight: 700; margin: 8px 0 0; color: var(--accent); }
details.errors { margin: 16px 0; background: var(--surface); border: 1px solid var(--border); border-radius: 10px; padding: 10px 14px; }
details.errors li { font-size: 12px; word-break: break-all; }
.settings label { display: block; margin: 14px 0 4px; font-weight: 600; }
.settings textarea, .settings input[type="number"] { width: 100%; font: inherit; padding: 8px; border-radius: 8px; border: 1px solid var(--border); background: var(--surface); color: var(--text); }
.settings .check { display: flex; gap: 8px; align-items: center; font-weight: 400; }
.settings .cleaner-toggles { columns: 2; }
```

- [ ] **Step 2: Write Dashboard and Scanning**

`src/screens/Dashboard.tsx`:
```tsx
import type { CleanSummary, Drive } from "../api";
import { formatAge, formatBytes } from "../format";

interface Props {
  drives: Drive[];
  last: CleanSummary | null;
  error: string | null;
  onScan: () => void;
  onSettings?: () => void;
}

export default function Dashboard({ drives, last, error, onScan, onSettings }: Props) {
  return (
    <div className="screen dashboard">
      <header className="hero">
        <h1>Clean My PC</h1>
        <p className="muted">Find and remove developer caches, Docker leftovers, stale build folders and Windows junk.</p>
      </header>
      {error && <div className="banner error">{error}</div>}
      <section className="drives">
        {drives.map((d) => {
          const pct = d.size > 0 ? ((d.size - d.freeSpace) / d.size) * 100 : 0;
          return (
            <div className="drive" key={d.deviceId}>
              <div className="drive-head">
                <strong>{d.deviceId}</strong>
                <span>
                  {formatBytes(d.freeSpace)} free of {formatBytes(d.size)}
                </span>
              </div>
              <div className="bar">
                <div className={`bar-fill ${pct > 90 ? "danger" : ""}`} style={{ width: `${pct}%` }} />
              </div>
            </div>
          );
        })}
      </section>
      <div className="actions">
        <button className="primary big" onClick={onScan}>
          Scan
        </button>
        {onSettings && (
          <button className="ghost" onClick={onSettings}>
            Settings
          </button>
        )}
      </div>
      {last && (
        <p className="muted">
          Last clean {formatAge(last.finishedAtMs)}: {formatBytes(last.totalFreed)} freed{last.dryRun ? " (dry run)" : ""}.
        </p>
      )}
    </div>
  );
}
```

`src/screens/Scanning.tsx`:
```tsx
import type { CleanerScan } from "../api";
import { formatBytes } from "../format";

const scanSize = (s: CleanerScan) => s.items.reduce((sum, i) => sum + i.sizeBytes, 0);

export default function Scanning({ progress, onCancel }: { progress: Record<string, CleanerScan | null>; onCancel: () => void }) {
  const entries = Object.entries(progress);
  const done = entries.filter(([, s]) => s !== null).length;
  const found = entries.reduce((sum, [, s]) => sum + (s ? scanSize(s) : 0), 0);
  return (
    <div className="screen">
      <h2>Scanning…</h2>
      <p className="muted">
        {done} of {entries.length} checks finished · {formatBytes(found)} found so far
      </p>
      <ul className="progress-list">
        {entries.map(([id, s]) => (
          <li key={id} className={s ? "done" : "running"}>
            <span className="status">{s ? "✓" : <span className="spinner" />}</span>
            <span className="name">{s ? s.info.name : id}</span>
            <span className="size">{s && s.availability.state === "available" ? formatBytes(scanSize(s)) : s ? "—" : ""}</span>
          </li>
        ))}
      </ul>
      <button className="ghost" onClick={onCancel}>
        Cancel
      </button>
    </div>
  );
}
```

- [ ] **Step 3: Write Review and ConfirmDialog**

`src/screens/Review.tsx`:
```tsx
import { useEffect, useRef, useState } from "react";
import type { Availability, CleanerScan, Item, Risk } from "../api";
import { formatAge, formatBytes } from "../format";
import { cleanerState, groupByCategory, selectedIds, selectedTotal, setCleaner, toggleItem, visibleItems } from "../selection";

export const RISK_LABEL: Record<Risk, string> = { safe: "Safe", review: "Review", dangerous: "Dangerous" };

function TriCheckbox({ state, label, onChange }: { state: "all" | "some" | "none"; label: string; onChange: (on: boolean) => void }) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = state === "some";
  }, [state]);
  return <input ref={ref} type="checkbox" aria-label={label} checked={state === "all"} onChange={(e) => onChange(e.target.checked)} />;
}

function availabilityText(a: Availability): string | null {
  switch (a.state) {
    case "available":
      return null;
    case "notInstalled":
      return "Not installed";
    case "unavailable":
      return a.reason;
  }
}

function sizeText(item: Item): string {
  if (item.sizeBytes > 0) return formatBytes(item.sizeBytes);
  if (item.meta.fileSize) return `disk ${formatBytes(Number(item.meta.fileSize))}`;
  return "—";
}

function ItemRow({ item, checked, onToggle }: { item: Item; checked: boolean; onToggle: () => void }) {
  return (
    <tr>
      <td>
        <input type="checkbox" checked={checked} onChange={onToggle} aria-label={item.label} />
      </td>
      <td className="label" title={item.path ?? item.label}>
        {item.label}
      </td>
      <td className="num">{sizeText(item)}</td>
      <td>{formatAge(item.lastModifiedMs)}</td>
      <td>
        <span className={`badge ${item.risk}`}>{RISK_LABEL[item.risk]}</span>
        {item.requiresAdmin && (
          <span className="badge admin" title="Needs administrator permission">
            Admin
          </span>
        )}
      </td>
    </tr>
  );
}

interface RowProps {
  scan: CleanerScan;
  selection: Set<string>;
  showAdvanced: boolean;
  onSelection: (s: Set<string>) => void;
}

function CleanerRow({ scan, selection, showAdvanced, onSelection }: RowProps) {
  const [open, setOpen] = useState(false);
  const items = visibleItems(scan, showAdvanced);
  const hidden = scan.items.length - items.length;
  const total = items.reduce((s, i) => s + i.sizeBytes, 0);
  const empty = items.length === 0;
  const note =
    availabilityText(scan.availability) ??
    scan.error ??
    (empty ? (hidden > 0 ? `${hidden} advanced item(s) hidden` : "Nothing to clean") : `${items.length} item${items.length === 1 ? "" : "s"}`);
  return (
    <div className={`cleaner ${empty ? "disabled" : ""}`}>
      <div className="cleaner-head">
        <TriCheckbox
          state={cleanerState(scan, selection, showAdvanced)}
          label={scan.info.name}
          onChange={(on) => onSelection(setCleaner(selection, scan, on, showAdvanced))}
        />
        <button className="link" disabled={empty} onClick={() => setOpen(!open)} aria-expanded={open}>
          {open ? "▾" : "▸"} {scan.info.name}
        </button>
        <span className="muted note" title={note}>
          {note}
        </span>
        <span className="num">{total > 0 ? formatBytes(total) : ""}</span>
      </div>
      {scan.info.warning && !empty && <p className="warning">{scan.info.warning}</p>}
      {open && !empty && (
        <table className="items">
          <tbody>
            {items.map((i) => (
              <ItemRow key={i.id} item={i} checked={selection.has(i.id)} onToggle={() => onSelection(toggleItem(selection, i.id))} />
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}

interface Props {
  scans: CleanerScan[];
  selection: Set<string>;
  showAdvanced: boolean;
  dryRun: boolean;
  onSelection: (s: Set<string>) => void;
  onClean: () => void;
  onBack: () => void;
}

export default function Review({ scans, selection, showAdvanced, dryRun, onSelection, onClean, onBack }: Props) {
  const total = selectedTotal(scans, selection, showAdvanced);
  const count = selectedIds(scans, selection, showAdvanced).length;
  return (
    <div className="screen review">
      <div className="review-head">
        <h2>Review what to clean</h2>
        <button className="ghost" onClick={onBack}>
          Back
        </button>
      </div>
      {groupByCategory(scans).map((g) => (
        <section key={g.category} className="category">
          <h3>{g.label}</h3>
          {g.scans.map((s) => (
            <CleanerRow key={s.info.id} scan={s} selection={selection} showAdvanced={showAdvanced} onSelection={onSelection} />
          ))}
        </section>
      ))}
      <footer className="footer">
        {dryRun && <span className="badge review">Dry run</span>}
        <span>
          Selected: <strong>{formatBytes(total)}</strong> ({count} items)
        </span>
        <button className="primary" disabled={count === 0} onClick={onClean}>
          Clean
        </button>
      </footer>
    </div>
  );
}
```

`src/screens/ConfirmDialog.tsx`:
```tsx
import type { Item } from "../api";
import { formatBytes } from "../format";
import { RISK_LABEL } from "./Review";

interface Props {
  notes: { riskyItems: Item[]; needsAdmin: boolean; warnings: string[] };
  total: number;
  count: number;
  dryRun: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}

const MAX_LISTED = 15;

export default function ConfirmDialog({ notes, total, count, dryRun, onCancel, onConfirm }: Props) {
  const shown = notes.riskyItems.slice(0, MAX_LISTED);
  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="confirm-title">
      <div className="modal">
        <h2 id="confirm-title">{dryRun ? "Start a dry run?" : "Clean now?"}</h2>
        <p>
          {count} items, about {formatBytes(total)}, {dryRun ? "would be removed (nothing is deleted in a dry run)." : "will be permanently removed."}
        </p>
        {shown.length > 0 && (
          <>
            <h4>Please double-check these</h4>
            <ul className="risky">
              {shown.map((i) => (
                <li key={i.id} title={i.path ?? i.label}>
                  <span className={`badge ${i.risk}`}>{RISK_LABEL[i.risk]}</span> {i.label}
                </li>
              ))}
            </ul>
            {notes.riskyItems.length > shown.length && <p className="muted">…and {notes.riskyItems.length - shown.length} more</p>}
          </>
        )}
        {notes.warnings.map((w) => (
          <p key={w} className="warning">
            {w}
          </p>
        ))}
        {notes.needsAdmin && <p className="warning">Windows will ask for administrator permission for some items.</p>}
        <div className="actions">
          <button className="ghost" onClick={onCancel}>
            Cancel
          </button>
          <button className="primary danger" onClick={onConfirm}>
            {dryRun ? "Start dry run" : "Clean now"}
          </button>
        </div>
      </div>
    </div>
  );
}
```

- [ ] **Step 4: Write Cleaning and Summary**

`src/screens/Cleaning.tsx`:
```tsx
import type { CleanEvent, CleanReport } from "../api";
import { formatBytes } from "../format";

export default function Cleaning({ events, names }: { events: CleanEvent[]; names: Record<string, string> }) {
  const finished = new Map<string, CleanReport>();
  const started: string[] = [];
  let elevating = false;
  for (const e of events) {
    if (e.type === "finished") finished.set(e.report.cleanerId, e.report);
    else if (e.type === "started") started.push(e.cleanerId);
    else elevating = true;
  }
  const running = started.filter((id) => !finished.has(id));
  return (
    <div className="screen">
      <h2>Cleaning…</h2>
      {elevating && (
        <div className="banner">
          Running administrator tasks — approve the Windows permission prompt. Compacting virtual disks can take several minutes.
        </div>
      )}
      <ul className="progress-list">
        {[...finished.values()].map((r) => (
          <li key={r.cleanerId} className="done">
            <span className="status">{r.errors.length > 0 ? "!" : "✓"}</span>
            <span className="name">{names[r.cleanerId] ?? r.cleanerId}</span>
            <span className="size">{formatBytes(r.bytesFreed)}</span>
          </li>
        ))}
        {running.map((id) => (
          <li key={id} className="running">
            <span className="status">
              <span className="spinner" />
            </span>
            <span className="name">{names[id] ?? id}</span>
            <span className="size" />
          </li>
        ))}
      </ul>
    </div>
  );
}
```

`src/screens/Summary.tsx`:
```tsx
import { revealLog, type CleanSummary } from "../api";
import { formatBytes } from "../format";

const MAX_ERRORS = 20;

export default function Summary({ summary, names, onDone }: { summary: CleanSummary; names: Record<string, string>; onDone: () => void }) {
  const failed = summary.reports.filter((r) => r.errors.length > 0);
  const name = (id: string) => names[id] ?? id;
  return (
    <div className="screen summary">
      <h2>{summary.dryRun ? "Dry run complete" : "Done"}</h2>
      <p className="freed">{formatBytes(summary.totalFreed)}</p>
      <p className="muted">{summary.dryRun ? "would be freed — nothing was deleted" : "freed"}</p>
      <table className="items">
        <thead>
          <tr>
            <th>What</th>
            <th className="num">Freed</th>
            <th className="num">Cleaned</th>
            <th className="num">Skipped</th>
          </tr>
        </thead>
        <tbody>
          {summary.reports.map((r) => (
            <tr key={r.cleanerId}>
              <td>{name(r.cleanerId)}</td>
              <td className="num">{formatBytes(r.bytesFreed)}</td>
              <td className="num">{r.itemsCleaned}</td>
              <td className="num">{r.skipped}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {failed.length > 0 && (
        <details className="errors">
          <summary>{failed.length} cleaner(s) reported problems (locked files are normal)</summary>
          {failed.map((r) => (
            <div key={r.cleanerId}>
              <strong>{name(r.cleanerId)}</strong>
              <ul>
                {r.errors.slice(0, MAX_ERRORS).map((e, i) => (
                  <li key={i}>{e}</li>
                ))}
              </ul>
              {r.errors.length > MAX_ERRORS && <p className="muted">…and {r.errors.length - MAX_ERRORS} more in the log</p>}
            </div>
          ))}
        </details>
      )}
      <div className="actions">
        {summary.logPath && (
          <button className="ghost" onClick={() => revealLog(summary.logPath as string)}>
            Open log
          </button>
        )}
        <button className="primary" onClick={onDone}>
          Done
        </button>
      </div>
    </div>
  );
}
```

- [ ] **Step 5: Replace App.tsx**

`src/App.tsx`:
```tsx
import { useEffect, useMemo, useState } from "react";
import * as api from "./api";
import type { CleanEvent, CleanSummary, CleanerScan, Drive, Settings } from "./api";
import { confirmationNotes, defaultSelection, selectedIds, selectedTotal } from "./selection";
import Cleaning from "./screens/Cleaning";
import ConfirmDialog from "./screens/ConfirmDialog";
import Dashboard from "./screens/Dashboard";
import Review from "./screens/Review";
import Scanning from "./screens/Scanning";
import Summary from "./screens/Summary";

type Screen = "dashboard" | "scanning" | "review" | "cleaning" | "summary";

export default function App() {
  const [screen, setScreen] = useState<Screen>("dashboard");
  const [settings, setSettings] = useState<Settings | null>(null);
  const [drives, setDrives] = useState<Drive[]>([]);
  const [last, setLast] = useState<CleanSummary | null>(null);
  const [scans, setScans] = useState<CleanerScan[]>([]);
  const [progress, setProgress] = useState<Record<string, CleanerScan | null>>({});
  const [selection, setSelection] = useState<Set<string>>(new Set());
  const [confirming, setConfirming] = useState(false);
  const [cleanEvents, setCleanEvents] = useState<CleanEvent[]>([]);
  const [summary, setSummary] = useState<CleanSummary | null>(null);
  const [error, setError] = useState<string | null>(null);

  const showAdvanced = settings?.showAdvanced ?? false;
  const dryRun = settings?.dryRun ?? false;
  const names = useMemo(() => Object.fromEntries(scans.map((s) => [s.info.id, s.info.name])), [scans]);

  function refreshHome() {
    api.diskInfo().then(setDrives).catch(() => setDrives([]));
    api.lastSummary().then(setLast).catch(() => setLast(null));
  }

  useEffect(() => {
    api.getSettings().then(setSettings).catch((e) => setError(String(e)));
    refreshHome();
    const unlisteners = [
      api.onScanEvent((e) =>
        setProgress((p) => (e.type === "started" ? { ...p, [e.cleanerId]: null } : { ...p, [e.scan.info.id]: e.scan })),
      ),
      api.onCleanEvent((e) => setCleanEvents((list) => [...list, e])),
    ];
    return () => unlisteners.forEach((u) => u.then((off) => off()));
  }, []);

  async function startScan() {
    setError(null);
    setProgress({});
    setScreen("scanning");
    try {
      const result = await api.scan();
      setScans(result);
      setSelection(defaultSelection(result));
      setScreen("review");
    } catch (e) {
      setError(String(e));
      setScreen("dashboard");
    }
  }

  async function startClean() {
    setConfirming(false);
    setCleanEvents([]);
    setScreen("cleaning");
    try {
      const result = await api.clean(selectedIds(scans, selection, showAdvanced));
      setSummary(result);
      setScreen("summary");
    } catch (e) {
      setError(String(e));
      setScreen("review");
    }
  }

  function finish() {
    setScans([]);
    setSelection(new Set());
    setSummary(null);
    refreshHome();
    setScreen("dashboard");
  }

  return (
    <main className="app">
      {screen === "dashboard" && <Dashboard drives={drives} last={last} error={error} onScan={startScan} />}
      {screen === "scanning" && <Scanning progress={progress} onCancel={() => api.cancelScan()} />}
      {screen === "review" && (
        <>
          {error && <div className="banner error">{error}</div>}
          <Review
            scans={scans}
            selection={selection}
            showAdvanced={showAdvanced}
            dryRun={dryRun}
            onSelection={setSelection}
            onClean={() => setConfirming(true)}
            onBack={() => setScreen("dashboard")}
          />
        </>
      )}
      {screen === "cleaning" && <Cleaning events={cleanEvents} names={names} />}
      {screen === "summary" && summary && <Summary summary={summary} names={names} onDone={finish} />}
      {confirming && (
        <ConfirmDialog
          notes={confirmationNotes(scans, selection, showAdvanced)}
          total={selectedTotal(scans, selection, showAdvanced)}
          count={selectedIds(scans, selection, showAdvanced).length}
          dryRun={dryRun}
          onCancel={() => setConfirming(false)}
          onConfirm={startClean}
        />
      )}
    </main>
  );
}
```

- [ ] **Step 6: Build and test the frontend**

```bash
npm test && npm run build
```
Expected: tests PASS; `tsc` clean; Vite writes `dist/`.

- [ ] **Step 7: End-to-end dry run on Windows**

Enable dry-run via the settings file (the Settings screen arrives in Task 17):
```bash
WINUSER=$(cmd.exe /c 'echo %USERNAME%' 2>/dev/null | tr -d '\r')
mkdir -p "/mnt/c/Users/$WINUSER/AppData/Roaming/clean-my-pc"
echo '{"dryRun": true}' > "/mnt/c/Users/$WINUSER/AppData/Roaming/clean-my-pc/settings.json"
npm run helper:debug
npm run tauri -- build --debug --runner cargo-xwin --target x86_64-pc-windows-msvc
./target/x86_64-pc-windows-msvc/debug/clean-my-pc.exe
```
Expected, in the app: Dashboard shows C: usage → Scan shows live progress → Review lists categories with sizes (Docker ≈ tens of GB here) → select a Docker item and `Shrink WSL & Docker virtual disks` → Confirm lists the risky items and the WSL warning → Clean shows a UAC prompt (approve) → Summary says "Dry run complete" with non-zero would-be-freed; `docker system df` afterwards is unchanged; Open log shows `[dry-run]` lines.

- [ ] **Step 8: Commit**

```bash
git add -A
git commit -m "feat(ui): add scan, review, confirm, clean and summary screens"
```

### Task 17: Settings screen

**Files:**
- Create: `src/screens/Settings.tsx`
- Modify: `src-tauri/src/lib.rs` (add `list_cleaners` command), `src/api.ts` (add `listCleaners`), `src/App.tsx` (route + Dashboard button)

**Interfaces:**
- Consumes: `get_settings`/`save_settings`, `engine::registry`, `CATEGORY_LABELS`
- Produces: Tauri command `list_cleaners() -> Vec<CleanerInfo>`; `api.listCleaners(): Promise<CleanerInfo[]>`; `SettingsScreen({ settings, onSaved, onBack })`

- [ ] **Step 1: Add the list_cleaners command**

In `src-tauri/src/lib.rs` add the import and command:
```rust
use cleaner_core::model::CleanerInfo;

#[tauri::command]
fn list_cleaners() -> Vec<CleanerInfo> {
    engine::registry().iter().map(|c| c.info()).collect()
}
```
and add `list_cleaners` to `tauri::generate_handler![...]`.

In `src/api.ts` add:
```ts
export const listCleaners = () => invoke<CleanerInfo[]>("list_cleaners");
```

- [ ] **Step 2: Write Settings.tsx**

`src/screens/Settings.tsx`:
```tsx
import { useEffect, useState } from "react";
import { listCleaners, saveSettings, type CleanerInfo, type Settings } from "../api";
import { CATEGORY_LABELS, CATEGORY_ORDER } from "../selection";

const toLines = (text: string) =>
  text
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);

interface Props {
  settings: Settings;
  onSaved: (s: Settings) => void;
  onBack: () => void;
}

export default function SettingsScreen({ settings, onSaved, onBack }: Props) {
  const [draft, setDraft] = useState<Settings>(settings);
  const [roots, setRoots] = useState(settings.scanRoots.join("\n"));
  const [excluded, setExcluded] = useState(settings.excludedPaths.join("\n"));
  const [cleaners, setCleaners] = useState<CleanerInfo[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    listCleaners().then(setCleaners).catch(() => setCleaners([]));
  }, []);

  function setEnabled(id: string, enabled: boolean) {
    setDraft((d) => ({
      ...d,
      disabledCleaners: enabled ? d.disabledCleaners.filter((x) => x !== id) : [...d.disabledCleaners, id],
    }));
  }

  async function save() {
    const next: Settings = {
      ...draft,
      scanRoots: toLines(roots),
      excludedPaths: toLines(excluded),
      staleDays: Math.max(1, Math.round(draft.staleDays || 30)),
      tempMinAgeHours: Math.max(1, Math.round(draft.tempMinAgeHours || 24)),
    };
    try {
      await saveSettings(next);
      onSaved(next);
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <div className="screen settings">
      <div className="review-head">
        <h2>Settings</h2>
        <button className="ghost" onClick={onBack}>
          Back
        </button>
      </div>
      {error && <div className="banner error">{error}</div>}

      <label htmlFor="roots">Project folders to scan for old build artifacts (one per line)</label>
      <textarea id="roots" rows={3} value={roots} onChange={(e) => setRoots(e.target.value)} />
      <p className="muted">Leave empty to use the defaults (%USERPROFILE%\Code and your WSL home).</p>

      <label htmlFor="stale">A project counts as inactive after this many days without changes</label>
      <input id="stale" type="number" min={1} value={draft.staleDays} onChange={(e) => setDraft({ ...draft, staleDays: Number(e.target.value) })} />

      <label htmlFor="temp">Only delete temporary files older than this many hours</label>
      <input id="temp" type="number" min={1} value={draft.tempMinAgeHours} onChange={(e) => setDraft({ ...draft, tempMinAgeHours: Number(e.target.value) })} />

      <label htmlFor="excluded">Never touch these folders (one per line)</label>
      <textarea id="excluded" rows={3} value={excluded} onChange={(e) => setExcluded(e.target.value)} />

      <label className="check">
        <input type="checkbox" checked={draft.dryRun} onChange={(e) => setDraft({ ...draft, dryRun: e.target.checked })} />
        Dry run — show what would be removed without deleting anything
      </label>
      <label className="check">
        <input type="checkbox" checked={draft.showAdvanced} onChange={(e) => setDraft({ ...draft, showAdvanced: e.target.checked })} />
        Show dangerous items (for example Docker volumes)
      </label>

      <label>Cleaners</label>
      {CATEGORY_ORDER.map((cat) => {
        const inCat = cleaners.filter((c) => c.category === cat);
        if (inCat.length === 0) return null;
        return (
          <div key={cat}>
            <p className="muted">{CATEGORY_LABELS[cat]}</p>
            <div className="cleaner-toggles">
              {inCat.map((c) => (
                <label key={c.id} className="check">
                  <input type="checkbox" checked={!draft.disabledCleaners.includes(c.id)} onChange={(e) => setEnabled(c.id, e.target.checked)} />
                  {c.name}
                </label>
              ))}
            </div>
          </div>
        );
      })}

      <div className="actions">
        <button className="primary" onClick={save}>
          Save
        </button>
        <button className="ghost" onClick={onBack}>
          Cancel
        </button>
      </div>
    </div>
  );
}
```

- [ ] **Step 3: Wire it into App.tsx**

In `src/App.tsx`:
1. Add the import: `import SettingsScreen from "./screens/Settings";`
2. Change the Screen type to: `type Screen = "dashboard" | "scanning" | "review" | "cleaning" | "summary" | "settings";`
3. Replace the Dashboard line with:
```tsx
      {screen === "dashboard" && <Dashboard drives={drives} last={last} error={error} onScan={startScan} onSettings={() => setScreen("settings")} />}
```
4. Add before `{confirming && (`:
```tsx
      {screen === "settings" && settings && (
        <SettingsScreen
          settings={settings}
          onSaved={(s) => {
            setSettings(s);
            setScreen("dashboard");
          }}
          onBack={() => setScreen("dashboard")}
        />
      )}
```

- [ ] **Step 4: Build, then verify on Windows**

```bash
npm test && npm run build
cargo xwin check -p clean-my-pc --target x86_64-pc-windows-msvc
npm run tauri -- build --debug --runner cargo-xwin --target x86_64-pc-windows-msvc
./target/x86_64-pc-windows-msvc/debug/clean-my-pc.exe
```
Expected: Settings opens from the Dashboard, shows the defaults (scan folders include `\\wsl.localhost\Ubuntu\home\...`), 23 cleaner toggles grouped by category. Turn **off** dry run, disable `pip`, Save → reopen Settings: changes persisted. Scan → `pip` is absent from Review.

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "feat(ui): add settings screen"
```

### Task 18: Release build, smoke checklist, README

**Files:**
- Create: `docs/smoke-test.md`, `README.md`

**Interfaces:**
- Consumes: everything.
- Produces: an NSIS installer at `target/x86_64-pc-windows-msvc/release/bundle/nsis/Clean My PC_0.1.0_x64-setup.exe`.

- [ ] **Step 1: Write docs/smoke-test.md**

`docs/smoke-test.md`:
```markdown
# Manual smoke test (run on every release)

Things that can't be automated: UAC, Docker Desktop, real WSL disks.

1. **Install** — run `Clean My PC_<ver>_x64-setup.exe`. SmartScreen warns (unsigned): More info → Run anyway. App starts; Dashboard shows C: usage.
2. **Dry run** — Settings → Dry run on → Save. Scan → select everything visible → Clean → approve UAC. Summary says "Dry run complete". `docker system df` and C: free space are unchanged. Open log shows `[dry-run]` lines only.
3. **Docker stopped** — quit Docker Desktop. Scan. All Docker rows show "Docker engine is not running"; nothing else is affected. Restart Docker Desktop.
4. **UAC declined** — dry run off. Select only `Your temporary files` and `Windows temporary files`. Clean → click **No** on the UAC prompt. Summary: user temp freed > 0, Windows temp shows "declined" error. App remains usable.
5. **UAC accepted** — repeat 4 and approve. Windows temp freed ≥ 0 with no "declined" error.
6. **Safe caches** — select npm, npx, Cargo, Docker build cache. Clean. Freed numbers roughly match Review sizes; `npm cache verify` still works; `docker builder du` is near zero.
7. **Stale project** — in PowerShell:
   `mkdir $env:USERPROFILE\Code\zz-smoke\node_modules\x; "{}" > $env:USERPROFILE\Code\zz-smoke\package.json; "x" > $env:USERPROFILE\Code\zz-smoke\node_modules\x\a.js; Get-ChildItem -Recurse $env:USERPROFILE\Code\zz-smoke | % { $_.LastWriteTime = (Get-Date).AddDays(-60) }; (Get-Item $env:USERPROFILE\Code\zz-smoke).LastWriteTime = (Get-Date).AddDays(-60)`
   Scan → `node_modules in ...\zz-smoke` appears under Inactive projects. Clean it → folder gone, `package.json` remains. Delete `zz-smoke`.
8. **Excluded path** — add `%USERPROFILE%\Code\zz-smoke` (expanded) to "Never touch", recreate step 7 → item no longer listed.
9. **WSL caches** — Review lists `Ubuntu — npm cache` etc. Clean `Ubuntu — /tmp entries...` → succeeds (runs as root inside WSL).
10. **Compact virtual disks** — note C: free space and the size of `ext4.vhdx`. Select `Shrink WSL & Docker virtual disks`. Confirm shows the shutdown warning. Approve UAC. Wait (minutes). C: free space increases; Summary shows freed bytes for `wsl-compact`. Reopen a WSL terminal and restart Docker Desktop — both work.
11. **Log** — Summary → Open log opens Explorer on `%LOCALAPPDATA%\clean-my-pc\logs\clean-*.log`.
```

- [ ] **Step 2: Write README.md**

`README.md`:
```markdown
# Clean My PC

Windows desktop app that frees disk space used by developer tools and system junk: Docker build cache/images/containers/volumes, npm/npx/yarn/pnpm/pip/Go/Cargo/Maven/Gradle caches, build folders in inactive projects (Windows and WSL), Windows temp/crash dumps/update cache/Recycle Bin, caches inside WSL distros, and WSL/Docker virtual disks that never shrink on their own.

Flow: **Scan → Review → Confirm → Clean → Summary**. Safe items are pre-selected; risky ones never are. Admin-only work runs in a separate helper after a UAC prompt; the app itself never runs elevated. Dry-run mode is in Settings.

## Develop (in WSL)

One-time setup:

    sudo apt install -y clang lld llvm nsis
    rustup target add x86_64-pc-windows-msvc
    cargo install --locked cargo-xwin
    npm install

Tests:

    cargo test -p cleaner-core -p cleanpc-helper                        # fast, Linux
    cargo xwin test -p cleaner-core --target x86_64-pc-windows-msvc     # Windows (runs via WSL interop)
    npm test

Run the app (opens a Windows window):

    npm run helper:debug
    npm run tauri -- dev --runner cargo-xwin --target x86_64-pc-windows-msvc

Release installer:

    npm run tauri -- build --runner cargo-xwin --target x86_64-pc-windows-msvc
    cp "target/x86_64-pc-windows-msvc/release/bundle/nsis/"*-setup.exe /mnt/c/Users/<you>/Downloads/

Before releasing, walk through `docs/smoke-test.md`.

## Layout

- `crates/cleaner-core` — all cleaning logic (cleaners, safety guard, engine). Platform-neutral and fully unit-tested.
- `crates/helper` — `cleanpc-helper.exe`, runs the fixed set of elevated actions.
- `src-tauri` — Tauri commands wrapping the engine.
- `src` — React UI.
- Design: `docs/superpowers/specs/2026-11-29-clean-my-pc-design.md`.
```

- [ ] **Step 3: Full verification**

```bash
cargo test -p cleaner-core -p cleanpc-helper
cargo xwin test -p cleaner-core --target x86_64-pc-windows-msvc
npm test
npm run tauri -- build --runner cargo-xwin --target x86_64-pc-windows-msvc
ls -la target/x86_64-pc-windows-msvc/release/bundle/nsis/
```
Expected: all tests PASS; one `*-setup.exe` listed.

- [ ] **Step 4: Copy installer to Windows and run the smoke test**

```bash
WINUSER=$(cmd.exe /c 'echo %USERNAME%' 2>/dev/null | tr -d '\r')
cp target/x86_64-pc-windows-msvc/release/bundle/nsis/*-setup.exe "/mnt/c/Users/$WINUSER/Downloads/"
```
Install from Downloads and walk through every step of `docs/smoke-test.md`. Fix any failure (with a regression test in `cleaner-core` where possible) before committing.

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "docs: add README and manual smoke test; first release build"
```
