//! Application caches on the Windows side: browsers, editors, chat apps, JetBrains IDEs, and the
//! Explorer thumbnail cache. Everything here is rebuilt by its app on demand.
use crate::cleaner::{Cleaner, Ctx, Removal};
use crate::cleaners::path_cache::PathCacheCleaner;
use crate::env::Env;
use crate::fsutil::dir_size;
use crate::model::{Availability, Category, CleanReport, Item, Risk};
use std::fs;
use std::path::{Path, PathBuf};

/// Chromium "User Data" folders of the browsers we know.
fn browser_user_data(e: &Env) -> Vec<PathBuf> {
    let l = &e.local_app_data;
    vec![
        l.join(r"Microsoft\Edge\User Data"),
        l.join(r"Google\Chrome\User Data"),
        l.join(r"BraveSoftware\Brave-Browser\User Data"),
    ]
}

/// Browser profiles: `Default` and `Profile N`.
fn profiles(user_data: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(user_data) else { return Vec::new() };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n == "Default" || n.starts_with("Profile ")
        })
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

fn in_profiles(e: &Env, subdirs: &[&str]) -> Vec<PathBuf> {
    browser_user_data(e).iter().flat_map(|u| profiles(u)).flat_map(|p| subdirs.iter().map(move |s| p.join(s))).collect()
}

fn under(base: PathBuf, subdirs: &[&str]) -> Vec<PathBuf> {
    subdirs.iter().map(|s| base.join(s)).collect()
}

const EDITORS: &[&str] = &["Code", "Code - Insiders", "Cursor", "VSCodium"];
const ELECTRON_CACHES: &[&str] = &["Cache", "Code Cache", "GPUCache"];

fn path_caches() -> Vec<PathCacheCleaner> {
    vec![
        PathCacheCleaner {
            id: "browser-cache",
            name: "Browser caches (Edge, Chrome, Brave)",
            risk: Risk::Safe,
            category: Category::Apps,
            warning: Some("Close your browsers first for the best result; files in use are skipped. You stay signed in."),
            targets: |e| in_profiles(e, &["Cache", "Code Cache", "GPUCache"]),
        },
        PathCacheCleaner {
            id: "browser-sw-cache",
            name: "Browser offline site caches (service workers)",
            risk: Risk::Review,
            category: Category::Apps,
            warning: Some("Web apps re-download their offline copies on next visit. Close your browsers first."),
            targets: |e| in_profiles(e, &[r"Service Worker\CacheStorage", r"Service Worker\ScriptCache"]),
        },
        PathCacheCleaner {
            id: "teams-cache",
            name: "Microsoft Teams cache",
            risk: Risk::Review,
            category: Category::Apps,
            warning: Some("Quit Teams first. Teams may ask you to sign in again."),
            targets: |e| {
                let new = e.local_app_data.join(r"Packages\MSTeams_8wekyb3d8bbwe\LocalCache\Microsoft\MSTeams");
                let classic = e.app_data.join(r"Microsoft\Teams");
                let mut v = under(new, &["EBWebView", "Logs", "tmp"]);
                v.extend(under(classic, &["Cache", "Code Cache", "GPUCache", "tmp"]));
                v
            },
        },
        PathCacheCleaner {
            id: "chat-cache",
            name: "Slack and Discord caches",
            risk: Risk::Safe,
            category: Category::Apps,
            warning: Some("Quit Slack and Discord first; files in use are skipped."),
            targets: |e| {
                let mut v = under(e.app_data.join("Slack"), &["Cache", "Code Cache", "GPUCache", r"Service Worker\CacheStorage"]);
                v.extend(under(e.app_data.join("discord"), ELECTRON_CACHES));
                v
            },
        },
        PathCacheCleaner {
            id: "editor-cache",
            name: "VS Code and Cursor caches",
            risk: Risk::Safe,
            category: Category::DevCaches,
            warning: Some("Close VS Code and Cursor first; files in use are skipped."),
            targets: |e| {
                EDITORS
                    .iter()
                    .flat_map(|ed| under(e.app_data.join(ed), &["Cache", "CachedData", "CachedExtensionVSIXs", "Code Cache", "GPUCache", "logs"]))
                    .collect()
            },
        },
        PathCacheCleaner::dev("electron-cache", "Electron download cache", Risk::Safe, |e| vec![e.local_app_data.join(r"electron\Cache")]),
        PathCacheCleaner::dev("nuget-http", "NuGet HTTP and plugin caches", Risk::Safe, |e| {
            under(e.local_app_data.join("NuGet"), &["v3-cache", "plugins-cache"])
        }),
        PathCacheCleaner::dev("nuget-packages", "NuGet global packages", Risk::Review, |e| vec![e.user_profile.join(r".nuget\packages")]),
    ]
}

/// Per-version JetBrains folders under `%LOCALAPPDATA%\JetBrains` (`IntelliJIdea2026.2`, `Rider2026.2`, ...).
/// Anything else there (Toolbox, Toolbox-installed IDEs such as `Rider`, `Daemon`) is never touched.
fn jetbrains_version(name: &str) -> Option<(&str, (u32, u32))> {
    let i = name.find(|c: char| c.is_ascii_digit())?;
    let (product, version) = name.split_at(i);
    if product.is_empty() || !product.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let (year, minor) = version.split_once('.')?;
    if year.len() != 4 {
        return None;
    }
    Some((product, (year.parse().ok()?, minor.parse().ok()?)))
}

