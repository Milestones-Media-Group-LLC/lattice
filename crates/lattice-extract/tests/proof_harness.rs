//! Executable 5-Obligation Proof Harness (Rosetta L1-L3, Self-Differential Oracle,
//! Metamorphic String/Comment Immunity, and Adversarial Totality/Determinism Laws).
#![cfg(all(
    feature = "fallback-generic",
    feature = "lang-rust",
    feature = "lang-go",
    feature = "lang-python",
    feature = "lang-js-ts",
    feature = "lang-dart"
))]

use lattice_core::{
    sha256_hex, AdapterCapability, AdapterRuntime, Confidence, EdgeKind, FileAnalysis,
    FileExtractor, FileInput, NodeKind, FALLBACK_CONFIDENCE_CAP,
};
use lattice_extract::{ExtractorRegistry, GenericFallbackStrategy, SpineAdapter};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rosetta")
}

fn analyze_path(reg: &ExtractorRegistry, rel: &str, src: &str) -> FileAnalysis {
    let bytes = src.as_bytes();
    let hash = sha256_hex(bytes);
    let input = FileInput {
        rel_path: rel,
        content_hash: &hash,
        bytes,
    };
    reg.analyze_file(
        &input,
        &[AdapterCapability::Graph, AdapterCapability::Complexity],
    )
    .expect("analyze_file error")
    .unwrap_or_else(|| panic!("no extractor matched {rel}"))
}

fn assert_common_laws(rel: &str, analysis: &FileAnalysis) {
    let cx = analysis.complexity.as_ref().expect("complexity missing");
    assert_eq!(
        cx.code_lines + cx.blank_lines + cx.comment_lines,
        cx.total_lines,
        "{rel}: line-accounting conservation violated ({}+{}+{} != {})",
        cx.code_lines,
        cx.blank_lines,
        cx.comment_lines,
        cx.total_lines
    );
    assert!(!cx.has_syntax_errors, "{rel}: unexpected syntax_errors");
    if analysis.mode == AdapterRuntime::GenericFallback {
        assert!(
            !analysis.unknown_edges.is_empty(),
            "{rel}: GenericFallback must emit UnknownEdgeMarker"
        );
        for e in &analysis.extraction.edges {
            assert_ne!(
                e.confidence,
                Confidence::Extracted,
                "{rel}: Tier 3 claimed Extracted"
            );
            assert!(
                e.confidence_score <= FALLBACK_CONFIDENCE_CAP + 1e-5,
                "{rel}: Tier 3 exceeded confidence cap"
            );
        }
    }
}

fn sym_names(analysis: &FileAnalysis, kind: Option<NodeKind>) -> BTreeSet<String> {
    analysis
        .extraction
        .nodes
        .iter()
        .filter(|n| !matches!(n.kind, NodeKind::File | NodeKind::Document))
        .filter(|n| kind.map_or(true, |k| n.kind == k))
        .map(|n| n.label.clone())
        .collect()
}

fn call_targets(analysis: &FileAnalysis) -> BTreeSet<String> {
    analysis
        .extraction
        .pending_refs
        .iter()
        .filter(|r| r.relation == EdgeKind::Calls)
        .map(|r| r.target_name.clone())
        .collect()
}

struct L1Expect {
    rel: &'static str,
    lang: &'static str,
    expect_imports: bool,
    expect_catch: bool,
    expect_calls: bool,
}

