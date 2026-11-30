use crate::cleaner::{Cleaner, Ctx};
use crate::command::DEFAULT_TIMEOUT;
use crate::model::{Availability, Category, CleanReport, Item, Risk, DOCKER_DISK};
use serde::Deserialize;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Df {
    images: Vec<DfImage>,
    containers: Vec<DfContainer>,
    volumes: Vec<DfVolume>,
    build_cache: Vec<DfBuildCache>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct DfImage {
    #[serde(rename = "ID")]
    id: String,
    repository: String,
    tag: String,
    containers: String,
    size: String,
    unique_size: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct DfContainer {
    #[serde(rename = "ID")]
    id: String,
    names: String,
    image: String,
    state: String,
    size: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct DfVolume {
    name: String,
    links: String,
    size: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct DfBuildCache {
    in_use: String,
    size: String,
}

pub fn parse_size(s: &str) -> u64 {
    let s = s.trim();
    let split = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let Ok(n) = num.trim().parse::<f64>() else { return 0 };
    let mult = match unit.trim() {
        "" | "B" => 1.0,
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return 0,
    };
    (n * mult).round() as u64
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    BuildCache,
    Containers,
    DanglingImages,
    UnusedImages,
    Volumes,
}

pub struct DockerCleaner {
    kind: Kind,
}

fn load_df(ctx: &Ctx) -> Result<Df, String> {
    let out = ctx.run_cached("docker", &["system", "df", "-v", "--format", "json"]).map_err(|e| e.to_string())?;
    if !out.success() {
        return Err(format!("docker system df failed: {}", out.stderr.trim()));
    }
    serde_json::from_str(&out.stdout).map_err(|e| format!("unexpected docker output: {e}"))
}

/// "Total:\t1.5GB" or "Total reclaimed space: 1.5GB" -> bytes
fn parse_reclaimed(stdout: &str) -> Option<u64> {
    let line = stdout.lines().rev().find(|l| l.contains("Total"))?;
    line.split_whitespace().last().map(parse_size)
}

impl Cleaner for DockerCleaner {
    fn id(&self) -> &'static str {
        match self.kind {
            Kind::BuildCache => "docker-build-cache",
            Kind::Containers => "docker-containers",
            Kind::DanglingImages => "docker-dangling-images",
            Kind::UnusedImages => "docker-unused-images",
            Kind::Volumes => "docker-volumes",
        }
    }
    fn name(&self) -> &'static str {
        match self.kind {
            Kind::BuildCache => "Docker build cache",
            Kind::Containers => "Stopped containers",
            Kind::DanglingImages => "Dangling images",
            Kind::UnusedImages => "Unused images",
            Kind::Volumes => "Unused volumes",
        }
    }
    fn category(&self) -> Category {
        Category::Docker
    }
    fn warning(&self) -> Option<&'static str> {
        match self.kind {
            Kind::Volumes => Some("Volumes can hold database data. Deleted volumes cannot be recovered."),
            _ => None,
        }
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        if !ctx.runner.exists("docker") {
            return Availability::NotInstalled;
        }
        match ctx.run_cached("docker", &["info", "--format", "{{.ServerVersion}}"]) {
            Ok(out) if out.success() => Availability::Available,
            _ => Availability::Unavailable("Docker is installed but the Docker engine is not running".into()),
        }
    }

    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        let df = load_df(ctx)?;
        let id = self.id();
        let items = match self.kind {
            Kind::BuildCache => {
                let unused: Vec<&DfBuildCache> = df.build_cache.iter().filter(|b| b.in_use != "true").collect();
                let total: u64 = unused.iter().map(|b| parse_size(&b.size)).sum();
                if total == 0 {
                    vec![]
                } else {
                    vec![Item::new(id, "all", format!("{} unused build cache records", unused.len()), total, Risk::Safe)]
                }
            }
            Kind::Containers => df
                .containers
                .iter()
                .filter(|c| matches!(c.state.as_str(), "exited" | "created" | "dead"))
                .map(|c| {
                    Item::new(id, &c.id, format!("{} ({})", c.names, c.image), parse_size(&c.size), Risk::Safe).with_meta("target", &c.id)
                })
                .collect(),
            Kind::DanglingImages => df
                .images
                .iter()
                .filter(|i| i.repository == "<none>" && i.containers == "0")
                .map(|i| {
                    let short: String = i.id.trim_start_matches("sha256:").chars().take(12).collect();
                    Item::new(id, &i.id, format!("<none> {short}"), parse_size(&i.size), Risk::Safe).with_meta("target", &i.id)
                })
                .collect(),
            Kind::UnusedImages => {
                let mut seen = std::collections::HashSet::new();
                df.images
                .iter()
                .filter(|i| i.repository != "<none>" && i.containers == "0")
                .map(|i| {
                    // Keyed by reference so several tags of one image stay distinct; untagged rows fall back to the ID.
                    let reference = if i.repository == "<none>" || i.tag == "<none>" {
                        i.id.clone()
                    } else {
                        format!("{}:{}", i.repository, i.tag)
                    };
                    let unique = parse_size(&i.unique_size);
                    let size = if unique > 0 { unique } else { parse_size(&i.size) };
                    Item::new(id, &reference, reference.clone(), size, Risk::Review).with_meta("target", reference)
                })
                // Rows without a usable tag fall back to the image ID, which can repeat.
                .filter(|item| seen.insert(item.id.clone()))
                .collect()
            }
            Kind::Volumes => df
                .volumes
                .iter()
                .filter(|v| v.links == "0")
                .map(|v| Item::new(id, &v.name, v.name.clone(), parse_size(&v.size), Risk::Dangerous).with_meta("target", &v.name))
                .collect(),
        };
        // Docker's data lives in Docker Desktop's virtual disk, not directly on the Windows drive.
        Ok(items.into_iter().map(|i| i.in_virtual_disk(DOCKER_DISK)).collect())
    }

    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut report = CleanReport::new(self.id());
        if items.is_empty() {
            return report;
        }
        if self.kind == Kind::BuildCache {
            let expected: u64 = items.iter().map(|i| i.size_bytes).sum();
            match ctx.run_destructive("docker", &["builder", "prune", "-af"], DEFAULT_TIMEOUT) {
                Ok(out) if out.success() => {
                    report.bytes_freed = parse_reclaimed(&out.stdout).unwrap_or(expected);
                    report.items_cleaned = items.len();
                }
                Ok(out) => report.errors.push(format!("docker builder prune failed: {}", out.stderr.trim())),
                Err(e) => report.errors.push(e.to_string()),
            }
            return report;
        }
        for item in items {
            let Some(target) = item.meta("target") else {
                report.skipped += 1;
                report.errors.push(format!("{}: missing docker reference", item.label));
                continue;
            };
            let args: Vec<&str> = match self.kind {
                Kind::Containers => vec!["rm", target],
                Kind::Volumes => vec!["volume", "rm", target],
                _ => vec!["image", "rm", target],
            };
            match ctx.run_destructive("docker", &args, DEFAULT_TIMEOUT) {
                Ok(out) if out.success() => {
                    report.bytes_freed += item.size_bytes;
                    report.items_cleaned += 1;
                }
                // Already gone (removed elsewhere, or a stale `docker system df` row): nothing to do.
                Ok(out) if out.stderr.contains("No such") => {
                    ctx.note(format!("{} was already gone: {}", item.label, out.stderr.trim()));
                    report.items_cleaned += 1;
                }
                Ok(out) => {
                    report.skipped += 1;
                    report.errors.push(format!("{}: {}", item.label, out.stderr.trim()));
                }
                Err(e) => {
                    report.skipped += 1;
                    report.errors.push(format!("{}: {e}", item.label));
                }
            }
        }
        report
    }
}

