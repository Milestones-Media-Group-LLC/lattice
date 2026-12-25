//! Integration tests for the self-contained `lattice-lang-rust` language package crate.

use lattice_core::{
    AdapterCapability, EdgeKind, FileExtractor, FileInput, LanguagePackage, NodeKind,
};
use lattice_lang_rust::{RustExtractor, RustLanguagePackage};

const RUST_SAMPLE: &str = r#"
use std::collections::{BTreeMap, HashSet};
use crate::audit::*;

pub trait Ledger {
    fn total(&self) -> i64;
}

pub struct OrderLedger {
    cents: i64,
}

impl Ledger for OrderLedger {
    fn total(&self) -> i64 {
        normalize_cents(self.cents)
    }
}

pub fn normalize_cents(v: i64) -> i64 {
    if v < 0 { 0 } else { v }
}
"#;

#[test]
fn rust_package_bundles_fingerprint_and_extracts_symbols_and_edges() {
    let fp = RustLanguagePackage.fingerprint().expect("rust fingerprint");
    assert_eq!(fp.language, "rust");
    assert!(fp.extensions.iter().any(|e| e == "rs"));
    assert_eq!(RustLanguagePackage.extractors().len(), 1);

    let input = FileInput {
        rel_path: "src/ledger.rs",
        content_hash: "r1",
        bytes: RUST_SAMPLE.as_bytes(),
    };
    let analysis = RustExtractor
        .analyze(
            &input,
            &[AdapterCapability::Graph, AdapterCapability::Complexity],
        )
        .expect("analyze rust");
    let ext = &analysis.extraction;

    for (label, kind) in [
        ("Ledger", NodeKind::Trait),
        ("OrderLedger", NodeKind::Struct),
        ("total", NodeKind::Method),
        ("normalize_cents", NodeKind::Function),
    ] {
        assert!(
            ext.nodes.iter().any(|n| n.label == label && n.kind == kind),
            "missing Rust symbol {label} ({kind:?})"
        );
    }

    assert!(ext
        .pending_refs
        .iter()
        .any(|r| r.relation == EdgeKind::Imports && r.target_name == "BTreeMap"));
    assert!(ext
        .pending_refs
        .iter()
        .any(|r| r.relation == EdgeKind::Implements && r.target_name == "Ledger"));

    let total_node = ext.nodes.iter().find(|n| n.label == "total").unwrap();
    assert!(ext.pending_refs.iter().any(|r| {
        r.from_id == total_node.id
            && r.relation == EdgeKind::Calls
            && r.target_name == "normalize_cents"
    }));
    assert!(analysis
        .unknown_edges
        .iter()
        .any(|u| u.kind == "glob_import"));
    let cx = analysis.complexity.expect("complexity");
    assert_eq!(
        cx.code_lines + cx.blank_lines + cx.comment_lines,
        cx.total_lines
    );
}
