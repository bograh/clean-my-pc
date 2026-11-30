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
    pub category: Category,
    pub warning: Option<&'static str>,
    pub targets: fn(&Env) -> Vec<PathBuf>,
}

impl PathCacheCleaner {
    /// A developer cache with no warning.
    pub fn dev(id: &'static str, name: &'static str, risk: Risk, targets: fn(&Env) -> Vec<PathBuf>) -> Self {
        PathCacheCleaner { id, name, risk, category: Category::DevCaches, warning: None, targets }
    }
}

impl Cleaner for PathCacheCleaner {
    fn id(&self) -> &'static str {
        self.id
    }
    fn name(&self) -> &'static str {
        self.name
    }
    fn category(&self) -> Category {
        self.category
    }
    fn warning(&self) -> Option<&'static str> {
        self.warning
    }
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
            let Some(path) = &item.path else {
                report.skipped += 1;
                report.errors.push(format!("{}: missing path", item.label));
                continue;
            };
            let root = path.parent().unwrap_or(path);
            ctx.remove(path, root, &mut report);
        }
        report
    }
}

pub fn all() -> Vec<Box<dyn Cleaner>> {
    vec![
        Box::new(PathCacheCleaner::dev("cargo", "Cargo registry & git cache", Risk::Safe, |e| {
            let c = e.user_profile.join(".cargo");
            vec![c.join("registry").join("cache"), c.join("registry").join("src"), c.join("git").join("checkouts")]
        })),
        Box::new(PathCacheCleaner::dev("npx", "npx package cache", Risk::Safe, |e| vec![e.local_app_data.join("npm-cache").join("_npx")])),
        Box::new(PathCacheCleaner::dev("maven", "Maven local repository", Risk::Review, |e| vec![e.user_profile.join(".m2").join("repository")])),
        Box::new(PathCacheCleaner::dev("gradle", "Gradle caches", Risk::Review, |e| vec![e.user_profile.join(".gradle").join("caches")])),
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
    fn item_without_path_is_skipped_with_error() {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&std::fs::canonicalize(d.path()).unwrap());
        let c = ctx(env, FakeRunner::new());
        let orphan = Item::new("cargo", "x", "orphan", 10, Risk::Safe);
        let report = cargo().clean(&c, &[orphan]);
        assert_eq!(report.skipped, 1);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.items_cleaned, 0);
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
