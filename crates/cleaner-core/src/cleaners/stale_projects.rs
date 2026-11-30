use crate::cleaner::{Cleaner, Ctx};
use crate::fsutil::{dir_size, display_path, mtime_ms, now_ms};
use crate::model::{wsl_distro_of, Availability, Category, CleanReport, Item, Risk};
use crate::safety::starts_with_ci;
use rayon::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 10;
/// Dot-named dirs (.git, .vscode-server, .bun, .cache, ...) are tool/VCS state, never project trees:
/// they are not descended into. Dot-named artifacts (.next, .venv, ...) are still matched by name.
fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

struct Rule {
    dir: &'static str,
    markers: &'static [&'static str],
}

const RULES: &[Rule] = &[
    Rule { dir: "node_modules", markers: &["package.json"] },
    Rule { dir: ".next", markers: &["package.json"] },
    Rule { dir: ".turbo", markers: &["package.json"] },
    Rule { dir: "dist", markers: &["package.json"] },
    Rule { dir: "build", markers: &["build.gradle", "build.gradle.kts"] },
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

/// Newest file mtime anywhere in the project tree. Symlinks are never followed, and artifact
/// dirs (by name, whatever their markers) and dot dirs are not counted. None if nothing is readable.
fn project_activity(project: &Path) -> Option<i64> {
    let mut newest = None;
    newest_file_mtime(project, 0, &mut newest);
    newest
}

fn newest_file_mtime(dir: &Path, depth: usize, newest: &mut Option<i64>) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_hidden(&name) || RULES.iter().any(|r| r.dir == name) {
                continue;
            }
            newest_file_mtime(&entry.path(), depth + 1, newest);
        } else if let Some(m) = entry.metadata().ok().as_ref().and_then(mtime_ms) {
            *newest = (*newest).max(Some(m));
        }
    }
}

/// True if `path` is inside an excluded path, or contains one.
fn touches_excluded(path: &Path, excluded: &[PathBuf]) -> bool {
    excluded.iter().any(|e| starts_with_ci(path, e) || starts_with_ci(e, path))
}

struct Candidate {
    path: PathBuf,
    root: PathBuf,
    activity: Option<i64>,
}

