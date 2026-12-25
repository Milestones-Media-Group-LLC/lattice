//! Obligation 1 Proof Suite: Multi-Vector Ridge Matrix Separability, Extensionless L1
//! Confusion Matrix, L3 Adversarial Confusable Disambiguation, Honest Abstention, and
//! Runtime Plugin Fingerprint Registration.

use lattice_core::{
    LanguageFingerprint, RidgeFeature, RidgeKind, RidgeVector, LANGUAGE_FINGERPRINT_SCHEMA_VERSION,
};
use lattice_extract::RidgeIdentifier;
use std::fs;
use std::path::PathBuf;

fn rosetta_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rosetta")
}

#[test]
fn proof_pairwise_ridge_separability_all_languages() {
    let id = RidgeIdentifier::builtin();
    let seps = id.pairwise_separations();
    assert!(
        seps.len() >= 100,
        "expected >= 100 language pairs, got {}",
        seps.len()
    );
    let weak: Vec<_> = seps
        .iter()
        .filter(|s| s.separating_ridges < 2)
        .map(|s| format!("{} vs {} (sep={})", s.lang_a, s.lang_b, s.separating_ridges))
        .collect();
    assert!(
        weak.is_empty(),
        "language pairs with <2 separating ridges:\n  - {}",
        weak.join("\n  - ")
    );
}

#[test]
fn proof_l1_rosetta_named_and_extensionless_signal_fusion() {
    let id = RidgeIdentifier::builtin();
    let root = rosetta_dir().join("l1");
    let cases = [
        ("rust/order_ledger.rs", "rust"),
        ("go/order_ledger.go", "go"),
        ("python/order_ledger.py", "python"),
        ("ts/order_ledger.ts", "typescript"),
        ("dart/order_ledger.dart", "dart"),
        ("cpp/order_ledger.cpp", "cpp"),
        ("c/order_ledger.c", "c"),
        ("java/OrderLedger.java", "java"),
        ("kotlin/order_ledger.kt", "kotlin"),
        ("swift/order_ledger.swift", "swift"),
        ("ruby/order_ledger.rb", "ruby"),
        ("csharp/OrderLedger.cs", "csharp"),
        ("zig/order_ledger.zig", "zig"),
        ("php/OrderLedger.php", "php"),
        ("shell/order_ledger.sh", "shell"),
    ];

    let mut named_ok = 0usize;
    let mut noext_ok = 0usize;
    let mut mismatches = Vec::new();
    for (rel, expected) in cases {
        let src = fs::read_to_string(root.join(rel)).expect("read l1");
        let r_named = id.identify(Some(rel), &src);
        if r_named.language == expected && !r_named.abstained {
            named_ok += 1;
        } else {
            mismatches.push(format!(
                "NAMED {rel}: expected={expected}, got={} (abstained={}, bel={:.2}, k={:.2}, margin={:.2}, q={}/{}, runner_up={})",
                r_named.language, r_named.abstained, r_named.belief, r_named.conflict_k,
                r_named.margin, r_named.quorum_count, r_named.active_ridges, r_named.runner_up_language
            ));
        }

        let r_noext = id.identify(None, &src);
        if r_noext.language == expected && !r_noext.abstained {
            noext_ok += 1;
        } else {
            mismatches.push(format!(
                "NOEXT {rel}: expected={expected}, got={} (abstained={}, bel={:.2}, k={:.2}, margin={:.2}, q={}/{}, runner_up={})",
                r_noext.language, r_noext.abstained, r_noext.belief, r_noext.conflict_k,
                r_noext.margin, r_noext.quorum_count, r_noext.active_ridges, r_noext.runner_up_language
            ));
        }
    }
    eprintln!(
        "SIGNAL_FUSION_L1: named={named_ok}/{} extensionless={noext_ok}/{}",
        cases.len(),
        cases.len()
    );
    assert!(
        mismatches.is_empty(),
        "Signal fusion L1 mismatches:\n  - {}",
        mismatches.join("\n  - ")
    );
}

