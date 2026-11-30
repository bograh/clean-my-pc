# Manual smoke test (run on every release)

Things that can't be automated: UAC, Docker Desktop, real WSL disks.

1. **Install** — run `Clean My PC_<ver>_x64-setup.exe`. It installs per-machine (Program Files) and asks for admin once. SmartScreen warns (unsigned): More info → Run anyway. App starts; Dashboard shows C: usage.
2. **UI under the CSP (release build)** — Dashboard drive bar renders with its width. Scan streams progress (rows appear as cleaners finish). Settings loads.
3. **Dry run** — Settings → Dry run on → Save. Scan → select everything visible → Clean → approve UAC. Summary says "Dry run complete". `docker system df` and C: free space are unchanged. Open log shows `[dry-run]` lines only.
4. **Docker stopped** — quit Docker Desktop. Scan. All Docker rows show "Docker engine is not running"; nothing else is affected. Restart Docker Desktop.
5. **Windows temp default** — on a machine with default permissions, the `Windows temporary files` row shows "size unknown" and is NOT pre-checked (so a default clean never prompts for UAC).
6. **UAC declined** — dry run off. Select only `Your temporary files` and `Windows temporary files`. Clean → click **No** on the UAC prompt. Summary: user temp freed > 0, Windows temp shows "declined" error. App remains usable.
7. **UAC accepted** — repeat 6 and approve. Windows temp freed ≥ 0 with no "declined" error. Locked files may be listed as errors, but an item that freed bytes counts as cleaned.
8. **Safe caches** — select npm, npx, Cargo, Docker build cache. Clean. Freed numbers roughly match Review sizes; `npm cache verify` still works; `docker builder du` is near zero.
9. **Stale project** — in PowerShell:
   `mkdir $env:USERPROFILE\Code\zz-smoke\node_modules\x; "{}" > $env:USERPROFILE\Code\zz-smoke\package.json; "x" > $env:USERPROFILE\Code\zz-smoke\node_modules\x\a.js; Get-ChildItem -Recurse $env:USERPROFILE\Code\zz-smoke | % { $_.LastWriteTime = (Get-Date).AddDays(-60) }; (Get-Item $env:USERPROFILE\Code\zz-smoke).LastWriteTime = (Get-Date).AddDays(-60)`
   Scan → `node_modules in ...\zz-smoke` appears under Inactive projects. Clean it → folder gone, `package.json` remains. Delete `zz-smoke`.
10. **Excluded path** — add `%USERPROFILE%\Code\zz-smoke` (expanded) to "Never touch", recreate step 9 → item no longer listed.
11. **WSL caches** — Review lists `Ubuntu — npm cache` etc. Clean `Ubuntu — /tmp entries...` → succeeds (runs as root inside WSL).
12. **Compact virtual disks** — note C: free space and the size of `ext4.vhdx`. Select `Shrink WSL & Docker virtual disks`. Confirm shows the shutdown warning. Approve UAC. Wait (minutes). C: free space increases; Summary shows freed bytes for `wsl-compact`. Reopen a WSL terminal and restart Docker Desktop — both work.
13. **Log** — Summary → Open log opens Explorer on `%LOCALAPPDATA%\clean-my-pc\logs\clean-*.log`. If testable, repeat with a user profile path that contains a space.
14. **Corrupt settings** — quit the app. Write `{bad` to `%AppData%\clean-my-pc\settings.json`. Launch. The corrupt-settings banner shows, and `settings.json.bak` exists next to it.