const L1_CASES: &[L1Expect] = &[
    L1Expect {
        rel: "rust/order_ledger.rs",
        lang: "rust",
        expect_imports: true,
        expect_catch: false,
        expect_calls: true,
    },
    L1Expect {
        rel: "go/order_ledger.go",
        lang: "go",
        expect_imports: true,
        expect_catch: false,
        expect_calls: true,
    },
    L1Expect {
        rel: "python/order_ledger.py",
        lang: "python",
        expect_imports: true,
        expect_catch: true,
        expect_calls: true,
    },
    L1Expect {
        rel: "ts/order_ledger.ts",
        lang: "typescript",
        expect_imports: false,
        expect_catch: true,
        expect_calls: true,
    },
    L1Expect {
        rel: "dart/order_ledger.dart",
        lang: "dart",
        expect_imports: false,
        expect_catch: true,
        expect_calls: true,
    },
    L1Expect {
        rel: "cpp/order_ledger.cpp",
        lang: "cpp",
        expect_imports: true,
        expect_catch: true,
        expect_calls: true,
    },
    L1Expect {
        rel: "c/order_ledger.c",
        lang: "c",
        expect_imports: true,
        expect_catch: false,
        expect_calls: true,
    },
    L1Expect {
        rel: "java/OrderLedger.java",
        lang: "java",
        expect_imports: true,
        expect_catch: true,
        expect_calls: true,
    },
    L1Expect {
        rel: "kotlin/order_ledger.kt",
        lang: "kotlin",
        expect_imports: true,
        expect_catch: true,
        expect_calls: true,
    },
    L1Expect {
        rel: "swift/order_ledger.swift",
        lang: "swift",
        expect_imports: true,
        expect_catch: true,
        expect_calls: true,
    },
    L1Expect {
        rel: "ruby/order_ledger.rb",
        lang: "ruby",
        expect_imports: true,
        expect_catch: true,
        expect_calls: true,
    },
    L1Expect {
        rel: "csharp/OrderLedger.cs",
        lang: "csharp",
        expect_imports: true,
        expect_catch: true,
        expect_calls: true,
    },
    L1Expect {
        rel: "zig/order_ledger.zig",
        lang: "zig",
        expect_imports: false,
        expect_catch: false,
        expect_calls: true,
    },
    L1Expect {
        rel: "php/OrderLedger.php",
        lang: "php",
        expect_imports: true,
        expect_catch: true,
        expect_calls: true,
    },
    L1Expect {
        rel: "shell/order_ledger.sh",
        lang: "shell",
        expect_imports: true,
        expect_catch: false,
        expect_calls: true,
    },
];

#[test]
fn proof_l1_rosetta_all_15_languages() {
    let reg = ExtractorRegistry::default_builtin();
    let root = fixtures_dir().join("l1");
    let mut failures = Vec::new();
    for case in L1_CASES {
        let src = fs::read_to_string(root.join(case.rel)).expect("read l1 fixture");
        let a = analyze_path(&reg, case.rel, &src);
        assert_common_laws(case.rel, &a);
        let cx = a.complexity.as_ref().unwrap();
        let max_p = cx.callables.iter().map(|c| c.params).max().unwrap_or(0);
        let calls = call_targets(&a);
        if a.extraction.language != case.lang {
            failures.push(format!(
                "{}: lang={} != {}",
                case.rel, a.extraction.language, case.lang
            ));
        }
        if cx.callables.len() < 5 {
            failures.push(format!(
                "{}: callables={} < 5",
                case.rel,
                cx.callables.len()
            ));
        }
        if max_p != 6 {
            failures.push(format!("{}: max_params={} != 6", case.rel, max_p));
        }
        if cx.banner_comment_lines.is_empty() {
            failures.push(format!("{}: missed BRB-007 banner", case.rel));
        }
        if case.expect_imports && cx.imports_count == 0 {
            failures.push(format!("{}: missed imports (imports_count=0)", case.rel));
        }
        if case.expect_catch && cx.empty_catch_lines.is_empty() {
            failures.push(format!("{}: missed BRB-010 empty catch", case.rel));
        }
        if case.expect_calls && calls.is_empty() {
            failures.push(format!("{}: emitted 0 call edges", case.rel));
        }
    }
    assert!(
        failures.is_empty(),
        "L1 Rosetta proof failed ({} defects):\n  - {}",
        failures.len(),
        failures.join("\n  - ")
    );
}

