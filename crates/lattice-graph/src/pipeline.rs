use crate::clustering::{
    canonicalize_partition, summarize_communities, BoundaryClusteringStrategy, ClusteringStrategy,
    LouvainPhase1Strategy, MultiLevelLouvainStrategy,
};
use crate::index::{GraphIndex, IndexedGraph};
use crate::manifest_resolver::ManifestRefResolver;
use crate::passes::{
    AnalysisPass, BoundaryAuditPass, GodNodesPass, ImportCyclesPass, PassOutput,
    SurprisingBridgesPass,
};
use crate::resolvers::{
    FederatedRepoResolver, HeuristicResolver, LangAwareResolver, RefResolver, ScipRefResolver,
};
use crate::semantic::ChurnHotspotsPass;
use anyhow::{anyhow, Result};
use lattice_core::{
    validate_provenance, Confidence, DiagnosticSeverity, Edge, EdgeKind, FileExtraction,
    GraphSnapshot, GraphStats, PendingRef, ServiceBoundary, ServiceDescriptor, ServiceDiagnostic,
    GRAPH_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Named preset configurations for [`GraphPipeline`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelinePreset {
    Default,
    Fast,
    Federated,
    Scip,
}

impl PipelinePreset {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Fast => "fast",
            Self::Federated => "federated",
            Self::Scip => "scip",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "default" => Ok(Self::Default),
            "fast" => Ok(Self::Fast),
            "federated" => Ok(Self::Federated),
            "scip" => Ok(Self::Scip),
            other => Err(anyhow!("unknown graph pipeline preset '{other}'")),
        }
    }
}

impl std::str::FromStr for PipelinePreset {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::from_str(s)
    }
}

/// Fluent builder / factory for assembling a composable [`GraphPipeline`].
#[derive(Default)]
pub struct GraphPipelineBuilder {
    resolvers: Vec<Box<dyn RefResolver>>,
    clustering: Option<Box<dyn ClusteringStrategy>>,
    passes: Vec<Box<dyn AnalysisPass>>,
}

impl GraphPipelineBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_resolver(mut self, resolver: impl RefResolver + 'static) -> Self {
        self.resolvers.push(Box::new(resolver));
        self
    }

    pub fn with_clustering(mut self, clustering: impl ClusteringStrategy + 'static) -> Self {
        self.clustering = Some(Box::new(clustering));
        self
    }

    pub fn with_pass(mut self, pass: impl AnalysisPass + 'static) -> Self {
        self.passes.push(Box::new(pass));
        self
    }

    pub fn build(mut self) -> GraphPipeline {
        self.resolvers.sort_by(|a, b| {
            let da = a.descriptor();
            let db = b.descriptor();
            da.priority
                .cmp(&db.priority)
                .then_with(|| da.id.cmp(&db.id))
        });
        self.passes.sort_by(|a, b| {
            let da = a.descriptor();
            let db = b.descriptor();
            da.priority
                .cmp(&db.priority)
                .then_with(|| da.id.cmp(&db.id))
        });
        let clustering = self
            .clustering
            .unwrap_or_else(|| Box::new(LouvainPhase1Strategy));

        GraphPipeline {
            resolvers: self.resolvers,
            clustering,
            passes: self.passes,
        }
    }
}

/// Composable graph construction pipeline executing resolution, clustering, and analysis passes
/// behind [`ServiceBoundary`] fault isolation (`INV-01`, `INV-02`).
pub struct GraphPipeline {
    resolvers: Vec<Box<dyn RefResolver>>,
    clustering: Box<dyn ClusteringStrategy>,
    passes: Vec<Box<dyn AnalysisPass>>,
}

impl GraphPipeline {
    pub fn builder() -> GraphPipelineBuilder {
        GraphPipelineBuilder::new()
    }

