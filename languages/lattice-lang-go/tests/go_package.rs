//! Integration tests for the self-contained `lattice-lang-go` language package crate.

use lattice_core::{
    AdapterCapability, EdgeKind, FileExtractor, FileInput, LanguagePackage, NodeKind,
};
use lattice_lang_go::{GoExtractor, GoLanguagePackage};

const GO_SAMPLE: &str = r#"package ledger

import (
	"fmt"
	"reflect"
)

type Ledger interface {
	Total() int
}

type OrderLedger struct {
	Cents int
}

func (o *OrderLedger) Total() int {
	_ = reflect.TypeOf(o)
	return normalizeCents(o.Cents)
}

func normalizeCents(v int) int {
	if v < 0 {
		return 0
	}
	return v
}
"#;

#[test]
fn go_package_bundles_fingerprint_and_extracts_symbols_calls_and_unknown_edges() {
    let fp = GoLanguagePackage.fingerprint().expect("go fingerprint");
    assert_eq!(fp.language, "go");
    assert!(fp.extensions.iter().any(|e| e == "go"));
    assert_eq!(GoLanguagePackage.extractors().len(), 1);

    let input = FileInput {
        rel_path: "internal/ledger.go",
        content_hash: "g1",
        bytes: GO_SAMPLE.as_bytes(),
    };
    let analysis = GoExtractor
        .analyze(
            &input,
            &[AdapterCapability::Graph, AdapterCapability::Complexity],
        )
        .expect("analyze go");
    let ext = &analysis.extraction;

    for (label, kind) in [
        ("Ledger", NodeKind::Interface),
        ("OrderLedger", NodeKind::Struct),
        ("Total", NodeKind::Method),
        ("normalizeCents", NodeKind::Function),
    ] {
        assert!(
            ext.nodes.iter().any(|n| n.label == label && n.kind == kind),
            "missing Go symbol {label} ({kind:?})"
        );
    }

    assert!(ext
        .pending_refs
        .iter()
        .any(|r| r.relation == EdgeKind::Imports && r.target_name == "fmt"));

    let total_node = ext.nodes.iter().find(|n| n.label == "Total").unwrap();
    assert!(ext.pending_refs.iter().any(|r| {
        r.from_id == total_node.id
            && r.relation == EdgeKind::Calls
            && r.target_name == "normalizeCents"
    }));
    assert!(analysis
        .unknown_edges
        .iter()
        .any(|u| u.kind == "reflection"));
    let cx = analysis.complexity.expect("complexity");
    assert_eq!(
        cx.code_lines + cx.blank_lines + cx.comment_lines,
        cx.total_lines
    );
}
