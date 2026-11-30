use crate::cleaner::{Cleaner, Ctx};
use crate::cleaners::{apps, command_cache, docker, path_cache, stale_projects, windows_junk, wsl};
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
    all.extend(apps::all());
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
    /// Everything the cleaners removed, including space inside WSL/Docker virtual disks.
    pub total_freed: u64,
    /// Part of `total_freed` that was inside virtual disks: Windows gets it back only after compacting.
    #[serde(default)]
    pub virtual_disk_freed: u64,
    /// Bytes compacting virtual disks returned to Windows (part of `total_freed`, not of `virtual_disk_freed`).
    #[serde(default)]
    pub compacted: u64,
    /// Free space on the Windows drive measured before and after cleaning (set by the app).
    #[serde(default)]
    pub free_space: Option<FreeSpaceChange>,
    pub dry_run: bool,
    pub log_path: Option<PathBuf>,
    pub finished_at_ms: i64,
}

impl CleanSummary {
    /// What left the Windows drive: everything except space freed inside virtual disks.
    pub fn host_freed(&self) -> u64 {
        self.total_freed.saturating_sub(self.virtual_disk_freed)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeSpaceChange {
    pub drive: String,
    pub before: u64,
    pub after: u64,
}

/// Cleaner id of the virtual disk compactor; its freed bytes are real Windows-drive space.
pub const COMPACT_CLEANER_ID: &str = "wsl-compact";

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
    let mut admin_items: HashMap<String, usize> = HashMap::new();

    for cleaner in ordered {
        let Some(items) = by_cleaner.get(cleaner.id()) else { continue };
        let (admin, normal): (Vec<Item>, Vec<Item>) = items.iter().cloned().partition(|i| i.requires_admin);
        if !normal.is_empty() {
            on_event(CleanEvent::Started { cleaner_id: cleaner.id().to_string() });
            // Items inside virtual disks are cleaned in their own call so their bytes are known exactly.
            let (in_vhd, on_host): (Vec<Item>, Vec<Item>) = normal.into_iter().partition(|i| i.virtual_disk().is_some());
            let mut report = CleanReport::new(cleaner.id());
            for (group, virtual_disk) in [(on_host, false), (in_vhd, true)] {
                if group.is_empty() {
                    continue;
                }
                let part = catch_unwind(AssertUnwindSafe(|| cleaner.clean(ctx, &group))).unwrap_or_else(|_| {
                    let mut r = CleanReport::new(cleaner.id());
                    r.skipped = group.len();
                    r.errors.push("Cleaner crashed unexpectedly".into());
                    r
                });
                report.bytes_freed += part.bytes_freed;
                report.items_cleaned += part.items_cleaned;
                report.skipped += part.skipped;
                report.errors.extend(part.errors);
                if virtual_disk {
                    report.virtual_disk_bytes += part.bytes_freed;
                }
            }
            on_event(CleanEvent::Finished { report: report.clone() });
            reports.push(report);
        }
        if !admin.is_empty() {
            let actions = catch_unwind(AssertUnwindSafe(|| cleaner.elevated_actions(ctx, &admin)));
            let problem = match &actions {
                Ok(a) if a.is_empty() => Some("No elevated action available for the selected admin items"),
                Err(_) => Some("Cleaner crashed while preparing elevated actions"),
                Ok(_) => None,
            };
            if let Some(msg) = problem {
                let report = merge(&mut reports, cleaner.id());
                report.skipped += admin.len();
                report.errors.push(msg.to_string());
                on_event(CleanEvent::Finished { report: report.clone() });
            } else if let Ok(actions) = actions {
                admin_items.insert(cleaner.id().to_string(), admin.len());
                let target = if cleaner.run_last() { &mut elevated_last } else { &mut elevated };
                for action in actions {
                    target.push(ActionRequest { cleaner_id: cleaner.id().to_string(), action });
                }
            }
        }
    }

    // Selected items whose cleaner is not registered can never be executed: report, don't drop.
    let mut unknown: Vec<&str> = Vec::new();
    for item in selected {
        let id = item.cleaner_id.as_str();
        if !cleaners.iter().any(|c| c.id() == id) {
            if !unknown.contains(&id) {
                unknown.push(id);
            }
            let report = merge(&mut reports, id);
            report.skipped += 1;
            if report.errors.is_empty() {
                report.errors.push("Unknown cleaner; selected items were not cleaned".into());
            }
        }
    }
    for id in unknown {
        if let Some(r) = reports.iter().find(|r| r.cleaner_id == id) {
            on_event(CleanEvent::Finished { report: r.clone() });
        }
    }

    elevated.extend(elevated_last);
    if !elevated.is_empty() {
        on_event(CleanEvent::Elevating { count: elevated.len() });
        for r in &elevated {
            ctx.note(format!("elevated request for {}: {:?}", r.cleaner_id, r.action));
        }
        let file = ActionFile { dry_run: ctx.dry_run, requests: elevated.clone(), excluded_paths: ctx.settings.excluded_paths.clone() };
        let outcome = match catch_unwind(AssertUnwindSafe(|| elevator.run(&file))) {
            Ok(r) => r,
            Err(_) => Err("Elevated helper crashed unexpectedly".to_string()),
        };
        match outcome {
            Ok(results) => {
                // Reconcile per cleaner: requests are authoritative. Each request needs a result;
                // surplus results and results for cleaners we never asked about are ignored.
                // Outcome rule: counts are in selected items, not files or actions. If every request
                // of a cleaner has a result and the cleaner freed bytes (> 0) or had no problems,
                // all of that cleaner's admin items count as cleaned, even if some files were
                // locked (those errors stay listed); otherwise (nothing freed with errors, or a
                // missing result) all of them count as skipped, since items cannot be attributed
                // to individual actions. Helper file-level skip counts go to the log.
                let mut requested: Vec<&str> = Vec::new();
                for req in &elevated {
                    if !requested.contains(&req.cleaner_id.as_str()) {
                        requested.push(req.cleaner_id.as_str());
                    }
                }
                for id in requested {
                    let want = elevated.iter().filter(|r| r.cleaner_id == id).count();
                    let mine: Vec<&ActionResult> = results.iter().filter(|r| r.cleaner_id == id).collect();
                    if mine.len() > want {
                        ctx.note(format!("elevated helper returned {} extra result(s) for {id}; ignored", mine.len() - want));
                    }
                    let report = merge(&mut reports, id);
                    let mut all_clean = mine.len() >= want;
                    let mut freed = 0u64;
                    for res in mine.iter().take(want) {
                        report.bytes_freed += res.bytes_freed;
                        freed += res.bytes_freed;
                        if res.skipped > 0 {
                            ctx.note(format!("elevated helper skipped {} file(s) for {id}", res.skipped));
                        }
                        report.errors.extend(res.errors.iter().cloned());
                        if !res.errors.is_empty() || res.skipped > 0 {
                            all_clean = false;
                        }
                    }
                    if mine.len() < want {
                        report.errors.push("elevated helper returned no result for this action".into());
                    }
                    let n_items = admin_items.get(id).copied().unwrap_or(0);
                    if mine.len() >= want && (all_clean || freed > 0) {
                        report.items_cleaned += n_items;
                    } else {
                        report.skipped += n_items;
                    }
                }
                for res in &results {
                    if !elevated.iter().any(|r| r.cleaner_id == res.cleaner_id) {
                        ctx.note(format!("error: elevated helper returned a result for unrequested cleaner {}; ignored", res.cleaner_id));
                    }
                }
            }
            Err(e) => {
                let mut counted: Vec<&str> = Vec::new();
                for req in &elevated {
                    let report = merge(&mut reports, &req.cleaner_id);
                    if !counted.contains(&req.cleaner_id.as_str()) {
                        counted.push(req.cleaner_id.as_str());
                        report.skipped += admin_items.get(&req.cleaner_id).copied().unwrap_or(0);
                    }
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
        virtual_disk_freed: reports.iter().map(|r| r.virtual_disk_bytes).sum(),
        compacted: reports.iter().filter(|r| r.cleaner_id == COMPACT_CLEANER_ID).map(|r| r.bytes_freed).sum(),
        free_space: None,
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
        let vhd = if r.virtual_disk_bytes > 0 { format!(" ({} inside virtual disks)", r.virtual_disk_bytes) } else { String::new() };
        writeln!(f, "{}: freed {} bytes{vhd}, cleaned {}, skipped {}", r.cleaner_id, r.bytes_freed, r.items_cleaned, r.skipped).ok()?;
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
    use std::sync::{Arc, Mutex};

    struct FakeCleaner {
        id: &'static str,
        items: Vec<Item>,
        available: bool,
        panic_scan: bool,
        panic_clean: bool,
        last: bool,
        cleaned: Arc<Mutex<Vec<String>>>,
        no_actions: bool,
        single_action: bool,
    }

    impl FakeCleaner {
        fn new(id: &'static str, n: usize) -> Self {
            let items = (0..n).map(|i| Item::new(id, &i.to_string(), format!("{id} {i}"), 10, Risk::Safe)).collect();
            FakeCleaner { id, items, available: true, panic_scan: false, panic_clean: false, last: false, cleaned: Arc::default(), no_actions: false, single_action: false }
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
            if self.no_actions {
                return vec![];
            }
            let n = if self.single_action { 1 } else { items.len() };
            (0..n).map(|_| if self.last { ElevatedAction::CompactVhd { path: "x.vhdx".into() } } else { ElevatedAction::CleanCrashDumps }).collect()
        }
        fn run_last(&self) -> bool {
            self.last
        }
    }

    struct FakeElevator {
        result: Result<(), String>,
        seen: Mutex<Vec<ActionFile>>,
        /// Return at most this many results.
        limit: Option<usize>,
        extra_result_for: Option<String>,
        panics: bool,
        /// Each result reports this many skipped files plus an error.
        failed_files: usize,
        /// Bytes each result reports as freed.
        freed: u64,
    }

    impl Elevator for FakeElevator {
        fn run(&self, file: &ActionFile) -> Result<Vec<ActionResult>, String> {
            self.seen.lock().unwrap().push(file.clone());
            if self.panics {
                panic!("elevator boom");
            }
            self.result.clone()?;
            let mut out: Vec<ActionResult> =
                file.requests
                .iter()
                .map(|r| ActionResult {
                    cleaner_id: r.cleaner_id.clone(),
                    bytes_freed: self.freed,
                    skipped: self.failed_files,
                    errors: if self.failed_files > 0 { vec!["file busy".into()] } else { vec![] },
                })
                .collect();
            if let Some(n) = self.limit {
                out.truncate(n);
            }
            if let Some(id) = &self.extra_result_for {
                out.push(ActionResult { cleaner_id: id.clone(), bytes_freed: 5, ..Default::default() });
            }
            Ok(out)
        }
    }

    fn elevator(ok: bool) -> FakeElevator {
        FakeElevator { result: if ok { Ok(()) } else { Err("declined".into()) }, seen: Mutex::new(vec![]), limit: None, extra_result_for: None, panics: false, failed_files: 0, freed: 100 }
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
        assert_eq!(reg.len(), 33);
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
        let a = FakeCleaner::new("a", 3);
        let a_cleaned = a.cleaned.clone();
        let cleaners = boxed(vec![a, crashing]);
        let c = test_ctx();
        let scans = scan_all(&cleaners, &c, &AtomicBool::new(false), &|_| {});
        let selected = vec![scans[0].items[0].clone(), scans[0].items[2].clone(), scans[1].items[0].clone()];
        let summary = clean_selected(&cleaners, &c, &selected, &elevator(true), None, &|_| {});
        assert_eq!(summary.reports.len(), 2);
        assert_eq!(summary.reports[0].items_cleaned, 2);
        assert_eq!(summary.reports[1].errors.len(), 1);
        assert_eq!(summary.total_freed, 20);
        assert_eq!(*a_cleaned.lock().unwrap(), vec!["a:0".to_string(), "a:2".to_string()]);
    }

    #[test]
    fn virtual_disk_items_are_counted_separately_from_host_space() {
        let mut a = FakeCleaner::new("a", 3);
        a.items[1] = a.items[1].clone().in_virtual_disk("Ubuntu");
        a.items[2] = a.items[2].clone().in_virtual_disk(crate::model::DOCKER_DISK);
        let a_cleaned = a.cleaned.clone();
        let cleaners = boxed(vec![a]);
        let c = test_ctx();
        let scans = scan_all(&cleaners, &c, &AtomicBool::new(false), &|_| {});
        let events = Mutex::new(Vec::new());
        let summary = clean_selected(&cleaners, &c, &scans[0].items, &elevator(true), None, &|e| events.lock().unwrap().push(e));
        assert_eq!(summary.reports.len(), 1);
        let r = &summary.reports[0];
        assert_eq!((r.bytes_freed, r.virtual_disk_bytes, r.items_cleaned), (30, 20, 3));
        assert_eq!((summary.total_freed, summary.virtual_disk_freed, summary.host_freed()), (30, 20, 10));
        assert_eq!(a_cleaned.lock().unwrap().len(), 3);
        // One started and one finished event, whatever the split.
        assert_eq!(events.lock().unwrap().len(), 2);
    }

    #[test]
    fn compactor_bytes_are_reported_as_compacted() {
        let mut compact = FakeCleaner::new(COMPACT_CLEANER_ID, 1).admin();
        compact.last = true;
        let cleaners = boxed(vec![compact]);
        let c = test_ctx();
        let scans = scan_all(&cleaners, &c, &AtomicBool::new(false), &|_| {});
        let summary = clean_selected(&cleaners, &c, &scans[0].items, &elevator(true), None, &|_| {});
        assert_eq!(summary.compacted, 100);
        assert_eq!(summary.host_freed(), 100);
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

    fn admin_setup(n: usize) -> (Vec<Box<dyn Cleaner>>, Vec<Item>) {
        let cleaners = boxed(vec![FakeCleaner::new("dumps", n).admin()]);
        let items = scan_all(&cleaners, &test_ctx(), &AtomicBool::new(false), &|_| {})[0].items.clone();
        (cleaners, items)
    }

    #[test]
    fn successful_elevation_counts_items_cleaned() {
        let (cleaners, items) = admin_setup(2);
        let summary = clean_selected(&cleaners, &test_ctx(), &items, &elevator(true), None, &|_| {});
        assert_eq!(summary.reports[0].items_cleaned, 2);
        assert_eq!(summary.reports[0].skipped, 0);
        assert!(summary.reports[0].errors.is_empty());
    }

    fn many_items_one_action() -> (Vec<Box<dyn Cleaner>>, Vec<Item>) {
        let mut cl = FakeCleaner::new("dumps", 3).admin();
        cl.single_action = true;
        let cleaners = boxed(vec![cl]);
        let items = scan_all(&cleaners, &test_ctx(), &AtomicBool::new(false), &|_| {})[0].items.clone();
        (cleaners, items)
    }

    #[test]
    fn helper_error_counts_skipped_per_selected_item() {
        let (cleaners, items) = many_items_one_action();
        let summary = clean_selected(&cleaners, &test_ctx(), &items, &elevator(false), None, &|_| {});
        assert_eq!(summary.reports[0].skipped, 3);
        assert_eq!(summary.reports[0].items_cleaned, 0);
    }

    #[test]
    fn helper_file_failures_with_bytes_freed_count_cleaned_and_keep_errors() {
        let (cleaners, items) = many_items_one_action();
        let mut el = elevator(true);
        el.failed_files = 40;
        let c = test_ctx();
        let summary = clean_selected(&cleaners, &c, &items, &el, None, &|_| {});
        let r = &summary.reports[0];
        assert_eq!(r.items_cleaned, 3);
        assert_eq!(r.skipped, 0);
        assert_eq!(r.bytes_freed, 100);
        assert_eq!(r.errors, vec!["file busy".to_string()]);
    }

    #[test]
    fn helper_file_failures_with_nothing_freed_count_skipped() {
        let (cleaners, items) = many_items_one_action();
        let mut el = elevator(true);
        el.failed_files = 40;
        el.freed = 0;
        let summary = clean_selected(&cleaners, &test_ctx(), &items, &el, None, &|_| {});
        let r = &summary.reports[0];
        assert_eq!(r.skipped, 3);
        assert_eq!(r.items_cleaned, 0);
        assert_eq!(r.errors, vec!["file busy".to_string()]);
    }

    #[test]
    fn empty_elevator_results_are_skipped_not_success() {
        let (cleaners, items) = admin_setup(2);
        let mut el = elevator(true);
        el.limit = Some(0);
        let summary = clean_selected(&cleaners, &test_ctx(), &items, &el, None, &|_| {});
        let r = &summary.reports[0];
        assert_eq!(r.items_cleaned, 0);
        assert_eq!(r.skipped, 2);
        assert!(r.errors.iter().any(|e| e.contains("returned no result")));
    }

    #[test]
    fn fewer_results_than_requests_flags_the_missing_ones() {
        let (cleaners, items) = admin_setup(3);
        let mut el = elevator(true);
        el.limit = Some(1);
        let summary = clean_selected(&cleaners, &test_ctx(), &items, &el, None, &|_| {});
        let r = &summary.reports[0];
        assert_eq!(r.items_cleaned, 0);
        assert_eq!(r.skipped, 3);
        assert_eq!(r.bytes_freed, 100);
        assert!(r.errors.iter().any(|e| e.contains("returned no result")));
    }

    #[test]
    fn results_for_unrequested_cleaners_are_ignored_with_a_note() {
        let (cleaners, items) = admin_setup(1);
        let mut el = elevator(true);
        el.extra_result_for = Some("ghost".into());
        let d = tempfile::tempdir().unwrap();
        let summary = clean_selected(&cleaners, &test_ctx(), &items, &el, Some(d.path()), &|_| {});
        assert_eq!(summary.reports.len(), 1);
        assert_eq!(summary.total_freed, 100);
        let log = std::fs::read_to_string(summary.log_path.unwrap()).unwrap();
        assert!(log.contains("unrequested cleaner ghost"));
    }

    #[test]
    fn admin_items_without_actions_are_skipped_with_error() {
        let mut c = FakeCleaner::new("dumps", 2).admin();
        c.no_actions = true;
        let cleaners = boxed(vec![c]);
        let items = scan_all(&cleaners, &test_ctx(), &AtomicBool::new(false), &|_| {})[0].items.clone();
        let el = elevator(true);
        let summary = clean_selected(&cleaners, &test_ctx(), &items, &el, None, &|_| {});
        assert!(el.seen.lock().unwrap().is_empty());
        assert_eq!(summary.reports[0].skipped, 2);
        assert_eq!(summary.reports[0].items_cleaned, 0);
        assert!(!summary.reports[0].errors.is_empty());
    }

    #[test]
    fn items_for_unknown_cleaners_are_skipped_with_error() {
        let cleaners = boxed(vec![FakeCleaner::new("a", 1)]);
        let stray = Item::new("gone", "1", "gone 1", 10, Risk::Safe);
        let summary = clean_selected(&cleaners, &test_ctx(), &[stray], &elevator(true), None, &|_| {});
        assert_eq!(summary.reports.len(), 1);
        assert_eq!(summary.reports[0].cleaner_id, "gone");
        assert_eq!(summary.reports[0].skipped, 1);
        assert!(!summary.reports[0].errors.is_empty());
    }

    #[test]
    fn elevator_panic_becomes_per_cleaner_errors_and_log_is_still_written() {
        let d = tempfile::tempdir().unwrap();
        let (cleaners, items) = admin_setup(2);
        let mut el = elevator(true);
        el.panics = true;
        let summary = clean_selected(&cleaners, &test_ctx(), &items, &el, Some(d.path()), &|_| {});
        assert_eq!(summary.reports[0].skipped, 2);
        assert_eq!(summary.reports[0].items_cleaned, 0);
        assert!(!summary.reports[0].errors.is_empty());
        assert!(summary.log_path.is_some());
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