#[test]
fn proof_l2_syntactic_stressors() {
    let reg = ExtractorRegistry::default_builtin();
    let root = fixtures_dir().join("l2");
    let cases = [
        ("java/StressLedger.java", 2u32, true),
        ("cpp/stress_ledger.cpp", 3u32, true),
        ("kotlin/stress_ledger.kt", 1u32, true),
        ("ruby/stress_ledger.rb", 1u32, false),
    ];
    let mut failures = Vec::new();
    for (rel, min_imports, has_generic_fn) in cases {
        let src = fs::read_to_string(root.join(rel)).expect("read l2 fixture");
        let a = analyze_path(&reg, rel, &src);
        assert_common_laws(rel, &a);
        let cx = a.complexity.as_ref().unwrap();
        let names = sym_names(&a, None);
        let calls = call_targets(&a);

        if names
            .iter()
            .any(|n| n.to_ascii_lowercase().contains("phantom"))
        {
            failures.push(format!(
                "{rel}: string trap leaked phantom declaration: {names:?}"
            ));
        }
        if calls
            .iter()
            .any(|c| c.to_ascii_lowercase().contains("phantom"))
        {
            failures.push(format!("{rel}: string trap leaked phantom call: {calls:?}"));
        }
        if !cx.banner_comment_lines.is_empty() {
            failures.push(format!(
                "{rel}: string trap leaked fake banner: {:?}",
                cx.banner_comment_lines
            ));
        }
        if cx.imports_count < min_imports {
            failures.push(format!(
                "{rel}: imports_count={} < {min_imports}",
                cx.imports_count
            ));
        }
        let max_p = cx.callables.iter().map(|c| c.params).max().unwrap_or(0);
        if max_p != 6 {
            failures.push(format!(
                "{rel}: multiline signature max_params={max_p} != 6"
            ));
        }
        if has_generic_fn {
            let generic_ok = cx.callables.iter().any(|c| c.params == 2);
            if !generic_ok {
                let ps: Vec<u32> = cx.callables.iter().map(|c| c.params).collect();
                failures.push(format!(
                    "{rel}: generic-param fn not counted as 2 params (got {ps:?})"
                ));
            }
        }
        if cx.empty_catch_lines.len() != 1 {
            failures.push(format!(
                "{rel}: expected exactly 1 multiline empty catch (ignoring string trap), got {:?}",
                cx.empty_catch_lines
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "L2 Syntactic Stressors proof failed ({} defects):\n  - {}",
        failures.len(),
        failures.join("\n  - ")
    );
}

#[test]
fn proof_metamorphic_string_and_comment_immunity() {
    let reg = ExtractorRegistry::default_builtin();
    let base = "import java.util.List;\npublic class Clean {\n    public int add(int a, int b) {\n        return a + b;\n    }\n}\n";
    let poisoned = "import java.util.List;\npublic class Clean {\n    /* public void ghost(int a, int b, int c, int d, int e, int f) { ghostCall(); } */\n    public int add(int a, int b) {\n        String s = \"public void phantom(int a, int b, int c, int d, int e, int f) { phantomCall(); } catch (Exception e) {}\";\n        return a + b;\n    }\n}\n";
    let a0 = analyze_path(&reg, "Clean.java", base);
    let a1 = analyze_path(&reg, "Clean.java", poisoned);
    assert_eq!(
        sym_names(&a0, None),
        sym_names(&a1, None),
        "metamorphic decls drifted"
    );
    assert_eq!(
        call_targets(&a0),
        call_targets(&a1),
        "metamorphic calls drifted"
    );
    let c0 = a0.complexity.as_ref().unwrap();
    let c1 = a1.complexity.as_ref().unwrap();
    assert_eq!(
        c0.callables.iter().map(|c| c.params).max(),
        c1.callables.iter().map(|c| c.params).max(),
        "metamorphic max_params drifted"
    );
    assert_eq!(
        c0.empty_catch_lines, c1.empty_catch_lines,
        "metamorphic empty catches drifted"
    );
}

#[test]
fn proof_adversarial_totality_and_determinism() {
    let fallback = SpineAdapter::new(GenericFallbackStrategy::catch_all());
    let deep_braces = "{".repeat(10_000) + &"}".repeat(10_000);
    let big_line = format!(
        "fn big({}) {{ {} }}",
        "a, ".repeat(500),
        "x(); ".repeat(2000)
    );
    let valid_samples: [(&str, &[u8]); 3] = [
        ("empty.kt", b""),
        ("deep.java", deep_braces.as_bytes()),
        ("bigline.swift", big_line.as_bytes()),
    ];
    let t0 = Instant::now();
    for (path, bytes) in valid_samples {
        let hash = sha256_hex(bytes);
        let input = FileInput {
            rel_path: path,
            content_hash: &hash,
            bytes,
        };
        let r1 = fallback
            .analyze(
                &input,
                &[AdapterCapability::Graph, AdapterCapability::Complexity],
            )
            .expect("totality: valid UTF-8 text must not error");
        let r2 = fallback
            .analyze(
                &input,
                &[AdapterCapability::Graph, AdapterCapability::Complexity],
            )
            .expect("determinism second run");
        assert_eq!(
            serde_json::to_string(&r1).unwrap(),
            serde_json::to_string(&r2).unwrap(),
            "{path}: non-deterministic output"
        );
        assert_common_laws(path, &r1);
    }
    for (path, bytes) in [
        ("nulls.cpp", b"int f() {\0\0 return 1; }\n".as_slice()),
        ("badutf8.rb", b"def foo(a)\n  \xff\xfe\nend\n".as_slice()),
    ] {
        let hash = sha256_hex(bytes);
        let input = FileInput {
            rel_path: path,
            content_hash: &hash,
            bytes,
        };
        assert!(
            fallback
                .analyze(
                    &input,
                    &[AdapterCapability::Graph, AdapterCapability::Complexity]
                )
                .is_err(),
            "{path}: binary/non-UTF-8 input must fail closed cleanly"
        );
    }
    assert!(
        t0.elapsed().as_millis() < 2000,
        "adversarial suite too slow: {:?}",
        t0.elapsed()
    );
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read_dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

#[test]
fn proof_self_differential_oracle_on_real_rust_files() {
    let reg = ExtractorRegistry::default_builtin();
    let fallback = SpineAdapter::new(GenericFallbackStrategy::catch_all());
    let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    collect_rs_files(&ws.join("lattice-core/src"), &mut files);
    collect_rs_files(&ws.join("lattice-extract/src"), &mut files);
    files.sort();
    assert!(files.len() >= 15, "expected real workspace .rs files");

    let (mut tp, mut fp, mut fn_cnt) = (0usize, 0usize, 0usize);
    let (mut brb4_agree, mut total_files, mut total_bytes) = (0usize, 0usize, 0usize);
    let t0 = Instant::now();
    for path in &files {
        let src = fs::read_to_string(path).expect("read rs");
        let rel = path.file_name().unwrap().to_str().unwrap();
        let bytes = src.as_bytes();
        let hash = sha256_hex(bytes);
        let input = FileInput {
            rel_path: rel,
            content_hash: &hash,
            bytes,
        };
        let oracle = reg
            .analyze_file(
                &input,
                &[AdapterCapability::Graph, AdapterCapability::Complexity],
            )
            .unwrap()
            .unwrap();
        let tier3 = fallback
            .analyze(
                &input,
                &[AdapterCapability::Graph, AdapterCapability::Complexity],
            )
            .unwrap();
        assert_common_laws(rel, &tier3);

        let o_syms = sym_names(&oracle, None);
        let t_syms = sym_names(&tier3, None);
        tp += o_syms.intersection(&t_syms).count();
        fp += t_syms.difference(&o_syms).count();
        fn_cnt += o_syms.difference(&t_syms).count();

        let o_b4 = oracle
            .complexity
            .as_ref()
            .unwrap()
            .callables
            .iter()
            .any(|c| c.params > 5);
        let t_b4 = tier3
            .complexity
            .as_ref()
            .unwrap()
            .callables
            .iter()
            .any(|c| c.params > 5);
        if o_b4 == t_b4 {
            brb4_agree += 1;
        }
        total_files += 1;
        total_bytes += bytes.len();
    }
    let secs = t0.elapsed().as_secs_f64().max(1e-6);
    let prec = tp as f64 / (tp + fp).max(1) as f64;
    let rec = tp as f64 / (tp + fn_cnt).max(1) as f64;
    let f1 = if prec + rec > 0.0 {
        2.0 * prec * rec / (prec + rec)
    } else {
        0.0
    };
    let b4_rate = brb4_agree as f64 / total_files.max(1) as f64;
    let mib_s = (total_bytes as f64 / (1024.0 * 1024.0)) / secs;
    let baseline: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/proof-baseline.json"),
        )
        .expect("read proof-baseline.json"),
    )
    .expect("parse proof-baseline.json");
    let floors = &baseline["floors"];
    let min_p = floors["self_diff_decl_precision"].as_f64().unwrap();
    let min_r = floors["self_diff_decl_recall"].as_f64().unwrap();
    let min_f1 = floors["self_diff_decl_f1"].as_f64().unwrap();
    let min_b4 = floors["self_diff_brb4_agreement"].as_f64().unwrap();

    eprintln!(
        "SELF_DIFF_ORACLE: files={total_files} bytes={total_bytes} decl_P={prec:.3} decl_R={rec:.3} decl_F1={f1:.3} brb4_agree={b4_rate:.3} throughput={mib_s:.1}MiB/s"
    );
    assert!(
        prec >= min_p,
        "Self-Diff decl_P={prec:.3} < ratchet {min_p:.3}"
    );
    assert!(
        rec >= min_r,
        "Self-Diff decl_R={rec:.3} < ratchet {min_r:.3}"
    );
    assert!(
        f1 >= min_f1,
        "Self-Diff decl_F1={f1:.3} < ratchet {min_f1:.3}"
    );
    assert!(
        b4_rate >= min_b4,
        "Self-Diff BRB-004={b4_rate:.3} < ratchet {min_b4:.3}"
    );
}