/// Folders an IDE rebuilds by itself. Settings, plugins and local history are never touched.
const JETBRAINS_CACHE_DIRS: &[&str] = &["caches", "index", "log", "jcef_cache", "jcef_cache_temp", "tmp", "_temp_", "compile-server"];

fn jetbrains_root(e: &Env) -> PathBuf {
    e.local_app_data.join("JetBrains")
}

pub struct JetBrainsCleaner;

impl Cleaner for JetBrainsCleaner {
    fn id(&self) -> &'static str {
        "jetbrains-cache"
    }
    fn name(&self) -> &'static str {
        "JetBrains IDE caches and indexes"
    }
    fn category(&self) -> Category {
        Category::DevCaches
    }
    fn warning(&self) -> Option<&'static str> {
        Some("Close JetBrains IDEs first. They rebuild caches and indexes on next start, which can take a few minutes.")
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        if jetbrains_root(&ctx.env).is_dir() {
            Availability::Available
        } else {
            Availability::NotInstalled
        }
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        let root = jetbrains_root(&ctx.env);
        let entries = fs::read_dir(&root).map_err(|e| format!("{}: {e}", root.display()))?;
        let mut versions: Vec<(String, (u32, u32), PathBuf)> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let (product, v) = jetbrains_version(&name)?;
                Some((product.to_string(), v, e.path()))
            })
            .collect();
        versions.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut items = Vec::new();
        for (i, (product, _, path)) in versions.iter().enumerate() {
            let newest = versions.get(i + 1).is_none_or(|next| &next.0 != product);
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let key = path.to_string_lossy();
            let item = if newest {
                let size = JETBRAINS_CACHE_DIRS.iter().map(|d| dir_size(&path.join(d))).sum();
                Item::new(self.id(), &key, format!("{name}: caches, indexes and logs"), size, Risk::Review).with_meta("kind", "current")
            } else {
                Item::new(self.id(), &key, format!("{name} (older version, replaced by a newer one)"), dir_size(path), Risk::Review)
                    .with_meta("kind", "old")
            };
            items.push(item.with_path(path));
        }
        Ok(items.into_iter().filter(|i| i.size_bytes > 0).collect())
    }
    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut report = CleanReport::new(self.id());
        let root = jetbrains_root(&ctx.env);
        for item in items {
            let Some(path) = &item.path else {
                report.skipped += 1;
                report.errors.push(format!("{}: missing path", item.label));
                continue;
            };
            if item.meta("kind") == Some("old") {
                ctx.remove(path, &root, &mut report);
                continue;
            }
            let mut total = Removal { complete: true, refused: false, freed: 0 };
            for d in JETBRAINS_CACHE_DIRS {
                let p = path.join(d);
                if p.exists() {
                    total.merge(ctx.remove_part(&p, path, &mut report));
                }
            }
            if !total.refused && total.counts_as_cleaned() {
                report.items_cleaned += 1;
            } else {
                report.skipped += 1;
            }
        }
        report
    }
}

fn explorer_dir(e: &Env) -> PathBuf {
    e.local_app_data.join(r"Microsoft\Windows\Explorer")
}

fn thumbnail_files(e: &Env) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(explorer_dir(e)) else { return Vec::new() };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            (n.starts_with("thumbcache_") || n.starts_with("iconcache_")) && n.ends_with(".db")
        })
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

pub struct ThumbnailCacheCleaner;

impl Cleaner for ThumbnailCacheCleaner {
    fn id(&self) -> &'static str {
        "thumbnail-cache"
    }
    fn name(&self) -> &'static str {
        "Thumbnail and icon cache"
    }
    fn category(&self) -> Category {
        Category::Windows
    }
    fn warning(&self) -> Option<&'static str> {
        Some("Explorer keeps some of these files open; those are skipped and cleared on a later run.")
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        if explorer_dir(&ctx.env).is_dir() {
            Availability::Available
        } else {
            Availability::NotInstalled
        }
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        let files = thumbnail_files(&ctx.env);
        let size: u64 = files.iter().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum();
        if size == 0 {
            return Ok(Vec::new());
        }
        let dir = explorer_dir(&ctx.env);
        Ok(vec![Item::new(self.id(), "all", format!("{} cache files in {}", files.len(), dir.display()), size, Risk::Safe).with_path(dir)])
    }
    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut report = CleanReport::new(self.id());
        if items.is_empty() {
            return report;
        }
        let dir = explorer_dir(&ctx.env);
        let mut total = Removal { complete: true, refused: false, freed: 0 };
        for f in thumbnail_files(&ctx.env) {
            total.merge(ctx.remove_part(&f, &dir, &mut report));
        }
        // Explorer holds the live cache files open; one error line is enough.
        report.errors.truncate(1);
        if total.counts_as_cleaned() {
            report.items_cleaned += items.len();
        } else {
            report.skipped += items.len();
        }
        report
    }
}

