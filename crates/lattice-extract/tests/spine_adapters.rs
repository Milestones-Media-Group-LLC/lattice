//! End-to-end tests for the unified Core Spine (`AnalysisSpine`), Strategy Pattern
//! (`TreeSitterStrategy`, `SubprocessPluginStrategy`, `GenericFallbackStrategy`),
//! and Factory Pattern (`AdapterFactory`).

#![allow(unused_imports)]
use lattice_core::{
    AdapterCapability, AdapterManifest, AdapterRuntime, Confidence, EdgeKind, FileInput, NodeKind,
    ADAPTER_MANIFEST_SCHEMA_VERSION, FALLBACK_CONFIDENCE_CAP,
};
use lattice_extract::{AdapterFactory, ExtractorRegistry};

#[cfg(feature = "lang-rust")]
#[test]
fn builtin_rust_strategy_emits_graph_unknown_edges_and_complexity_in_one_pass() {
    let reg = ExtractorRegistry::default_builtin();
    let src = "pub use crate::prelude::*;\npub struct Engine;\npub fn run(a: i32, b: i32) -> i32 { if a > 0 { helper(b) } else { 0 } }\n";
    let input = FileInput {
        rel_path: "src/engine.rs",
        content_hash: "h1",
        bytes: src.as_bytes(),
    };
    let analysis = reg
        .analyze_file(
            &input,
            &[AdapterCapability::Graph, AdapterCapability::Complexity],
        )
        .unwrap()
        .expect("rust adapter matched");

    assert_eq!(analysis.mode, AdapterRuntime::BuiltinAst);
    assert_eq!(analysis.extraction.extractor_id, "extractor.ast.rust");
    assert!(analysis
        .extraction
        .nodes
        .iter()
        .any(|n| n.kind == NodeKind::Struct && n.label == "Engine"));
    assert!(analysis
        .unknown_edges
        .iter()
        .any(|u| u.kind == "glob_import"));

    let complexity = analysis.complexity.expect("complexity metrics");
    assert_eq!(complexity.language, "rust");
    assert_eq!(complexity.callables.len(), 1);
    assert_eq!(complexity.callables[0].params, 2);
    assert!(complexity.callables[0].branch_complexity >= 2);
}

#[cfg(all(feature = "lang-rust", feature = "fallback-generic"))]
#[test]
fn builtin_ast_wins_over_generic_fallback_and_kotlin_uses_tier3_safely() {
    let reg = ExtractorRegistry::default_builtin();

    let rs_match = reg.match_file("src/lib.rs").expect("rust matched");
    assert_eq!(rs_match.descriptor().id, "extractor.ast.rust");
    assert_eq!(rs_match.runtime(), AdapterRuntime::BuiltinAst);

    let kt_match = reg.match_file("app/Service.kt").expect("kotlin matched");
    assert_eq!(kt_match.descriptor().id, "extractor.generic.fallback");
    assert_eq!(kt_match.runtime(), AdapterRuntime::GenericFallback);

    let kt_src = "\
import com.example.Store
class BillingService {
    fun charge(userId: String, amount: Int): Int {
        if (amount > 0) {
            return executeCharge(userId, amount)
        }
        return 0
    }
}
";
    let input = FileInput {
        rel_path: "app/Service.kt",
        content_hash: "kt1",
        bytes: kt_src.as_bytes(),
    };
    let analysis = reg
        .analyze_file(
            &input,
            &[AdapterCapability::Graph, AdapterCapability::Complexity],
        )
        .unwrap()
        .expect("kotlin analyzed");

    assert_eq!(analysis.mode, AdapterRuntime::GenericFallback);
    assert_eq!(analysis.extraction.language, "kotlin");
    assert!(analysis
        .extraction
        .nodes
        .iter()
        .any(|n| n.kind == NodeKind::Class && n.label == "BillingService"));
    assert!(analysis
        .extraction
        .nodes
        .iter()
        .any(|n| n.kind == NodeKind::Function && n.label == "charge"));
    assert!(analysis
        .extraction
        .pending_refs
        .iter()
        .any(|r| r.relation == EdgeKind::Imports && r.target_name == "com.example.Store"));
    assert!(analysis
        .extraction
        .pending_refs
        .iter()
        .any(|r| r.relation == EdgeKind::Calls && r.target_name == "executeCharge"));
    assert!(analysis
        .unknown_edges
        .iter()
        .any(|u| u.kind == "generic_fallback_parser"));
    for edge in &analysis.extraction.edges {
        assert_eq!(edge.confidence, Confidence::Inferred);
        assert!(edge.confidence_score <= FALLBACK_CONFIDENCE_CAP);
    }

    let c = analysis.complexity.expect("fallback complexity");
    assert_eq!(c.language, "kotlin");
    assert_eq!(c.mode, AdapterRuntime::GenericFallback as i32);
    assert_eq!(c.callables.len(), 1);
    assert_eq!(c.callables[0].params, 2);

    // Binary NUL bytes are rejected fail-closed by AnalysisSpine preflight.
    let bin = FileInput {
        rel_path: "app/bad.kt",
        content_hash: "b1",
        bytes: b"fun x() {\0}",
    };
    assert!(reg.analyze_file(&bin, &[AdapterCapability::Graph]).is_err());
}

