use anyhow::Result;
use lattice_core::{safe_io, GraphSnapshot, SemanticOverlay};
use lattice_graph::{
    apply_semantic_overlay, export_blindspot_dossier, BlindspotDossier, OverlayReport,
};
use std::collections::BTreeMap;
use std::path::Path;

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
    let raw = safe_io::read_non_symlink_to_string(overlay_path)?
        .ok_or_else(|| anyhow::anyhow!("overlay file not found: {}", overlay_path.display()))?;
    let overlay: SemanticOverlay = serde_json::from_str(&raw)?;
    let report = apply_semantic_overlay(&mut snapshot, &overlay, &BTreeMap::new());
    let json = serde_json::to_string_pretty(&snapshot)?;
    safe_io::write_file_atomic(graph_path, json.as_bytes())?;
    Ok(report)
}
