use lattice_core::{
    compute_community_members_sha256, CommunityBrief, Confidence, Edge, EdgeKind, GraphSnapshot,
    NodeKind, SemanticEdgeProposal, SemanticOverlay, MAX_OVERLAY_BRIEFS, MAX_OVERLAY_CONFIDENCE,
    MAX_OVERLAY_EDGE_PROPOSALS, MAX_OVERLAY_GENERATOR_BYTES, MAX_OVERLAY_TEXT_BYTES,
    MIN_OVERLAY_CONFIDENCE, OVERLAY_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlindspotEdge {
    pub source: String,
    pub target: String,
    pub relation: String,
    pub source_file: String,
    pub line: usize,
    pub file_content_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlindspotCommunity {
    pub community_id: usize,
    pub label: String,
    pub members_sha256: String,
    pub size: usize,
    pub sample_nodes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlindspotDossier {
    pub schema_version: u32,
    pub ambiguous_edges: Vec<BlindspotEdge>,
    pub unlabeled_communities: Vec<BlindspotCommunity>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayReport {
    pub accepted_edges: usize,
    pub rejected_edges: usize,
    pub accepted_briefs: usize,
    pub rejected_briefs: usize,
    pub reasons: BTreeMap<String, usize>,
}

impl OverlayReport {
    fn reject_edge(&mut self, reason: &str) {
        self.rejected_edges += 1;
        *self.reasons.entry(reason.to_string()).or_insert(0) += 1;
    }

    fn reject_brief(&mut self, reason: &str) {
        self.rejected_briefs += 1;
        *self.reasons.entry(reason.to_string()).or_insert(0) += 1;
    }

    fn reject_all(&mut self, reason: &str, overlay: &SemanticOverlay) {
        *self.reasons.entry(reason.to_string()).or_insert(0) += 1;
        self.rejected_edges = overlay.edge_proposals.len();
        self.rejected_briefs = overlay.community_briefs.len();
    }
}

fn has_unsafe_text_with_limit(text: &str, max_bytes: usize) -> bool {
    text.trim().is_empty()
        || text.len() > max_bytes
        || text.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '\u{061C}'
                        | '\u{200B}'
                        | '\u{200E}'
                        | '\u{200F}'
                        | '\u{202A}'..='\u{202E}'
                        | '\u{2060}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{FEFF}'
                )
        })
}

fn has_unsafe_text(text: &str) -> bool {
    has_unsafe_text_with_limit(text, MAX_OVERLAY_TEXT_BYTES)
}

fn parse_edge_kind(raw: &str) -> Option<EdgeKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "contains" => Some(EdgeKind::Contains),
        "imports" => Some(EdgeKind::Imports),
        "calls" => Some(EdgeKind::Calls),
        "inherits" => Some(EdgeKind::Inherits),
        "implements" => Some(EdgeKind::Implements),
        "references" => Some(EdgeKind::References),
        "documents" => Some(EdgeKind::Documents),
        _ => None,
    }
}

fn collect_snapshot_file_hashes(snapshot: &GraphSnapshot) -> BTreeMap<String, String> {
    let mut hashes = BTreeMap::new();
    for node in &snapshot.nodes {
        if !matches!(node.kind, NodeKind::File | NodeKind::Document) {
            continue;
        }
        if let Some(hash) = node.meta.get("content_hash").and_then(Value::as_str) {
            if !hash.trim().is_empty() {
                hashes.insert(node.source_file.clone(), hash.to_string());
            }
        }
    }
    hashes
}

