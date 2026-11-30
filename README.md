# Clean My PC

Clean My PC is a Windows desktop app for developers that finds and removes the disk space eaten by build tools, package caches, Docker, WSL and everyday system junk.

## What it can do

- **Package caches:** npm, npx, Yarn, pnpm, pip, Go, Cargo, Maven, Gradle and NuGet.
- **Editor and IDE caches:** VS Code, Cursor and JetBrains IDEs (caches, indexes, logs and old IDE versions).
- **Docker:** build cache, unused and dangling images, stopped containers and unused volumes.
- **Inactive projects:** `node_modules`, `target`, `dist`, `.venv` and other build folders in projects you haven't touched, on Windows and in WSL.
- **App and browser caches:** Edge, Chrome, Brave, Teams, Slack and Discord.
- **Windows junk:** temp files, crash dumps, Windows Update downloads, the thumbnail cache and the Recycle Bin.
- **Inside WSL:** caches and old system logs in each distro.
- **Shrinks virtual disks:** compacts WSL and Docker virtual disks, which never get smaller on their own.
- **Honest totals:** reports space freed on the Windows drive separately from space freed inside virtual disks, and shows the measured change in free space.

## How it works

Flow: **Scan → Review → Confirm → Clean → Summary**.

- Nothing is deleted until you confirm.
- Safe items are pre-selected, except items whose size is unknown; risky ones never are.
- Space freed inside WSL or Docker lives in a virtual disk file, so Windows gets it back only once that disk is shrunk. The confirm dialog offers to add the shrink step when it's missing.
- Admin-only work runs in a separate helper after a UAC prompt; the app itself never runs elevated.
- Dry-run mode is in Settings.
- Every clean writes a log to `%LOCALAPPDATA%\clean-my-pc\logs`.

## Development

All development happens in WSL. Set up the toolchain first (see [Install](#install), step 1).

Tests:

    cargo test -p cleaner-core -p cleanpc-helper      # fast, Linux
    CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER=$PWD/scripts/winrun.sh \
      cargo xwin test -p cleaner-core --target x86_64-pc-windows-msvc   # Windows, via WSL interop
    npm test

The runner variable is required for `cargo xwin test`, otherwise cargo-xwin tries to use wine. Do not run `cargo test --workspace`.

Run the app (opens a Windows window). This builds the debug helper first and sets the runner for you:

    npm run tauri:dev

Other scripts: `npm run helper` (release helper), `npm run helper:debug`, `npm run build` (tsc + vite).

Before releasing, walk through [`docs/smoke-test.md`](docs/smoke-test.md). Changes are recorded in [`CHANGELOG.md`](CHANGELOG.md).

### Project layout

- `crates/cleaner-core`: all cleaning logic (cleaners, safety guard, engine). Platform-neutral and fully unit-tested.
- `crates/helper`: `cleanpc-helper.exe`, runs the fixed set of elevated actions.
- `src-tauri`: Tauri commands wrapping the engine.
- `src`: React UI.
- Design: [`docs/superpowers/specs/2026-11-29-clean-my-pc-design.md`](docs/superpowers/specs/2026-11-29-clean-my-pc-design.md).

## Install

There is no prebuilt download yet: you build the installer from source in WSL, then run it on Windows.

### Requirements

| Requirement | Needed for | Notes |
|---|---|---|
| Windows, 64-bit (x64) | Running the app | The installer installs per-machine (Program Files) and asks for admin once. |
| WSL with a Linux distro | Building the installer | All build commands run inside WSL. |
| `clang`, `lld`, `llvm`, `nsis` | Building the installer | Installed with `apt` in step 1. |
| Rust with the `x86_64-pc-windows-msvc` target | Building the installer | Added with `rustup` in step 1. |
| `cargo-xwin` | Cross-compiling for Windows | May need a `clang-cl` symlink (step 1). |
| Node.js and npm | Building the UI | Dependencies installed with `npm install`. |
| Docker Desktop | Optional | Only needed for the Docker cleaners. |

### Steps

1. **Set up the build tools** (once, in WSL, from the repository root):

       sudo apt install -y clang lld llvm nsis
       rustup target add x86_64-pc-windows-msvc
       cargo install --locked cargo-xwin
       npm install

   If `cargo-xwin` can't find `clang-cl`, add a symlink, for example `ln -s $(which clang) ~/.local/bin/clang-cl`.

2. **Build the installer:**

       npm run tauri -- build --runner cargo-xwin --target x86_64-pc-windows-msvc

3. **Copy it to Windows** (replace `<you>` with your Windows user name):

       cp target/x86_64-pc-windows-msvc/release/bundle/nsis/*-setup.exe /mnt/c/Users/<you>/Downloads/

4. **Run `Clean My PC_<version>_x64-setup.exe`** from your Downloads folder and approve the admin prompt. The installer is unsigned, so SmartScreen warns: choose **More info → Run anyway**.
