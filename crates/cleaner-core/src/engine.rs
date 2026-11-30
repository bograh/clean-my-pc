use crate::cleaner::{Cleaner, Ctx};
use crate::cleaners::{command_cache, docker, path_cache, stale_projects, windows_junk, wsl};
use crate::elevated::{ActionFile, ActionRequest, ActionResult};
use crate::fsutil::now_ms;
use crate::model::{Availability, CleanReport, CleanerInfo, Item};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub fn registry() -> Vec<Box<dyn Cleaner>> {
    let mut all = Vec::new();
    all.extend(path_cache::all());
    all.extend(command_cache::all());
    all.extend(docker::all());
    all.extend(stale_projects::all());
    all.extend(windows_junk::all());
    all.extend(wsl::all());
    all
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanerScan {
    pub info: CleanerInfo,
    pub availability: Availability,
    pub items: Vec<Item>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ScanEvent {
    Started { cleaner_id: String },
    Finished { scan: CleanerScan },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CleanEvent {
    Started { cleaner_id: String },
    Elevating { count: usize },
    Finished { report: CleanReport },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanSummary {
    pub reports: Vec<CleanReport>,
    pub total_freed: u64,
    pub dry_run: bool,
    pub log_path: Option<PathBuf>,
    pub finished_at_ms: i64,
}

pub trait Elevator: Send + Sync {
    fn run(&self, file: &ActionFile) -> Result<Vec<ActionResult>, String>;
}

pub fn scan_all(cleaners: &[Box<dyn Cleaner>], ctx: &Ctx, cancel: &AtomicBool, on_event: &(dyn Fn(ScanEvent) + Sync)) -> Vec<CleanerScan> {
    cleaners
        .par_iter()
        .filter(|c| ctx.settings.is_enabled(c.id()))
        .map(|c| {
            let info = c.info();
            if cancel.load(Ordering::Relaxed) {
                return CleanerScan { info, availability: Availability::Unavailable("Scan cancelled".into()), items: vec![], error: None };
            }
            on_event(ScanEvent::Started { cleaner_id: info.id.clone() });
            let availability = catch_unwind(AssertUnwindSafe(|| c.detect(ctx)))
                .unwrap_or_else(|_| Availability::Unavailable("Detection crashed".into()));
            let (items, error) = if availability == Availability::Available {
                match catch_unwind(AssertUnwindSafe(|| c.scan(ctx))) {
                    Ok(Ok(items)) => (items, None),
                    Ok(Err(e)) => (vec![], Some(e)),
                    Err(_) => (vec![], Some("Scanner crashed unexpectedly".to_string())),
                }
            } else {
                (vec![], None)
            };
            let scan = CleanerScan { info, availability, items, error };
            on_event(ScanEvent::Finished { scan: scan.clone() });
            scan
        })
        .collect()
}

fn merge<'a>(reports: &'a mut Vec<CleanReport>, cleaner_id: &str) -> &'a mut CleanReport {
    if let Some(i) = reports.iter().position(|r| r.cleaner_id == cleaner_id) {
        &mut reports[i]
    } else {
        reports.push(CleanReport::new(cleaner_id));
        reports.last_mut().unwrap()
    }
}

pub fn clean_selected(
    cleaners: &[Box<dyn Cleaner>],
    ctx: &Ctx,
    selected: &[Item],
    elevator: &dyn Elevator,
    log_dir: Option<&Path>,
    on_event: &dyn Fn(CleanEvent),
) -> CleanSummary {
    let mut by_cleaner: HashMap<&str, Vec<Item>> = HashMap::new();
    for item in selected {
        by_cleaner.entry(item.cleaner_id.as_str()).or_default().push(item.clone());
    }
    let ordered = cleaners.iter().filter(|c| !c.run_last()).chain(cleaners.iter().filter(|c| c.run_last()));

    let mut reports: Vec<CleanReport> = Vec::new();
    let mut elevated: Vec<ActionRequest> = Vec::new();
    let mut elevated_last: Vec<ActionRequest> = Vec::new();

    for cleaner in ordered {
        let Some(items) = by_cleaner.get(cleaner.id()) else { continue };
        let (admin, normal): (Vec<Item>, Vec<Item>) = items.iter().cloned().partition(|i| i.requires_admin);
        if !normal.is_empty() {
            on_event(CleanEvent::Started { cleaner_id: cleaner.id().to_string() });
            let report = catch_unwind(AssertUnwindSafe(|| cleaner.clean(ctx, &normal))).unwrap_or_else(|_| {
                let mut r = CleanReport::new(cleaner.id());
                r.skipped = normal.len();
                r.errors.push("Cleaner crashed unexpectedly".into());
                r
            });
            on_event(CleanEvent::Finished { report: report.clone() });
            reports.push(report);
        }
        if !admin.is_empty() {
            let target = if cleaner.run_last() { &mut elevated_last } else { &mut elevated };
            for action in cleaner.elevated_actions(ctx, &admin) {
                target.push(ActionRequest { cleaner_id: cleaner.id().to_string(), action });
            }
        }
    }

    elevated.extend(elevated_last);
    if !elevated.is_empty() {
        on_event(CleanEvent::Elevating { count: elevated.len() });
        for r in &elevated {
            ctx.note(format!("elevated request for {}: {:?}", r.cleaner_id, r.action));
        }
        let file = ActionFile { dry_run: ctx.dry_run, requests: elevated.clone() };
        match elevator.run(&file) {
            Ok(results) => {
                for res in results {
                    let report = merge(&mut reports, &res.cleaner_id);
                    report.bytes_freed += res.bytes_freed;
                    report.skipped += res.skipped;
                    if res.errors.is_empty() {
                        report.items_cleaned += 1;
                    }
                    report.errors.extend(res.errors);
                }
            }
            Err(e) => {
                for req in &elevated {
                    let report = merge(&mut reports, &req.cleaner_id);
                    report.skipped += 1;
                    if !report.errors.contains(&e) {
                        report.errors.push(e.clone());
                    }
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        for req in &elevated {
            if seen.insert(req.cleaner_id.clone()) {
                if let Some(r) = reports.iter().find(|r| r.cleaner_id == req.cleaner_id) {
                    on_event(CleanEvent::Finished { report: r.clone() });
                }
            }
        }
    }

    let notes = ctx.take_notes();
    let log_path = log_dir.and_then(|dir| write_log(dir, &notes, &reports, ctx.dry_run));
    CleanSummary {
        total_freed: reports.iter().map(|r| r.bytes_freed).sum(),
        reports,
        dry_run: ctx.dry_run,
        log_path,
        finished_at_ms: now_ms(),
    }
}

fn write_log(dir: &Path, notes: &[String], reports: &[CleanReport], dry_run: bool) -> Option<PathBuf> {
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join(format!("clean-{}.log", now_ms()));
    let mut f = std::fs::File::create(&path).ok()?;
    writeln!(f, "Clean My PC log{}", if dry_run { " (DRY RUN — nothing was deleted)" } else { "" }).ok()?;
    for line in notes {
        writeln!(f, "{line}").ok()?;
    }
    writeln!(f, "--- summary ---").ok()?;
    for r in reports {
        writeln!(f, "{}: freed {} bytes, cleaned {}, skipped {}", r.cleaner_id, r.bytes_freed, r.items_cleaned, r.skipped).ok()?;
        for e in &r.errors {
            writeln!(f, "  error: {e}").ok()?;
        }
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elevated::ElevatedAction;
    use crate::env::Env;
    use crate::model::{Category, Risk};
    use crate::settings::Settings;
    use crate::testing::{ctx, ctx_with, FakeRunner};
    use std::collections::HashSet;
    use std::sync::Mutex;

    struct FakeCleaner {
        id: &'static str,
        items: Vec<Item>,
        available: bool,
        panic_scan: bool,
        panic_clean: bool,
        last: bool,
        cleaned: Mutex<Vec<String>>,
    }

    impl FakeCleaner {
        fn new(id: &'static str, n: usize) -> Self {
            let items = (0..n).map(|i| Item::new(id, &i.to_string(), format!("{id} {i}"), 10, Risk::Safe)).collect();
            FakeCleaner { id, items, available: true, panic_scan: false, panic_clean: false, last: false, cleaned: Mutex::new(vec![]) }
        }
        fn admin(mut self) -> Self {
            self.items = self.items.into_iter().map(Item::admin).collect();
            self
        }
    }

    impl Cleaner for FakeCleaner {
        fn id(&self) -> &'static str {
            self.id
        }
        fn name(&self) -> &'static str {
            self.id
        }
        fn category(&self) -> Category {
            Category::DevCaches
        }
        fn detect(&self, _ctx: &Ctx) -> Availability {
            if self.available { Availability::Available } else { Availability::NotInstalled }
        }
        fn scan(&self, _ctx: &Ctx) -> Result<Vec<Item>, String> {
            if self.panic_scan {
                panic!("boom");
            }
            Ok(self.items.clone())
        }
        fn clean(&self, _ctx: &Ctx, items: &[Item]) -> CleanReport {
            if self.panic_clean {
                panic!("boom");
            }
            self.cleaned.lock().unwrap().extend(items.iter().map(|i| i.id.clone()));
            CleanReport { cleaner_id: self.id.into(), bytes_freed: items.iter().map(|i| i.size_bytes).sum(), items_cleaned: items.len(), ..Default::default() }
        }
        fn elevated_actions(&self, _ctx: &Ctx, items: &[Item]) -> Vec<ElevatedAction> {
            items.iter().map(|_| if self.last { ElevatedAction::CompactVhd { path: "x.vhdx".into() } } else { ElevatedAction::CleanCrashDumps }).collect()
        }
        fn run_last(&self) -> bool {
            self.last
        }
    }

    struct FakeElevator {
        result: Result<(), String>,
        seen: Mutex<Vec<ActionFile>>,
    }

    impl Elevator for FakeElevator {
        fn run(&self, file: &ActionFile) -> Result<Vec<ActionResult>, String> {
            self.seen.lock().unwrap().push(file.clone());
            self.result.clone()?;
            Ok(file.requests.iter().map(|r| ActionResult { cleaner_id: r.cleaner_id.clone(), bytes_freed: 100, ..Default::default() }).collect())
        }
    }

    fn elevator(ok: bool) -> FakeElevator {
        FakeElevator { result: if ok { Ok(()) } else { Err("declined".into()) }, seen: Mutex::new(vec![]) }
    }

    fn test_ctx() -> Ctx {
        ctx(Env::rooted(Path::new("/x")), FakeRunner::new())
    }

    fn boxed(v: Vec<FakeCleaner>) -> Vec<Box<dyn Cleaner>> {
        v.into_iter().map(|c| Box::new(c) as Box<dyn Cleaner>).collect()
    }

    #[test]
    fn registry_ids_are_unique() {
        let reg = registry();
        let ids: HashSet<&str> = reg.iter().map(|c| c.id()).collect();
        assert_eq!(ids.len(), reg.len());
        assert_eq!(reg.len(), 23);
    }

    #[test]
    fn scan_keeps_order_isolates_panics_and_skips_unavailable() {
        let mut unavailable = FakeCleaner::new("b", 1);
        unavailable.available = false;
        let mut crashing = FakeCleaner::new("c", 1);
        crashing.panic_scan = true;
        let cleaners = boxed(vec![FakeCleaner::new("a", 2), unavailable, crashing, FakeCleaner::new("d", 1)]);
        let events = Mutex::new(Vec::new());
        let scans = scan_all(&cleaners, &test_ctx(), &AtomicBool::new(false), &|e| events.lock().unwrap().push(e));
        let ids: Vec<&str> = scans.iter().map(|s| s.info.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c", "d"]);
        assert_eq!(scans[0].items.len(), 2);
        assert_eq!(scans[1].availability, Availability::NotInstalled);
        assert!(scans[1].items.is_empty());
        assert!(scans[2].error.is_some());
        assert_eq!(scans[3].items.len(), 1);
        assert_eq!(events.lock().unwrap().len(), 8);
    }

    #[test]
    fn scan_skips_disabled_cleaners() {
        let settings = Settings { disabled_cleaners: vec!["a".into()], ..Default::default() };
        let c = ctx_with(Env::rooted(Path::new("/x")), FakeRunner::new(), settings);
        let scans = scan_all(&boxed(vec![FakeCleaner::new("a", 1), FakeCleaner::new("b", 1)]), &c, &AtomicBool::new(false), &|_| {});
        assert_eq!(scans.len(), 1);
        assert_eq!(scans[0].info.id, "b");
    }

    #[test]
    fn clean_passes_only_selected_items_and_isolates_panics() {
        let mut crashing = FakeCleaner::new("b", 1);
        crashing.panic_clean = true;
        let cleaners = boxed(vec![FakeCleaner::new("a", 3), crashing]);
        let c = test_ctx();
        let scans = scan_all(&cleaners, &c, &AtomicBool::new(false), &|_| {});
        let selected = vec![scans[0].items[0].clone(), scans[0].items[2].clone(), scans[1].items[0].clone()];
        let summary = clean_selected(&cleaners, &c, &selected, &elevator(true), None, &|_| {});
        assert_eq!(summary.reports.len(), 2);
        assert_eq!(summary.reports[0].items_cleaned, 2);
        assert_eq!(summary.reports[1].errors.len(), 1);
        assert_eq!(summary.total_freed, 20);
    }

    #[test]
    fn admin_items_go_to_one_elevator_call_with_last_actions_at_the_end() {
        let mut compact = FakeCleaner::new("compact", 1).admin();
        compact.last = true;
        let cleaners = boxed(vec![compact, FakeCleaner::new("dumps", 1).admin(), FakeCleaner::new("plain", 1)]);
        let c = test_ctx();
        let scans = scan_all(&cleaners, &c, &AtomicBool::new(false), &|_| {});
        let selected: Vec<Item> = scans.iter().flat_map(|s| s.items.clone()).collect();
        let el = elevator(true);
        let summary = clean_selected(&cleaners, &c, &selected, &el, None, &|_| {});
        let seen = el.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let ids: Vec<&str> = seen[0].requests.iter().map(|r| r.cleaner_id.as_str()).collect();
        assert_eq!(ids, vec!["dumps", "compact"]);
        assert_eq!(summary.total_freed, 210);
    }

    #[test]
    fn declined_elevation_is_reported_per_cleaner() {
        let cleaners = boxed(vec![FakeCleaner::new("dumps", 2).admin()]);
        let c = test_ctx();
        let scans = scan_all(&cleaners, &c, &AtomicBool::new(false), &|_| {});
        let summary = clean_selected(&cleaners, &c, &scans[0].items, &elevator(false), None, &|_| {});
        assert_eq!(summary.reports.len(), 1);
        assert_eq!(summary.reports[0].skipped, 2);
        assert!(summary.reports[0].errors[0].contains("declined"));
    }

    #[test]
    fn writes_log_file() {
        let d = tempfile::tempdir().unwrap();
        let cleaners = boxed(vec![FakeCleaner::new("a", 1)]);
        let c = test_ctx();
        c.note("removed something");
        let scans = scan_all(&cleaners, &c, &AtomicBool::new(false), &|_| {});
        let summary = clean_selected(&cleaners, &c, &scans[0].items, &elevator(true), Some(d.path()), &|_| {});
        let log = std::fs::read_to_string(summary.log_path.unwrap()).unwrap();
        assert!(log.contains("removed something"));
        assert!(log.contains("a: freed 10 bytes"));
    }
}
