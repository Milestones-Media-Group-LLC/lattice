//! Process-spawning policy check: only feature-gated modules may reference `std::process`.
//!
//! Library consumers build with `--no-default-features --features lang-*,docs-md`; neither
//! `corpus-git` nor `plugin-subprocess` is enabled there, so no process-spawning code is
//! compiled. This test scans the crate sources so a new ungated `Command` use fails CI in
//! every feature configuration.
use std::fs;
use std::path::{Path, PathBuf};

const GATED: &[(&str, &str)] = &[
    ("src/extractors/git.rs", "corpus-git"),
    ("src/extractors/subprocess.rs", "plugin-subprocess"),
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn process_spawning_is_confined_to_feature_gated_modules() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    let mut offenders = Vec::new();
    for file in files {
        let rel = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let text = fs::read_to_string(&file).unwrap();
        let spawns = text.contains("std::process")
            || text.contains("process::Command")
            || text.contains("Command::new");
        if spawns && !GATED.iter().any(|(path, _)| *path == rel) {
            offenders.push(rel);
        }
    }
    assert!(
        offenders.is_empty(),
        "ungated process spawning in {offenders:?}"
    );

    let mods = fs::read_to_string(root.join("src/extractors/mod.rs"))
        .unwrap()
        .replace("\r\n", "\n");
    for (path, feature) in GATED {
        let module = Path::new(path).file_stem().unwrap().to_string_lossy();
        let gate = format!("#[cfg(feature = \"{feature}\")]\npub mod {module};");
        assert!(mods.contains(&gate), "{path} must be gated by `{feature}`");
    }
}

#[cfg(not(any(feature = "corpus-git", feature = "plugin-subprocess")))]
#[test]
fn library_profile_compiles_without_process_modules() {
    // Compile-time evidence: in this configuration the gated modules do not exist.
    let registry = lattice_extract::ExtractorRegistry::default_builtin();
    let ids: Vec<String> = registry
        .descriptors()
        .into_iter()
        .map(|d| d.id.to_string())
        .collect();
    assert!(ids
        .iter()
        .all(|id| !id.contains("git") && !id.contains("subprocess")));
}
