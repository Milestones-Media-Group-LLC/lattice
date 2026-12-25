//! Integration tests for the self-contained `lattice-lang-dart` language package crate.

use lattice_core::{
    AdapterCapability, EdgeKind, FileAnalysis, FileExtractor, FileInput, LanguagePackage, NodeKind,
};
use lattice_lang_dart::{DartExtractor, DartLanguagePackage};

const DART3_SAMPLE: &str = r#"
import 'package:flutter/widgets.dart';
part 'ledger_state.g.dart';

typedef LedgerCallback = void Function(int cents);

mixin Auditable on Object {
  void recordAudit(String event) {
    emitTrace(event);
  }
}

sealed class BaseLedger {}

final class OrderLedger extends BaseLedger with Auditable implements Comparable<OrderLedger> {
  final int balance;

  const OrderLedger(this.balance);
  factory OrderLedger.empty() {
    return OrderLedger(defaultBalance());
  }

  int get totalCents => computeTotal(balance);

  set bonus(int value) {
    applyBonus(value);
  }

  void processOrder(int amount) {
    validateAmount(amount);
    recordAudit('processed');
  }
}

int topLevelHelper(int x) {
  return normalizeValue(x);
}
"#;

fn analyze_sample() -> FileAnalysis {
    let input = FileInput {
        rel_path: "lib/order_ledger.dart",
        content_hash: "d1",
        bytes: DART3_SAMPLE.as_bytes(),
    };
    DartExtractor
        .analyze(
            &input,
            &[AdapterCapability::Graph, AdapterCapability::Complexity],
        )
        .expect("analyze dart sample")
}

#[test]
fn dart_package_bundles_fingerprint_and_extracts_directives() {
    let fp = DartLanguagePackage.fingerprint().expect("dart fingerprint");
    assert_eq!(fp.language, "dart");
    assert!(fp.extensions.iter().any(|e| e == "dart"));

    let ext = analyze_sample().extraction;
    assert!(ext.pending_refs.iter().any(|r| {
        r.relation == EdgeKind::Imports && r.target_name == "package:flutter/widgets.dart"
    }));
    assert!(ext
        .pending_refs
        .iter()
        .any(|r| r.relation == EdgeKind::Imports && r.target_name == "ledger_state.g.dart"));
}

#[test]
fn dart_package_extracts_dart3_symbols_and_heritage() {
    let ext = analyze_sample().extraction;
    let labels: Vec<&str> = ext.nodes.iter().map(|n| n.label.as_str()).collect();
    for expected in [
        "LedgerCallback",
        "Auditable",
        "BaseLedger",
        "OrderLedger",
        "OrderLedger.empty",
        "totalCents",
        "bonus",
        "processOrder",
        "topLevelHelper",
    ] {
        assert!(
            labels.contains(&expected),
            "missing Dart symbol '{expected}'; got: {labels:?}"
        );
    }

    let ledger = ext
        .nodes
        .iter()
        .find(|n| n.label == "OrderLedger" && n.kind == NodeKind::Class)
        .expect("OrderLedger class");
    for (target, rel) in [
        ("BaseLedger", EdgeKind::Inherits),
        ("Auditable", EdgeKind::Implements),
        ("Comparable", EdgeKind::Implements),
    ] {
        assert!(
            ext.pending_refs
                .iter()
                .any(|r| r.from_id == ledger.id && r.target_name == target && r.relation == rel),
            "missing heritage edge {target} ({rel:?})"
        );
    }
}

#[test]
fn dart_package_attributes_all_calls_to_enclosing_callables() {
    let ext = analyze_sample().extraction;
    let file_id = "file:lib/order_ledger.dart";
    let ledger = ext
        .nodes
        .iter()
        .find(|n| n.label == "OrderLedger" && n.kind == NodeKind::Class)
        .expect("OrderLedger class");
    let calls: Vec<_> = ext
        .pending_refs
        .iter()
        .filter(|r| r.relation == EdgeKind::Calls)
        .collect();
    assert!(!calls.is_empty());
    for r in &calls {
        assert_ne!(
            r.from_id, file_id,
            "call '{}' fell back to file",
            r.target_name
        );
        assert_ne!(
            r.from_id, ledger.id,
            "call '{}' fell back to class",
            r.target_name
        );
    }

    for (owner_label, callee) in [
        ("processOrder", "validateAmount"),
        ("topLevelHelper", "normalizeValue"),
        ("OrderLedger.empty", "defaultBalance"),
        ("totalCents", "computeTotal"),
        ("bonus", "applyBonus"),
        ("recordAudit", "emitTrace"),
    ] {
        let owner = ext
            .nodes
            .iter()
            .find(|n| n.label == owner_label)
            .unwrap_or_else(|| panic!("missing owner {owner_label}"));
        assert!(
            calls
                .iter()
                .any(|r| r.from_id == owner.id && r.target_name == callee),
            "expected {owner_label} -> {callee}"
        );
    }
}