    pub fn preset(preset: PipelinePreset) -> Self {
        match preset {
            PipelinePreset::Default => Self::builder()
                .with_resolver(ScipRefResolver)
                .with_resolver(LangAwareResolver)
                .with_resolver(ManifestRefResolver)
                .with_resolver(HeuristicResolver)
                .with_clustering(LouvainPhase1Strategy)
                .with_pass(GodNodesPass::default())
                .with_pass(SurprisingBridgesPass::default())
                .with_pass(ImportCyclesPass)
                .with_pass(BoundaryAuditPass)
                .with_pass(ChurnHotspotsPass::default())
                .build(),
            PipelinePreset::Fast => Self::builder()
                .with_resolver(HeuristicResolver)
                .with_clustering(BoundaryClusteringStrategy)
                .with_pass(GodNodesPass::default())
                .with_pass(ImportCyclesPass)
                .build(),
            PipelinePreset::Federated => Self::builder()
                .with_resolver(ScipRefResolver)
                .with_resolver(LangAwareResolver)
                .with_resolver(ManifestRefResolver)
                .with_resolver(FederatedRepoResolver)
                .with_resolver(HeuristicResolver)
                .with_clustering(BoundaryClusteringStrategy)
                .with_pass(GodNodesPass::default())
                .with_pass(SurprisingBridgesPass::default())
                .with_pass(ImportCyclesPass)
                .with_pass(BoundaryAuditPass)
                .with_pass(ChurnHotspotsPass::default())
                .build(),
            PipelinePreset::Scip => Self::builder()
                .with_resolver(ScipRefResolver)
                .with_resolver(LangAwareResolver)
                .with_resolver(ManifestRefResolver)
                .with_resolver(FederatedRepoResolver)
                .with_resolver(HeuristicResolver)
                .with_clustering(MultiLevelLouvainStrategy)
                .with_pass(GodNodesPass::default())
                .with_pass(SurprisingBridgesPass::default())
                .with_pass(ImportCyclesPass)
                .with_pass(BoundaryAuditPass)
                .with_pass(ChurnHotspotsPass::default())
                .build(),
        }
    }

    pub fn descriptors(&self) -> Vec<ServiceDescriptor> {
        let mut out = Vec::with_capacity(self.resolvers.len() + 1 + self.passes.len());
        for r in &self.resolvers {
            out.push(r.descriptor());
        }
        out.push(self.clustering.descriptor());
        for p in &self.passes {
            out.push(p.descriptor());
        }
        out.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
        out
    }

    pub fn build(&self, root: &str, extractions: &[FileExtraction]) -> GraphSnapshot {
        self.build_with_diagnostics(root, extractions, Vec::new())
    }

