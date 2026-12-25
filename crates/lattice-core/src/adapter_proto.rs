//! Conversions between native `lattice-core` types and `mmg.graph.v1` wire types.

use crate::adapter::FileAnalysis;
use crate::{Confidence, Edge, EdgeKind, FileExtraction, Node, NodeKind, PendingRef};
use anyhow::{anyhow, Result};
use mmg_public_proto::graph::v1 as proto;
use std::collections::BTreeMap;

impl FileAnalysis {
    pub fn to_proto(&self) -> proto::FileAnalysis {
        proto::FileAnalysis {
            source_file: self.extraction.source_file.clone(),
            language: self.extraction.language.clone(),
            content_hash: self.extraction.content_hash.clone(),
            adapter_id: self.extraction.extractor_id.clone(),
            adapter_version: self.extraction.extractor_version.clone(),
            mode: self.mode as i32,
            nodes: self.extraction.nodes.iter().map(node_to_proto).collect(),
            edges: self.extraction.edges.iter().map(edge_to_proto).collect(),
            pending_refs: self
                .extraction
                .pending_refs
                .iter()
                .map(ref_to_proto)
                .collect(),
            unknown_edges: self.unknown_edges.clone(),
            complexity: self.complexity.clone(),
        }
    }

    pub fn from_proto(p: proto::FileAnalysis) -> Result<Self> {
        let mode =
            proto::AdapterRuntime::try_from(p.mode).unwrap_or(proto::AdapterRuntime::Subprocess);
        let mut nodes = Vec::with_capacity(p.nodes.len());
        for n in p.nodes {
            nodes.push(node_from_proto(n)?);
        }
        let mut edges = Vec::with_capacity(p.edges.len());
        for e in p.edges {
            edges.push(edge_from_proto(e)?);
        }
        let mut pending_refs = Vec::with_capacity(p.pending_refs.len());
        for r in p.pending_refs {
            pending_refs.push(ref_from_proto(r)?);
        }
        Ok(Self {
            extraction: FileExtraction {
                source_file: p.source_file,
                language: p.language,
                content_hash: p.content_hash,
                extractor_id: p.adapter_id,
                extractor_version: p.adapter_version,
                nodes,
                edges,
                pending_refs,
            },
            mode,
            unknown_edges: p.unknown_edges,
            complexity: p.complexity,
        })
    }
}

fn node_to_proto(n: &Node) -> proto::ExtractedNode {
    proto::ExtractedNode {
        id: n.id.clone(),
        label: n.label.clone(),
        kind: node_kind_to_proto(n.kind) as i32,
        language: n.language.clone(),
        source_file: n.source_file.clone(),
        line: u32::try_from(n.line).unwrap_or(u32::MAX),
        end_line: n.end_line.and_then(|v| u32::try_from(v).ok()).unwrap_or(0),
        signature: n.signature.clone().unwrap_or_default(),
    }
}

fn node_from_proto(n: proto::ExtractedNode) -> Result<Node> {
    let kind = proto::NodeKind::try_from(n.kind)
        .map_err(|_| anyhow!("unknown proto NodeKind {}", n.kind))?;
    Ok(Node {
        id: n.id,
        label: n.label,
        kind: node_kind_from_proto(kind)?,
        language: n.language,
        source_file: n.source_file,
        line: n.line as usize,
        end_line: (n.end_line > 0).then_some(n.end_line as usize),
        community: None,
        signature: (!n.signature.is_empty()).then_some(n.signature),
        meta: BTreeMap::new(),
    })
}

fn edge_to_proto(e: &Edge) -> proto::ExtractedEdge {
    let conf = match e.confidence {
        Confidence::Extracted => proto::EdgeConfidence::Extracted,
        Confidence::Inferred => proto::EdgeConfidence::Inferred,
        Confidence::Ambiguous => proto::EdgeConfidence::Ambiguous,
    };
    proto::ExtractedEdge {
        source: e.source.clone(),
        target: e.target.clone(),
        relation: edge_kind_to_proto(e.relation) as i32,
        confidence: conf as i32,
        confidence_score: e.confidence_score,
        source_file: e.source_file.clone(),
        line: u32::try_from(e.line).unwrap_or(u32::MAX),
    }
}

