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
    let entries = entries_older_than(dir, hours(ctx));
    let size: u64 = entries.iter().map(|p| dir_size(p)).sum();
    if entries.is_empty() || size == 0 {
        return None;
    }
    let label = format!("{} items older than {}h in {}", entries.len(), ctx.settings.temp_min_age_hours, dir.display());
    Some(Item::new(cleaner_id, "old", label, size, Risk::Safe).with_path(dir))
}

/// True if `dir` exists but cannot be listed by this (unelevated) process, e.g. C:\\Windows\\Temp.
fn unlistable(dir: &Path) -> bool {
    dir.is_dir() && matches!(std::fs::read_dir(dir), Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied)
}

/// Admin item standing in for a directory we are not allowed to measure; the helper sizes it while cleaning.
fn unknown_size_admin_item(cleaner_id: &str, key: &str, label: impl Into<String>, dir: &Path, risk: Risk) -> Item {
    Item::new(cleaner_id, key, label, 0, risk).with_path(dir).with_meta("sizeUnknown", "true").admin()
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
    if items.is_empty() {
        return r;
    }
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
    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut report = CleanReport::new(self.id());
        if items.is_empty() {
            return report;
        }
        // Each entry is still checked by safe_remove against the real temp folder as the allowed root.
        let temp = ctx.env.temp.clone();
        for item in items {
            let Some(dir) = &item.path else {
                report.skipped += 1;
                report.errors.push(format!("{}: missing path", item.label));
                continue;
            };
            let mut total = crate::cleaner::Removal { complete: true, refused: false, freed: 0 };
            for entry in entries_older_than(dir, hours(ctx)) {
                total.merge(ctx.remove_part(&entry, &temp, &mut report));
            }
            if total.counts_as_cleaned() {
                report.items_cleaned += 1;
            } else {
                report.skipped += 1;
            }
        }
        report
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
        let dir = windows_temp(&ctx.env);
        if unlistable(&dir) {
            let label = "Windows temp files (size measured during cleaning)";
            return Ok(vec![unknown_size_admin_item(self.id(), "old", label, &dir, Risk::Safe)]);
        }
        Ok(old_entries_item(self.id(), &dir, ctx).map(Item::admin).into_iter().collect())
    }
    fn clean(&self, _ctx: &Ctx, items: &[Item]) -> CleanReport {
        admin_only_report(self.id(), items)
    }
    fn elevated_actions(&self, ctx: &Ctx, _items: &[Item]) -> Vec<ElevatedAction> {
        vec![ElevatedAction::CleanWindowsTemp { min_age_hours: ctx.settings.temp_min_age_hours }]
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
        let user_dir = ctx.env.local_app_data.join("CrashDumps");
        let mut dirs: Vec<(PathBuf, bool)> = vec![(user_dir, false)];
        dirs.extend(wer_dirs(&ctx.env).into_iter().map(|d| (d, true)));
        Ok(dirs
            .into_iter()
            .filter_map(|(dir, admin)| {
                if admin && unlistable(&dir) {
                    let label = format!("{} (size measured during cleaning)", dir.display());
                    return Some(unknown_size_admin_item(self.id(), &dir.to_string_lossy(), label, &dir, Risk::Safe));
                }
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
        if items.is_empty() {
            return report;
        }
        for item in items.iter().filter(|i| !i.requires_admin) {
            let Some(dir) = &item.path else {
                report.skipped += 1;
                report.errors.push(format!("{}: missing path", item.label));
                continue;
            };
            ctx.remove_children(dir, &mut report);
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
        let dir = wu_download(&ctx.env);
        if unlistable(&dir) {
            let label = format!("{} (size measured during cleaning)", dir.display());
            return Ok(vec![unknown_size_admin_item(self.id(), "download", label, &dir, Risk::Review)]);
        }
        let size = dir_size(&dir);
        if size == 0 {
            return Ok(vec![]);
        }
        Ok(vec![Item::new(self.id(), "download", dir.display().to_string(), size, Risk::Review).with_path(&dir).admin()])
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
        let out = ctx.powershell_cached(RECYCLE_SIZE_PS).map_err(|e| e.to_string())?;
        let size: u64 = out.stdout.trim().parse().unwrap_or(0);
        if size == 0 {
            return Ok(vec![]);
        }
        Ok(vec![Item::new(self.id(), "all", "Files in the Recycle Bin (all drives)", size, Risk::Review)])
    }
    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut report = CleanReport::new(self.id());
        if items.is_empty() {
            return report;
        }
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
    #[allow(deprecated)] // filetime's set_file_mtime is deprecated upstream; kept for brevity
    use filetime::{set_file_mtime, FileTime};
    use std::sync::Arc;

    #[allow(deprecated)] // filetime's set_file_mtime is deprecated upstream; kept for brevity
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
        assert_eq!(report.items_cleaned, 1);
        assert!(env.temp.join("new.tmp").exists());
        assert!(!env.temp.join("old.tmp").exists());
    }

    #[test]
    fn user_temp_counts_one_item_regardless_of_entries() {
        let (_d, env) = setup();
        for n in ["a.tmp", "b.tmp", "c.tmp"] {
            write_file(&env.temp.join(n), 10);
            old(&env.temp.join(n));
        }
        let c = ctx(env, FakeRunner::new());
        let items = UserTempCleaner.scan(&c).unwrap();
        let report = UserTempCleaner.clean(&c, &items);
        assert_eq!(report.bytes_freed, 30);
        assert_eq!(report.items_cleaned, 1);
        assert_eq!(report.skipped, 0);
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

    /// chmod 000 the dir; returns false (test should skip) if permissions are not enforced (root).
    #[cfg(unix)]
    fn deny_listing(dir: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::read_dir(dir).is_err()
    }

    #[cfg(unix)]
    fn restore(dir: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unlistable_windows_temp_is_offered_as_unknown_size_admin_item() {
        let (_d, env) = setup();
        let wt = windows_temp(&env);
        if !deny_listing(&wt) {
            return;
        }
        let c = ctx(env, FakeRunner::new());
        let items = WindowsTempCleaner.scan(&c).unwrap();
        restore(&wt);
        assert_eq!(items.len(), 1);
        assert!(items[0].requires_admin);
        assert_eq!(items[0].size_bytes, 0);
        assert_eq!(items[0].meta("sizeUnknown"), Some("true"));
        assert_eq!(items[0].label, "Windows temp files (size measured during cleaning)");
        assert_eq!(WindowsTempCleaner.elevated_actions(&c, &items), vec![ElevatedAction::CleanWindowsTemp { min_age_hours: 24 }]);
    }

    #[cfg(unix)]
    #[test]
    fn unlistable_update_cache_and_wer_dirs_are_offered() {
        let (_d, env) = setup();
        let wu = wu_download(&env);
        let wer = wer_dirs(&env)[0].clone();
        let ok = deny_listing(&wu) & deny_listing(&wer);
        if !ok {
            restore(&wu);
            restore(&wer);
            return;
        }
        let c = ctx(env, FakeRunner::new());
        let wu_items = WindowsUpdateCleaner.scan(&c).unwrap();
        let dump_items = CrashDumpsCleaner.scan(&c).unwrap();
        restore(&wu);
        restore(&wer);
        assert_eq!(wu_items.len(), 1);
        assert!(wu_items[0].requires_admin);
        assert_eq!(wu_items[0].meta("sizeUnknown"), Some("true"));
        assert_eq!(dump_items.len(), 1, "{dump_items:?}");
        assert!(dump_items[0].requires_admin);
        assert_eq!(dump_items[0].meta("sizeUnknown"), Some("true"));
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

    #[test]
    fn clean_with_no_items_runs_nothing() {
        let (_d, env) = setup();
        let r = Arc::new(FakeRunner::new().installed(&["powershell"]));
        let c = ctx(env, r.clone());
        let cleaners: Vec<Box<dyn Cleaner>> = all();
        for cl in &cleaners {
            assert_eq!(cl.clean(&c, &[]), CleanReport::new(cl.id()), "{}", cl.id());
        }
        assert!(r.calls().is_empty(), "{:?}", r.calls());
    }

    #[test]
    fn item_without_path_is_skipped_with_error() {
        let (_d, env) = setup();
        let c = ctx(env, FakeRunner::new());
        let orphan = Item::new("user-temp", "old", "orphan", 10, Risk::Safe);
        let report = UserTempCleaner.clean(&c, &[orphan]);
        assert_eq!(report.skipped, 1);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.bytes_freed, 0);

        let orphan = Item::new("crash-dumps", "x", "orphan", 10, Risk::Safe);
        let report = CrashDumpsCleaner.clean(&c, &[orphan]);
        assert_eq!(report.skipped, 1);
        assert_eq!(report.errors.len(), 1);
    }
}