fn check_proposal_basics(
    p: &SemanticEdgeProposal,
    node_ids: &BTreeSet<&str>,
    file_hashes: &BTreeMap<String, String>,
) -> Result<(EdgeKind, f32), &'static str> {
    if p.source == p.target {
        return Err("self_loop");
    }
    if !node_ids.contains(p.source.as_str()) || !node_ids.contains(p.target.as_str()) {
        return Err("unknown_node");
    }
    if p.line == 0 || p.source_file.trim().is_empty() {
        return Err("invalid_location");
    }
    if has_unsafe_text(&p.rationale) || has_unsafe_text(&p.source_file) {
        return Err("unsafe_text");
    }
    if !p.confidence_score.is_finite() {
        return Err("non_finite_score");
    }
    let Some(relation) = parse_edge_kind(&p.relation) else {
        return Err("invalid_relation");
    };
    if p.file_content_hash.trim().is_empty() {
        return Err("missing_file_hash");
    }
    let Some(expected) = file_hashes.get(&p.source_file) else {
        return Err("unknown_source_file_hash");
    };
    if expected != &p.file_content_hash {
        return Err("stale_file_hash");
    }
    let clamped = p
        .confidence_score
        .clamp(MIN_OVERLAY_CONFIDENCE, MAX_OVERLAY_CONFIDENCE);
    Ok((relation, clamped))
}

fn apply_briefs(
    snapshot: &mut GraphSnapshot,
    briefs: &[CommunityBrief],
    report: &mut OverlayReport,
) {
    let mut accepted: BTreeMap<String, Value> = snapshot
        .extensions
        .get("community_briefs")
        .and_then(Value::as_object)
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();

    let communities: BTreeMap<usize, &lattice_core::Community> =
        snapshot.communities.iter().map(|c| (c.id, c)).collect();

    for brief in briefs {
        let Some(comm) = communities.get(&brief.community_id) else {
            report.reject_brief("unknown_community");
            continue;
        };
        if has_unsafe_text(&brief.summary) {
            report.reject_brief("unsafe_text");
            continue;
        }
        let expected = compute_community_members_sha256(&comm.node_ids);
        if brief.members_sha256 != expected {
            report.reject_brief("stale_community_hash");
            continue;
        }
        accepted.insert(
            brief.community_id.to_string(),
            json!({
                "community_id": brief.community_id,
                "members_sha256": brief.members_sha256,
                "summary": brief.summary.trim(),
                "confidence": "INFERRED",
                "provenance": "assisted_overlay",
            }),
        );
        report.accepted_briefs += 1;
    }

    if !accepted.is_empty() {
        let obj: serde_json::Map<String, Value> = accepted.into_iter().collect();
        snapshot
            .extensions
            .insert("community_briefs".to_string(), Value::Object(obj));
    }
}

fn recompute_link_stats(snapshot: &mut GraphSnapshot) {
    snapshot.links.sort_by(|a, b| {
        a.source
            .cmp(&b.source)
            .then_with(|| a.target.cmp(&b.target))
            .then_with(|| a.relation.cmp(&b.relation))
            .then_with(|| a.source_file.cmp(&b.source_file))
            .then_with(|| a.line.cmp(&b.line))
    });
    snapshot.stats.total_edges = snapshot.links.len();
    snapshot.stats.extracted_edges = snapshot
        .links
        .iter()
        .filter(|e| e.confidence == Confidence::Extracted)
        .count();
    snapshot.stats.inferred_edges = snapshot
        .links
        .iter()
        .filter(|e| e.confidence == Confidence::Inferred)
        .count();
    snapshot.stats.ambiguous_edges = snapshot
        .links
        .iter()
        .filter(|e| e.confidence == Confidence::Ambiguous)
        .count();
}

