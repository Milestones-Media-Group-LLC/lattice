use anyhow::{bail, Context, Result};
use lattice_core::{safe_io, GraphSnapshot, SemanticOverlay};
use lattice_graph::{
    apply_semantic_overlay, export_blindspot_dossier, BlindspotDossier, OverlayReport,
};
use std::collections::BTreeMap;
use std::path::Path;

const MAX_OVERLAY_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Export a deterministic blindspot dossier from a built `graph.json` snapshot.
pub fn export_dossier_from_graph(
    graph_path: &Path,
    max_items: usize,
    max_bytes: usize,
) -> Result<BlindspotDossier> {
    let snapshot = GraphSnapshot::load_json(graph_path)?;
    Ok(export_blindspot_dossier(&snapshot, max_items, max_bytes))
}

/// Apply an `INFERRED`-only semantic overlay JSON file onto a built `graph.json` snapshot.
pub fn apply_overlay_to_graph(graph_path: &Path, overlay_path: &Path) -> Result<OverlayReport> {
    let mut snapshot = GraphSnapshot::load_json(graph_path)?;
    let bytes = safe_io::read_non_symlink_bytes_bounded(overlay_path, MAX_OVERLAY_FILE_BYTES)?;
    let raw = String::from_utf8(bytes).with_context(|| {
        format!(
            "overlay file is not valid UTF-8: {}",
            overlay_path.display()
        )
    })?;
    let overlay: SemanticOverlay = serde_json::from_str(&raw)?;
    let report = apply_semantic_overlay(&mut snapshot, &overlay, &BTreeMap::new());
    for fatal in [
        "unsupported_schema_version",
        "invalid_generator",
        "too_many_community_briefs",
        "too_many_edge_proposals",
    ] {
        if report.reasons.contains_key(fatal) {
            bail!("overlay rejected ({fatal})");
        }
    }
    if report.accepted_edges > 0 || report.accepted_briefs > 0 {
        let json = serde_json::to_string_pretty(&snapshot)?;
        safe_io::write_file_atomic(graph_path, json.as_bytes())?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BuildRequest, LatticeApp, QueryToolsModule, WorkspacePathGuard};
    use lattice_core::{
        compute_community_members_sha256, CommunityBrief, SemanticEdgeProposal,
        OVERLAY_SCHEMA_VERSION,
    };
    use lattice_mcp::McpToolModule;
    use serde_json::json;
    use std::sync::Arc;
    use tempfile::tempdir;

    #[test]
    fn real_build_populates_content_hash_enforces_overlay_and_renders_mcp_briefs() {
        let dir = tempdir().unwrap();
        let repo = dir.path().join("repo");
        let out_dir = dir.path().join("out");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/a.rs"), "pub fn alpha() {}\n").unwrap();
        std::fs::write(repo.join("src/b.rs"), "pub fn beta() {}\n").unwrap();

        let app = Arc::new(LatticeApp::default_builtin().unwrap());
        let build = app
            .build(&BuildRequest {
                root: repo.clone(),
                out_dir: out_dir.clone(),
                no_cache: true,
                ..BuildRequest::default()
            })
            .unwrap();
        let graph_path = build.graph_path;
        let snap = GraphSnapshot::load_json(&graph_path).unwrap();
        let a_file = snap
            .nodes
            .iter()
            .find(|n| n.source_file == "src/a.rs" && n.kind == lattice_core::NodeKind::File)
            .expect("file node for src/a.rs");
        let real_hash = a_file
            .meta
            .get("content_hash")
            .and_then(serde_json::Value::as_str)
            .expect("content_hash populated during real build")
            .to_string();
        assert_eq!(real_hash.len(), 64);

        let before_bytes = std::fs::read(&graph_path).unwrap();
        let stale_path = dir.path().join("stale.json");
        let stale_overlay = SemanticOverlay {
            schema_version: OVERLAY_SCHEMA_VERSION,
            generator: "test-assist".into(),
            community_briefs: vec![],
            edge_proposals: vec![SemanticEdgeProposal {
                source: "file:src/a.rs".into(),
                target: "file:src/b.rs".into(),
                relation: "calls".into(),
                confidence_score: 0.6,
                source_file: "src/a.rs".into(),
                line: 1,
                file_content_hash: "0".repeat(64),
                rationale: "stale hash must be rejected".into(),
            }],
        };
        std::fs::write(&stale_path, serde_json::to_vec(&stale_overlay).unwrap()).unwrap();
        let stale_report = apply_overlay_to_graph(&graph_path, &stale_path).unwrap();
        assert_eq!(stale_report.accepted_edges, 0);
        assert_eq!(stale_report.reasons.get("stale_file_hash"), Some(&1));
        assert_eq!(std::fs::read(&graph_path).unwrap(), before_bytes);

        let comm = &snap.communities[0];
        let valid_path = dir.path().join("valid.json");
        let valid_overlay = SemanticOverlay {
            schema_version: OVERLAY_SCHEMA_VERSION,
            generator: "test-assist".into(),
            community_briefs: vec![CommunityBrief {
                community_id: comm.id,
                members_sha256: compute_community_members_sha256(&comm.node_ids),
                summary: "Core alpha/beta module".into(),
            }],
            edge_proposals: vec![SemanticEdgeProposal {
                source: "file:src/a.rs".into(),
                target: "file:src/b.rs".into(),
                relation: "calls".into(),
                confidence_score: 0.99,
                source_file: "src/a.rs".into(),
                line: 1,
                file_content_hash: real_hash,
                rationale: "Verified dynamic hook".into(),
            }],
        };
        std::fs::write(&valid_path, serde_json::to_vec(&valid_overlay).unwrap()).unwrap();
        let ok_report = apply_overlay_to_graph(&graph_path, &valid_path).unwrap();
        assert_eq!(ok_report.accepted_edges, 1);
        assert_eq!(ok_report.accepted_briefs, 1);

        let guard = WorkspacePathGuard::new(dir.path()).unwrap();
        let query_mod = QueryToolsModule::new(Arc::clone(&app), guard, graph_path.clone());
        let comms_res = query_mod.call("lattice_communities", &json!({})).unwrap();
        assert_eq!(
            comms_res["communities"][0]["assisted_brief"]["summary"],
            "Core alpha/beta module"
        );
        let explain_res = query_mod
            .call("lattice_explain", &json!({ "symbol": "alpha" }))
            .unwrap();
        assert_eq!(
            explain_res["assisted_brief"]["summary"],
            "Core alpha/beta module"
        );
    }

    #[cfg(unix)]
    #[test]
    fn apply_overlay_preserves_symlink_rejection_error() {
        let dir = tempdir().unwrap();
        let repo = dir.path().join("repo");
        let out_dir = dir.path().join("out");
        std::fs::create_dir_all(&repo).unwrap();
        let app = LatticeApp::default_builtin().unwrap();
        let graph_path = app
            .build(&BuildRequest {
                root: repo,
                out_dir,
                no_cache: true,
                ..BuildRequest::default()
            })
            .unwrap()
            .graph_path;
        let target = dir.path().join("target.json");
        let link = dir.path().join("link.json");
        std::fs::write(&target, "{}").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = apply_overlay_to_graph(&graph_path, &link).unwrap_err();
        assert!(
            err.to_string().contains("symlink"),
            "expected symlink error, got: {err}"
        );
    }
}
