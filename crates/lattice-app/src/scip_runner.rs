use anyhow::{bail, Context, Result};
use lattice_core::{normalize_rel, safe_io};
use lattice_extract::decode_scip_index;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const SKIP_MARKER_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".lattice",
    ".dart_tool",
    "build",
    ".scratch",
];

const MAX_MARKER_DEPTH: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScipLanguage {
    Rust,
    Dart,
    Go,
    TypeScript,
    Python,
}

impl ScipLanguage {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Dart => "dart",
            Self::Go => "go",
            Self::TypeScript => "typescript",
            Self::Python => "python",
        }
    }

    pub fn all() -> [ScipLanguage; 5] {
        [
            Self::Rust,
            Self::Dart,
            Self::Go,
            Self::TypeScript,
            Self::Python,
        ]
    }
}

impl std::str::FromStr for ScipLanguage {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "rust" | "rs" => Ok(Self::Rust),
            "dart" => Ok(Self::Dart),
            "go" | "golang" => Ok(Self::Go),
            "typescript" | "type_script" | "ts" | "javascript" | "js" => Ok(Self::TypeScript),
            "python" | "py" => Ok(Self::Python),
            other => bail!(
                "unsupported SCIP language '{other}' (expected rust, dart, go, typescript, or python)"
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScipIndexerPlan {
    pub language: ScipLanguage,
    pub binary: String,
    pub args: Vec<String>,
    pub install_hint: String,
    pub detected_markers: Vec<String>,
    pub available: bool,
    pub output_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct ScipRunRequest {
    pub root: PathBuf,
    pub out_dir: PathBuf,
    pub languages: Vec<ScipLanguage>,
    pub dry_run: bool,
    pub continue_on_error: bool,
}

impl Default for ScipRunRequest {
    fn default() -> Self {
        Self {
            root: PathBuf::from("."),
            out_dir: PathBuf::from(".lattice"),
            languages: Vec::new(),
            dry_run: false,
            continue_on_error: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScipRunReport {
    pub plans: Vec<ScipIndexerPlan>,
    pub generated_indexes: Vec<PathBuf>,
    pub merged_index: Option<PathBuf>,
    pub skipped_missing: Vec<ScipIndexerPlan>,
    pub errors: Vec<String>,
}

/// Discover language markers up to depth 2 under `root` and build deterministic SCIP indexer
/// plans for each detected language (optionally filtered by `filter`).
pub fn discover_scip_plans(
    root: &Path,
    out_dir: &Path,
    filter: &[ScipLanguage],
) -> Vec<ScipIndexerPlan> {
    let mut detected: BTreeMap<ScipLanguage, BTreeSet<String>> = BTreeMap::new();
    if root.is_dir() {
        scan_markers(root, root, 0, &mut detected);
    }

    let filter_set: BTreeSet<ScipLanguage> = filter.iter().copied().collect();
    let mut plans = Vec::new();

    for lang in ScipLanguage::all() {
        if !filter_set.is_empty() && !filter_set.contains(&lang) {
            continue;
        }
        let Some(markers) = detected.remove(&lang) else {
            continue;
        };
        if markers.is_empty() {
            continue;
        }

        let (binary, output_name, install_hint) = language_spec(lang);
        let output_path = out_dir.join(output_name);
        let output_str = output_path.to_string_lossy().into_owned();
        let args = build_indexer_args(lang, &output_str);
        let available = find_executable_in_path(binary);

        plans.push(ScipIndexerPlan {
            language: lang,
            binary: binary.to_string(),
            args,
            install_hint: install_hint.to_string(),
            detected_markers: markers.into_iter().collect(),
            available,
            output_path,
        });
    }

    plans.sort_by_key(|p| p.language);
    plans
}

/// Validate and merge multiple binary `*.scip` index files into `merged_out`, returning the total
/// number of merged SCIP documents.
pub fn merge_scip_index_files(inputs: &[PathBuf], merged_out: &Path) -> Result<usize> {
    if inputs.is_empty() {
        bail!("no SCIP index files provided to merge");
    }

    let mut expected_docs = 0usize;
    let mut merged_bytes = Vec::new();

    for input_path in inputs {
        let bytes = safe_io::read_non_symlink_bytes(input_path)
            .with_context(|| format!("failed to read SCIP index {}", input_path.display()))?;
        let index = decode_scip_index(&bytes)
            .with_context(|| format!("failed to decode SCIP index {}", input_path.display()))?;
        expected_docs += index.documents.len();
        merged_bytes.extend_from_slice(&bytes);
    }

    let verified = decode_scip_index(&merged_bytes)
        .context("merged SCIP index failed protobuf verification")?;
    if verified.documents.len() != expected_docs {
        bail!(
            "merged SCIP index document count mismatch: expected {expected_docs}, got {}",
            verified.documents.len()
        );
    }

    safe_io::write_file_atomic(merged_out, &merged_bytes).with_context(|| {
        format!(
            "failed to write merged SCIP index to {}",
            merged_out.display()
        )
    })?;

    Ok(expected_docs)
}

/// Execute a pre-discovered list of SCIP indexer plans under `root`, merging any produced
/// per-language `.scip` files into `<out_dir>/index.scip`.
pub fn run_plans_with_dir(
    root: &Path,
    out_dir: &Path,
    mut plans: Vec<ScipIndexerPlan>,
    dry_run: bool,
    continue_on_error: bool,
) -> Result<ScipRunReport> {
    plans.sort_by_key(|p| p.language);

    if dry_run {
        let skipped_missing = plans.iter().filter(|p| !p.available).cloned().collect();
        return Ok(ScipRunReport {
            plans,
            generated_indexes: Vec::new(),
            merged_index: None,
            skipped_missing,
            errors: Vec::new(),
        });
    }

    let root_canonical = fs::canonicalize(root).ok();
    ensure_safe_output_dir(root, root_canonical.as_deref(), out_dir)
        .with_context(|| format!("invalid SCIP output directory {}", out_dir.display()))?;

    let mut generated_indexes = Vec::new();
    let mut skipped_missing = Vec::new();
    let mut errors = Vec::new();

    for plan in &plans {
        if !plan.available {
            skipped_missing.push(plan.clone());
            continue;
        }

        if let Some(parent) = plan.output_path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(err) = ensure_safe_output_dir(root, root_canonical.as_deref(), parent) {
                    let msg = format!(
                        "{} ({}): failed to create output directory {}: {err:#}",
                        plan.language.as_str(),
                        plan.binary,
                        parent.display()
                    );
                    if !continue_on_error {
                        bail!("{msg}");
                    }
                    errors.push(msg);
                    continue;
                }
            }
        }

        if let Err(err) = safe_io::reject_symlink_or_non_regular_file(&plan.output_path) {
            let msg = format!("{} ({}): {err:#}", plan.language.as_str(), plan.binary);
            if !continue_on_error {
                bail!("{msg}");
            }
            errors.push(msg);
            continue;
        }

        let cmd_args = resolve_command_args(plan);
        let output = match Command::new(&plan.binary)
            .args(&cmd_args)
            .current_dir(root)
            .output()
        {
            Ok(out) => out,
            Err(err) => {
                let msg = format!(
                    "{} ({}): failed to spawn indexer: {err} (install: {})",
                    plan.language.as_str(),
                    plan.binary,
                    plan.install_hint
                );
                if !continue_on_error {
                    bail!("{msg}");
                }
                errors.push(msg);
                continue;
            }
        };

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let detail = if !stderr.is_empty() {
                stderr
            } else if !stdout.is_empty() {
                stdout
            } else {
                format!("exit status {}", output.status)
            };
            let msg = format!(
                "{} ({}): exited with {}: {detail}",
                plan.language.as_str(),
                plan.binary,
                output.status
            );
            if !continue_on_error {
                bail!("{msg}");
            }
            errors.push(msg);
            continue;
        }

        match fs::symlink_metadata(&plan.output_path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let msg = format!(
                    "{} ({}): completed without producing {}",
                    plan.language.as_str(),
                    plan.binary,
                    plan.output_path.display()
                );
                if !continue_on_error {
                    bail!("{msg}");
                }
                errors.push(msg);
                continue;
            }
            Err(err) => {
                let msg = format!(
                    "{} ({}): failed to inspect {}: {err}",
                    plan.language.as_str(),
                    plan.binary,
                    plan.output_path.display()
                );
                if !continue_on_error {
                    bail!("{msg}");
                }
                errors.push(msg);
                continue;
            }
            Ok(_) => {}
        }

        if let Err(err) = validate_scip_file(&plan.output_path) {
            let msg = format!("{} ({}): {err:#}", plan.language.as_str(), plan.binary);
            if !continue_on_error {
                bail!("{msg}");
            }
            errors.push(msg);
            continue;
        }

        generated_indexes.push(plan.output_path.clone());
    }

    let merged_index = if generated_indexes.is_empty() {
        None
    } else {
        let merged_path = out_dir.join("index.scip");
        merge_scip_index_files(&generated_indexes, &merged_path)?;
        Some(merged_path)
    };

    Ok(ScipRunReport {
        plans,
        generated_indexes,
        merged_index,
        skipped_missing,
        errors,
    })
}

/// Discover SCIP indexer plans for `req.root` and execute them via [`run_plans_with_dir`].
pub fn run_scip_indexers(req: &ScipRunRequest) -> Result<ScipRunReport> {
    let plans = discover_scip_plans(&req.root, &req.out_dir, &req.languages);
    run_plans_with_dir(
        &req.root,
        &req.out_dir,
        plans,
        req.dry_run,
        req.continue_on_error,
    )
}

fn language_spec(lang: ScipLanguage) -> (&'static str, &'static str, &'static str) {
    match lang {
        ScipLanguage::Rust => (
            "rust-analyzer",
            "scip-rust.scip",
            "rustup component add rust-analyzer",
        ),
        ScipLanguage::Dart => (
            "scip-dart",
            "scip-dart.scip",
            "dart pub global activate scip_dart",
        ),
        ScipLanguage::Go => (
            "scip-go",
            "scip-go.scip",
            "go install github.com/sourcegraph/scip-go/cmd/scip-go@latest",
        ),
        ScipLanguage::TypeScript => (
            "scip-typescript",
            "scip-typescript.scip",
            "npm install -g @sourcegraph/scip-typescript",
        ),
        ScipLanguage::Python => ("scip-python", "scip-python.scip", "pip install scip-python"),
    }
}

fn build_indexer_args(lang: ScipLanguage, output: &str) -> Vec<String> {
    let raw: &[&str] = match lang {
        ScipLanguage::Rust => &["scip", ".", "--output", output],
        ScipLanguage::Dart => &["--output", output, "."],
        ScipLanguage::Go => &["--output", output],
        ScipLanguage::TypeScript => &["index", "--output", output],
        ScipLanguage::Python => &["index", ".", "--output", output],
    };
    raw.iter().map(|s| (*s).to_string()).collect()
}

fn marker_language(file_name: &str) -> Option<ScipLanguage> {
    match file_name {
        "Cargo.toml" => Some(ScipLanguage::Rust),
        "pubspec.yaml" => Some(ScipLanguage::Dart),
        "go.mod" => Some(ScipLanguage::Go),
        "tsconfig.json" | "package.json" => Some(ScipLanguage::TypeScript),
        "pyproject.toml" | "setup.py" | "requirements.txt" => Some(ScipLanguage::Python),
        _ => None,
    }
}

fn scan_markers(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut BTreeMap<ScipLanguage, BTreeSet<String>>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        let name_str = name.to_string_lossy();

        if ft.is_dir() {
            if depth < MAX_MARKER_DEPTH && !SKIP_MARKER_DIRS.contains(&name_str.as_ref()) {
                subdirs.push(entry.path());
            }
            continue;
        }

        let path = entry.path();
        if !(ft.is_file() || (ft.is_symlink() && path.is_file())) {
            continue;
        }

        if let Some(lang) = marker_language(name_str.as_ref()) {
            if let Ok(rel) = path.strip_prefix(root) {
                let norm = normalize_rel(&rel.to_string_lossy());
                if !norm.is_empty() {
                    out.entry(lang).or_default().insert(norm);
                }
            }
        }
    }

    subdirs.sort();
    for child in subdirs {
        scan_markers(root, &child, depth + 1, out);
    }
}

fn find_executable_in_path(binary: &str) -> bool {
    let bin_path = Path::new(binary);
    if bin_path.components().count() > 1 {
        return is_executable_file(bin_path);
    }
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    find_executable_in_path_var(binary, &path_var)
}

fn find_executable_in_path_var(binary: &str, path_var: &OsStr) -> bool {
    for dir in std::env::split_paths(path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(binary);
        if is_executable_file(&candidate) {
            return true;
        }
        #[cfg(not(unix))]
        if candidate.extension().is_none() {
            if let Some(pathext) = std::env::var_os("PATHEXT") {
                for ext in pathext.to_string_lossy().split(';') {
                    let ext = ext.trim().trim_start_matches('.');
                    if ext.is_empty() {
                        continue;
                    }
                    if is_executable_file(&dir.join(format!("{binary}.{ext}"))) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn resolve_command_args(plan: &ScipIndexerPlan) -> Vec<String> {
    if plan.output_path.is_relative() {
        if let Ok(cwd) = std::env::current_dir() {
            let abs_out = cwd.join(&plan.output_path).to_string_lossy().into_owned();
            let raw_out = plan.output_path.to_string_lossy();
            return plan
                .args
                .iter()
                .map(|arg| {
                    if arg == raw_out.as_ref() {
                        abs_out.clone()
                    } else {
                        arg.clone()
                    }
                })
                .collect();
        }
    }
    plan.args.clone()
}

fn ensure_safe_output_dir(
    root: &Path,
    root_canonical: Option<&Path>,
    dir: &Path,
) -> Result<PathBuf> {
    if let Some(base_canonical) = root_canonical {
        let rel = dir
            .strip_prefix(root)
            .ok()
            .or_else(|| dir.strip_prefix(base_canonical).ok());
        if let Some(rel) = rel {
            let has_parent_dir = rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir));
            if !has_parent_dir {
                return safe_io::ensure_safe_dir_under(base_canonical, rel);
            }
        }
    }
    safe_io::ensure_safe_dir(dir)
}

fn validate_scip_file(path: &Path) -> Result<()> {
    let bytes = safe_io::read_non_symlink_bytes(path)
        .with_context(|| format!("failed to read SCIP output {}", path.display()))?;
    decode_scip_index(&bytes).with_context(|| format!("invalid SCIP output {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    type TestScipOccurrence<'a> = (&'a str, i32, i32, i32);
    type TestScipDoc<'a> = (&'a str, &'a str, &'a [TestScipOccurrence<'a>]);

    /// Minimal test-only `scip.Index` protobuf encoder matching official `scip.proto` tags.
    fn encode_test_scip_index(docs: &[TestScipDoc<'_>]) -> Vec<u8> {
        fn put_varint(out: &mut Vec<u8>, mut v: u64) {
            while v >= 0x80 {
                out.push((v as u8) | 0x80);
                v >>= 7;
            }
            out.push(v as u8);
        }

        fn put_ld(field: u32, payload: &[u8], out: &mut Vec<u8>) {
            put_varint(out, (u64::from(field) << 3) | 2);
            put_varint(out, payload.len() as u64);
            out.extend_from_slice(payload);
        }

        let mut index = Vec::new();
        // Index.metadata (field 1) to ensure merging handles singular metadata + repeated docs.
        put_ld(1, &[0x08, 0x01], &mut index);

        for (rel_path, language, occs) in docs {
            let mut doc = Vec::new();
            put_ld(1, rel_path.as_bytes(), &mut doc);
            for (symbol, line, col, roles) in *occs {
                let mut occ = Vec::new();
                let mut range = Vec::new();
                for val in [*line, *col, col + 3] {
                    put_varint(&mut range, i64::from(val) as u64);
                }
                put_ld(1, &range, &mut occ);
                put_ld(2, symbol.as_bytes(), &mut occ);
                if *roles != 0 {
                    put_varint(&mut occ, 3 << 3);
                    put_varint(&mut occ, i64::from(*roles) as u64);
                }
                put_ld(2, &occ, &mut doc);
            }
            if !language.is_empty() {
                put_ld(4, language.as_bytes(), &mut doc);
            }
            put_ld(2, &doc, &mut index);
        }
        index
    }

    #[test]
    fn language_parsing_aliases_and_canonical_order() {
        assert_eq!(
            ScipLanguage::all(),
            [
                ScipLanguage::Rust,
                ScipLanguage::Dart,
                ScipLanguage::Go,
                ScipLanguage::TypeScript,
                ScipLanguage::Python,
            ]
        );
        assert_eq!(ScipLanguage::Rust.as_str(), "rust");
        assert_eq!(ScipLanguage::Dart.as_str(), "dart");
        assert_eq!(ScipLanguage::Go.as_str(), "go");
        assert_eq!(ScipLanguage::TypeScript.as_str(), "typescript");
        assert_eq!(ScipLanguage::Python.as_str(), "python");

        assert_eq!("rs".parse::<ScipLanguage>().unwrap(), ScipLanguage::Rust);
        assert_eq!(
            "  RUST ".parse::<ScipLanguage>().unwrap(),
            ScipLanguage::Rust
        );
        assert_eq!("dart".parse::<ScipLanguage>().unwrap(), ScipLanguage::Dart);
        assert_eq!("golang".parse::<ScipLanguage>().unwrap(), ScipLanguage::Go);
        assert_eq!(
            "ts".parse::<ScipLanguage>().unwrap(),
            ScipLanguage::TypeScript
        );
        assert_eq!(
            "JS".parse::<ScipLanguage>().unwrap(),
            ScipLanguage::TypeScript
        );
        assert_eq!(
            "javascript".parse::<ScipLanguage>().unwrap(),
            ScipLanguage::TypeScript
        );
        assert_eq!(
            "type_script".parse::<ScipLanguage>().unwrap(),
            ScipLanguage::TypeScript
        );
        assert_eq!("py".parse::<ScipLanguage>().unwrap(), ScipLanguage::Python);
        assert!("".parse::<ScipLanguage>().is_err());
        assert!("ruby".parse::<ScipLanguage>().is_err());

        let encoded = serde_json::to_string(&ScipLanguage::TypeScript).unwrap();
        let roundtrip: ScipLanguage = serde_json::from_str(&encoded).unwrap();
        assert_eq!(roundtrip, ScipLanguage::TypeScript);
    }

    #[test]
    fn discovers_markers_across_all_languages_depth_2_and_skips_ignored() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        // Depth 0
        fs::write(root.join("Cargo.toml"), "[package]\nname = \"root\"\n").unwrap();
        fs::write(root.join("go.mod"), "module example.com/root\n").unwrap();

        // Depth 1
        fs::create_dir_all(root.join("mobile")).unwrap();
        fs::write(root.join("mobile/pubspec.yaml"), "name: mobile\n").unwrap();
        fs::create_dir_all(root.join("web")).unwrap();
        fs::write(root.join("web/package.json"), "{}\n").unwrap();

        // Depth 2
        fs::create_dir_all(root.join("crates/core")).unwrap();
        fs::write(root.join("crates/core/Cargo.toml"), "[package]\n").unwrap();
        fs::create_dir_all(root.join("apps/portal")).unwrap();
        fs::write(root.join("apps/portal/tsconfig.json"), "{}\n").unwrap();
        fs::create_dir_all(root.join("services/ml")).unwrap();
        fs::write(root.join("services/ml/pyproject.toml"), "[project]\n").unwrap();

        // Depth 3 -> must NOT be scanned
        fs::create_dir_all(root.join("deep/lvl1/lvl2")).unwrap();
        fs::write(root.join("deep/lvl1/lvl2/requirements.txt"), "pytest\n").unwrap();
        fs::write(root.join("deep/lvl1/lvl2/setup.py"), "").unwrap();

        // Skipped directories at depth 0 and depth 1 -> must NOT be scanned
        for skipped in [
            ".git/hooks",
            "target/debug",
            "node_modules/pkg",
            ".lattice/tmp",
            ".dart_tool/build",
            "build/out",
            ".scratch/exp",
            "apps/.git",
        ] {
            let p = root.join(skipped);
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join("Cargo.toml"), "").unwrap();
            fs::write(p.join("pubspec.yaml"), "").unwrap();
            fs::write(p.join("go.mod"), "").unwrap();
            fs::write(p.join("package.json"), "{}").unwrap();
            fs::write(p.join("requirements.txt"), "").unwrap();
        }

        let out_dir = root.join(".lattice");
        let plans = discover_scip_plans(root, &out_dir, &[]);
        let langs: Vec<ScipLanguage> = plans.iter().map(|p| p.language).collect();
        assert_eq!(
            langs,
            vec![
                ScipLanguage::Rust,
                ScipLanguage::Dart,
                ScipLanguage::Go,
                ScipLanguage::TypeScript,
                ScipLanguage::Python,
            ]
        );

        let rust_out = out_dir.join("scip-rust.scip");
        let dart_out = out_dir.join("scip-dart.scip");
        let go_out = out_dir.join("scip-go.scip");
        let ts_out = out_dir.join("scip-typescript.scip");
        let py_out = out_dir.join("scip-python.scip");

        let rust_arg = rust_out.to_string_lossy();
        let dart_arg = dart_out.to_string_lossy();
        let go_arg = go_out.to_string_lossy();
        let ts_arg = ts_out.to_string_lossy();
        let py_arg = py_out.to_string_lossy();

        assert_eq!(plans[0].binary, "rust-analyzer");
        assert_eq!(
            plans[0].detected_markers,
            vec!["Cargo.toml", "crates/core/Cargo.toml"]
        );
        assert_eq!(plans[0].output_path, rust_out);
        assert_eq!(
            plans[0].args,
            vec!["scip", ".", "--output", rust_arg.as_ref()]
        );

        assert_eq!(plans[1].binary, "scip-dart");
        assert_eq!(plans[1].detected_markers, vec!["mobile/pubspec.yaml"]);
        assert_eq!(plans[1].output_path, dart_out);
        assert_eq!(plans[1].args, vec!["--output", dart_arg.as_ref(), "."]);

        assert_eq!(plans[2].binary, "scip-go");
        assert_eq!(plans[2].detected_markers, vec!["go.mod"]);
        assert_eq!(plans[2].output_path, go_out);
        assert_eq!(plans[2].args, vec!["--output", go_arg.as_ref()]);

        assert_eq!(plans[3].binary, "scip-typescript");
        assert_eq!(
            plans[3].detected_markers,
            vec!["apps/portal/tsconfig.json", "web/package.json"]
        );
        assert_eq!(plans[3].output_path, ts_out);
        assert_eq!(plans[3].args, vec!["index", "--output", ts_arg.as_ref()]);

        assert_eq!(plans[4].binary, "scip-python");
        assert_eq!(
            plans[4].detected_markers,
            vec!["services/ml/pyproject.toml"]
        );
        assert_eq!(plans[4].output_path, py_out);
        assert_eq!(
            plans[4].args,
            vec!["index", ".", "--output", py_arg.as_ref()]
        );

        // Filtering preserves canonical language order and deduplicates filters.
        let filter = [
            ScipLanguage::Python,
            ScipLanguage::Rust,
            ScipLanguage::Python,
        ];
        let filtered = discover_scip_plans(root, &out_dir, &filter);
        let filtered_langs: Vec<ScipLanguage> = filtered.iter().map(|p| p.language).collect();
        assert_eq!(
            filtered_langs,
            vec![ScipLanguage::Rust, ScipLanguage::Python]
        );
    }

    #[test]
    fn dry_run_returns_plans_without_writing_files() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("Cargo.toml"), "[package]\n").unwrap();
        fs::write(root.join("pyproject.toml"), "[project]\n").unwrap();

        let out_dir = root.join(".lattice");
        let report = run_scip_indexers(&ScipRunRequest {
            root: root.to_path_buf(),
            out_dir: out_dir.clone(),
            languages: Vec::new(),
            dry_run: true,
            continue_on_error: true,
        })
        .unwrap();

        assert_eq!(report.plans.len(), 2);
        assert!(report.generated_indexes.is_empty());
        assert!(report.merged_index.is_none());
        assert!(report.errors.is_empty());
        assert!(!out_dir.exists());
    }

    #[test]
    fn merge_scip_index_files_merges_valid_and_rejects_empty_or_corrupt() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let out = root.join(".lattice/index.scip");

        assert!(merge_scip_index_files(&[], &out).is_err());

        let p1 = root.join("scip-rust.scip");
        let p2 = root.join("scip-dart.scip");
        fs::write(
            &p1,
            encode_test_scip_index(&[(
                "src/a.rs",
                "rust",
                &[("rust-analyzer cargo demo 0.1.0 a/alpha().", 0, 7, 1)],
            )]),
        )
        .unwrap();
        fs::write(
            &p2,
            encode_test_scip_index(&[(
                "lib/b.dart",
                "dart",
                &[("scip-dart pub demo 0.1.0 b/beta().", 2, 5, 1)],
            )]),
        )
        .unwrap();

        let count = merge_scip_index_files(&[p1.clone(), p2], &out).unwrap();
        assert_eq!(count, 2);
        assert!(out.is_file());

        let decoded = decode_scip_index(&fs::read(&out).unwrap()).unwrap();
        assert_eq!(decoded.documents.len(), 2);
        assert_eq!(decoded.documents[0].relative_path, "src/a.rs");
        assert_eq!(decoded.documents[1].relative_path, "lib/b.dart");

        let corrupt = root.join("corrupt.scip");
        fs::write(&corrupt, [0x12, 0x7f, 0x01]).unwrap();
        let err_out = root.join("should_not_exist/index.scip");
        assert!(merge_scip_index_files(&[p1, corrupt], &err_out).is_err());
        assert!(!err_out.exists());
    }

    #[cfg(unix)]
    fn write_fake_scip_script(script_path: &Path, payload: &[u8]) {
        use std::fmt::Write as _;
        use std::os::unix::fs::PermissionsExt;

        let mut escaped = String::with_capacity(payload.len() * 5);
        for &b in payload {
            let _ = write!(&mut escaped, "\\0{:03o}", b);
        }

        let script = format!(
            "#!/bin/sh\nset -eu\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  case \"$1\" in\n    --output) out=\"$2\"; shift 2 ;;\n    *) shift ;;\n  esac\ndone\n[ -n \"$out\" ] || exit 2\nprintf '%b' '{escaped}' > \"$out\"\n"
        );
        fs::write(script_path, script).unwrap();
        let mut perms = fs::metadata(script_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(script_path, perms).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unix_path_exec_check_and_fake_scip_runner_merge_to_lattice_index() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir().unwrap();
        let root = dir.path();
        let bin_dir = root.join("fake_bin");
        fs::create_dir_all(&bin_dir).unwrap();

        let non_exec = bin_dir.join("not-exec");
        fs::write(&non_exec, "#!/bin/sh\n").unwrap();
        let mut p = fs::metadata(&non_exec).unwrap().permissions();
        p.set_mode(0o644);
        fs::set_permissions(&non_exec, p).unwrap();
        assert!(!find_executable_in_path_var(
            "not-exec",
            bin_dir.as_os_str()
        ));

        let rust_bin = bin_dir.join("fake-rust-analyzer");
        let go_bin = bin_dir.join("fake-scip-go");

        let rust_bytes = encode_test_scip_index(&[(
            "src/lib.rs",
            "rust",
            &[("rust-analyzer cargo demo 0.1.0 lib/run().", 0, 7, 1)],
        )]);
        let go_bytes = encode_test_scip_index(&[(
            "cmd/main.go",
            "go",
            &[("scip-go gomod demo v1 cmd/main().", 4, 5, 1)],
        )]);

        write_fake_scip_script(&rust_bin, &rust_bytes);
        write_fake_scip_script(&go_bin, &go_bytes);
        assert!(find_executable_in_path_var(
            "fake-rust-analyzer",
            bin_dir.as_os_str()
        ));

        let out_dir = root.join(".lattice");
        let rust_out = out_dir.join("scip-rust.scip");
        let dart_out = out_dir.join("scip-dart.scip");
        let go_out = out_dir.join("scip-go.scip");

        let plans = vec![
            ScipIndexerPlan {
                language: ScipLanguage::Go,
                binary: go_bin.display().to_string(),
                args: vec!["--output".into(), go_out.display().to_string()],
                install_hint: "go install".into(),
                detected_markers: vec!["go.mod".into()],
                available: true,
                output_path: go_out.clone(),
            },
            ScipIndexerPlan {
                language: ScipLanguage::Dart,
                binary: "missing-scip-dart".into(),
                args: vec![
                    "--output".into(),
                    dart_out.display().to_string(),
                    ".".into(),
                ],
                install_hint: "dart pub global activate scip_dart".into(),
                detected_markers: vec!["pubspec.yaml".into()],
                available: false,
                output_path: dart_out,
            },
            ScipIndexerPlan {
                language: ScipLanguage::Rust,
                binary: rust_bin.display().to_string(),
                args: vec![
                    "scip".into(),
                    ".".into(),
                    "--output".into(),
                    rust_out.display().to_string(),
                ],
                install_hint: "rustup component add rust-analyzer".into(),
                detected_markers: vec!["Cargo.toml".into()],
                available: true,
                output_path: rust_out.clone(),
            },
        ];

        let report = run_plans_with_dir(root, &out_dir, plans, false, true).unwrap();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.skipped_missing.len(), 1);
        assert_eq!(report.skipped_missing[0].language, ScipLanguage::Dart);
        assert_eq!(report.generated_indexes, vec![rust_out, go_out]);

        let expected_merged = out_dir.join("index.scip");
        assert_eq!(report.merged_index.as_ref(), Some(&expected_merged));
        assert!(expected_merged.is_file());

        let decoded = decode_scip_index(&fs::read(&expected_merged).unwrap()).unwrap();
        assert_eq!(decoded.documents.len(), 2);
        assert_eq!(decoded.documents[0].relative_path, "src/lib.rs");
        assert_eq!(decoded.documents[1].relative_path, "cmd/main.go");
    }

    #[cfg(unix)]
    #[test]
    fn run_plans_handles_failures_according_to_continue_on_error() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir().unwrap();
        let root = dir.path();
        let out_dir = root.join(".lattice");

        let failing_bin = root.join("fail-indexer");
        fs::write(&failing_bin, "#!/bin/sh\necho 'indexer boom' >&2\nexit 1\n").unwrap();
        let mut perms = fs::metadata(&failing_bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&failing_bin, perms).unwrap();

        let noop_bin = root.join("noop-indexer");
        fs::write(&noop_bin, "#!/bin/sh\nexit 0\n").unwrap();
        let mut perms2 = fs::metadata(&noop_bin).unwrap().permissions();
        perms2.set_mode(0o755);
        fs::set_permissions(&noop_bin, perms2).unwrap();

        let ok_bin = root.join("ok-indexer");
        let ok_bytes = encode_test_scip_index(&[(
            "src/ok.go",
            "go",
            &[("scip-go gomod demo v1 ok/run().", 0, 5, 1)],
        )]);
        write_fake_scip_script(&ok_bin, &ok_bytes);

        let rust_out = out_dir.join("scip-rust.scip");
        let dart_out = out_dir.join("scip-dart.scip");
        let go_out = out_dir.join("scip-go.scip");
        let plans = vec![
            ScipIndexerPlan {
                language: ScipLanguage::Rust,
                binary: failing_bin.display().to_string(),
                args: vec!["--output".into(), rust_out.display().to_string()],
                install_hint: "rustup".into(),
                detected_markers: vec!["Cargo.toml".into()],
                available: true,
                output_path: rust_out,
            },
            ScipIndexerPlan {
                language: ScipLanguage::Dart,
                binary: noop_bin.display().to_string(),
                args: vec![],
                install_hint: "dart".into(),
                detected_markers: vec!["pubspec.yaml".into()],
                available: true,
                output_path: dart_out,
            },
            ScipIndexerPlan {
                language: ScipLanguage::Go,
                binary: ok_bin.display().to_string(),
                args: vec!["--output".into(), go_out.display().to_string()],
                install_hint: "go".into(),
                detected_markers: vec!["go.mod".into()],
                available: true,
                output_path: go_out.clone(),
            },
        ];

        let report = run_plans_with_dir(root, &out_dir, plans.clone(), false, true).unwrap();
        assert_eq!(report.errors.len(), 2);
        assert!(report.errors[0].contains("indexer boom"));
        assert!(report.errors[1].contains("completed without producing"));
        assert_eq!(report.generated_indexes, vec![go_out]);
        assert_eq!(report.merged_index, Some(out_dir.join("index.scip")));

        let err = run_plans_with_dir(root, &out_dir, plans, false, false).unwrap_err();
        assert!(format!("{err:#}").contains("indexer boom"));
    }

    #[cfg(unix)]
    #[test]
    fn merge_scip_index_files_rejects_symlink_output_and_inputs_without_modifying_canary() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let repo = dir.path().join("repo");
        let outside = dir.path().join("outside");
        fs::create_dir_all(repo.join(".lattice")).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let canary = outside.join("canary.txt");
        fs::write(&canary, "ORIGINAL_CANARY_CONTENT").unwrap();

        let valid_input = repo.join(".lattice/scip-go.scip");
        let go_bytes = encode_test_scip_index(&[(
            "main.go",
            "go",
            &[("scip-go gomod demo v1 main/main().", 0, 5, 1)],
        )]);
        fs::write(&valid_input, &go_bytes).unwrap();

        // 1. Symlinked merged_out target must fail closed and leave canary untouched.
        let linked_merged = repo.join(".lattice/index.scip");
        symlink(&canary, &linked_merged).unwrap();
        let err = merge_scip_index_files(&[valid_input.clone()], &linked_merged).unwrap_err();
        assert!(
            format!("{err:#}").contains("symlink"),
            "unexpected error: {err:#}"
        );
        assert_eq!(
            fs::read_to_string(&canary).unwrap(),
            "ORIGINAL_CANARY_CONTENT"
        );

        // 2. Symlinked input file must be rejected.
        let outside_scip = outside.join("external.scip");
        fs::write(&outside_scip, &go_bytes).unwrap();
        let linked_input = repo.join(".lattice/scip-linked.scip");
        symlink(&outside_scip, &linked_input).unwrap();
        let regular_merged = repo.join(".lattice/regular-index.scip");
        let err = merge_scip_index_files(&[linked_input], &regular_merged).unwrap_err();
        assert!(
            format!("{err:#}").contains("symlink"),
            "unexpected error: {err:#}"
        );
        assert!(!regular_merged.exists());

        // 3. Regular file merge and overwrite continue to succeed.
        assert_eq!(
            merge_scip_index_files(&[valid_input.clone()], &regular_merged).unwrap(),
            1
        );
        assert_eq!(
            merge_scip_index_files(&[valid_input], &regular_merged).unwrap(),
            1
        );
    }

    #[cfg(unix)]
    #[test]
    fn run_plans_rejects_symlinked_out_dir_and_plan_output_path() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let repo = dir.path().join("repo");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let go_bin = dir.path().join("fake-scip-go");
        let rust_bin = dir.path().join("fake-rust-analyzer");
        let go_bytes = encode_test_scip_index(&[(
            "cmd/main.go",
            "go",
            &[("scip-go gomod demo v1 cmd/main().", 0, 5, 1)],
        )]);
        let rust_bytes = encode_test_scip_index(&[(
            "src/lib.rs",
            "rust",
            &[("rust-analyzer cargo demo 0.1.0 lib/run().", 0, 7, 1)],
        )]);
        write_fake_scip_script(&go_bin, &go_bytes);
        write_fake_scip_script(&rust_bin, &rust_bytes);

        // 1. Symlinked out_dir (.lattice -> outside) must be rejected before running plans.
        let linked_out_dir = repo.join(".lattice");
        symlink(&outside, &linked_out_dir).unwrap();
        let go_out = linked_out_dir.join("scip-go.scip");
        let linked_dir_plan = vec![ScipIndexerPlan {
            language: ScipLanguage::Go,
            binary: go_bin.display().to_string(),
            args: vec!["--output".into(), go_out.display().to_string()],
            install_hint: "go".into(),
            detected_markers: vec!["go.mod".into()],
            available: true,
            output_path: go_out,
        }];
        let err =
            run_plans_with_dir(&repo, &linked_out_dir, linked_dir_plan, false, true).unwrap_err();
        assert!(
            format!("{err:#}").contains("symlink"),
            "unexpected error: {err:#}"
        );
        assert!(!outside.join("scip-go.scip").exists());
        assert!(!outside.join("index.scip").exists());

        // 2. Nested out_dir under a symlinked directory (.lattice/sub where outside/sub exists)
        //    must also be rejected.
        fs::create_dir_all(outside.join("sub")).unwrap();
        let nested_linked_out = linked_out_dir.join("sub");
        let err = run_plans_with_dir(&repo, &nested_linked_out, vec![], false, true).unwrap_err();
        assert!(
            format!("{err:#}").contains("symlink"),
            "unexpected error: {err:#}"
        );

        // 3. Symlinked per-language plan.output_path must be rejected without modifying canary.
        fs::remove_file(&linked_out_dir).unwrap();
        fs::create_dir_all(&linked_out_dir).unwrap();

        let canary = outside.join("canary.txt");
        fs::write(&canary, "ORIGINAL_CANARY_CONTENT").unwrap();

        let linked_go_out = linked_out_dir.join("scip-go.scip");
        symlink(&canary, &linked_go_out).unwrap();
        let regular_rust_out = linked_out_dir.join("scip-rust.scip");

        let plans = vec![
            ScipIndexerPlan {
                language: ScipLanguage::Rust,
                binary: rust_bin.display().to_string(),
                args: vec!["--output".into(), regular_rust_out.display().to_string()],
                install_hint: "rustup".into(),
                detected_markers: vec!["Cargo.toml".into()],
                available: true,
                output_path: regular_rust_out.clone(),
            },
            ScipIndexerPlan {
                language: ScipLanguage::Go,
                binary: go_bin.display().to_string(),
                args: vec!["--output".into(), linked_go_out.display().to_string()],
                install_hint: "go".into(),
                detected_markers: vec!["go.mod".into()],
                available: true,
                output_path: linked_go_out.clone(),
            },
        ];

        // With continue_on_error: true, symlink error is recorded cleanly and other plans succeed.
        let report =
            run_plans_with_dir(&repo, &linked_out_dir, plans.clone(), false, true).unwrap();
        assert_eq!(report.errors.len(), 1);
        assert!(
            report.errors[0].contains("symlink"),
            "unexpected error: {:?}",
            report.errors
        );
        assert_eq!(report.generated_indexes, vec![regular_rust_out]);
        assert_eq!(report.merged_index, Some(linked_out_dir.join("index.scip")));
        assert_eq!(
            fs::read_to_string(&canary).unwrap(),
            "ORIGINAL_CANARY_CONTENT"
        );

        // With continue_on_error: false, symlinked plan.output_path fails immediately.
        let err = run_plans_with_dir(&repo, &linked_out_dir, plans, false, false).unwrap_err();
        assert!(
            format!("{err:#}").contains("symlink"),
            "unexpected error: {err:#}"
        );
        assert_eq!(
            fs::read_to_string(&canary).unwrap(),
            "ORIGINAL_CANARY_CONTENT"
        );

        // 4. validate_scip_file rejects symlinks directly.
        let err = validate_scip_file(&linked_go_out).unwrap_err();
        assert!(
            format!("{err:#}").contains("symlink"),
            "unexpected error: {err:#}"
        );
    }
}
