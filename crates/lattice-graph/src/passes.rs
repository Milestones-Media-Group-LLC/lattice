use crate::clustering::boundary_key;
use crate::index::IndexedGraph;
use anyhow::Result;
use lattice_core::{
    EdgeKind, GodNode, NodeKind, ServiceDescriptor, ServiceKind, SurprisingBridge,
    GRAPH_SCHEMA_VERSION,
};
use petgraph::algo::tarjan_scc;
use petgraph::graph::{DiGraph, NodeIndex};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

/// Structured result produced by a [`AnalysisPass`].
#[derive(Debug, Clone)]
pub enum PassOutput {
    GodNodes(Vec<GodNode>),
    SurprisingBridges(Vec<SurprisingBridge>),
    ImportCycles(Vec<Vec<String>>),
    Extension { key: String, value: Value },
}

/// Pluggable graph analysis microservice contract.
pub trait AnalysisPass: Send + Sync {
    fn descriptor(&self) -> ServiceDescriptor;
    fn run(&self, graph: &IndexedGraph<'_>) -> Result<PassOutput>;
}

impl<T: AnalysisPass + ?Sized> AnalysisPass for Box<T> {
    fn descriptor(&self) -> ServiceDescriptor {
        (**self).descriptor()
    }

    fn run(&self, graph: &IndexedGraph<'_>) -> Result<PassOutput> {
        (**self).run(graph)
    }
}

/// Identifies the highest-degree non-configuration nodes in the graph.
#[derive(Debug, Clone, Copy)]
pub struct GodNodesPass {
    pub limit: usize,
}

impl Default for GodNodesPass {
    fn default() -> Self {
        Self { limit: 15 }
    }
}

impl AnalysisPass for GodNodesPass {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "graph.analysis.god_nodes".to_string(),
            kind: ServiceKind::Analysis,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 10,
            capabilities: vec!["god_nodes".to_string()],
        }
    }

    fn run(&self, graph: &IndexedGraph<'_>) -> Result<PassOutput> {
        let mut in_deg = vec![0usize; graph.nodes.len()];
        let mut out_deg = vec![0usize; graph.nodes.len()];
        for e in graph.edges {
            if let (Some(&u), Some(&v)) = (
                graph.index_by_id.get(&e.source),
                graph.index_by_id.get(&e.target),
            ) {
                out_deg[u] += 1;
                in_deg[v] += 1;
            }
        }

        let mut ranked: Vec<GodNode> = graph
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| !matches!(n.kind, NodeKind::ConfigKey))
            .map(|(i, n)| GodNode {
                id: n.id.clone(),
                label: n.label.clone(),
                kind: n.kind,
                source_file: n.source_file.clone(),
                degree: in_deg[i] + out_deg[i],
                in_degree: in_deg[i],
                out_degree: out_deg[i],
            })
            .filter(|g| g.degree > 0)
            .collect();

        ranked.sort_by(|a, b| b.degree.cmp(&a.degree).then_with(|| a.id.cmp(&b.id)));
        ranked.truncate(self.limit);
        Ok(PassOutput::GodNodes(ranked))
    }
}

/// Identifies non-containment cross-community edges.
#[derive(Debug, Clone, Copy)]
pub struct SurprisingBridgesPass {
    pub limit: usize,
}

impl Default for SurprisingBridgesPass {
    fn default() -> Self {
        Self { limit: 20 }
    }
}

impl AnalysisPass for SurprisingBridgesPass {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "graph.analysis.surprising_bridges".to_string(),
            kind: ServiceKind::Analysis,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 20,
            capabilities: vec!["bridges".to_string()],
        }
    }

    fn run(&self, graph: &IndexedGraph<'_>) -> Result<PassOutput> {
        let mut bridges = Vec::new();
        for e in graph.edges {
            if matches!(e.relation, EdgeKind::Contains) {
                continue;
            }
            let (Some(&u), Some(&v)) = (
                graph.index_by_id.get(&e.source),
                graph.index_by_id.get(&e.target),
            ) else {
                continue;
            };
            let (Some(cu), Some(cv)) = (graph.nodes[u].community, graph.nodes[v].community) else {
                continue;
            };
            if cu != cv {
                bridges.push(SurprisingBridge {
                    source: graph.nodes[u].id.clone(),
                    source_label: graph.nodes[u].label.clone(),
                    target: graph.nodes[v].id.clone(),
                    target_label: graph.nodes[v].label.clone(),
                    source_community: cu,
                    target_community: cv,
                    relation: e.relation,
                    confidence: e.confidence,
                });
            }
        }
        bridges.sort_by(|a, b| {
            a.source_community
                .cmp(&b.source_community)
                .then_with(|| a.target_community.cmp(&b.target_community))
                .then_with(|| a.source.cmp(&b.source))
                .then_with(|| a.target.cmp(&b.target))
                .then_with(|| a.relation.cmp(&b.relation))
        });
        bridges.truncate(self.limit);
        Ok(PassOutput::SurprisingBridges(bridges))
    }
}

/// Detects strongly connected file import cycles via Tarjan's SCC algorithm.
#[derive(Debug, Default, Clone, Copy)]
pub struct ImportCyclesPass;