fn walk(dir: &Path, root: &Path, depth: usize, cutoff: i64, excluded: &[PathBuf], out: &mut Vec<Candidate>) {
    if depth > MAX_DEPTH || excluded.iter().any(|e| starts_with_ci(dir, e)) {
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
            if touches_excluded(&path, excluded) {
                continue;
            }
            let act = *activity.get_or_insert_with(|| project_activity(dir));
            if act.is_some_and(|a| a < cutoff) {
                out.push(Candidate { path, root: root.to_path_buf(), activity: act });
            }
        } else if !is_hidden(&name) && name != "node_modules" {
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
        // Walked paths come from canonical roots, so exclusions must be canonical too.
        let excluded: Vec<PathBuf> = ctx.settings.excluded_paths.iter().filter_map(|p| fs::canonicalize(p).ok()).collect();
        let roots: Vec<PathBuf> =
            ctx.settings.scan_roots.iter().filter_map(|r| fs::canonicalize(r).ok()).filter(|r| r.is_dir()).collect();
        let mut candidates = Vec::new();
        for root in &roots {
            walk(root, root, 0, cutoff, &excluded, &mut candidates);
        }
        // Overlapping scan roots reach the same artifact twice; keep the first.
        let mut seen = HashSet::new();
        candidates.retain(|c| seen.insert(c.path.clone()));
        Ok(candidates
            .into_par_iter()
            .map(|c| {
                let name = c.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let project = c.path.parent().map(display_path).unwrap_or_default();
                let item = Item::new(self.id(), &c.path.to_string_lossy(), format!("{name} in {project}"), dir_size(&c.path), Risk::Review)
                    .with_path(&c.path)
                    .with_modified(c.activity)
                    .with_meta("root", c.root.to_string_lossy());
                match wsl_distro_of(&c.path) {
                    Some(distro) => item.in_virtual_disk(&distro),
                    None => item,
                }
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
            let (Some(path), Some(root)) = (&item.path, item.meta("root")) else {
                report.skipped += 1;
                report.errors.push(format!("{}: missing path or scan root", item.label));
                continue;
            };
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
        fixture_excluding(&[], build)
    }

    /// `excluded` are paths relative to the scan root; they must exist once `build` has run.
    fn fixture_excluding(excluded: &[&str], build: impl FnOnce(&Path)) -> Fx {
        let d = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(d.path()).unwrap();
        let env = materialize(&base.join("env"));
        let root = base.join("Code");
        fs::create_dir_all(&root).unwrap();
        build(&root);
        let excluded_paths = excluded.iter().map(|e| root.join(e)).collect();
        let settings = Settings { scan_roots: vec![root.clone()], excluded_paths, ..Default::default() };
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
    fn excluded_artifact_is_not_offered() {
        let fx = fixture_excluding(&["web/node_modules"], |root| {
            write_file(&root.join("web/package.json"), 10);
            write_file(&root.join("web/node_modules/x.js"), 5);
            write_file(&root.join("api/package.json"), 10);
            write_file(&root.join("api/node_modules/y.js"), 7);
            age_tree(&root.join("web"), 60);
            age_tree(&root.join("api"), 60);
        });
        let items = StaleProjectsCleaner.scan(&fx.ctx).unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(items[0].path.as_ref().unwrap().starts_with(fx.root.join("api")));
    }

    #[test]
    fn artifact_containing_excluded_path_is_not_offered() {
        let fx = fixture_excluding(&["p/target/keep"], |root| {
            write_file(&root.join("p/Cargo.toml"), 1);
            write_file(&root.join("p/target/keep/precious.rlib"), 9);
            write_file(&root.join("p/target/debug/app"), 100);
            age_tree(&root.join("p"), 60);
        });
        assert!(StaleProjectsCleaner.scan(&fx.ctx).unwrap().is_empty());
    }

    #[test]
    fn recent_file_outside_src_keeps_project_fresh() {
        let fx = fixture(|root| {
            write_file(&root.join("web/package.json"), 10);
            write_file(&root.join("web/node_modules/x.js"), 5);
            age_tree(&root.join("web"), 60);
            write_file(&root.join("web/app/page.tsx"), 5);
        });
        assert!(StaleProjectsCleaner.scan(&fx.ctx).unwrap().is_empty());
    }

    #[test]
    fn recent_file_inside_artifact_is_not_activity() {
        let fx = fixture(|root| {
            write_file(&root.join("web/package.json"), 10);
            write_file(&root.join("web/node_modules/x.js"), 5);
            age_tree(&root.join("web"), 60);
            write_file(&root.join("web/node_modules/fresh.js"), 5);
        });
        let items = StaleProjectsCleaner.scan(&fx.ctx).unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
    }

    #[test]
    fn build_dir_needs_gradle_marker() {
        let fx = fixture(|root| {
            write_file(&root.join("js/package.json"), 10);
            write_file(&root.join("js/build/bundle.js"), 50);
            write_file(&root.join("jvm/build.gradle"), 10);
            write_file(&root.join("jvm/build/libs/app.jar"), 60);
            age_tree(&root.join("js"), 60);
            age_tree(&root.join("jvm"), 60);
        });
        let items = StaleProjectsCleaner.scan(&fx.ctx).unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(items[0].path.as_ref().unwrap().starts_with(fx.root.join("jvm")));
    }

    #[test]
    fn pycache_uses_py_source_marker() {
        let fx = fixture(|root| {
            write_file(&root.join("tool/main.py"), 10);
            write_file(&root.join("tool/__pycache__/main.cpython-312.pyc"), 30);
            age_tree(&root.join("tool"), 60);
        });
        let items = StaleProjectsCleaner.scan(&fx.ctx).unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].size_bytes, 30);
    }

    #[test]
    fn overlapping_roots_do_not_duplicate_candidates() {
        let fx = fixture(|root| {
            write_file(&root.join("p/package.json"), 10);
            write_file(&root.join("p/node_modules/x.js"), 5);
            age_tree(&root.join("p"), 60);
        });
        let settings = Settings { scan_roots: vec![fx.root.clone(), fx.root.join("p")], ..Default::default() };
        let ctx = ctx_with(materialize(&fx.root.parent().unwrap().join("env2")), FakeRunner::new(), settings);
        let items = StaleProjectsCleaner.scan(&ctx).unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
    }

    #[test]
    fn item_without_path_is_skipped_with_error() {
        let fx = fixture(|_| {});
        let orphan = Item::new("stale-projects", "orphan", "orphan", 10, Risk::Review);
        let report = StaleProjectsCleaner.clean(&fx.ctx, &[orphan]);
        assert_eq!(report.skipped, 1);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.bytes_freed, 0);
    }

    #[test]
    fn does_not_descend_into_dot_dirs() {
        let fx = fixture(|root| {
            write_file(&root.join("home/.vscode-server/extensions/ext/package.json"), 1);
            write_file(&root.join("home/.vscode-server/extensions/ext/dist/a.js"), 9);
            write_file(&root.join("home/.bun/install/global/package.json"), 1);
            write_file(&root.join("home/.bun/install/global/node_modules/x/index.js"), 9);
            age_tree(&root.join("home"), 60);
        });
        let items = StaleProjectsCleaner.scan(&fx.ctx).unwrap();
        assert!(items.is_empty(), "{items:?}");
    }

    #[test]
    fn dot_named_artifacts_are_still_matched() {
        let fx = fixture(|root| {
            write_file(&root.join("proj/package.json"), 1);
            write_file(&root.join("proj/.next/cache/x"), 9);
            age_tree(&root.join("proj"), 60);
        });
        let items = StaleProjectsCleaner.scan(&fx.ctx).unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].path.as_deref(), Some(fx.root.join("proj/.next").as_path()));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_dirs_are_not_descended_or_counted_as_activity() {
        let fx = fixture(|root| {
            write_file(&root.join("real/package.json"), 10);
            write_file(&root.join("real/node_modules/x.js"), 5);
            age_tree(&root.join("real"), 60);
            write_file(&root.join("outside/fresh.txt"), 5);
            std::os::unix::fs::symlink(root.join("outside"), root.join("real/link")).unwrap();
            std::os::unix::fs::symlink(root.join("real"), root.join("alias")).unwrap();
        });
        let items = StaleProjectsCleaner.scan(&fx.ctx).unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(items[0].path.as_ref().unwrap().starts_with(fx.root.join("real")));
    }

    #[test]
    fn unavailable_without_roots() {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&fs::canonicalize(d.path()).unwrap());
        let c = ctx_with(env, FakeRunner::new(), Settings::default());
        assert!(matches!(StaleProjectsCleaner.detect(&c), Availability::Unavailable(_)));
    }
}
