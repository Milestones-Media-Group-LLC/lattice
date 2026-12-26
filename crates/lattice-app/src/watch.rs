use crate::{BuildOutcome, BuildRequest, LatticeApp};
use anyhow::Result;
use lattice_core::normalize_rel;
use lattice_extract::{collect_files_for, ExtractorRegistry};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchConfig {
    pub interval_ms: u64,
    pub debounce_ms: u64,
    pub max_rebuilds: Option<usize>,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            interval_ms: 500,
            debounce_ms: 300,
            max_rebuilds: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct WatchEvent {
    pub rebuild_index: usize,
    pub changed_files: Vec<String>,
    pub outcome: BuildOutcome,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanMetrics {
    pub dir_walks: usize,
    pub dir_cache_hits: usize,
    pub file_stats: usize,
    pub tracked_files: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdaptiveWatchConfig {
    pub min_interval_ms: u64,
    pub max_interval_ms: u64,
    pub debounce_ms: u64,
    pub max_rebuilds: Option<usize>,
}

impl Default for AdaptiveWatchConfig {
    fn default() -> Self {
        Self {
            min_interval_ms: 200,
            max_interval_ms: 4000,
            debounce_ms: 300,
            max_rebuilds: None,
        }
    }
}

pub trait WatchBackend: Send {
    fn name(&self) -> &'static str;
    fn scan(
        &mut self,
        root: &Path,
        extractors: &ExtractorRegistry,
    ) -> (BTreeMap<String, (u64, u128)>, ScanMetrics);
}

#[derive(Debug, Default, Clone, Copy)]
pub struct PollingWatchBackend;

impl WatchBackend for PollingWatchBackend {
    fn name(&self) -> &'static str {
        "polling"
    }

    fn scan(
        &mut self,
        root: &Path,
        extractors: &ExtractorRegistry,
    ) -> (BTreeMap<String, (u64, u128)>, ScanMetrics) {
        let fingerprints = scan_fingerprint(root, extractors);
        let count = fingerprints.len();
        let metrics = ScanMetrics {
            dir_walks: 1,
            dir_cache_hits: 0,
            file_stats: count,
            tracked_files: count,
        };
        (fingerprints, metrics)
    }
}

type FileFingerprintMap = BTreeMap<String, (u64, u128)>;
type CachedScanResult = (FileFingerprintMap, ScanMetrics);

#[derive(Debug, Clone, Default)]
pub struct AdaptiveDirTreeBackend {
    dir_mtimes: BTreeMap<PathBuf, u128>,
    tracked_files: BTreeMap<PathBuf, String>,
    initialized: bool,
}

impl AdaptiveDirTreeBackend {
    pub fn new() -> Self {
        Self::default()
    }

    fn try_cached_scan(&self, root: &Path) -> Option<CachedScanResult> {
        if !self.initialized || self.dir_mtimes.is_empty() || !self.dir_mtimes.contains_key(root) {
            return None;
        }

        for (dir, &cached_mtime) in &self.dir_mtimes {
            let current_mtime = dir_mtime_nanos(dir)?;
            if current_mtime != cached_mtime {
                return None;
            }
        }

        let mut fingerprints = BTreeMap::new();
        for (abs_path, rel_path) in &self.tracked_files {
            let Ok(rel) = abs_path.strip_prefix(root) else {
                return None;
            };
            if normalize_rel(&rel.to_string_lossy()) != *rel_path {
                return None;
            }
            let meta = fs::metadata(abs_path).ok()?;
            if !meta.is_file() {
                return None;
            }
            let len = meta.len();
            let mtime_nanos = meta_mtime_nanos(&meta);
            fingerprints.insert(rel_path.clone(), (len, mtime_nanos));
        }

        let metrics = ScanMetrics {
            dir_walks: 0,
            dir_cache_hits: self.dir_mtimes.len(),
            file_stats: self.tracked_files.len(),
            tracked_files: self.tracked_files.len(),
        };
        Some((fingerprints, metrics))
    }
}

impl WatchBackend for AdaptiveDirTreeBackend {
    fn name(&self) -> &'static str {
        "adaptive_dir_tree"
    }

    fn scan(
        &mut self,
        root: &Path,
        extractors: &ExtractorRegistry,
    ) -> (BTreeMap<String, (u64, u128)>, ScanMetrics) {
        if let Some(cached) = self.try_cached_scan(root) {
            return cached;
        }

        let discovered = collect_files_for(root, extractors);
        let mut new_dir_mtimes = BTreeMap::new();
        if let Some(root_mtime) = dir_mtime_nanos(root) {
            new_dir_mtimes.insert(root.to_path_buf(), root_mtime);
        }

        let mut new_tracked_files = BTreeMap::new();
        let mut fingerprints = BTreeMap::new();
        let mut file_stats = 0usize;

        for abs_path in discovered {
            file_stats += 1;
            let Ok(meta) = fs::metadata(&abs_path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let Ok(rel) = abs_path.strip_prefix(root) else {
                continue;
            };
            let rel_str = normalize_rel(&rel.to_string_lossy());
            let len = meta.len();
            let mtime_nanos = meta_mtime_nanos(&meta);

            fingerprints.insert(rel_str.clone(), (len, mtime_nanos));
            new_tracked_files.insert(abs_path.clone(), rel_str);

            let mut cur = abs_path.parent();
            while let Some(dir) = cur {
                if !dir.starts_with(root) {
                    break;
                }
                if !new_dir_mtimes.contains_key(dir) {
                    if let Some(dm) = dir_mtime_nanos(dir) {
                        new_dir_mtimes.insert(dir.to_path_buf(), dm);
                    }
                }
                if dir == root {
                    break;
                }
                cur = dir.parent();
            }
        }

        self.dir_mtimes = new_dir_mtimes;
        self.tracked_files = new_tracked_files;
        self.initialized = true;

        let metrics = ScanMetrics {
            dir_walks: 1,
            dir_cache_hits: 0,
            file_stats,
            tracked_files: self.tracked_files.len(),
        };
        (fingerprints, metrics)
    }
}

/// Scan `root` for files matched by `extractors` and record `(size_bytes, mtime_nanos)`
/// keyed by repository-relative normalized path (`INV-02`).
pub fn scan_fingerprint(
    root: &Path,
    extractors: &ExtractorRegistry,
) -> BTreeMap<String, (u64, u128)> {
    let mut fingerprints = BTreeMap::new();
    for abs_path in collect_files_for(root, extractors) {
        let Ok(meta) = fs::metadata(&abs_path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(rel) = abs_path.strip_prefix(root) else {
            continue;
        };
        let rel_str = normalize_rel(&rel.to_string_lossy());
        let len = meta.len();
        let mtime_nanos = meta_mtime_nanos(&meta);
        fingerprints.insert(rel_str, (len, mtime_nanos));
    }
    fingerprints
}

/// Perform an initial build (`rebuild_index = 0`), then poll for filesystem changes with
/// debouncing and emit cached rebuild events until `on_event` returns `false` or
/// `cfg.max_rebuilds` is reached. Returns the number of rebuilds performed after the initial build.
pub fn run_watch(
    app: &LatticeApp,
    req: &BuildRequest,
    cfg: &WatchConfig,
    on_event: impl FnMut(&WatchEvent) -> bool,
) -> Result<usize> {
    let adaptive_cfg = AdaptiveWatchConfig {
        min_interval_ms: cfg.interval_ms,
        max_interval_ms: cfg.interval_ms,
        debounce_ms: cfg.debounce_ms,
        max_rebuilds: cfg.max_rebuilds,
    };
    let mut backend = PollingWatchBackend;
    run_watch_with_backend(app, req, &adaptive_cfg, &mut backend, on_event)
}

/// Perform an initial build (`rebuild_index = 0`), then watch for filesystem changes using
/// `backend` with adaptive exponential polling backoff and debouncing until `on_event` returns
/// `false` or `cfg.max_rebuilds` is reached.
pub fn run_watch_with_backend(
    app: &LatticeApp,
    req: &BuildRequest,
    cfg: &AdaptiveWatchConfig,
    backend: &mut dyn WatchBackend,
    mut on_event: impl FnMut(&WatchEvent) -> bool,
) -> Result<usize> {
    let root = req.root.canonicalize().unwrap_or_else(|_| req.root.clone());

    let initial_outcome = app.build(req)?;
    let (mut last_fp, _) = backend.scan(&root, app.extractors());

    let initial_event = WatchEvent {
        rebuild_index: 0,
        changed_files: Vec::new(),
        outcome: initial_outcome,
    };
    if !on_event(&initial_event) || cfg.max_rebuilds == Some(0) {
        return Ok(0);
    }

    let mut cached_req = req.clone();
    cached_req.no_cache = false;

    let min_interval = cfg.min_interval_ms.max(1);
    let max_interval = cfg.max_interval_ms.max(min_interval);
    let mut current_interval = min_interval;
    let debounce = Duration::from_millis(cfg.debounce_ms);
    let mut rebuilds = 0usize;

    loop {
        thread::sleep(Duration::from_millis(current_interval));
        let (mut current_fp, _) = backend.scan(&root, app.extractors());
        if current_fp == last_fp {
            current_interval = current_interval.saturating_mul(2).min(max_interval);
            continue;
        }

        current_interval = min_interval;

        if !debounce.is_zero() {
            loop {
                thread::sleep(debounce);
                let (next_fp, _) = backend.scan(&root, app.extractors());
                if next_fp == current_fp {
                    break;
                }
                current_fp = next_fp;
            }
        }

        let changed_files = diff_fingerprints(&last_fp, &current_fp);
        if changed_files.is_empty() {
            last_fp = current_fp;
            continue;
        }

        let outcome = app.build(&cached_req)?;
        rebuilds += 1;
        last_fp = current_fp;

        let event = WatchEvent {
            rebuild_index: rebuilds,
            changed_files,
            outcome,
        };
        if !on_event(&event) {
            break;
        }
        if let Some(max) = cfg.max_rebuilds {
            if rebuilds >= max {
                break;
            }
        }
    }

    Ok(rebuilds)
}

fn meta_mtime_nanos(meta: &fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn dir_mtime_nanos(dir: &Path) -> Option<u128> {
    let meta = fs::metadata(dir).ok()?;
    if !meta.is_dir() {
        return None;
    }
    let modified = meta.modified().ok()?;
    let nanos = modified
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some(nanos)
}

fn diff_fingerprints(
    old: &BTreeMap<String, (u64, u128)>,
    new: &BTreeMap<String, (u64, u128)>,
) -> Vec<String> {
    let mut changed = BTreeSet::new();
    for (path, old_meta) in old {
        match new.get(path) {
            Some(new_meta) if new_meta == old_meta => {}
            _ => {
                changed.insert(path.clone());
            }
        }
    }
    for path in new.keys() {
        if !old.contains_key(path) {
            changed.insert(path.clone());
        }
    }
    changed.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PipelinePreset;
    use std::sync::mpsc;
    use tempfile::tempdir;

    #[test]
    fn watch_emits_initial_then_rebuilds_only_modified_file_with_cache() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        fs::write(root.join("alpha.md"), "# Alpha\nInitial alpha content.\n").unwrap();
        fs::write(root.join("beta.md"), "# Beta\nInitial beta content.\n").unwrap();

        let req = BuildRequest {
            root: root.to_path_buf(),
            out_dir: root.join(".lattice"),
            no_cache: false,
            preset: PipelinePreset::Default,
            formats: vec!["json".to_string()],
        };
        let cfg = WatchConfig {
            interval_ms: 20,
            debounce_ms: 20,
            max_rebuilds: Some(1),
        };

        let (ev_tx, ev_rx) = mpsc::channel::<WatchEvent>();
        let (done_tx, done_rx) = mpsc::channel::<Result<usize>>();

        let handle = thread::spawn(move || {
            let app = LatticeApp::default_builtin().unwrap();
            let res = run_watch(&app, &req, &cfg, move |ev| {
                let _ = ev_tx.send(ev.clone());
                true
            });
            let _ = done_tx.send(res);
        });

        let initial = ev_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("timed out waiting for initial watch event");
        assert_eq!(initial.rebuild_index, 0);
        assert!(initial.changed_files.is_empty());
        assert_eq!(initial.outcome.parsed_files, 2);

        thread::sleep(Duration::from_millis(30));
        fs::write(
            root.join("beta.md"),
            "# Beta\nUpdated beta content with extra heading.\n## Details\n",
        )
        .unwrap();

        let rebuild = ev_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("timed out waiting for rebuild watch event");
        assert_eq!(rebuild.rebuild_index, 1);
        assert_eq!(rebuild.changed_files, vec!["beta.md".to_string()]);
        assert_eq!(rebuild.outcome.parsed_files, 1);
        assert!(rebuild.outcome.cache_hits >= 1);

        let total_rebuilds = done_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("timed out waiting for watch thread completion")
            .unwrap();
        assert_eq!(total_rebuilds, 1);
        handle.join().unwrap();
    }

    #[test]
    fn watch_respects_max_rebuilds_zero_and_callback_stop() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("doc.md"), "# Doc\n").unwrap();

        let app = LatticeApp::default_builtin().unwrap();
        let req = BuildRequest {
            root: root.to_path_buf(),
            out_dir: root.join(".lattice"),
            no_cache: false,
            preset: PipelinePreset::Default,
            formats: vec!["json".to_string()],
        };
        let cfg = WatchConfig {
            interval_ms: 10,
            debounce_ms: 10,
            max_rebuilds: Some(0),
        };

        let mut events = 0usize;
        let rebuilds = run_watch(&app, &req, &cfg, |ev| {
            events += 1;
            assert_eq!(ev.rebuild_index, 0);
            true
        })
        .unwrap();
        assert_eq!(events, 1);
        assert_eq!(rebuilds, 0);

        let cfg_unlimited = WatchConfig {
            interval_ms: 10,
            debounce_ms: 10,
            max_rebuilds: None,
        };
        let mut seen = 0usize;
        let rebuilds_stopped = run_watch(&app, &req, &cfg_unlimited, |_| {
            seen += 1;
            false
        })
        .unwrap();
        assert_eq!(seen, 1);
        assert_eq!(rebuilds_stopped, 0);
    }

    #[test]
    fn scan_fingerprint_ignores_excluded_dirs_and_tracks_changes() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::create_dir_all(root.join(".lattice")).unwrap();
        fs::write(root.join(".git/ignored.md"), "# Ignored\n").unwrap();
        fs::write(root.join("target/ignored.md"), "# Ignored\n").unwrap();
        fs::write(root.join(".lattice/ignored.md"), "# Ignored\n").unwrap();
        fs::write(root.join("README.md"), "# Root\n").unwrap();

        let reg = ExtractorRegistry::default_builtin();
        let fp1 = scan_fingerprint(root, &reg);
        assert_eq!(fp1.keys().cloned().collect::<Vec<_>>(), vec!["README.md"]);

        fs::write(root.join("GUIDE.md"), "# Guide\n").unwrap();
        let fp2 = scan_fingerprint(root, &reg);
        assert_eq!(diff_fingerprints(&fp1, &fp2), vec!["GUIDE.md".to_string()]);

        fs::remove_file(root.join("README.md")).unwrap();
        let fp3 = scan_fingerprint(root, &reg);
        assert_eq!(diff_fingerprints(&fp2, &fp3), vec!["README.md".to_string()]);
    }

    #[test]
    fn adaptive_backend_cache_hits_on_existing_file_edit_and_detects_new_mtime_and_len() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(root.join("top.md"), "# Top\n").unwrap();
        fs::write(sub.join("note.md"), "# Note\nInitial.\n").unwrap();

        let extractors = ExtractorRegistry::default_builtin();
        let mut backend = AdaptiveDirTreeBackend::new();
        assert_eq!(backend.name(), "adaptive_dir_tree");

        let (fp1, m1) = backend.scan(root, &extractors);
        assert_eq!(m1.dir_walks, 1);
        assert_eq!(m1.dir_cache_hits, 0);
        assert_eq!(m1.tracked_files, 2);
        assert_eq!(m1.file_stats, 2);
        let initial_meta = fp1.get("sub/note.md").copied().unwrap();

        thread::sleep(Duration::from_millis(25));
        let updated_body = "# Note\nUpdated content with additional lines and bytes.\n";
        fs::write(sub.join("note.md"), updated_body).unwrap();

        let (fp2, m2) = backend.scan(root, &extractors);
        assert_eq!(m2.dir_walks, 0);
        assert!(m2.dir_cache_hits > 0);
        assert_eq!(m2.tracked_files, 2);
        assert_eq!(m2.file_stats, 2);

        let updated_meta = fp2.get("sub/note.md").copied().unwrap();
        assert_eq!(updated_meta.0, updated_body.len() as u64);
        assert_ne!(updated_meta, initial_meta);
        assert!(updated_meta.1 >= initial_meta.1);
        assert_eq!(
            diff_fingerprints(&fp1, &fp2),
            vec!["sub/note.md".to_string()]
        );
    }

    #[test]
    fn adaptive_backend_rewalks_when_new_file_created_in_subdir() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let sub = root.join("nested/pkg");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("existing.md"), "# Existing\n").unwrap();

        let extractors = ExtractorRegistry::default_builtin();
        let mut backend = AdaptiveDirTreeBackend::new();

        let (fp1, m1) = backend.scan(root, &extractors);
        assert_eq!(m1.dir_walks, 1);
        assert_eq!(fp1.len(), 1);

        let (_, m2) = backend.scan(root, &extractors);
        assert_eq!(m2.dir_walks, 0);
        assert_eq!(m2.dir_cache_hits, 3); // root, root/nested, root/nested/pkg

        thread::sleep(Duration::from_millis(25));
        fs::write(sub.join("brand_new.md"), "# New File\n").unwrap();

        let (fp3, m3) = backend.scan(root, &extractors);
        assert_eq!(m3.dir_walks, 1);
        assert_eq!(m3.dir_cache_hits, 0);
        assert_eq!(m3.tracked_files, 2);
        assert!(fp3.contains_key("nested/pkg/brand_new.md"));
        assert_eq!(
            diff_fingerprints(&fp1, &fp3),
            vec!["nested/pkg/brand_new.md".to_string()]
        );

        let (fp4, m4) = backend.scan(root, &extractors);
        assert_eq!(m4.dir_walks, 0);
        assert_eq!(m4.dir_cache_hits, 3);
        assert_eq!(fp4, fp3);
    }

    #[test]
    fn run_watch_with_backend_emits_initial_and_cached_rebuild_events() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        fs::write(root.join("alpha.md"), "# Alpha\nInitial alpha.\n").unwrap();
        fs::write(root.join("beta.md"), "# Beta\nInitial beta.\n").unwrap();

        let req = BuildRequest {
            root: root.to_path_buf(),
            out_dir: root.join(".lattice"),
            no_cache: false,
            preset: PipelinePreset::Default,
            formats: vec!["json".to_string()],
        };
        let cfg = AdaptiveWatchConfig {
            min_interval_ms: 20,
            max_interval_ms: 80,
            debounce_ms: 20,
            max_rebuilds: Some(1),
        };

        let (ev_tx, ev_rx) = mpsc::channel::<WatchEvent>();
        let (done_tx, done_rx) = mpsc::channel::<Result<usize>>();

        let handle = thread::spawn(move || {
            let app = LatticeApp::default_builtin().unwrap();
            let mut backend = AdaptiveDirTreeBackend::new();
            let res = run_watch_with_backend(&app, &req, &cfg, &mut backend, move |ev| {
                let _ = ev_tx.send(ev.clone());
                true
            });
            let _ = done_tx.send(res);
        });

        let initial = ev_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("timed out waiting for initial adaptive watch event");
        assert_eq!(initial.rebuild_index, 0);
        assert!(initial.changed_files.is_empty());
        assert_eq!(initial.outcome.parsed_files, 2);

        thread::sleep(Duration::from_millis(30));
        fs::write(
            root.join("beta.md"),
            "# Beta\nUpdated beta content.\n## Extra\n",
        )
        .unwrap();

        let rebuild = ev_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("timed out waiting for rebuild adaptive watch event");
        assert_eq!(rebuild.rebuild_index, 1);
        assert_eq!(rebuild.changed_files, vec!["beta.md".to_string()]);
        assert_eq!(rebuild.outcome.parsed_files, 1);
        assert!(rebuild.outcome.cache_hits >= 1);

        let total_rebuilds = done_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("timed out waiting for adaptive watch thread completion")
            .unwrap();
        assert_eq!(total_rebuilds, 1);
        handle.join().unwrap();
    }

    #[test]
    fn adaptive_config_defaults_polling_backend_and_stop_guards() {
        let def = AdaptiveWatchConfig::default();
        assert_eq!(def.min_interval_ms, 200);
        assert_eq!(def.max_interval_ms, 4000);
        assert_eq!(def.debounce_ms, 300);
        assert_eq!(def.max_rebuilds, None);

        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("doc.md"), "# Doc\n").unwrap();

        let extractors = ExtractorRegistry::default_builtin();
        let mut polling = PollingWatchBackend;
        assert_eq!(polling.name(), "polling");
        let (fp, metrics) = polling.scan(root, &extractors);
        assert_eq!(fp.len(), 1);
        assert_eq!(metrics.dir_walks, 1);
        assert_eq!(metrics.dir_cache_hits, 0);
        assert_eq!(metrics.tracked_files, 1);

        let app = LatticeApp::default_builtin().unwrap();
        let req = BuildRequest {
            root: root.to_path_buf(),
            out_dir: root.join(".lattice"),
            no_cache: false,
            preset: PipelinePreset::Default,
            formats: vec!["json".to_string()],
        };
        let cfg_zero = AdaptiveWatchConfig {
            min_interval_ms: 10,
            max_interval_ms: 40,
            debounce_ms: 10,
            max_rebuilds: Some(0),
        };
        let mut events = 0usize;
        let rebuilds = run_watch_with_backend(&app, &req, &cfg_zero, &mut polling, |ev| {
            events += 1;
            assert_eq!(ev.rebuild_index, 0);
            true
        })
        .unwrap();
        assert_eq!(events, 1);
        assert_eq!(rebuilds, 0);

        let cfg_unbounded = AdaptiveWatchConfig {
            max_rebuilds: None,
            ..cfg_zero
        };
        let mut seen = 0usize;
        let stopped = run_watch_with_backend(&app, &req, &cfg_unbounded, &mut polling, |_| {
            seen += 1;
            false
        })
        .unwrap();
        assert_eq!(seen, 1);
        assert_eq!(stopped, 0);
    }
}
