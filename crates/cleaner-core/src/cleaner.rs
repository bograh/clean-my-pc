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

    /// Removes one selected item. Counts 1 in `items_cleaned` when it freed bytes or was removed
    /// completely, and 1 in `skipped` when Safety refused it or nothing could be removed. Per-file
    /// failures (locked or in-use files) are listed in `errors` but do not make the item skipped.
    pub fn remove(&self, path: &Path, allowed_root: &Path, report: &mut CleanReport) {
        let part = self.remove_part(path, allowed_root, report);
        if !part.refused && part.counts_as_cleaned() {
            report.items_cleaned += 1;
        } else {
            report.skipped += 1;
        }
    }

    /// Removes part of an item (bytes and errors are reported, item counts are left to the caller,
    /// see `Removal::counts_as_cleaned`).
    pub fn remove_part(&self, path: &Path, allowed_root: &Path, report: &mut CleanReport) -> Removal {
        let prefix = if self.dry_run { "[dry-run] " } else { "" };
        match safe_remove(&self.safety, path, allowed_root, self.dry_run) {
            Err(e) => {
                report.errors.push(e.to_string());
                self.note(format!("refused {}: {e}", path.display()));
                Removal { complete: false, refused: true, freed: 0 }
            }
            Ok(s) => {
                report.bytes_freed += s.bytes_freed;
                if let Some(e) = s.first_error {
                    report.errors.push(e);
                }
                self.note(format!("{prefix}removed {} ({} bytes, {} skipped)", path.display(), s.bytes_freed, s.skipped));
                Removal { complete: s.skipped == 0, refused: false, freed: s.bytes_freed }
            }
        }
    }

    /// Removes every direct child of `dir`, keeping `dir` itself. The whole directory is one item.
    pub fn remove_children(&self, dir: &Path, report: &mut CleanReport) {
        match std::fs::read_dir(dir) {
            Ok(entries) => {
                let mut total = Removal { complete: true, refused: false, freed: 0 };
                for entry in entries.flatten() {
                    total.merge(self.remove_part(&entry.path(), dir, report));
                }
                if total.counts_as_cleaned() {
                    report.items_cleaned += 1;
                } else {
                    report.skipped += 1;
                }
            }
            Err(e) => {
                report.skipped += 1;
                report.errors.push(format!("{}: {e}", dir.display()));
            }
        }
    }
}

/// Outcome of removing (part of) one item.
#[derive(Debug, Clone, Copy)]
pub struct Removal {
    pub complete: bool,
    /// Safety refused the path outright.
    pub refused: bool,
    pub freed: u64,
}

impl Removal {
    pub fn merge(&mut self, other: Removal) {
        self.complete &= other.complete;
        self.refused |= other.refused;
        self.freed += other.freed;
    }

    /// An item counts as cleaned when it was removed completely or freed bytes; per-file failures
    /// alone do not make it skipped.
    pub fn counts_as_cleaned(&self) -> bool {
        self.complete || self.freed > 0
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
        assert_eq!(r.items_cleaned, 1, "one selected item, not one per child");
        assert_eq!(r.skipped, 0);
        assert!(target.exists());
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
    }

    #[test]
    fn remove_counts_skipped_when_safety_refuses_the_item() {
        let d = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(d.path()).unwrap();
        let c = ctx(Env::rooted(&root.join("env")), FakeRunner::new());
        // A path outside the allowed root is refused by Safety: whole item skipped.
        let other = root.join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("a.bin"), vec![0u8; 4]).unwrap();
        let mut r = CleanReport::new("x");
        c.remove(&other, &root.join("elsewhere"), &mut r);
        assert_eq!((r.items_cleaned, r.skipped), (0, 1));
        assert!(!r.errors.is_empty());
    }

    #[test]
    fn removal_counts_cleaned_only_when_complete_or_bytes_freed() {
        assert!(Removal { complete: false, refused: false, freed: 5 }.counts_as_cleaned());
        assert!(Removal { complete: true, refused: false, freed: 0 }.counts_as_cleaned());
        assert!(!Removal { complete: false, refused: false, freed: 0 }.counts_as_cleaned());
        let mut m = Removal { complete: true, refused: false, freed: 0 };
        m.merge(Removal { complete: false, refused: false, freed: 7 });
        assert!(m.counts_as_cleaned() && !m.complete && m.freed == 7);
    }
}
