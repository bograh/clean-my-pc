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
        if items.is_empty() {
            return report;
        }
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

    #[test]
    fn clean_with_no_items_runs_nothing() {
        let runner = Arc::new(FakeRunner::new().installed(&["npm"]));
        let c = ctx(Env::rooted(std::path::Path::new("/x")), runner.clone());
        let report = npm().clean(&c, &[]);
        assert_eq!(report, CleanReport::new("npm"));
        assert!(runner.calls().is_empty(), "{:?}", runner.calls());
    }
}
