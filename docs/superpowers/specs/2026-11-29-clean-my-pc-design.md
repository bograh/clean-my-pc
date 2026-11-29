# Clean My PC — Design Spec

**Date:** 2026-11-29
**Status:** Approved (pending written-spec review)

## 1. Goal

A native Windows desktop app that reclaims disk space used by developer tooling and system junk:
Docker build caches/images/containers, npm/npx and other package-manager caches, stale project
build artifacts (Rust `target/`, `node_modules/`, …) on both Windows and WSL, Windows temp files,
and WSL virtual disks (`ext4.vhdx`) that never shrink on their own.

Workflow is always **Scan → Review → Confirm → Clean → Summary**. Nothing is deleted without the
user confirming a reviewed selection.

### Non-goals (v1)

- macOS/Linux builds (architecture allows it later; not built or tested now).
- Registry cleaning, startup-program management, app uninstalling, browser caches.
- Scheduled/background cleaning.
- Recycle-Bin-based undo (deletions are permanent; dry-run mode exists instead).

## 2. Tech stack

- **Tauri 2** desktop shell.
- **Rust** backend: all scanning, size calculation, deletion, and external-command execution.
- **React + TypeScript** (Vite) frontend: display and selection only; holds no cleaning logic.
- Developed **and built entirely inside WSL** (repo at `~/Code/clean-my-pc`, WSL git identity).
  The Windows installer is cross-compiled from WSL (target `x86_64-pc-windows-msvc` via
  `cargo-xwin`; see §8) and copied to Windows to install. No toolchain is required on Windows.

## 3. Architecture

```
React UI ──(Tauri commands + events)──> src-tauri ──> cleaner-core
                                                       ├─ std::fs        (temp, caches, project dirs)
                                                       ├─ CommandRunner  (docker, npm, go, wsl, …)
                                                       └─ helper launch  (cleanpc-helper.exe via UAC)
```

### Repo layout

```
clean-my-pc/
  Cargo.toml                 # workspace
  crates/cleaner-core/       # library: Cleaner trait, cleaners/, scanner, safety, settings, report
  crates/helper/             # cleanpc-helper.exe — elevated actions only
  src-tauri/                 # Tauri app: commands/events wrapping cleaner-core
  src/                       # React + TS UI
```

### Core types (cleaner-core)

```rust
enum Category { DevCaches, Docker, StaleProjects, Windows, Wsl }
enum Risk { Safe, Review, Dangerous }

struct Item {
    id: String,            // stable within a scan
    cleaner_id: String,
    label: String,         // human text, e.g. "node_modules in C:\…\my-app"
    path: Option<PathBuf>, // None for command-only items (e.g. docker build cache)
    size_bytes: u64,
    last_modified: Option<SystemTime>,
    risk: Risk,
    requires_admin: bool,
}

trait Cleaner: Send + Sync {
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn category(&self) -> Category;
    fn detect(&self, ctx: &Ctx) -> Availability;   // Available | NotInstalled | Unavailable(reason)
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>>;
    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport; // freed bytes, skipped, errors
}
```

`Ctx` carries settings, the `CommandRunner`, a `Safety` guard, a dry-run flag, a cancellation
token, and a progress sink.

- **Registry:** a single list of all `Box<dyn Cleaner>`; adding a cleaner = one new file + one
  registry line.
- **Scanner:** runs `detect` + `scan` for all enabled cleaners in parallel (rayon); directory
  sizing uses `jwalk` with symlink/junction following disabled. Progress streamed as Tauri events.
- **Executor:** runs `clean` per cleaner; non-admin cleaners in-process, admin items batched into a
  single helper invocation; WSL vhdx compaction always runs last.
- **CommandRunner trait:** `run(program, args, timeout) -> Output`. Real impl spawns processes
  (hidden window); test impl records calls and returns canned output.
- **Prefer native tool commands** (`npm cache clean --force`, `docker builder prune`, …) over raw
  deletion when the tool provides one; raw deletion is the fallback.

### Elevated helper (`cleanpc-helper.exe`)

- The main app never runs elevated.
- When admin items are selected, the app writes a JSON action file to a temp path and launches the
  helper via `ShellExecuteW` with the `runas` verb (one UAC prompt per clean).
- The helper accepts only a fixed enum of actions — no arbitrary paths:
  `CleanWindowsTemp`, `CleanCrashDumps`, `CleanWindowsUpdateCache`, `CompactVhd { distro }`.
  vhdx paths are resolved by the helper itself from the registry
  (`HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss`), and must end in `.vhdx`.
- The helper writes a JSON result file; the app reads it and merges it into the summary.
- If the user declines UAC, admin items are reported as "skipped (elevation declined)".