fn edge_from_proto(e: proto::ExtractedEdge) -> Result<Edge> {
    let rel = proto::EdgeKind::try_from(e.relation)
        .map_err(|_| anyhow!("unknown proto EdgeKind {}", e.relation))?;
    let conf = match proto::EdgeConfidence::try_from(e.confidence)
        .unwrap_or(proto::EdgeConfidence::Inferred)
    {
        proto::EdgeConfidence::Extracted => Confidence::Extracted,
        proto::EdgeConfidence::Inferred | proto::EdgeConfidence::Unspecified => {
            Confidence::Inferred
        }
        proto::EdgeConfidence::Ambiguous => Confidence::Ambiguous,
    };
    Ok(Edge {
        source: e.source,
        target: e.target,
        relation: edge_kind_from_proto(rel)?,
        confidence: conf,
        confidence_score: e.confidence_score,
        source_file: e.source_file,
        line: e.line as usize,
        meta: BTreeMap::new(),
    })
}

fn ref_to_proto(r: &PendingRef) -> proto::PendingReference {
    proto::PendingReference {
        from_id: r.from_id.clone(),
        target_name: r.target_name.clone(),
        relation: edge_kind_to_proto(r.relation) as i32,
        source_file: r.source_file.clone(),
        line: u32::try_from(r.line).unwrap_or(u32::MAX),
    }
}

fn ref_from_proto(r: proto::PendingReference) -> Result<PendingRef> {
    let rel = proto::EdgeKind::try_from(r.relation)
        .map_err(|_| anyhow!("unknown proto EdgeKind {}", r.relation))?;
    Ok(PendingRef {
        from_id: r.from_id,
        target_name: r.target_name,
        relation: edge_kind_from_proto(rel)?,
        source_file: r.source_file,
        line: r.line as usize,
    })
}

const NODE_KIND_MAP: &[(NodeKind, proto::NodeKind)] = &[
    (NodeKind::File, proto::NodeKind::File),
    (NodeKind::Module, proto::NodeKind::Module),
    (NodeKind::Class, proto::NodeKind::Class),
    (NodeKind::Struct, proto::NodeKind::Struct),
    (NodeKind::Enum, proto::NodeKind::Enum),
    (NodeKind::Trait, proto::NodeKind::Trait),
    (NodeKind::Interface, proto::NodeKind::Interface),
    (NodeKind::Function, proto::NodeKind::Function),
    (NodeKind::Method, proto::NodeKind::Method),
    (NodeKind::Message, proto::NodeKind::Message),
    (NodeKind::Service, proto::NodeKind::Service),
    (NodeKind::Rpc, proto::NodeKind::Rpc),
    (NodeKind::Document, proto::NodeKind::Document),
    (NodeKind::Heading, proto::NodeKind::Heading),
    (NodeKind::ConfigKey, proto::NodeKind::ConfigKey),
];

const EDGE_KIND_MAP: &[(EdgeKind, proto::EdgeKind)] = &[
    (EdgeKind::Contains, proto::EdgeKind::Contains),
    (EdgeKind::Imports, proto::EdgeKind::Imports),
    (EdgeKind::Calls, proto::EdgeKind::Calls),
    (EdgeKind::Inherits, proto::EdgeKind::Inherits),
    (EdgeKind::Implements, proto::EdgeKind::Implements),
    (EdgeKind::References, proto::EdgeKind::References),
    (EdgeKind::Documents, proto::EdgeKind::Documents),
];

fn node_kind_to_proto(k: NodeKind) -> proto::NodeKind {
    NODE_KIND_MAP
        .iter()
        .find_map(|&(nat, pr)| (nat == k).then_some(pr))
        .unwrap_or(proto::NodeKind::Unspecified)
}

fn node_kind_from_proto(k: proto::NodeKind) -> Result<NodeKind> {
    NODE_KIND_MAP
        .iter()
        .find_map(|&(nat, pr)| (pr == k).then_some(nat))
        .ok_or_else(|| anyhow!("unspecified proto NodeKind"))
}

fn edge_kind_to_proto(k: EdgeKind) -> proto::EdgeKind {
    EDGE_KIND_MAP
        .iter()
        .find_map(|&(nat, pr)| (nat == k).then_some(pr))
        .unwrap_or(proto::EdgeKind::Unspecified)
}

fn edge_kind_from_proto(k: proto::EdgeKind) -> Result<EdgeKind> {
    EDGE_KIND_MAP
        .iter()
        .find_map(|&(nat, pr)| (pr == k).then_some(nat))
        .ok_or_else(|| anyhow!("unspecified proto EdgeKind"))
}
