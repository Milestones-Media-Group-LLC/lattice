use lattice_core::{
    Edge, EdgeKind, GraphDiff, GraphSnapshot, Node, ServiceDescriptor, ServiceKind,
    GRAPH_SCHEMA_VERSION,
};
use std::collections::{BTreeMap, BTreeSet};

/// Pluggable structural snapshot diff microservice contract.
pub trait SnapshotDiffStrategy: Send + Sync {
    fn descriptor(&self) -> ServiceDescriptor;
    fn diff(&self, old: &GraphSnapshot, new: &GraphSnapshot) -> GraphDiff;
}

/// Deterministic structural diff over nodes, edges, and import cycles (`INV-02`).
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultDiffStrategy;

impl SnapshotDiffStrategy for DefaultDiffStrategy {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "graph.diff.default".to_string(),
            kind: ServiceKind::Diff,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 10,
            capabilities: vec!["structural_diff".to_string()],
        }
    }

    fn diff(&self, old: &GraphSnapshot, new: &GraphSnapshot) -> GraphDiff {
        let old_nodes: BTreeMap<&str, &Node> =
            old.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        let new_nodes: BTreeMap<&str, &Node> =
            new.nodes.iter().map(|n| (n.id.as_str(), n)).collect();

        let mut added_nodes: Vec<Node> = new_nodes
            .iter()
            .filter(|(id, _)| !old_nodes.contains_key(*id))
            .map(|(_, n)| (*n).clone())
            .collect();
        added_nodes.sort_by(|a, b| a.id.cmp(&b.id));

        let mut removed_nodes: Vec<Node> = old_nodes
            .iter()
            .filter(|(id, _)| !new_nodes.contains_key(*id))
            .map(|(_, n)| (*n).clone())
            .collect();
        removed_nodes.sort_by(|a, b| a.id.cmp(&b.id));

        let edge_key = |e: &Edge| -> (String, String, EdgeKind) {
            (e.source.clone(), e.target.clone(), e.relation)
        };
        let old_edges: BTreeSet<(String, String, EdgeKind)> =
            old.links.iter().map(edge_key).collect();
        let new_edges: BTreeSet<(String, String, EdgeKind)> =
            new.links.iter().map(edge_key).collect();

        let mut added_edges: Vec<Edge> = new
            .links
            .iter()
            .filter(|e| !old_edges.contains(&edge_key(e)))
            .cloned()
            .collect();
        added_edges.sort_by(|a, b| {
            a.source
                .cmp(&b.source)
                .then_with(|| a.target.cmp(&b.target))
                .then_with(|| a.relation.cmp(&b.relation))
                .then_with(|| a.source_file.cmp(&b.source_file))
                .then_with(|| a.line.cmp(&b.line))
        });

        let mut removed_edges: Vec<Edge> = old
            .links
            .iter()
            .filter(|e| !new_edges.contains(&edge_key(e)))
            .cloned()
            .collect();
        removed_edges.sort_by(|a, b| {
            a.source
                .cmp(&b.source)
                .then_with(|| a.target.cmp(&b.target))
                .then_with(|| a.relation.cmp(&b.relation))
                .then_with(|| a.source_file.cmp(&b.source_file))
                .then_with(|| a.line.cmp(&b.line))
        });

        let normalize_cycles = |cycles: &[Vec<String>]| -> BTreeSet<Vec<String>> {
            cycles
                .iter()
                .map(|c| {
                    let mut sorted = c.clone();
                    sorted.sort();
                    sorted.dedup();
                    sorted
                })
                .collect()
        };
        let old_cycles = normalize_cycles(&old.import_cycles);
        let new_cycles = normalize_cycles(&new.import_cycles);

        let added_cycles: Vec<Vec<String>> = new_cycles.difference(&old_cycles).cloned().collect();
        let resolved_cycles: Vec<Vec<String>> =
            old_cycles.difference(&new_cycles).cloned().collect();

        GraphDiff {
            old_root: old.root.clone(),
            new_root: new.root.clone(),
            added_nodes,
            removed_nodes,
            added_edges,
            removed_edges,
            added_cycles,
            resolved_cycles,
        }
    }
}