## 4. Cleaner catalog (v1)

| Category | Cleaner | Method | Risk | Admin |
|---|---|---|---|---|
| Dev caches | npm / npx | `npm cache clean --force`; delete `%LocalAppData%\npm-cache\_npx` | Safe | – |
| | yarn | `yarn cache clean` | Safe | – |
| | pnpm | `pnpm store prune` | Safe | – |
| | pip | `pip cache purge` | Safe | – |
| | Cargo | delete `%USERPROFILE%\.cargo\registry\{cache,src}`, `.cargo\git\checkouts` | Safe | – |
| | Go | `go clean -cache` (Safe), `go clean -modcache` (Review) | Safe/Review | – |
| | Maven | delete `%USERPROFILE%\.m2\repository` | Review | – |
| | Gradle | delete `%USERPROFILE%\.gradle\caches` | Review | – |
| Docker | Build cache | `docker builder prune -af` | Safe | – |
| | Stopped containers | `docker container prune -f` | Safe | – |
| | Dangling images | `docker image prune -f` | Safe | – |
| | Unused images | listed per image from `docker image ls`; removed with `docker image rm <id>` | Review | – |
| | Unused volumes | listed per volume; `docker volume rm <name>` | Dangerous | – |
| Stale projects | Build artifact dirs | see §4.1 | Review | – |
| Windows | User temp | delete entries in `%TEMP%` older than 24h; skip locked | Safe | – |
| | Windows temp | same for `C:\Windows\Temp` | Safe | ✔ |
| | Crash dumps / WER | `%LocalAppData%\CrashDumps`, `C:\ProgramData\Microsoft\Windows\WER\{ReportArchive,ReportQueue}` | Safe | ✔ (ProgramData part) |
| | Windows Update cache | stop `wuauserv` → clear `C:\Windows\SoftwareDistribution\Download` → start `wuauserv` | Review | ✔ |
| | Recycle Bin | `SHQueryRecycleBinW` for size; `SHEmptyRecycleBinW` to empty | Review | – |
| WSL | In-distro caches | per running/installed user distro (not `docker-desktop`): `wsl -d <d> -- sh -c '…'` for `~/.npm/_cacache`, `~/.cache`, `~/.cargo/registry/{cache,src}`, `/tmp` files >24h, `apt-get clean` (via `-u root`) | Safe (apt: Review) | – |
| | Compact vhdx | `wsl --shutdown`, then `Optimize-VHD -Mode Full` if Hyper-V module present, else `diskpart` `compact vdisk`; for each distro incl. `docker-desktop` | Review | ✔ |

Detection: a command cleaner is `NotInstalled` if its binary isn't on PATH; Docker cleaners are
`Unavailable("Docker daemon not running")` if `docker info` fails. Unavailable cleaners appear
greyed out, never as errors.

Docker sizes come from `docker system df -v --format json` (build cache, images, volumes) and
`docker container ls -a --filter status=exited --format json`.

### 4.1 Stale project artifacts

- **Scan roots** (settings): default `%USERPROFILE%\Code` (if it exists) and
  `\\wsl$\<default-distro>\home\<wsl-user>` (if reachable).
- **Targets:** a directory with a given name counts only if a marker exists in its parent:

  | Dir | Marker in parent |
  |---|---|
  | `node_modules`, `.next`, `.turbo`, `dist`, `build` | `package.json` |
  | `target` | `Cargo.toml` (or `pom.xml` for Maven) |
  | `build`, `.gradle` | `build.gradle` / `build.gradle.kts` |
  | `__pycache__`, `.venv`, `venv` | `pyproject.toml` / `requirements.txt` / `setup.py` (`__pycache__`: any `.py` sibling) |
  | `bin`, `obj` | `*.csproj` / `*.fsproj` |

- **Staleness:** project = the parent dir. Its "last activity" = newest mtime among the parent's
  files **excluding** the artifact directories themselves (shallow: parent's direct files plus
  `src/` if present). Stale if older than `stale_days` (default 30).
- The walk does not descend into found artifact dirs, `.git`, or symlinks/junctions.
- Each artifact dir is one `Item` with its total size.

## 5. UI flow

1. **Dashboard:** free/used per fixed drive; **Scan** button; last-clean summary.
2. **Scan:** category cards fill in live (running size, spinner); cancel button.
3. **Review:** tree Category → Cleaner → Items; columns: label/path, size, last modified, risk
   badge, 🛡 if admin. `Safe` pre-checked; `Review` unchecked; `Dangerous` hidden unless
   "Show advanced" is on. Footer: total selected size + **Clean**.
4. **Confirm dialog:** lists checked `Review`/`Dangerous` items, plus warnings: "WSL will be shut
   down" (vhdx), "Windows will ask for administrator permission" (admin items), "Dry run" banner.
