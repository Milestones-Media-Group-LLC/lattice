use anyhow::Result;
use lattice_core::{
    Community, Edge, EdgeKind, ExportBundle, ExportOptions, GraphExporter, GraphSnapshot, Node,
    ServiceDescriptor, ServiceKind,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

const MAX_MERMAID_EDGES: usize = 80;

/// Exports a [`GraphSnapshot`] as a deterministic Mermaid `flowchart LR` diagram (`graph.mmd`).
#[derive(Debug, Default, Clone, Copy)]
pub struct MermaidExporter;

impl GraphExporter for MermaidExporter {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "exporter.mermaid".to_string(),
            kind: ServiceKind::Exporter,
            version: "0.1.0".to_string(),
            contract_req: "^1.0".to_string(),
            priority: 70,
            capabilities: vec!["mermaid".to_string(), "diagram".to_string()],
        }
    }

    fn format_id(&self) -> &'static str {
        "mermaid"
    }

    fn export(&self, snap: &GraphSnapshot, _opts: &ExportOptions) -> Result<ExportBundle> {
        let mut out = String::from("flowchart LR\n");

        if snap.links.len() > MAX_MERMAID_EDGES && !snap.communities.is_empty() {
            if render_community_summary(snap, &mut out) {
                return Ok(ExportBundle::Single {
                    filename: "graph.mmd".to_string(),
                    bytes: out.into_bytes(),
                });
            }
        }

        render_node_edges(snap, &mut out);

        Ok(ExportBundle::Single {
            filename: "graph.mmd".to_string(),
            bytes: out.into_bytes(),
        })
    }
}

fn render_community_summary(snap: &GraphSnapshot, out: &mut String) -> bool {
    let mut node_comm: BTreeMap<&str, usize> = BTreeMap::new();
    for node in &snap.nodes {
        if let Some(cid) = node.community {
            node_comm.insert(node.id.as_str(), cid);
        }
    }
    let mut comm_by_id: BTreeMap<usize, &Community> = BTreeMap::new();
    for c in &snap.communities {
        comm_by_id.insert(c.id, c);
        for nid in &c.node_ids {
            node_comm.entry(nid.as_str()).or_insert(c.id);
        }
    }

    let mut agg: BTreeMap<(usize, usize, EdgeKind), usize> = BTreeMap::new();
    for e in &snap.links {
        if let (Some(&sc), Some(&tc)) = (
            node_comm.get(e.source.as_str()),
            node_comm.get(e.target.as_str()),
        ) {
            if sc != tc {
                *agg.entry((sc, tc, e.relation)).or_insert(0) += 1;
            }
        }
    }
    if agg.is_empty() {
        return false;
    }

    let mut sorted_edges: Vec<((usize, usize, EdgeKind), usize)> = agg.into_iter().collect();
    sorted_edges.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    sorted_edges.truncate(MAX_MERMAID_EDGES);

    let mut used_comms: BTreeSet<usize> = BTreeSet::new();
    for ((sc, tc, _), _) in &sorted_edges {
        used_comms.insert(*sc);
        used_comms.insert(*tc);
    }

    for cid in used_comms {
        if let Some(c) = comm_by_id.get(&cid) {
            let _ = writeln!(
                out,
                "  C{cid}[\"C{cid}: {} ({} nodes)\"]",
                mermaid_label(&c.label),
                c.node_ids.len()
            );
        } else {
            let _ = writeln!(out, "  C{cid}[\"C{cid}\"]");
        }
    }

    for ((sc, tc, rel), count) in sorted_edges {
        let _ = writeln!(
            out,
            "  C{sc} -->|\"{} ({count})\"| C{tc}",
            edge_kind_str(rel)
        );
    }
    true
}

fn render_node_edges(snap: &GraphSnapshot, out: &mut String) {
    let node_by_id: BTreeMap<&str, &Node> = snap.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut edges: Vec<&Edge> = snap.links.iter().collect();
    edges.sort_by(|a, b| {
        b.confidence
            .cmp(&a.confidence)
            .then_with(|| a.source.cmp(&b.source))
            .then_with(|| a.target.cmp(&b.target))
            .then_with(|| a.relation.cmp(&b.relation))
            .then_with(|| a.line.cmp(&b.line))
    });
    edges.truncate(MAX_MERMAID_EDGES);

    let mut used_ids: BTreeSet<&str> = BTreeSet::new();
    for e in &edges {
        used_ids.insert(e.source.as_str());
        used_ids.insert(e.target.as_str());
    }
    if used_ids.is_empty() {
        for n in snap.nodes.iter().take(MAX_MERMAID_EDGES) {
            used_ids.insert(n.id.as_str());
        }
    }

    let mut alias_map: BTreeMap<&str, String> = BTreeMap::new();
    for (idx, nid) in used_ids.iter().enumerate() {
        let alias = format!("n{idx}");
        let label = node_by_id
            .get(nid)
            .map(|n| n.label.as_str())
            .unwrap_or(*nid);
        let _ = writeln!(out, "  {alias}[\"{}\"]", mermaid_label(label));
        alias_map.insert(*nid, alias);
    }

    for e in edges {
        if let (Some(src), Some(tgt)) = (
            alias_map.get(e.source.as_str()),
            alias_map.get(e.target.as_str()),
        ) {
            let _ = writeln!(out, "  {src} -->|{}| {tgt}", edge_kind_str(e.relation));
        }
    }
}

fn mermaid_label(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => out.push('\''),
            '[' => out.push('('),
            ']' => out.push(')'),
            '<' | '>' => out.push('_'),
            '\n' | '\r' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

const fn edge_kind_str(kind: EdgeKind) -> &'static str {
    match kind {
        EdgeKind::Contains => "contains",
        EdgeKind::Imports => "imports",
        EdgeKind::Calls => "calls",
        EdgeKind::Inherits => "inherits",
        EdgeKind::Implements => "implements",
        EdgeKind::References => "references",
        EdgeKind::Documents => "documents",
    }
}
