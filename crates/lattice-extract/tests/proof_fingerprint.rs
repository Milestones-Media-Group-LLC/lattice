//! Obligation 1 Proof Suite: Layered Signal Processing (`Coarse -> Medium -> Fine`),
//! Multi-Vector Ridge Matrix Separability, Extensionless L1 Confusion Matrix,
//! L3 Adversarial Confusable Disambiguation, Honest Abstention, and `.textproto`/`.pb` Plugins.

use lattice_core::SignalLayer;
use lattice_extract::RidgeIdentifier;
use prost::Message as _;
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
        ("rust/order_ledger.rs", "rust", true),
        ("go/order_ledger.go", "go", true),
        ("python/order_ledger.py", "python", true),
        ("ts/order_ledger.ts", "typescript", false),
        ("dart/order_ledger.dart", "dart", true),
        ("cpp/order_ledger.cpp", "cpp", true),
        ("c/order_ledger.c", "c", true),
        ("java/OrderLedger.java", "java", true),
        ("kotlin/order_ledger.kt", "kotlin", true),
        ("swift/order_ledger.swift", "swift", true),
        ("ruby/order_ledger.rb", "ruby", true),
        ("csharp/OrderLedger.cs", "csharp", true),
        ("zig/order_ledger.zig", "zig", true),
        ("php/OrderLedger.php", "php", true),
        ("shell/order_ledger.sh", "shell", true),
    ];

    let mut named_ok = 0usize;
    let mut noext_ok = 0usize;
    let mut mismatches = Vec::new();
    for (rel, expected, expect_coarse) in cases {
        let src = fs::read_to_string(root.join(rel)).expect("read l1");
        let r_named = id.identify(Some(rel), &src);
        let layer_ok = if expect_coarse {
            r_named.decided_layer == SignalLayer::Coarse as i32
                && r_named.layers_executed == vec![SignalLayer::Coarse as i32]
        } else {
            r_named
                .layers_executed
                .contains(&(SignalLayer::Medium as i32))
        };
        if r_named.language == expected && !r_named.abstained && layer_ok {
            named_ok += 1;
        } else {
            mismatches.push(format!(
                "NAMED {rel}: expected={expected}, got={} (layer={}, layers={:?}, abstained={}, bel={:.2}, k={:.2})",
                r_named.language, r_named.decided_layer, r_named.layers_executed, r_named.abstained, r_named.belief, r_named.conflict_k
            ));
        }

        let r_noext = id.identify(None, &src);
        let noext_layer_ok = if src.starts_with("#!") {
            r_noext.decided_layer == SignalLayer::Coarse as i32
        } else {
            r_noext
                .layers_executed
                .contains(&(SignalLayer::Medium as i32))
        };
        if r_noext.language == expected && !r_noext.abstained && noext_layer_ok {
            noext_ok += 1;
        } else {
            mismatches.push(format!(
                "NOEXT {rel}: expected={expected}, got={} (layer={}, layers={:?}, abstained={}, bel={:.2}, k={:.2}, margin={:.2}, q={}/{}, runner_up={})",
                r_noext.language, r_noext.decided_layer, r_noext.layers_executed, r_noext.abstained, r_noext.belief, r_noext.conflict_k,
                r_noext.margin, r_noext.quorum_count, r_noext.active_ridges, r_noext.runner_up_language
            ));
        }
    }
    eprintln!(
        "LAYERED_SIGNAL_L1: named={named_ok}/{} extensionless={noext_ok}/{}",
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
                "{file}: expected={expected}, got={} (layer={}, abstained={}, bel={:.2}, k={:.2}, margin={:.2}, q={}/{}, runner_up={}, tb={:?})",
                res.language, res.decided_layer, res.abstained, res.belief, res.conflict_k,
                res.margin, res.quorum_count, res.active_ridges, res.runner_up_language, res.applied_tie_breakers
            ));
        }
    }

    // Coarse contradiction guard: <?xml header inside a mislabeled .rs file must escalate & resolve to xml.
    let mislabeled = id.identify(
        Some("mislabeled.rs"),
        "<?xml version=\"1.0\"?>\n<TS version=\"2.1\"><context><name>App</name></context></TS>\n",
    );
    assert_eq!(mislabeled.language, "xml");
    assert!(!mislabeled.abstained);
    assert_eq!(mislabeled.coarse_candidate, "rust");
    assert!(mislabeled
        .layers_executed
        .contains(&(SignalLayer::Medium as i32)));

    // Fine tie-breaker proof: minimal ambiguous C++ header with .h escalates Coarse -> Medium -> Fine.
    let tight_cpp_h =
        "#pragma once\n#include <stdint.h>\nnamespace mmg { struct Box { int32_t x; }; }\n";
    let h_res = id.identify(Some("box.h"), tight_cpp_h);
    assert_eq!(h_res.language, "cpp");
    assert!(!h_res.abstained);
    assert_eq!(h_res.decided_layer, SignalLayer::Fine as i32);
    assert_eq!(
        h_res.layers_executed,
        vec![
            SignalLayer::Coarse as i32,
            SignalLayer::Medium as i32,
            SignalLayer::Fine as i32,
        ]
    );
    assert!(h_res
        .applied_tie_breakers
        .iter()
        .any(|r| r == "cpp-vs-c-syntax"));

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
fn proof_textproto_plugin_and_binary_pb_bundle_round_trip() {
    let mut id = RidgeIdentifier::builtin();
    let elixir_tp = r#"
# proto-file: mmg/graph/v1/fingerprint.proto
# proto-message: mmg.graph.v1.LanguageFingerprint
schema_version: 1
language: "elixir"
extensions: "ex"
extensions: "exs"
shebang_interpreters: "elixir"
ridges {
  kind: RIDGE_KIND_LEXICAL_KEYWORDS
  precision_weight: 1.6
  features { key: "defmodule" weight: 0.99 }
  features { key: "defp" weight: 0.95 }
  features { key: "do" weight: 0.7 }
  features { key: "end" weight: 0.8 }
}
ridges {
  kind: RIDGE_KIND_STRUCTURAL_GEOMETRY
  precision_weight: 1.3
  features { key: "semi_low" weight: 0.9 }
  features { key: "keyword_end" weight: 0.95 }
}
ridges {
  kind: RIDGE_KIND_DECLARATION_SYNTAX
  precision_weight: 1.2
  features { key: "decl_def_end" weight: 0.9 }
}
tie_breakers {
  id: "elixir-vs-ruby-defmodule"
  competitor_languages: "ruby"
  any_patterns: "defmodule "
  any_patterns: "defp "
  boost: 0.4
}
"#;
    id.register_textproto(elixir_tp)
        .expect("register elixir .textproto");

    // Binary Protobuf (.pb) wire transport round-trip (ConnectRPC / gRPC ready).
    let wire_bytes = id.export_bundle().encode_to_vec();
    let mut from_pb = RidgeIdentifier::builtin();
    from_pb
        .register_bundle_pb(&wire_bytes)
        .expect("decode binary .pb bundle");

    let elixir_src = "defmodule Ledger do\n  def total(a, b) do\n    a + b\n  end\n  defp helper(x) do\n    x * 2\n  end\nend\n";
    let res = from_pb.identify(None, elixir_src);
    assert_eq!(res.language, "elixir");
    assert!(!res.abstained);

    // Coarse fast-path for named .ex file
    let named = from_pb.identify(Some("lib/ledger.ex"), elixir_src);
    assert_eq!(named.language, "elixir");
    assert_eq!(named.decided_layer, SignalLayer::Coarse as i32);
    assert_eq!(named.layers_executed, vec![SignalLayer::Coarse as i32]);
}
