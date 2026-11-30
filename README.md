# Clean My PC

Windows desktop app that frees disk space used by developer tools and system junk: Docker build cache/images/containers/volumes, npm/npx/yarn/pnpm/pip/Go/Cargo/Maven/Gradle/NuGet caches, VS Code/Cursor and JetBrains IDE caches, browser/Teams/Slack/Discord caches, build folders in inactive projects (Windows and WSL), Windows temp/crash dumps/update cache/thumbnail cache/Recycle Bin, caches and old logs inside WSL distros, and WSL/Docker virtual disks that never shrink on their own.

Space freed inside WSL or Docker (their caches, images, WSL project folders) lives in a virtual disk file, so Windows only gets it back once that disk is shrunk. The Summary reports it separately from what actually left the Windows drive, shows the measured change in free space, and the confirm dialog offers to add the shrink step when it is missing.

Flow: **Scan → Review → Confirm → Clean → Summary**. Safe items are pre-selected (except items whose size is unknown); risky ones never are. Admin-only work runs in a separate helper after a UAC prompt; the app itself never runs elevated. Dry-run mode is in Settings. The installer installs per-machine (Program Files) and asks for admin once.

## Develop (in WSL)

One-time setup:

    sudo apt install -y clang lld llvm nsis
    rustup target add x86_64-pc-windows-msvc
    cargo install --locked cargo-xwin
    npm install

`cargo-xwin` may need a `clang-cl` symlink (e.g. `ln -s $(which clang) ~/.local/bin/clang-cl`).

Tests:

    cargo test -p cleaner-core -p cleanpc-helper      # fast, Linux
    CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER=$PWD/scripts/winrun.sh \
      cargo xwin test -p cleaner-core --target x86_64-pc-windows-msvc   # Windows, via WSL interop
    npm test

The runner variable is required for `cargo xwin test`, otherwise cargo-xwin tries to use wine. Do not run `cargo test --workspace`.

Run the app (opens a Windows window). This builds the debug helper first and sets the runner for you:

    npm run tauri:dev

Other scripts: `npm run helper` (release helper), `npm run helper:debug`, `npm run build` (tsc + vite).

Release installer:

    npm run tauri -- build --runner cargo-xwin --target x86_64-pc-windows-msvc
    cp target/x86_64-pc-windows-msvc/release/bundle/nsis/*-setup.exe /mnt/c/Users/<you>/Downloads/

Before releasing, walk through `docs/smoke-test.md`.

## Layout

- `crates/cleaner-core` — all cleaning logic (cleaners, safety guard, engine). Platform-neutral and fully unit-tested.
- `crates/helper` — `cleanpc-helper.exe`, runs the fixed set of elevated actions.
- `src-tauri` — Tauri commands wrapping the engine.
- `src` — React UI.
- Design: `docs/superpowers/specs/2026-11-29-clean-my-pc-design.md`.
