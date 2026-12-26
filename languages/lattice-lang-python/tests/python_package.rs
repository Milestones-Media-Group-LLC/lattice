//! Integration tests for the self-contained `lattice-lang-python` language package crate.

use lattice_core::{
    AdapterCapability, EdgeKind, FileExtractor, FileInput, LanguagePackage, NodeKind,
};
use lattice_lang_python::{PythonExtractor, PythonLanguagePackage};

const PYTHON_SAMPLE: &str = r#"from decimal import Decimal
import importlib

class BaseLedger:
    pass

class OrderLedger(BaseLedger):
    def total(self, cents: int) -> int:
        try:
            return normalize_cents(cents)
        except ValueError:
            pass
        return 0

def normalize_cents(v: int) -> int:
    return v if v > 0 else 0
"#;

#[test]
fn python_package_bundles_fingerprint_and_extracts_heritage_calls_and_catches() {
    let fp = PythonLanguagePackage
        .fingerprint()
        .expect("python fingerprint");
    assert_eq!(fp.language, "python");
    assert!(fp.extensions.iter().any(|e| e == "py"));
    assert_eq!(PythonLanguagePackage.extractors().len(), 1);

    let input = FileInput {
        rel_path: "src/ledger.py",
        content_hash: "p1",
        bytes: PYTHON_SAMPLE.as_bytes(),
    };
    let analysis = PythonExtractor
        .analyze(
            &input,
            &[AdapterCapability::Graph, AdapterCapability::Complexity],
        )
        .expect("analyze python");
    let ext = &analysis.extraction;

    for (label, kind) in [
        ("BaseLedger", NodeKind::Class),
        ("OrderLedger", NodeKind::Class),
        ("total", NodeKind::Method),
        ("normalize_cents", NodeKind::Function),
    ] {
        assert!(ext.nodes.iter().any(|n| n.label == label && n.kind == kind));
    }

    let order_cls = ext.nodes.iter().find(|n| n.label == "OrderLedger").unwrap();
    assert!(ext.pending_refs.iter().any(|r| {
        r.from_id == order_cls.id
            && r.relation == EdgeKind::Inherits
            && r.target_name == "BaseLedger"
    }));
    let total_m = ext.nodes.iter().find(|n| n.label == "total").unwrap();
    assert!(ext.pending_refs.iter().any(|r| {
        r.from_id == total_m.id
            && r.relation == EdgeKind::Calls
            && r.target_name == "normalize_cents"
    }));
    assert!(analysis
        .unknown_edges
        .iter()
        .any(|u| u.kind == "dynamic_import"));
    let cx = analysis.complexity.expect("complexity");
    assert_eq!(cx.empty_catch_lines.len(), 1);
    assert_eq!(
        cx.code_lines + cx.blank_lines + cx.comment_lines,
        cx.total_lines
    );
}
