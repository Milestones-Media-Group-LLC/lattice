//! Integration tests for the self-contained `lattice-lang-js-ts` language package crate.

use lattice_core::{
    AdapterCapability, EdgeKind, FileExtractor, FileInput, LanguagePackage, NodeKind,
};
use lattice_lang_js_ts::{
    JavaScriptExtractor, JsTsLanguagePackage, TsxExtractor, TypeScriptExtractor,
};

const TS_SAMPLE: &str = r#"import { formatMoney } from "./money";

export interface Ledger {
  total(): number;
}

export class OrderLedger implements Ledger {
  total(): number {
    try {
      return normalizeCents(42);
    } catch (e) {}
    return 0;
  }
}

export function normalizeCents(v: number): number {
  return formatMoney(v);
}
"#;

#[test]
fn js_ts_package_bundles_fingerprint_and_covers_ts_tsx_and_js() {
    let fp = JsTsLanguagePackage
        .fingerprint()
        .expect("typescript fingerprint");
    assert_eq!(fp.language, "typescript");
    assert_eq!(JsTsLanguagePackage.extractors().len(), 3);

    let ts_input = FileInput {
        rel_path: "src/ledger.ts",
        content_hash: "ts1",
        bytes: TS_SAMPLE.as_bytes(),
    };
    let analysis = TypeScriptExtractor
        .analyze(
            &ts_input,
            &[AdapterCapability::Graph, AdapterCapability::Complexity],
        )
        .expect("analyze ts");
    let ext = &analysis.extraction;
    for (label, kind) in [
        ("Ledger", NodeKind::Interface),
        ("OrderLedger", NodeKind::Class),
        ("total", NodeKind::Method),
        ("normalizeCents", NodeKind::Function),
    ] {
        assert!(ext.nodes.iter().any(|n| n.label == label && n.kind == kind));
    }
    assert!(ext
        .pending_refs
        .iter()
        .any(|r| r.relation == EdgeKind::Imports && r.target_name == "./money"));
    let total_m = ext.nodes.iter().find(|n| n.label == "total").unwrap();
    assert!(ext.pending_refs.iter().any(|r| {
        r.from_id == total_m.id
            && r.relation == EdgeKind::Calls
            && r.target_name == "normalizeCents"
    }));
    let cx = analysis.complexity.expect("complexity");
    assert_eq!(cx.empty_catch_lines.len(), 1);

    let tsx_input = FileInput {
        rel_path: "src/Badge.tsx",
        content_hash: "tsx1",
        bytes: b"export function Badge() { return <span>ok</span>; }\n",
    };
    let tsx_ext = TsxExtractor.extract(&tsx_input).expect("extract tsx");
    assert!(tsx_ext.nodes.iter().any(|n| n.label == "Badge"));

    let js_input = FileInput {
        rel_path: "src/util.mjs",
        content_hash: "js1",
        bytes: b"export function helper() { return eval('1+1'); }\n",
    };
    let js_analysis = JavaScriptExtractor
        .analyze(&js_input, &[AdapterCapability::Graph])
        .expect("analyze js");
    assert!(js_analysis
        .unknown_edges
        .iter()
        .any(|u| u.kind == "dynamic_eval"));
}