/// Apply an optional semantic overlay while enforcing `INFERRED`-only epistemic bounds.
/// Never overwrites deterministic `EXTRACTED` or `INFERRED` edges and fails closed on
/// missing/stale file hashes, invalid generators, schema caps, dangling nodes, and unsafe text.
pub fn apply_semantic_overlay(
    snapshot: &mut GraphSnapshot,
    overlay: &SemanticOverlay,
    explicit_file_hashes: &BTreeMap<String, String>,
) -> OverlayReport {
    let mut report = OverlayReport::default();
    if overlay.schema_version != OVERLAY_SCHEMA_VERSION {
        report.reject_all("unsupported_schema_version", overlay);
        return report;
    }
    if has_unsafe_text_with_limit(&overlay.generator, MAX_OVERLAY_GENERATOR_BYTES) {
        report.reject_all("invalid_generator", overlay);
        return report;
    }
    if overlay.community_briefs.len() > MAX_OVERLAY_BRIEFS {
        report.reject_all("too_many_community_briefs", overlay);
        return report;
    }
    if overlay.edge_proposals.len() > MAX_OVERLAY_EDGE_PROPOSALS {
        report.reject_all("too_many_edge_proposals", overlay);
        return report;
    }

    let mut file_hashes = collect_snapshot_file_hashes(snapshot);
    for (k, v) in explicit_file_hashes {
        file_hashes.insert(k.clone(), v.clone());
    }

    apply_briefs(snapshot, &overlay.community_briefs, &mut report);

    let node_ids: BTreeSet<&str> = snapshot.nodes.iter().map(|n| n.id.as_str()).collect();
    let extracted_triples: BTreeSet<(String, String, EdgeKind)> = snapshot
        .links
        .iter()
        .filter(|e| e.confidence == Confidence::Extracted)
        .map(|e| (e.source.clone(), e.target.clone(), e.relation))
        .collect();
    let deterministic_inferred_triples: BTreeSet<(String, String, EdgeKind)> = snapshot
        .links
        .iter()
        .filter(|e| {
            e.confidence == Confidence::Inferred
                && e.meta.get("provenance").and_then(Value::as_str) != Some("assisted_overlay")
        })
        .map(|e| (e.source.clone(), e.target.clone(), e.relation))
        .collect();

    let generator = overlay.generator.trim();
    for proposal in &overlay.edge_proposals {
        let (relation, clamped_score) =
            match check_proposal_basics(proposal, &node_ids, &file_hashes) {
                Ok(v) => v,
                Err(reason) => {
                    report.reject_edge(reason);
                    continue;
                }
            };
        let key = (proposal.source.clone(), proposal.target.clone(), relation);
        if extracted_triples.contains(&key) {
            report.reject_edge("extracted_edge_protected");
            continue;
        }
        if deterministic_inferred_triples.contains(&key) {
            report.reject_edge("deterministic_edge_protected");
            continue;
        }
        let mut meta = BTreeMap::new();
        meta.insert("provenance".to_string(), json!("assisted_overlay"));
        meta.insert("rationale".to_string(), json!(proposal.rationale.trim()));
        meta.insert("generator".to_string(), json!(generator));
        snapshot
            .links
            .retain(|e| !(e.source == key.0 && e.target == key.1 && e.relation == key.2));
        snapshot.links.push(Edge {
            source: key.0,
            target: key.1,
            relation,
            confidence: Confidence::Inferred,
            confidence_score: clamped_score,
            source_file: proposal.source_file.clone(),
            line: proposal.line,
            meta,
        });
        report.accepted_edges += 1;
    }

    recompute_link_stats(snapshot);
    report
}