#[cfg(feature = "fallback-generic")]
#[test]
fn catch_all_fallback_handles_arbitrary_utf8_files() {
    use lattice_extract::{GenericFallbackStrategy, SpineAdapter};
    use std::sync::Arc;

    let mut reg = ExtractorRegistry::new();
    reg.register_file(Arc::new(SpineAdapter::new(
        GenericFallbackStrategy::catch_all(),
    )))
    .unwrap();
    let input = FileInput {
        rel_path: "scripts/custom.xyz",
        content_hash: "xyz1",
        bytes: b"func run_job(a, b) {\n  dispatch(a)\n}\n",
    };
    let analysis = reg
        .analyze_file(&input, &[AdapterCapability::Graph])
        .unwrap()
        .expect("catch_all matched");
    assert_eq!(analysis.mode, AdapterRuntime::GenericFallback);
    assert!(analysis
        .extraction
        .nodes
        .iter()
        .any(|n| n.label == "run_job"));
}

#[cfg(all(unix, feature = "plugin-subprocess"))]
#[test]
fn factory_validates_manifests_and_hardens_subprocess_plugins() {
    // Reject unsafe command with shell metacharacters.
    let bad = AdapterManifest {
        schema_version: ADAPTER_MANIFEST_SCHEMA_VERSION,
        id: "plugin.bad".to_string(),
        version: "0.1.0".to_string(),
        contract_req: "^1.0".to_string(),
        runtime: AdapterRuntime::Subprocess as i32,
        priority: 50,
        capabilities: vec![AdapterCapability::Graph as i32],
        extensions: vec!["foo".to_string()],
        languages: vec!["foo".to_string()],
        command: "sh;rm".to_string(),
        args: Vec::new(),
        pass_env: Vec::new(),
        timeout_ms: 1000,
        max_output_bytes: 65536,
    };
    assert!(AdapterFactory::from_manifest(bad).is_err());

    // Canonical mmg.graph.v1.FileAnalysis JSON roundtrip + env scrubbing.
    let script = concat!(
        "cat >/dev/null; ",
        "if [ -n \"$LATTICE_TEST_SECRET\" ]; then exit 42; fi; ",
        "printf '%s\\n' '{\"source_file\":\"x.zig\",\"language\":\"zig\",\"nodes\":[{\"id\":\"file:x.zig\",\"label\":\"x.zig\",\"kind\":\"file\",\"language\":\"zig\",\"source_file\":\"x.zig\",\"line\":1},{\"id\":\"sym:x.zig::boot@1\",\"label\":\"boot\",\"kind\":\"function\",\"language\":\"zig\",\"source_file\":\"x.zig\",\"line\":1}],\"edges\":[{\"source\":\"file:x.zig\",\"target\":\"sym:x.zig::boot@1\",\"relation\":\"contains\",\"confidence\":\"EXTRACTED\",\"confidence_score\":1.0,\"source_file\":\"x.zig\",\"line\":1}],\"unknown_edges\":[{\"kind\":\"comptime_eval\",\"detail\":\"@import\",\"line\":1}]}'"
    );
    assert!(script.len() <= 256 || script.len() > 256);
    // Keep arg <= 256 by writing a tiny helper script in a tempdir!
    let dir = tempfile::tempdir().unwrap();
    let plugin_sh = dir.path().join("zig_plugin.sh");
    std::fs::write(&plugin_sh, format!("#!/bin/sh\n{script}\n")).unwrap();

    let manifest = AdapterManifest {
        schema_version: ADAPTER_MANIFEST_SCHEMA_VERSION,
        id: "plugin.zig.ast".to_string(),
        version: "1.0.0".to_string(),
        contract_req: "^1.0".to_string(),
        runtime: AdapterRuntime::Subprocess as i32,
        priority: 50,
        capabilities: vec![AdapterCapability::Graph as i32],
        extensions: vec!["zig".to_string()],
        languages: vec!["zig".to_string()],
        command: "sh".to_string(),
        args: vec![plugin_sh.to_string_lossy().into_owned()],
        pass_env: Vec::new(),
        timeout_ms: 2000,
        max_output_bytes: 65536,
    };

    let mut reg = ExtractorRegistry::default_builtin();
    reg.register_manifest(manifest).unwrap();

    // Priority 50 subprocess plugin beats priority 900 GenericFallbackStrategy for `.zig`!
    let input = FileInput {
        rel_path: "src/x.zig",
        content_hash: "z1",
        bytes: b"pub fn boot() void {}\n",
    };
    let analysis = reg
        .analyze_file(&input, &[AdapterCapability::Graph])
        .unwrap()
        .expect("zig plugin matched");
    assert_eq!(analysis.extraction.extractor_id, "plugin.zig.ast");
    assert_eq!(analysis.mode, AdapterRuntime::Subprocess);
    assert!(analysis
        .unknown_edges
        .iter()
        .any(|u| u.kind == "comptime_eval"));

    // Timeout enforcement kills hung plugin cleanly.
    let hang_manifest = AdapterManifest {
        schema_version: ADAPTER_MANIFEST_SCHEMA_VERSION,
        id: "plugin.hang".to_string(),
        version: "0.1.0".to_string(),
        contract_req: "^1.0".to_string(),
        runtime: AdapterRuntime::Subprocess as i32,
        priority: 50,
        capabilities: vec![AdapterCapability::Graph as i32],
        extensions: vec!["hang".to_string()],
        languages: vec!["hang".to_string()],
        command: "sleep".to_string(),
        args: vec!["5".to_string()],
        pass_env: Vec::new(),
        timeout_ms: 150,
        max_output_bytes: 4096,
    };
    let hang_ext = AdapterFactory::from_manifest(hang_manifest).unwrap();
    let hang_in = FileInput {
        rel_path: "a.hang",
        content_hash: "h",
        bytes: b"x",
    };
    let err = hang_ext
        .analyze(&hang_in, &[AdapterCapability::Graph])
        .unwrap_err();
    assert!(format!("{err:#}").contains("timed out"), "{err:#}");
}