impl AnalysisPass for ImportCyclesPass {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "graph.analysis.import_cycles".to_string(),
            kind: ServiceKind::Analysis,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 30,
            capabilities: vec!["import_cycles".to_string()],
        }
    }

    fn run(&self, graph: &IndexedGraph<'_>) -> Result<PassOutput> {
        let mut g: DiGraph<usize, ()> = DiGraph::new();
        let mut map: HashMap<usize, NodeIndex> = HashMap::new();
        for e in graph.edges {
            if !matches!(e.relation, EdgeKind::Imports) {
                continue;
            }
            let (Some(&u), Some(&v)) = (
                graph.index_by_id.get(&e.source),
                graph.index_by_id.get(&e.target),
            ) else {
                continue;
            };
            let ui = *map.entry(u).or_insert_with(|| g.add_node(u));
            let vi = *map.entry(v).or_insert_with(|| g.add_node(v));
            g.add_edge(ui, vi, ());
        }

        let mut cycles = Vec::new();
        for scc in tarjan_scc(&g) {
            if scc.len() > 1 {
                let mut names: Vec<String> = scc
                    .into_iter()
                    .map(|ni| graph.nodes[g[ni]].source_file.clone())
                    .collect();
                names.sort();
                names.dedup();
                if names.len() > 1 {
                    cycles.push(names);
                }
            }
        }
        cycles.sort();
        Ok(PassOutput::ImportCycles(cycles))
    }
}

/// Audits cross-boundary edges across top-level crate/package/directory boundaries.
#[derive(Debug, Default, Clone, Copy)]
pub struct BoundaryAuditPass;

impl AnalysisPass for BoundaryAuditPass {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "graph.analysis.boundary_audit".to_string(),
            kind: ServiceKind::Analysis,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 40,
            capabilities: vec!["boundary_audit".to_string()],
        }
    }

    fn run(&self, graph: &IndexedGraph<'_>) -> Result<PassOutput> {
        let mut boundaries: BTreeMap<String, usize> = BTreeMap::new();
        let mut node_boundaries: Vec<String> = Vec::with_capacity(graph.nodes.len());
        for node in graph.nodes {
            let b = boundary_key(&node.source_file);
            *boundaries.entry(b.clone()).or_insert(0) += 1;
            node_boundaries.push(b);
        }

        let mut cross_boundary_edges: usize = 0;
        for e in graph.edges {
            if matches!(e.relation, EdgeKind::Contains) {
                continue;
            }
            let (Some(&u), Some(&v)) = (
                graph.index_by_id.get(&e.source),
                graph.index_by_id.get(&e.target),
            ) else {
                continue;
            };
            if node_boundaries[u] != node_boundaries[v] {
                cross_boundary_edges += 1;
            }
        }

        Ok(PassOutput::Extension {
            key: "boundary_audit".to_string(),
            value: json!({
                "cross_boundary_edges": cross_boundary_edges,
                "boundaries": boundaries,
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::{Confidence, Edge, Node};

    fn node(id: &str, file: &str, comm: Option<usize>) -> Node {
        Node {
            id: id.into(),
            label: id.into(),
            kind: NodeKind::File,
            language: "rust".into(),
            source_file: file.into(),
            line: 1,
            end_line: Some(10),
            community: comm,
            signature: None,
            meta: BTreeMap::new(),
        }
    }

    fn edge(src: &str, dst: &str, rel: EdgeKind, file: &str) -> Edge {
        Edge {
            source: src.into(),
            target: dst.into(),
            relation: rel,
            confidence: Confidence::Extracted,
            confidence_score: 1.0,
            source_file: file.into(),
            line: 1,
            meta: BTreeMap::new(),
        }
    }

    #[test]
    fn passes_produce_deterministic_outputs() {
        let nodes = vec![
            node("a", "crates/a/src/lib.rs", Some(0)),
            node("b", "crates/b/src/lib.rs", Some(1)),
        ];
        let edges = vec![
            edge("a", "b", EdgeKind::Imports, "crates/a/src/lib.rs"),
            edge("b", "a", EdgeKind::Imports, "crates/b/src/lib.rs"),
        ];
        let index_by_id: HashMap<String, usize> = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i))
            .collect();
        let ig = IndexedGraph::new(&nodes, &edges, &index_by_id);

        match GodNodesPass::default().run(&ig).unwrap() {
            PassOutput::GodNodes(g) => assert_eq!(g.len(), 2),
            other => panic!("unexpected output: {other:?}"),
        }
        match SurprisingBridgesPass::default().run(&ig).unwrap() {
            PassOutput::SurprisingBridges(b) => assert_eq!(b.len(), 2),
            other => panic!("unexpected output: {other:?}"),
        }
        match ImportCyclesPass.run(&ig).unwrap() {
            PassOutput::ImportCycles(c) => {
                assert_eq!(c.len(), 1);
                assert_eq!(
                    c[0],
                    vec![
                        "crates/a/src/lib.rs".to_string(),
                        "crates/b/src/lib.rs".to_string()
                    ]
                );
            }
            other => panic!("unexpected output: {other:?}"),
        }
        match BoundaryAuditPass.run(&ig).unwrap() {
            PassOutput::Extension { key, value } => {
                assert_eq!(key, "boundary_audit");
                assert_eq!(value["cross_boundary_edges"], 2);
                assert_eq!(value["boundaries"]["crates/a"], 1);
                assert_eq!(value["boundaries"]["crates/b"], 1);
            }
            other => panic!("unexpected output: {other:?}"),
        }
    }
}