pub fn all() -> Vec<Box<dyn Cleaner>> {
    [Kind::BuildCache, Kind::Containers, Kind::DanglingImages, Kind::UnusedImages, Kind::Volumes]
        .into_iter()
        .map(|kind| Box::new(DockerCleaner { kind }) as Box<dyn Cleaner>)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::Env;
    use crate::testing::{ctx, FakeRunner};
    use std::path::Path;
    use std::sync::Arc;

    const DF: &str = r#"{
      "Images": [
        {"ID":"sha256:aaa111","Repository":"taskforge-api","Tag":"local","Containers":"0","Size":"36.4MB","UniqueSize":"27.39MB"},
        {"ID":"sha256:bbb222","Repository":"<none>","Tag":"<none>","Containers":"0","Size":"23MB","UniqueSize":"5.2MB"},
        {"ID":"sha256:ccc333","Repository":"mysql","Tag":"5.7","Containers":"1","Size":"500MB","UniqueSize":"500MB"}
      ],
      "Containers": [
        {"ID":"c1","Names":"cbs-mysql","Image":"mysql:5.7","State":"exited","Size":"12.3kB"},
        {"ID":"c2","Names":"reaper","Image":"ryuk","State":"running","Size":"1kB"}
      ],
      "Volumes": [
        {"Name":"vol-unused","Links":"0","Size":"50.94MB"},
        {"Name":"vol-used","Links":"1","Size":"1GB"}
      ],
      "BuildCache": [
        {"InUse":"false","Size":"666kB"},
        {"InUse":"false","Size":"1.2GB"},
        {"InUse":"true","Size":"5GB"}
      ]
    }"#;

    fn runner() -> FakeRunner {
        FakeRunner::new()
            .installed(&["docker"])
            .on("docker info", 0, "29.1.3")
            .on("docker system df -v --format json", 0, DF)
    }

    fn cleaner(id: &str) -> Box<dyn Cleaner> {
        all().into_iter().find(|c| c.id() == id).unwrap()
    }

    fn env() -> Env {
        Env::rooted(Path::new("/x"))
    }

    #[test]
    fn parses_docker_sizes() {
        assert_eq!(parse_size("36.4MB"), 36_400_000);
        assert_eq!(parse_size("666kB"), 666_000);
        assert_eq!(parse_size("0B"), 0);
        assert_eq!(parse_size("1.2GB"), 1_200_000_000);
        assert_eq!(parse_size("N/A"), 0);
        assert_eq!(parse_size(" 2TB "), 2_000_000_000_000);
    }

    #[test]
    fn detects_daemon_down() {
        let r = FakeRunner::new().installed(&["docker"]).on("docker info", 1, "");
        assert!(matches!(cleaner("docker-build-cache").detect(&ctx(env(), r)), Availability::Unavailable(_)));
        assert_eq!(cleaner("docker-build-cache").detect(&ctx(env(), FakeRunner::new())), Availability::NotInstalled);
        assert_eq!(cleaner("docker-build-cache").detect(&ctx(env(), runner())), Availability::Available);
    }

    #[test]
    fn build_cache_sums_unused_records() {
        let items = cleaner("docker-build-cache").scan(&ctx(env(), runner())).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].size_bytes, 1_200_666_000);
    }

    #[test]
    fn containers_only_stopped() {
        let items = cleaner("docker-containers").scan(&ctx(env(), runner())).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].meta("target"), Some("c1"));
        assert_eq!(items[0].label, "cbs-mysql (mysql:5.7)");
    }

    #[test]
    fn images_split_dangling_and_unused() {
        let c = ctx(env(), runner());
        let dangling = cleaner("docker-dangling-images").scan(&c).unwrap();
        assert_eq!(dangling.len(), 1);
        assert_eq!(dangling[0].meta("target"), Some("sha256:bbb222"));
        let unused = cleaner("docker-unused-images").scan(&c).unwrap();
        assert_eq!(unused.len(), 1);
        assert_eq!(unused[0].meta("target"), Some("taskforge-api:local"));
        assert_eq!(unused[0].size_bytes, 27_390_000);
        assert_eq!(unused[0].risk, Risk::Review);
    }

    #[test]
    fn volumes_unused_are_dangerous() {
        let items = cleaner("docker-volumes").scan(&ctx(env(), runner())).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].risk, Risk::Dangerous);
        assert_eq!(items[0].meta("target"), Some("vol-unused"));
    }

    #[test]
    fn build_cache_clean_uses_reported_total() {
        let r = Arc::new(runner().on("docker builder prune -af", 0, "ID\tRECLAIMABLE\nabc\t1GB\nTotal:\t1.5GB\n"));
        let c = ctx(env(), r.clone());
        let cl = cleaner("docker-build-cache");
        let items = cl.scan(&c).unwrap();
        let report = cl.clean(&c, &items);
        assert_eq!(report.bytes_freed, 1_500_000_000);
        assert!(r.calls().contains(&"docker builder prune -af".to_string()));
    }

    #[test]
    fn per_object_clean_removes_each_and_reports_failures() {
        let r = Arc::new(runner().on("docker image rm taskforge-api:local", 1, ""));
        let c = ctx(env(), r.clone());
        let cl = cleaner("docker-containers");
        let items = cl.scan(&c).unwrap();
        let report = cl.clean(&c, &items);
        assert_eq!(report.bytes_freed, 12_300);
        assert!(r.calls().contains(&"docker rm c1".to_string()));

        let cl = cleaner("docker-unused-images");
        let items = cl.scan(&c).unwrap();
        let report = cl.clean(&c, &items);
        assert_eq!(report.bytes_freed, 0);
        assert_eq!(report.skipped, 1);
        assert_eq!(report.errors.len(), 1);
    }

    #[test]
    fn already_removed_container_counts_as_cleaned_without_error() {
        let r = runner().on_stderr("docker rm c1", 1, "Error response from daemon: No such container: c1");
        let c = ctx(env(), r);
        let item = Item::new("docker-containers", "c1", "web", 100, Risk::Safe).with_meta("target", "c1");
        let report = cleaner("docker-containers").clean(&c, &[item]);
        assert_eq!((report.items_cleaned, report.skipped, report.bytes_freed), (1, 0, 0));
        assert!(report.errors.is_empty(), "{:?}", report.errors);
    }

    #[test]
    fn scanned_items_are_marked_as_inside_dockers_virtual_disk() {
        for id in ["docker-build-cache", "docker-containers", "docker-dangling-images", "docker-unused-images", "docker-volumes"] {
            let items = cleaner(id).scan(&ctx(env(), runner())).unwrap();
            assert!(!items.is_empty(), "{id}");
            assert!(items.iter().all(|i| i.virtual_disk() == Some(DOCKER_DISK)), "{id}");
        }
    }

    #[test]
    fn clean_with_no_items_runs_nothing() {
        for id in ["docker-build-cache", "docker-containers", "docker-dangling-images", "docker-unused-images", "docker-volumes"] {
            let r = Arc::new(runner());
            let c = ctx(env(), r.clone());
            let report = cleaner(id).clean(&c, &[]);
            assert_eq!(report, CleanReport::new(id));
            assert!(r.calls().is_empty(), "{id}: {:?}", r.calls());
        }
    }

    #[test]
    fn multi_tagged_image_rows_get_distinct_ids() {
        const DF2: &str = r#"{"Images": [
          {"ID":"sha256:same","Repository":"app","Tag":"v1","Containers":"0","Size":"10MB","UniqueSize":"10MB"},
          {"ID":"sha256:same","Repository":"app","Tag":"latest","Containers":"0","Size":"10MB","UniqueSize":"10MB"},
          {"ID":"sha256:untag","Repository":"scratch","Tag":"<none>","Containers":"0","Size":"1MB","UniqueSize":"1MB"}
        ]}"#;
        let r = FakeRunner::new().installed(&["docker"]).on("docker system df -v --format json", 0, DF2);
        let items = cleaner("docker-unused-images").scan(&ctx(env(), r)).unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].id, "docker-unused-images:app:v1");
        assert_eq!(items[0].meta("target"), Some("app:v1"));
        assert_eq!(items[1].id, "docker-unused-images:app:latest");
        assert_eq!(items[1].meta("target"), Some("app:latest"));
        assert_eq!(items[2].id, "docker-unused-images:sha256:untag");
        assert_eq!(items[2].meta("target"), Some("sha256:untag"));
    }

    #[test]
    fn untagged_unused_images_sharing_an_id_are_deduped() {
        const DF3: &str = r#"{"Images": [
          {"ID":"sha256:dup","Repository":"a","Tag":"<none>","Containers":"0","Size":"1MB","UniqueSize":"1MB"},
          {"ID":"sha256:dup","Repository":"b","Tag":"<none>","Containers":"0","Size":"1MB","UniqueSize":"1MB"}
        ]}"#;
        let r = FakeRunner::new().installed(&["docker"]).on("docker system df -v --format json", 0, DF3);
        let items = cleaner("docker-unused-images").scan(&ctx(env(), r)).unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].id, "docker-unused-images:sha256:dup");
    }

    #[test]
    fn item_without_target_is_skipped_with_error() {
        let r = Arc::new(runner());
        let c = ctx(env(), r.clone());
        let orphan = Item::new("docker-containers", "c9", "orphan", 100, Risk::Safe);
        let report = cleaner("docker-containers").clean(&c, &[orphan]);
        assert_eq!(report.skipped, 1);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.bytes_freed, 0);
        assert!(r.calls().is_empty(), "{:?}", r.calls());
    }
}
