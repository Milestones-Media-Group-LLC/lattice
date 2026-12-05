use anyhow::Result;
use lattice_core::{
    Confidence, Edge, EdgeKind, ExportBundle, ExportOptions, GraphExporter, GraphSnapshot, Node,
    NodeKind, ServiceDescriptor, ServiceKind,
};
use std::fmt::Write as _;

/// Exports a [`GraphSnapshot`] as deterministic Neo4j Cypher `MERGE` statements (`graph.cypher`).
#[derive(Debug, Default, Clone, Copy)]
pub struct CypherExporter;

impl GraphExporter for CypherExporter {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "exporter.cypher".to_string(),
            kind: ServiceKind::Exporter,
            version: "0.1.0".to_string(),
            contract_req: "^1.0".to_string(),
            priority: 60,
            capabilities: vec!["cypher".to_string(), "neo4j".to_string()],
        }
    }

    fn format_id(&self) -> &'static str {
        "cypher"
    }

    fn export(&self, snap: &GraphSnapshot, _opts: &ExportOptions) -> Result<ExportBundle> {
        let mut nodes: Vec<&Node> = snap.nodes.iter().collect();
        nodes.sort_by(|a, b| a.id.cmp(&b.id));

        let mut edges: Vec<&Edge> = snap.links.iter().collect();
        edges.sort_by(|a, b| {
            a.source
                .cmp(&b.source)
                .then_with(|| a.target.cmp(&b.target))
                .then_with(|| a.relation.cmp(&b.relation))
                .then_with(|| a.source_file.cmp(&b.source_file))
                .then_with(|| a.line.cmp(&b.line))
        });

        let mut out = String::new();
        let _ = writeln!(
            out,
            "// Lattice Knowledge Graph Neo4j Cypher Export (schema {})",
            snap.schema_version
        );

        for n in nodes {
            let comm_clause = match n.community {
                Some(cid) => format!(", n.community = {cid}"),
                None => String::new(),
            };
            let _ = writeln!(
                out,
                "MERGE (n:Node {{id: '{}'}}) SET n.label = '{}', n.kind = '{}', n.language = '{}', n.source_file = '{}', n.line = {}{};",
                cypher_escape(&n.id),
                cypher_escape(&n.label),
                node_kind_str(n.kind),
                cypher_escape(&n.language),
                cypher_escape(&n.source_file),
                n.line,
                comm_clause
            );
        }

        for e in edges {
            let rel_type = edge_kind_cypher(e.relation);
            let _ = writeln!(
                out,
                "MATCH (a:Node {{id: '{}'}}), (b:Node {{id: '{}'}}) MERGE (a)-[r:{rel_type} {{source_file: '{}', line: {}}}]->(b) SET r.confidence = '{}', r.confidence_score = {:.4};",
                cypher_escape(&e.source),
                cypher_escape(&e.target),
                cypher_escape(&e.source_file),
                e.line,
                confidence_str(e.confidence),
                e.confidence_score
            );
        }

        Ok(ExportBundle::Single {
            filename: "graph.cypher".to_string(),
            bytes: out.into_bytes(),
        })
    }
}

/// Pure-Rust Cypher single-quoted string literal escaping.
pub fn cypher_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

const fn node_kind_str(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::File => "file",
        NodeKind::Module => "module",
        NodeKind::Class => "class",
        NodeKind::Struct => "struct",
        NodeKind::Enum => "enum",
        NodeKind::Trait => "trait",
        NodeKind::Interface => "interface",
        NodeKind::Function => "function",
        NodeKind::Method => "method",
        NodeKind::Message => "message",
        NodeKind::Service => "service",
        NodeKind::Rpc => "rpc",
        NodeKind::Document => "document",
        NodeKind::Heading => "heading",
        NodeKind::ConfigKey => "config_key",
    }
}

const fn edge_kind_cypher(kind: EdgeKind) -> &'static str {
    match kind {
        EdgeKind::Contains => "CONTAINS",
        EdgeKind::Imports => "IMPORTS",
        EdgeKind::Calls => "CALLS",
        EdgeKind::Inherits => "INHERITS",
        EdgeKind::Implements => "IMPLEMENTS",
        EdgeKind::References => "REFERENCES",
        EdgeKind::Documents => "DOCUMENTS",
    }
}

const fn confidence_str(conf: Confidence) -> &'static str {
    match conf {
        Confidence::Extracted => "EXTRACTED",
        Confidence::Inferred => "INFERRED",
        Confidence::Ambiguous => "AMBIGUOUS",
    }
}