/// Export a deterministic, bounded dossier of `AMBIGUOUS` edges and largest unlabeled communities.
pub fn export_blindspot_dossier(
    snapshot: &GraphSnapshot,
    max_items: usize,
    max_bytes: usize,
) -> BlindspotDossier {
    let file_hashes = collect_snapshot_file_hashes(snapshot);
    let mut dossier = BlindspotDossier {
        schema_version: OVERLAY_SCHEMA_VERSION,
        ambiguous_edges: Vec::new(),
        unlabeled_communities: Vec::new(),
    };
    if max_items == 0 || max_bytes == 0 {
        return dossier;
    }

    let mut edges: Vec<&Edge> = snapshot
        .links
        .iter()
        .filter(|e| e.confidence == Confidence::Ambiguous)
        .collect();
    edges.sort_by(|a, b| {
        a.source
            .cmp(&b.source)
            .then_with(|| a.target.cmp(&b.target))
            .then_with(|| a.source_file.cmp(&b.source_file))
            .then_with(|| a.line.cmp(&b.line))
    });

    for edge in edges.into_iter().take(max_items) {
        let candidate = BlindspotEdge {
            source: edge.source.clone(),
            target: edge.target.clone(),
            relation: format!("{:?}", edge.relation).to_ascii_lowercase(),
            source_file: edge.source_file.clone(),
            line: edge.line,
            file_content_hash: file_hashes.get(&edge.source_file).cloned(),
        };
        dossier.ambiguous_edges.push(candidate);
        if serde_json::to_vec(&dossier).is_ok_and(|b| b.len() > max_bytes) {
            dossier.ambiguous_edges.pop();
            break;
        }
    }

    let briefed = snapshot
        .extensions
        .get("community_briefs")
        .and_then(Value::as_object);
    let mut comms: Vec<&lattice_core::Community> = snapshot
        .communities
        .iter()
        .filter(|c| briefed.is_none_or(|b| !b.contains_key(&c.id.to_string())))
        .collect();
    comms.sort_by(|a, b| {
        b.node_ids
            .len()
            .cmp(&a.node_ids.len())
            .then(a.id.cmp(&b.id))
    });

    for comm in comms.into_iter().take(max_items) {
        let mut sample_nodes: Vec<String> = comm.node_ids.to_vec();
        sample_nodes.sort();
        sample_nodes.truncate(6);
        dossier.unlabeled_communities.push(BlindspotCommunity {
            community_id: comm.id,
            label: comm.label.clone(),
            members_sha256: compute_community_members_sha256(&comm.node_ids),
            size: comm.node_ids.len(),
            sample_nodes,
        });
        if serde_json::to_vec(&dossier).is_ok_and(|b| b.len() > max_bytes) {
            dossier.unlabeled_communities.pop();
            break;
        }
    }

    dossier
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::{Community, GraphStats, Node};

    fn sample_snapshot() -> GraphSnapshot {
        let mut file_meta = BTreeMap::new();
        file_meta.insert("content_hash".to_string(), json!("a".repeat(64)));
        let n1 = Node {
            id: "file:a.rs".into(),
            label: "a.rs".into(),
            kind: NodeKind::File,
            language: "rust".into(),
            source_file: "a.rs".into(),
            line: 1,
            end_line: Some(10),
            community: Some(0),
            signature: None,
            meta: file_meta,
        };
        let n2 = Node {
            id: "file:b.rs".into(),
            label: "b.rs".into(),
            kind: NodeKind::File,
            language: "rust".into(),
            source_file: "b.rs".into(),
            line: 1,
            end_line: Some(10),
            community: Some(0),
            signature: None,
            meta: BTreeMap::new(),
        };
        let n3 = Node {
            id: "file:c.rs".into(),
            label: "c.rs".into(),
            kind: NodeKind::File,
            language: "rust".into(),
            source_file: "c.rs".into(),
            line: 1,
            end_line: Some(10),
            community: Some(0),
            signature: None,
            meta: BTreeMap::new(),
        };
        let members = vec!["file:a.rs".into(), "file:b.rs".into(), "file:c.rs".into()];
        GraphSnapshot {
            directed: true,
            multigraph: false,
            schema_version: "1.0".into(),
            root: ".".into(),
            stats: GraphStats {
                total_files: 3,
                total_nodes: 3,
                total_edges: 2,
                extracted_edges: 1,
                inferred_edges: 0,
                ambiguous_edges: 1,
                communities: 1,
                languages: BTreeMap::new(),
            },
            nodes: vec![n1, n2, n3],
            links: vec![
                Edge {
                    source: "file:a.rs".into(),
                    target: "file:b.rs".into(),
                    relation: EdgeKind::Imports,
                    confidence: Confidence::Extracted,
                    confidence_score: 1.0,
                    source_file: "a.rs".into(),
                    line: 1,
                    meta: BTreeMap::new(),
                },
                Edge {
                    source: "file:b.rs".into(),
                    target: "file:c.rs".into(),
                    relation: EdgeKind::Calls,
                    confidence: Confidence::Ambiguous,
                    confidence_score: 0.3,
                    source_file: "b.rs".into(),
                    line: 4,
                    meta: BTreeMap::new(),
                },
            ],
            communities: vec![Community {
                id: 0,
                label: "core".into(),
                node_ids: members,
                cohesion: 0.8,
                languages: vec!["rust".into()],
            }],
            god_nodes: vec![],
            surprising_bridges: vec![],
            import_cycles: vec![],
            diagnostics: vec![],
            extensions: BTreeMap::new(),
            meta: BTreeMap::new(),
        }
    }

    #[test]
    fn overlay_enforces_inferred_ceiling_and_protects_extracted_edges() {
        let mut snap = sample_snapshot();
        let comm_hash = compute_community_members_sha256(&snap.communities[0].node_ids);
        let overlay = SemanticOverlay {
            schema_version: OVERLAY_SCHEMA_VERSION,
            generator: "test".into(),
            community_briefs: vec![CommunityBrief {
                community_id: 0,
                members_sha256: comm_hash,
                summary: "Core routing".into(),
            }],
            edge_proposals: vec![
                SemanticEdgeProposal {
                    source: "file:a.rs".into(),
                    target: "file:c.rs".into(),
                    relation: "calls".into(),
                    confidence_score: 1.0,
                    source_file: "a.rs".into(),
                    line: 5,
                    file_content_hash: "a".repeat(64),
                    rationale: "Dynamic dispatch".into(),
                },
                SemanticEdgeProposal {
                    source: "file:a.rs".into(),
                    target: "file:b.rs".into(),
                    relation: "imports".into(),
                    confidence_score: 0.5,
                    source_file: "a.rs".into(),
                    line: 1,
                    file_content_hash: "a".repeat(64),
                    rationale: "Should not overwrite extracted".into(),
                },
            ],
        };
        let report = apply_semantic_overlay(&mut snap, &overlay, &BTreeMap::new());
        assert_eq!(report.accepted_edges, 1);
        assert_eq!(report.rejected_edges, 1);
        assert_eq!(report.accepted_briefs, 1);
        let added = snap
            .links
            .iter()
            .find(|e| e.source == "file:a.rs" && e.target == "file:c.rs")
            .unwrap();
        assert_eq!(added.confidence, Confidence::Inferred);
        assert!((added.confidence_score - MAX_OVERLAY_CONFIDENCE).abs() < f32::EPSILON);
        assert_eq!(
            added.meta.get("provenance").and_then(Value::as_str),
            Some("assisted_overlay")
        );
        let protected = snap
            .links
            .iter()
            .find(|e| e.source == "file:a.rs" && e.target == "file:b.rs")
            .unwrap();
        assert_eq!(protected.confidence, Confidence::Extracted);
    }

    #[test]
    fn overlay_rejects_stale_hash_dangling_node_and_bidi_text() {
        let mut snap = sample_snapshot();
        let overlay = SemanticOverlay {
            schema_version: OVERLAY_SCHEMA_VERSION,
            generator: "test".into(),
            community_briefs: vec![CommunityBrief {
                community_id: 0,
                members_sha256: "f".repeat(64),
                summary: "Stale".into(),
            }],
            edge_proposals: vec![
                SemanticEdgeProposal {
                    source: "file:a.rs".into(),
                    target: "file:c.rs".into(),
                    relation: "calls".into(),
                    confidence_score: 0.6,
                    source_file: "a.rs".into(),
                    line: 2,
                    file_content_hash: "b".repeat(64),
                    rationale: "stale file".into(),
                },
                SemanticEdgeProposal {
                    source: "file:missing.rs".into(),
                    target: "file:c.rs".into(),
                    relation: "calls".into(),
                    confidence_score: 0.6,
                    source_file: "a.rs".into(),
                    line: 2,
                    file_content_hash: "a".repeat(64),
                    rationale: "dangling".into(),
                },
                SemanticEdgeProposal {
                    source: "file:a.rs".into(),
                    target: "file:c.rs".into(),
                    relation: "calls".into(),
                    confidence_score: 0.6,
                    source_file: "a.rs".into(),
                    line: 2,
                    file_content_hash: "a".repeat(64),
                    rationale: "bidi \u{202E} attack".into(),
                },
            ],
        };
        let report = apply_semantic_overlay(&mut snap, &overlay, &BTreeMap::new());
        assert_eq!(report.accepted_edges, 0);
        assert_eq!(report.rejected_edges, 3);
        assert_eq!(report.rejected_briefs, 1);
        assert_eq!(report.reasons.get("stale_file_hash"), Some(&1));
        assert_eq!(report.reasons.get("unknown_node"), Some(&1));
        assert_eq!(report.reasons.get("unsafe_text"), Some(&1));
        assert_eq!(report.reasons.get("stale_community_hash"), Some(&1));
    }

    #[test]
    fn dossier_export_is_deterministic_and_bounded() {
        let snap = sample_snapshot();
        let d1 = export_blindspot_dossier(&snap, 5, 4096);
        let d2 = export_blindspot_dossier(&snap, 5, 4096);
        assert_eq!(d1, d2);
        assert_eq!(d1.ambiguous_edges.len(), 1);
        assert_eq!(d1.unlabeled_communities.len(), 1);
        let tiny = export_blindspot_dossier(&snap, 5, 16);
        assert!(tiny.ambiguous_edges.is_empty());
    }

    #[test]
    fn overlay_fails_closed_on_missing_or_unknown_file_hash_and_protects_deterministic_inferred() {
        let mut snap = sample_snapshot();
        snap.links.push(Edge {
            source: "file:a.rs".into(),
            target: "file:c.rs".into(),
            relation: EdgeKind::References,
            confidence: Confidence::Inferred,
            confidence_score: 0.70,
            source_file: "a.rs".into(),
            line: 2,
            meta: BTreeMap::new(),
        });
        let overlay = SemanticOverlay {
            schema_version: OVERLAY_SCHEMA_VERSION,
            generator: "test".into(),
            community_briefs: vec![],
            edge_proposals: vec![
                SemanticEdgeProposal {
                    source: "file:a.rs".into(),
                    target: "file:c.rs".into(),
                    relation: "calls".into(),
                    confidence_score: 0.6,
                    source_file: "b.rs".into(), // b.rs has no content_hash in sample_snapshot
                    line: 2,
                    file_content_hash: "a".repeat(64),
                    rationale: "unhashed file must fail closed".into(),
                },
                SemanticEdgeProposal {
                    source: "file:a.rs".into(),
                    target: "file:c.rs".into(),
                    relation: "references".into(),
                    confidence_score: 0.75,
                    source_file: "a.rs".into(),
                    line: 2,
                    file_content_hash: "a".repeat(64),
                    rationale: "must not overwrite deterministic inferred edge".into(),
                },
                SemanticEdgeProposal {
                    source: "file:a.rs".into(),
                    target: "file:c.rs".into(),
                    relation: "calls".into(),
                    confidence_score: 0.6,
                    source_file: "a.rs".into(),
                    line: 2,
                    file_content_hash: String::new(),
                    rationale: "empty hash must fail closed".into(),
                },
            ],
        };
        let report = apply_semantic_overlay(&mut snap, &overlay, &BTreeMap::new());
        assert_eq!(report.accepted_edges, 0);
        assert_eq!(report.rejected_edges, 3);
        assert_eq!(report.reasons.get("unknown_source_file_hash"), Some(&1));
        assert_eq!(report.reasons.get("deterministic_edge_protected"), Some(&1));
        assert_eq!(report.reasons.get("missing_file_hash"), Some(&1));
    }

    #[test]
    fn overlay_rejects_invalid_generator_and_arabic_letter_mark() {
        let mut snap = sample_snapshot();
        let bad_gen = SemanticOverlay {
            schema_version: OVERLAY_SCHEMA_VERSION,
            generator: "bad\u{061C}gen".into(),
            community_briefs: vec![],
            edge_proposals: vec![],
        };
        let r = apply_semantic_overlay(&mut snap, &bad_gen, &BTreeMap::new());
        assert_eq!(r.reasons.get("invalid_generator"), Some(&1));

        let empty_gen = SemanticOverlay {
            schema_version: OVERLAY_SCHEMA_VERSION,
            generator: "   ".into(),
            community_briefs: vec![],
            edge_proposals: vec![],
        };
        let r2 = apply_semantic_overlay(&mut snap, &empty_gen, &BTreeMap::new());
        assert_eq!(r2.reasons.get("invalid_generator"), Some(&1));
    }
}