pub fn all() -> Vec<Box<dyn Cleaner>> {
    let mut v: Vec<Box<dyn Cleaner>> = path_caches().into_iter().map(|c| Box::new(c) as Box<dyn Cleaner>).collect();
    v.push(Box::new(JetBrainsCleaner));
    v.push(Box::new(ThumbnailCacheCleaner));
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ctx, materialize, write_file, FakeRunner};

    fn setup() -> (tempfile::TempDir, Env) {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&fs::canonicalize(d.path()).unwrap());
        (d, env)
    }

    fn cleaner(id: &str) -> Box<dyn Cleaner> {
        all().into_iter().find(|c| c.id() == id).unwrap()
    }

    // Env paths are joined with Windows separators; on Linux test runs those are plain characters,
    // so tests build fixtures through the same joins the cleaners use.

    #[test]
    fn browser_caches_cover_every_profile_but_nothing_else() {
        let (_d, env) = setup();
        let edge = env.local_app_data.join(r"Microsoft\Edge\User Data");
        write_file(&edge.join("Default").join("Cache").join("data_0"), 100);
        write_file(&edge.join("Profile 2").join("Code Cache").join("js"), 50);
        write_file(&edge.join("Default").join("Cookies"), 10);
        write_file(&edge.join("System Profile").join("Cache").join("x"), 10);
        let c = ctx(env, FakeRunner::new());
        let items = cleaner("browser-cache").scan(&c).unwrap();
        assert_eq!(items.len(), 2, "{items:?}");
        assert_eq!(items.iter().map(|i| i.size_bytes).sum::<u64>(), 150);
        let report = cleaner("browser-cache").clean(&c, &items);
        assert_eq!(report.bytes_freed, 150);
        assert!(edge.join("Default").join("Cookies").exists());
    }

    #[test]
    fn jetbrains_version_names() {
        assert_eq!(jetbrains_version("IntelliJIdea2026.2"), Some(("IntelliJIdea", (2026, 2))));
        assert_eq!(jetbrains_version("PyCharmCE2025.10"), Some(("PyCharmCE", (2025, 10))));
        assert_eq!(jetbrains_version("Rider"), None);
        assert_eq!(jetbrains_version("Toolbox"), None);
        assert_eq!(jetbrains_version("Rider2026"), None);
        assert_eq!(jetbrains_version("Foo-2026.1"), None);
    }

    #[test]
    fn jetbrains_offers_current_caches_and_whole_old_versions_only() {
        let (_d, env) = setup();
        let jb = env.local_app_data.join("JetBrains");
        write_file(&jb.join("Rider2026.2").join("caches").join("a"), 100);
        write_file(&jb.join("Rider2026.2").join("index").join("b"), 50);
        write_file(&jb.join("Rider2026.2").join("plugins").join("p"), 1000);
        write_file(&jb.join("Rider2025.3").join("plugins").join("p"), 70);
        write_file(&jb.join("Rider").join("lib").join("app.jar"), 5000);
        write_file(&jb.join("Toolbox").join("bin").join("t"), 5000);
        let c = ctx(env, FakeRunner::new());
        let jc = JetBrainsCleaner;
        let items = jc.scan(&c).unwrap();
        let labels: Vec<(&str, u64)> = items.iter().map(|i| (i.label.as_str(), i.size_bytes)).collect();
        assert_eq!(
            labels,
            vec![("Rider2025.3 (older version, replaced by a newer one)", 70), ("Rider2026.2: caches, indexes and logs", 150)]
        );
        let report = jc.clean(&c, &items);
        assert_eq!((report.bytes_freed, report.items_cleaned), (220, 2));
        assert!(!jb.join("Rider2025.3").exists());
        assert!(jb.join("Rider2026.2").join("plugins").join("p").exists());
        assert!(!jb.join("Rider2026.2").join("caches").exists());
        assert!(jb.join("Rider").join("lib").join("app.jar").exists());
    }

    #[test]
    fn thumbnail_cache_is_one_item_of_matching_files() {
        let (_d, env) = setup();
        let dir = explorer_dir(&env);
        write_file(&dir.join("thumbcache_256.db"), 100);
        write_file(&dir.join("iconcache_16.db"), 20);
        write_file(&dir.join("ExplorerStartupLog.etl"), 5);
        let c = ctx(env, FakeRunner::new());
        let t = ThumbnailCacheCleaner;
        let items = t.scan(&c).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].size_bytes, 120);
        let report = t.clean(&c, &items);
        assert_eq!((report.bytes_freed, report.items_cleaned), (120, 1));
        assert!(dir.join("ExplorerStartupLog.etl").exists());
    }

    #[test]
    fn teams_targets_only_cache_folders() {
        let (_d, env) = setup();
        let targets = (path_caches().into_iter().find(|c| c.id == "teams-cache").unwrap().targets)(&env);
        assert!(targets.iter().all(|p| {
            let n = p.file_name().unwrap().to_string_lossy();
            ["EBWebView", "Logs", "tmp", "Cache", "Code Cache", "GPUCache"].contains(&n.as_ref())
        }));
    }
}