5. **Clean progress → Summary:** freed bytes per cleaner (measured before/after where possible),
   skipped counts, errors with messages, **Open log** button.

**Settings page** (persisted at `%AppData%\clean-my-pc\settings.json`): scan roots,
`stale_days` (30), `temp_min_age_hours` (24), excluded paths, per-cleaner enable toggle,
show-advanced, dry-run.

## 6. Safety & error handling

- **Safety guard** (`Safety::check(path, allowed_root)`) runs before every filesystem deletion:
  1. Canonicalize the path (resolving `\\?\` / UNC forms).
  2. Must be strictly inside the cleaner's declared allowed root.
  3. Must not equal or be an ancestor of any hard-denied path: drive roots, `C:\Windows`,
     `C:\Program Files`, `C:\Program Files (x86)`, `C:\ProgramData`, `%USERPROFILE%`,
     `%AppData%`, `%LocalAppData%`, `\\wsl$\<distro>` root and `/home/<user>` in it. (Allowed
     subfolders like `C:\Windows\Temp` pass because the check is "not equal to / not an ancestor
     of", combined with rule 2.)
  4. Not in the user's excluded paths.
  Failure → item skipped and logged; never deleted.
- Deletion never follows symlinks/junctions (removes the link, not the target).
- Locked/in-use files: skipped and counted; never fatal.
- Each cleaner is isolated: a panic or error in one is caught and reported; others continue.
- External commands: 10-minute timeout (vhdx compaction: 60 min); stderr surfaced in summary.
- **Dry-run:** full scan and executor path, but deletion/commands replaced by logging.
- **Log:** `%LocalAppData%\clean-my-pc\logs\clean-<timestamp>.log` — every path removed, every
  command run, bytes freed, errors.

## 7. Testing

- **cleaner-core unit tests** (platform-neutral logic: `cargo test` on Linux; Windows-specific code: `cargo xwin test
  --target x86_64-pc-windows-msvc`, whose test `.exe` runs directly on Windows via WSL interop):
  - Filesystem cleaners against `tempfile` fixture trees: stale vs fresh projects, marker
    detection, nested projects, artifact dirs not descended into, age filtering for temp.
  - Safety guard: denylist rejection, path-outside-root rejection, `..` traversal, symlink /
    junction not followed.
  - Command cleaners with a recording `CommandRunner`: exact command lines, parsing of
    `docker system df` / `docker image ls` JSON fixtures, NotInstalled/Unavailable detection.
  - Executor: one cleaner failing doesn't stop others; vhdx runs last; dry-run deletes nothing.
- **helper:** action-file parsing, rejection of unknown actions, dry-run execution.
- **Frontend:** Vitest for selection-tree state (defaults by risk, totals, advanced toggle).
- **Manual smoke checklist** (in repo): UAC accept/decline, vhdx compaction with Docker Desktop
  running, Docker daemon stopped, real dry-run against the dev machine.

## 8. Build & setup (all in WSL)

**One-time setup in WSL**
- `sudo apt install clang lld llvm nsis` (clang/lld-link/llvm-rc for MSVC-target linking and
  resources; `makensis` for the installer).
- `rustup target add x86_64-pc-windows-msvc`
- `cargo install --locked cargo-xwin` (downloads the MSVC CRT + Windows SDK headers/libs on first use;
  accepts the Microsoft license on your behalf—acceptable for personal use).
- `cargo install --locked tauri-cli --version "^2"`; Node already present.

**Day-to-day**
- UI work: `npm run dev` (Vite) plus the Tauri app. Windows-specific cleaners only work in a
  Windows build, so the dev loop builds the Windows debug exe with
  `cargo tauri dev --runner cargo-xwin --target x86_64-pc-windows-msvc`; the exe launches on the
  Windows desktop via interop and loads the Vite server through WSL2's localhost forwarding.
  **This is verified as the first plan task**; fallback is to build a debug exe with
  `cargo tauri build --debug …` and run it from WSL.
- Cleaners that could run on Linux (Docker, npm, stale-project scanning logic) are written
  platform-neutral where it costs nothing, but v1 only ships and supports Windows.

**Release**
- `cargo tauri build --runner cargo-xwin --target x86_64-pc-windows-msvc` → NSIS installer at
  `target/x86_64-pc-windows-msvc/release/bundle/nsis/*-setup.exe`.
- Copy it to Windows (e.g. `cp … /mnt/c/Users/BernardOgrah/Downloads/`) and run it. The installer
  is unsigned in v1, so SmartScreen shows a warning (More info → Run anyway).
- `cleanpc-helper.exe` is built for the same target and bundled as a Tauri sidecar/resource.