#[test]
fn proof_l3_confusables_disambiguation_and_honest_abstention() {
    let id = RidgeIdentifier::builtin();
    let root = rosetta_dir().join("l3");

    let named_cases = [
        ("java_ternary_noext", None, "java"),
        ("cpp_header.h", Some("cpp_header.h"), "cpp"),
        ("c_header.h", Some("c_header.h"), "c"),
        ("qt_linguist.ts", Some("qt_linguist.ts"), "xml"),
        ("shebang_py", Some("shebang_py"), "python"),
        ("shebang_rb", Some("shebang_rb"), "ruby"),
        ("shebang_sh", Some("shebang_sh"), "shell"),
    ];
    let mut errs = Vec::new();
    for (file, path_hint, expected) in named_cases {
        let src = fs::read_to_string(root.join(file)).expect("read l3");
        let res = id.identify(path_hint, &src);
        if res.language != expected || res.abstained {
            errs.push(format!(
                "{file}: expected={expected}, got={} (abstained={}, bel={:.2}, k={:.2}, margin={:.2}, q={}/{}, runner_up={})",
                res.language, res.abstained, res.belief, res.conflict_k,
                res.margin, res.quorum_count, res.active_ridges, res.runner_up_language
            ));
        }
    }

    let stub = fs::read_to_string(root.join("stub_ambiguous")).expect("read stub");
    let stub_res = id.identify(None, &stub);
    if !stub_res.abstained || stub_res.language != "generic" {
        errs.push(format!(
            "stub_ambiguous: must abstain to generic, got {} (abstained={}, bel={:.2})",
            stub_res.language, stub_res.abstained, stub_res.belief
        ));
    }

    assert!(
        errs.is_empty(),
        "L3 Confusable Signal Fusion failed:\n  - {}",
        errs.join("\n  - ")
    );
}

#[test]
fn proof_runtime_plugin_fingerprint_registration() {
    let mut id = RidgeIdentifier::builtin();
    id.register_fingerprint(LanguageFingerprint {
        schema_version: LANGUAGE_FINGERPRINT_SCHEMA_VERSION,
        language: "elixir".into(),
        extensions: vec!["ex".into(), "exs".into()],
        ambiguous_extensions: vec![],
        filenames: vec![],
        shebang_interpreters: vec!["elixir".into()],
        ridges: vec![
            RidgeVector {
                kind: RidgeKind::LexicalKeywords as i32,
                custom_name: String::new(),
                precision_weight: 1.6,
                features: vec![
                    RidgeFeature {
                        key: "defmodule".into(),
                        weight: 0.99,
                    },
                    RidgeFeature {
                        key: "defp".into(),
                        weight: 0.95,
                    },
                    RidgeFeature {
                        key: "do".into(),
                        weight: 0.7,
                    },
                    RidgeFeature {
                        key: "end".into(),
                        weight: 0.8,
                    },
                ],
            },
            RidgeVector {
                kind: RidgeKind::StructuralGeometry as i32,
                custom_name: String::new(),
                precision_weight: 1.3,
                features: vec![
                    RidgeFeature {
                        key: "semi_low".into(),
                        weight: 0.9,
                    },
                    RidgeFeature {
                        key: "keyword_end".into(),
                        weight: 0.95,
                    },
                ],
            },
            RidgeVector {
                kind: RidgeKind::DeclarationSyntax as i32,
                custom_name: String::new(),
                precision_weight: 1.2,
                features: vec![RidgeFeature {
                    key: "decl_def_end".into(),
                    weight: 0.9,
                }],
            },
        ],
        profile: None,
    });

    let elixir_src = "defmodule Ledger do\n  def total(a, b) do\n    a + b\n  end\n  defp helper(x) do\n    x * 2\n  end\nend\n";
    let res = id.identify(None, elixir_src);
    assert_eq!(res.language, "elixir");
    assert!(!res.abstained);
}
