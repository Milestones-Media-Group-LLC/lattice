#![forbid(unsafe_code)]

pub mod clustering;
pub mod diff;
pub mod index;
pub mod kernel;
pub mod manifest_resolver;
pub mod overlay;
pub mod passes;
pub mod pipeline;
pub mod query;
pub mod resolvers;
pub mod semantic;

pub use clustering::*;
pub use diff::*;
pub use index::*;
pub use manifest_resolver::*;
pub use overlay::*;
pub use passes::*;
pub use pipeline::*;
pub use query::*;
pub use resolvers::*;
pub use semantic::*;

use lattice_core::{FileExtraction, GraphSnapshot};

/// Build a complete [`GraphSnapshot`] from per-file extractions using the default pipeline preset:
/// resolves cross-file references, runs Louvain modularity clustering, computes god nodes,
/// surprising cross-community bridges, import cycles, and boundary audit extensions.
pub fn build_snapshot(root: &str, extractions: &[FileExtraction]) -> GraphSnapshot {
    GraphPipeline::preset(PipelinePreset::Default).build(root, extractions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::{
        file_node_id, symbol_node_id, Confidence, Edge, EdgeKind, Node, NodeKind, PendingRef,
    };
    use std::collections::BTreeMap;

    fn sample_extractions() -> Vec<FileExtraction> {
        let f_a = file_node_id("src/a.rs");
        let fn_a = symbol_node_id("src/a.rs", None, "alpha", 1);
        let f_b = file_node_id("src/b.rs");
        let fn_b = symbol_node_id("src/b.rs", None, "beta", 1);

        vec![
            FileExtraction {
                source_file: "src/a.rs".into(),
                language: "rust".into(),
                content_hash: "h1".into(),
                extractor_id: "extractor.ast.rust".into(),
                extractor_version: "0.1.0".into(),
                nodes: vec![
                    Node {
                        id: f_a.clone(),
                        label: "a.rs".into(),
                        kind: NodeKind::File,
                        language: "rust".into(),
                        source_file: "src/a.rs".into(),
                        line: 1,
                        end_line: Some(10),
                        community: None,
                        signature: None,
                        meta: BTreeMap::new(),
                    },
                    Node {
                        id: fn_a.clone(),
                        label: "alpha".into(),
                        kind: NodeKind::Function,
                        language: "rust".into(),
                        source_file: "src/a.rs".into(),
                        line: 1,
                        end_line: Some(5),
                        community: None,
                        signature: None,
                        meta: BTreeMap::new(),
                    },
                ],
                edges: vec![Edge {
                    source: f_a,
                    target: fn_a.clone(),
                    relation: EdgeKind::Contains,
                    confidence: Confidence::Extracted,
                    confidence_score: 1.0,
                    source_file: "src/a.rs".into(),
                    line: 1,
                    meta: BTreeMap::new(),
                }],
                pending_refs: vec![PendingRef {
                    from_id: fn_a,
                    target_name: "beta".into(),
                    relation: EdgeKind::Calls,
                    source_file: "src/a.rs".into(),
                    line: 3,
                }],
            },
            FileExtraction {
                source_file: "src/b.rs".into(),
                language: "rust".into(),
                content_hash: "h2".into(),
                extractor_id: "extractor.ast.rust".into(),
                extractor_version: "0.1.0".into(),
                nodes: vec![
                    Node {
                        id: f_b.clone(),
                        label: "b.rs".into(),
                        kind: NodeKind::File,
                        language: "rust".into(),
                        source_file: "src/b.rs".into(),
                        line: 1,
                        end_line: Some(10),
                        community: None,
                        signature: None,
                        meta: BTreeMap::new(),
                    },
                    Node {
                        id: fn_b.clone(),
                        label: "beta".into(),
                        kind: NodeKind::Function,
                        language: "rust".into(),
                        source_file: "src/b.rs".into(),
                        line: 1,
                        end_line: Some(5),
                        community: None,
                        signature: None,
                        meta: BTreeMap::new(),
                    },
                ],
                edges: vec![Edge {
                    source: f_b,
                    target: fn_b,
                    relation: EdgeKind::Contains,
                    confidence: Confidence::Extracted,
                    confidence_score: 1.0,
                    source_file: "src/b.rs".into(),
                    line: 1,
                    meta: BTreeMap::new(),
                }],
                pending_refs: vec![],
            },
        ]
    }

    #[test]
    fn resolves_calls_detects_communities_and_computes_impact() {
        let exts = sample_extractions();

        let snap = build_snapshot(".", &exts);
        assert_eq!(snap.stats.total_nodes, 4);
        assert_eq!(snap.stats.total_edges, 3);
        assert!(!snap.communities.is_empty());

        let engine = QueryEngine::from_snapshot(snap);
        let callers = engine.callers("beta");
        assert_eq!(callers.len(), 1);
        assert_eq!(callers[0].0.label, "alpha");

        let impact = engine.impact("beta", 3).unwrap();
        assert!(impact.affected_files.contains(&"src/a.rs".to_string()));

        let filtered = engine.impact_filtered("beta", 3, false).unwrap();
        assert_eq!(filtered.directly_affected.len(), 1);
        assert_eq!(filtered.directly_affected[0].label, "alpha");

        let path = engine.shortest_path("alpha", "beta").unwrap();
        assert_eq!(path.len(), 2);
    }

    #[test]
    fn permutation_invariance_is_byte_identical() {
        let exts = sample_extractions();
        let mut reversed = exts.clone();
        reversed.reverse();
        for ext in &mut reversed {
            ext.nodes.reverse();
        }

        let snap_fwd = build_snapshot(".", &exts).to_json_pretty().unwrap();
        let snap_rev = build_snapshot(".", &reversed).to_json_pretty().unwrap();
        assert_eq!(snap_fwd, snap_rev);
    }

    #[test]
    fn presets_produce_valid_snapshots() {
        let exts = sample_extractions();
        for preset in [
            PipelinePreset::Default,
            PipelinePreset::Fast,
            PipelinePreset::Federated,
            PipelinePreset::Scip,
        ] {
            let pipeline = GraphPipeline::preset(preset);
            assert!(!pipeline.descriptors().is_empty());
            let snap = pipeline.build(".", &exts);
            assert_eq!(snap.stats.total_nodes, 4);
            assert_eq!(snap.stats.total_edges, 3);
            assert!(!snap.communities.is_empty());
            assert!(snap.diagnostics.is_empty());
        }
    }

    #[test]
    fn default_diff_detects_added_and_removed_structure() {
        let exts = sample_extractions();
        let old_snap = build_snapshot(".", &exts[..1]);
        let new_snap = build_snapshot(".", &exts);

        let diff = DefaultDiffStrategy.diff(&old_snap, &new_snap);
        assert_eq!(diff.added_nodes.len(), 2);
        assert!(diff.removed_nodes.is_empty());
        assert_eq!(diff.added_edges.len(), 2);
        assert!(diff.removed_edges.is_empty());

        let rev_diff = DefaultDiffStrategy.diff(&new_snap, &old_snap);
        assert!(rev_diff.added_nodes.is_empty());
        assert_eq!(rev_diff.removed_nodes.len(), 2);
        assert!(rev_diff.added_edges.is_empty());
        assert_eq!(rev_diff.removed_edges.len(), 2);
    }

    #[test]
    fn shortest_path_falls_back_to_undirected() {
        let exts = sample_extractions();
        let snap = build_snapshot(".", &exts);
        let engine = QueryEngine::from_snapshot(snap);

        // Directed edge is alpha -> beta, so beta -> alpha requires undirected fallback.
        let path = engine.shortest_path("beta", "alpha").unwrap();
        assert_eq!(path.len(), 2);
        assert_eq!(path[0].label, "beta");
        assert_eq!(path[1].label, "alpha");
    }
}
