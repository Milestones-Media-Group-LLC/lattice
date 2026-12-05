use crate::{BuildOutcome, BuildRequest, LatticeApp};
use anyhow::Result;
use lattice_core::normalize_rel;
use lattice_extract::{collect_files_for, ExtractorRegistry};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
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
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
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
    mut on_event: impl FnMut(&WatchEvent) -> bool,
) -> Result<usize> {
    let root = req.root.canonicalize().unwrap_or_else(|_| req.root.clone());

    let initial_outcome = app.build(req)?;
    let mut last_fp = scan_fingerprint(&root, app.extractors());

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

    let interval = Duration::from_millis(cfg.interval_ms.max(1));
    let debounce = Duration::from_millis(cfg.debounce_ms);
    let mut rebuilds = 0usize;

    loop {
        thread::sleep(interval);
        let mut current_fp = scan_fingerprint(&root, app.extractors());
        if current_fp == last_fp {
            continue;
        }

        if !debounce.is_zero() {
            loop {
                thread::sleep(debounce);
                let next_fp = scan_fingerprint(&root, app.extractors());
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
}
