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
        if items.is_empty() {
            return report;
        }
        for item in items {
            let (Some(path), Some(root)) = (&item.path, item.meta("root")) else { continue };
            ctx.remove(path, Path::new(root), &mut report);
        }
        report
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
    #[allow(deprecated)] // filetime's set_file_mtime is deprecated upstream; kept for brevity
    use filetime::{set_file_mtime, FileTime};

    #[allow(deprecated)] // filetime's set_file_mtime is deprecated upstream; kept for brevity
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
    fn clean_with_no_items_runs_nothing() {
        let fx = fixture(|root| {
            write_file(&root.join("p/Cargo.toml"), 1);
            write_file(&root.join("p/target/x"), 100);
        });
        let report = StaleProjectsCleaner.clean(&fx.ctx, &[]);
        assert_eq!(report, CleanReport::new("stale-projects"));
        assert!(fx.root.join("p/target/x").exists());
    }

    #[test]
    fn unavailable_without_roots() {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&fs::canonicalize(d.path()).unwrap());
        let c = ctx_with(env, FakeRunner::new(), Settings::default());
        assert!(matches!(StaleProjectsCleaner.detect(&c), Availability::Unavailable(_)));
    }
}
