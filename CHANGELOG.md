# Changelog

All notable changes to Clean My PC. Versions follow [Semantic Versioning](https://semver.org/).

## [0.1.0] — unreleased

First version.

### Added

- Scan → Review → Confirm → Clean → Summary flow, with dry-run mode, a settings screen and a log for every clean.
- Cleaners for npm, npx, Yarn, pnpm, pip, Go, Cargo, Maven and Gradle caches.
- Docker cleaners: build cache, unused and dangling images, stopped containers, unused volumes.
- Build folders in inactive projects, on Windows and in WSL.
- Windows temp files, crash dumps, Windows Update cache and Recycle Bin.
- Caches inside WSL distros, and compaction of WSL and Docker virtual disks.
- Elevated helper (`cleanpc-helper.exe`) that runs a fixed set of admin actions after a UAC prompt.
- Sidebar layout and redesigned screens.
- App and browser caches (Edge, Chrome, Brave, Teams, Slack, Discord), VS Code/Cursor and JetBrains caches, NuGet caches, the thumbnail cache, and more WSL targets (Go modules, pnpm, bun, Yarn, Maven, Gradle, editor servers, old system logs).
- The Summary reports space freed on the Windows drive separately from space freed inside virtual disks, and shows the measured change in free space; the confirm dialog offers to shrink virtual disks when needed.

### Fixed

- Space freed inside WSL/Docker virtual disks was reported as freed on the PC.
- pnpm and bun stores were sized by folder size instead of the space deleting them actually frees.
- Partly failed WSL cleanups reported nothing freed; already-removed Docker containers were reported as errors.
- Items are counted as cleaned when they freed bytes; items of unknown size are no longer pre-selected.
- Untagged Docker images are deduplicated, and multi-tagged images get unique ids.
- The elevated helper honours user exclusions and is hardened against same-user tampering.
- Inactive-project scanning never descends into dot-named folders (tool state in a WSL home).
- Admin item offered when Windows temp, update or crash-dump folders can't be listed without elevation.
- Restrictive content security policy for the app window.