    pub fn build_with_diagnostics(
        &self,
        root: &str,
        extractions: &[FileExtraction],
        upstream_diagnostics: Vec<ServiceDiagnostic>,
    ) -> GraphSnapshot {
        let mut diagnostics = upstream_diagnostics;
        let index = GraphIndex::build(extractions);

        // Sort extractions deterministically so edge/pending_ref processing is permutation-invariant.
        let mut sorted_exts: Vec<&FileExtraction> = extractions.iter().collect();
        sorted_exts.sort_by(|a, b| {
            a.source_file
                .cmp(&b.source_file)
                .then_with(|| a.language.cmp(&b.language))
                .then_with(|| a.content_hash.cmp(&b.content_hash))
                .then_with(|| a.extractor_id.cmp(&b.extractor_id))
        });

        let mut edge_map: BTreeMap<(String, String, EdgeKind), Edge> = BTreeMap::new();

        for ext in &sorted_exts {
            for e in &ext.edges {
                if !index.node_by_id.contains_key(&e.source)
                    || !index.node_by_id.contains_key(&e.target)
                    || e.source == e.target
                {
                    continue;
                }
                if let Err(err) = validate_provenance(e) {
                    diagnostics.push(ServiceDiagnostic {
                        service_id: if ext.extractor_id.is_empty() {
                            "graph.pipeline.provenance".to_string()
                        } else {
                            ext.extractor_id.clone()
                        },
                        severity: DiagnosticSeverity::Warning,
                        source_file: Some(e.source_file.clone()),
                        message: format!("{err:#}"),
                    });
                    continue;
                }
                insert_preferred_edge(&mut edge_map, e.clone());
            }
        }

        let mut pending_refs: Vec<&PendingRef> = sorted_exts
            .iter()
            .flat_map(|ext| ext.pending_refs.iter())
            .collect();
        pending_refs.sort_by(|a, b| {
            a.from_id
                .cmp(&b.from_id)
                .then_with(|| a.target_name.cmp(&b.target_name))
                .then_with(|| a.relation.cmp(&b.relation))
                .then_with(|| a.source_file.cmp(&b.source_file))
                .then_with(|| a.line.cmp(&b.line))
        });

        for pref in pending_refs {
            if !index.node_by_id.contains_key(&pref.from_id) {
                continue;
            }
            for resolver in &self.resolvers {
                let desc = resolver.descriptor();
                let res = ServiceBoundary::run(&desc.id, Some(&pref.source_file), || {
                    Ok(resolver.resolve(pref, &index))
                });
                match res {
                    Ok(Some(resolved)) => {
                        if resolved.target_id == pref.from_id
                            || !index.node_by_id.contains_key(&resolved.target_id)
                        {
                            continue;
                        }
                        let mut meta = BTreeMap::new();
                        meta.insert(
                            "resolver".to_string(),
                            serde_json::Value::String(resolved.resolver.to_string()),
                        );
                        let edge = Edge {
                            source: pref.from_id.clone(),
                            target: resolved.target_id,
                            relation: pref.relation,
                            confidence: resolved.confidence,
                            confidence_score: resolved.score,
                            source_file: pref.source_file.clone(),
                            line: pref.line,
                            meta,
                        };
                        if let Err(err) = validate_provenance(&edge) {
                            diagnostics.push(ServiceDiagnostic {
                                service_id: desc.id,
                                severity: DiagnosticSeverity::Warning,
                                source_file: Some(pref.source_file.clone()),
                                message: format!("{err:#}"),
                            });
                        } else {
                            insert_preferred_edge(&mut edge_map, edge);
                        }
                        break;
                    }
                    Ok(None) => continue,
                    Err(diag) => {
                        diagnostics.push(diag);
                        continue;
                    }
                }
            }
        }

        let (mut nodes, index_by_id, languages, total_files) = index.into_parts();
        let mut edges: Vec<Edge> = edge_map.into_values().collect();
        edges.sort_by(|a, b| {
            a.source
                .cmp(&b.source)
                .then_with(|| a.target.cmp(&b.target))
                .then_with(|| a.relation.cmp(&b.relation))
                .then_with(|| a.source_file.cmp(&b.source_file))
                .then_with(|| a.line.cmp(&b.line))
        });

        // Clustering stage wrapped in ServiceBoundary.
        let clustering_desc = self.clustering.descriptor();
        let mut communities = Vec::new();
        {
            let indexed = IndexedGraph::new(&nodes, &edges, &index_by_id);
            match ServiceBoundary::run(&clustering_desc.id, None, || {
                Ok(self.clustering.cluster(&indexed))
            }) {
                Ok(partition) => {
                    let canon =
                        canonicalize_partition(&nodes, &partition.assignment, &partition.labels);
                    for (idx, c) in canon.assignment.iter().enumerate() {
                        nodes[idx].community = Some(*c);
                    }
                    let indexed_with_comm = IndexedGraph::new(&nodes, &edges, &index_by_id);
                    communities = summarize_communities(&indexed_with_comm, &canon.labels);
                }
                Err(diag) => diagnostics.push(diag),
            }
        }

        // Analysis passes wrapped in ServiceBoundary.
        let mut god_nodes = Vec::new();
        let mut surprising_bridges = Vec::new();
        let mut import_cycles = Vec::new();
        let mut extensions = BTreeMap::new();

        let indexed = IndexedGraph::new(&nodes, &edges, &index_by_id);
        for pass in &self.passes {
            let desc = pass.descriptor();
            match ServiceBoundary::run(&desc.id, None, || pass.run(&indexed)) {
                Ok(PassOutput::GodNodes(v)) => god_nodes = v,
                Ok(PassOutput::SurprisingBridges(v)) => surprising_bridges = v,
                Ok(PassOutput::ImportCycles(v)) => import_cycles = v,
                Ok(PassOutput::Extension { key, value }) => {
                    extensions.insert(key, value);
                }
                Err(diag) => diagnostics.push(diag),
            }
        }

        diagnostics.sort();
        diagnostics.dedup();

        let extracted_edges = edges
            .iter()
            .filter(|e| e.confidence == Confidence::Extracted)
            .count();
        let inferred_edges = edges
            .iter()
            .filter(|e| e.confidence == Confidence::Inferred)
            .count();
        let ambiguous_edges = edges
            .iter()
            .filter(|e| e.confidence == Confidence::Ambiguous)
            .count();

        let stats = GraphStats {
            total_files,
            total_nodes: nodes.len(),
            total_edges: edges.len(),
            extracted_edges,
            inferred_edges,
            ambiguous_edges,
            communities: communities.len(),
            languages,
        };

        GraphSnapshot {
            directed: true,
            multigraph: false,
            schema_version: GRAPH_SCHEMA_VERSION.to_string(),
            root: root.to_string(),
            stats,
            nodes,
            links: edges,
            communities,
            god_nodes,
            surprising_bridges,
            import_cycles,
            diagnostics,
            extensions,
            meta: BTreeMap::new(),
        }
    }
}

