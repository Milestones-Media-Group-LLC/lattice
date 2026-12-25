use mmg_public_proto::graph::v1 as proto;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const OVERLAY_SCHEMA_VERSION: u32 = mmg_public_proto::GRAPH_OVERLAY_SCHEMA_VERSION;
pub const MAX_OVERLAY_TEXT_BYTES: usize = 256;
pub const MAX_OVERLAY_GENERATOR_BYTES: usize = 128;
pub const MAX_OVERLAY_BRIEFS: usize = 256;
pub const MAX_OVERLAY_EDGE_PROPOSALS: usize = 512;
pub const MIN_OVERLAY_CONFIDENCE: f32 = 0.10;
pub const MAX_OVERLAY_CONFIDENCE: f32 = 0.75;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommunityBrief {
    pub community_id: usize,
    pub members_sha256: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticEdgeProposal {
    pub source: String,
    pub target: String,
    pub relation: String,
    pub confidence_score: f32,
    pub source_file: String,
    pub line: usize,
    pub file_content_hash: String,
    pub rationale: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticOverlay {
    pub schema_version: u32,
    pub generator: String,
    #[serde(default)]
    pub community_briefs: Vec<CommunityBrief>,
    #[serde(default)]
    pub edge_proposals: Vec<SemanticEdgeProposal>,
}

/// Deterministic SHA-256 over canonically sorted unique community member node IDs.
pub fn compute_community_members_sha256(node_ids: &[String]) -> String {
    let sorted: BTreeSet<&str> = node_ids.iter().map(String::as_str).collect();
    let mut hasher = Sha256::new();
    for id in sorted {
        hasher.update(id.as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

impl From<&CommunityBrief> for proto::CommunityBrief {
    fn from(brief: &CommunityBrief) -> Self {
        Self {
            community_id: brief.community_id as u32,
            members_sha256: brief.members_sha256.clone(),
            summary: brief.summary.clone(),
        }
    }
}

impl From<&proto::CommunityBrief> for CommunityBrief {
    fn from(brief: &proto::CommunityBrief) -> Self {
        Self {
            community_id: brief.community_id as usize,
            members_sha256: brief.members_sha256.clone(),
            summary: brief.summary.clone(),
        }
    }
}

impl From<&SemanticEdgeProposal> for proto::SemanticEdgeProposal {
    fn from(p: &SemanticEdgeProposal) -> Self {
        Self {
            source: p.source.clone(),
            target: p.target.clone(),
            relation: p.relation.clone(),
            confidence_score: p.confidence_score,
            source_file: p.source_file.clone(),
            line: p.line as u32,
            file_content_hash: p.file_content_hash.clone(),
            rationale: p.rationale.clone(),
        }
    }
}

impl From<&proto::SemanticEdgeProposal> for SemanticEdgeProposal {
    fn from(p: &proto::SemanticEdgeProposal) -> Self {
        Self {
            source: p.source.clone(),
            target: p.target.clone(),
            relation: p.relation.clone(),
            confidence_score: p.confidence_score,
            source_file: p.source_file.clone(),
            line: p.line as usize,
            file_content_hash: p.file_content_hash.clone(),
            rationale: p.rationale.clone(),
        }
    }
}

impl From<&SemanticOverlay> for proto::SemanticOverlay {
    fn from(overlay: &SemanticOverlay) -> Self {
        Self {
            schema_version: overlay.schema_version,
            generator: overlay.generator.clone(),
            community_briefs: overlay.community_briefs.iter().map(Into::into).collect(),
            edge_proposals: overlay.edge_proposals.iter().map(Into::into).collect(),
        }
    }
}

impl From<&proto::SemanticOverlay> for SemanticOverlay {
    fn from(overlay: &proto::SemanticOverlay) -> Self {
        Self {
            schema_version: overlay.schema_version,
            generator: overlay.generator.clone(),
            community_briefs: overlay.community_briefs.iter().map(Into::into).collect(),
            edge_proposals: overlay.edge_proposals.iter().map(Into::into).collect(),
        }
    }
}