fn insert_preferred_edge(map: &mut BTreeMap<(String, String, EdgeKind), Edge>, candidate: Edge) {
    let key = (
        candidate.source.clone(),
        candidate.target.clone(),
        candidate.relation,
    );
    match map.get(&key) {
        Some(existing) => {
            let cand_better = (
                candidate.confidence,
                candidate.confidence_score.to_bits(),
                &existing.source_file,
                existing.line,
            ) > (
                existing.confidence,
                existing.confidence_score.to_bits(),
                &candidate.source_file,
                candidate.line,
            );
            if cand_better {
                map.insert(key, candidate);
            }
        }
        None => {
            map.insert(key, candidate);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::{file_node_id, Node, NodeKind, ServiceKind};

    struct PanickingPass;

    impl AnalysisPass for PanickingPass {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor {
                id: "graph.analysis.panic_test".to_string(),
                kind: ServiceKind::Analysis,
                version: "0.1.0".to_string(),
                contract_req: "^1.0".to_string(),
                priority: 99,
                capabilities: vec![],
            }
        }

        fn run(&self, _graph: &IndexedGraph<'_>) -> Result<PassOutput> {
            panic!("simulated pass failure");
        }
    }

    #[test]
    fn preset_roundtrip_and_service_boundary_containment() {
        for name in ["default", "fast", "federated", "scip"] {
            let parsed = PipelinePreset::from_str(name).unwrap();
            assert_eq!(parsed.as_str(), name);
        }
        assert!(PipelinePreset::from_str("unknown").is_err());

        let pipeline = GraphPipeline::builder()
            .with_resolver(HeuristicResolver)
            .with_clustering(LouvainPhase1Strategy)
            .with_pass(GodNodesPass::default())
            .with_pass(PanickingPass)
            .build();

        let exts = vec![FileExtraction {
            source_file: "src/a.rs".into(),
            language: "rust".into(),
            content_hash: "h1".into(),
            extractor_id: "test".into(),
            extractor_version: "0.1.0".into(),
            nodes: vec![Node {
                id: file_node_id("src/a.rs"),
                label: "a.rs".into(),
                kind: NodeKind::File,
                language: "rust".into(),
                source_file: "src/a.rs".into(),
                line: 1,
                end_line: Some(10),
                community: None,
                signature: None,
                meta: BTreeMap::new(),
            }],
            edges: vec![],
            pending_refs: vec![],
        }];

        let snap = pipeline.build(".", &exts);
        assert_eq!(snap.stats.total_nodes, 1);
        assert_eq!(snap.diagnostics.len(), 1);
        assert_eq!(snap.diagnostics[0].service_id, "graph.analysis.panic_test");
        assert!(snap.diagnostics[0]
            .message
            .contains("simulated pass failure"));
    }

    #[test]
    fn provenance_validation_rejects_invalid_edges_into_diagnostics() {
        let f_a = file_node_id("src/a.rs");
        let f_b = file_node_id("src/b.rs");
        let exts = vec![
            FileExtraction {
                source_file: "src/a.rs".into(),
                language: "rust".into(),
                content_hash: "h1".into(),
                extractor_id: "ext.bad".into(),
                extractor_version: "0.1.0".into(),
                nodes: vec![Node {
                    id: f_a.clone(),
                    label: "a.rs".into(),
                    kind: NodeKind::File,
                    language: "rust".into(),
                    source_file: "src/a.rs".into(),
                    line: 1,
                    end_line: Some(5),
                    community: None,
                    signature: None,
                    meta: BTreeMap::new(),
                }],
                edges: vec![Edge {
                    source: f_a,
                    target: f_b.clone(),
                    relation: EdgeKind::Imports,
                    confidence: Confidence::Extracted,
                    confidence_score: 1.0,
                    source_file: "src/a.rs".into(),
                    line: 0, // Invalid line 0 violates INV-01
                    meta: BTreeMap::new(),
                }],
                pending_refs: vec![],
            },
            FileExtraction {
                source_file: "src/b.rs".into(),
                language: "rust".into(),
                content_hash: "h2".into(),
                extractor_id: "ext.good".into(),
                extractor_version: "0.1.0".into(),
                nodes: vec![Node {
                    id: f_b,
                    label: "b.rs".into(),
                    kind: NodeKind::File,
                    language: "rust".into(),
                    source_file: "src/b.rs".into(),
                    line: 1,
                    end_line: Some(5),
                    community: None,
                    signature: None,
                    meta: BTreeMap::new(),
                }],
                edges: vec![],
                pending_refs: vec![],
            },
        ];

        let snap = GraphPipeline::preset(PipelinePreset::Default).build(".", &exts);
        assert!(snap.links.is_empty());
        assert_eq!(snap.diagnostics.len(), 1);
        assert_eq!(snap.diagnostics[0].service_id, "ext.bad");
    }
}
