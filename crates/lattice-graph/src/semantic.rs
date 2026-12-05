use crate::index::IndexedGraph;
use crate::passes::{AnalysisPass, PassOutput};
use anyhow::Result;
use lattice_core::{
    GraphSnapshot, Node, NodeKind, ServiceDescriptor, ServiceKind, GRAPH_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

const BM25_K1: f32 = 1.2;
const BM25_B: f32 = 0.75;

/// Split an identifier, symbol, or path into lowercase tokens (`len >= 2`),
/// splitting on non-alphanumeric separators and camelCase / PascalCase / acronym boundaries.
pub fn split_identifier_tokens(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut seg = Vec::new();

    for ch in input.chars() {
        if ch.is_alphanumeric() {
            seg.push(ch);
        } else if !seg.is_empty() {
            push_camel_segments(&seg, &mut tokens);
            seg.clear();
        }
    }
    if !seg.is_empty() {
        push_camel_segments(&seg, &mut tokens);
    }

    tokens
}

fn push_camel_segments(chars: &[char], out: &mut Vec<String>) {
    let mut start = 0usize;
    for i in 1..chars.len() {
        let prev = chars[i - 1];
        let curr = chars[i];
        let next = chars.get(i + 1).copied();

        let split = (prev.is_lowercase() && curr.is_uppercase())
            || (prev.is_numeric() && curr.is_uppercase())
            || (prev.is_uppercase()
                && curr.is_uppercase()
                && matches!(next, Some(n) if n.is_lowercase()));

        if split {
            emit_token(&chars[start..i], out);
            start = i;
        }
    }
    emit_token(&chars[start..], out);
}

fn emit_token(slice: &[char], out: &mut Vec<String>) {
    let token: String = slice.iter().flat_map(|c| c.to_lowercase()).collect();
    if token.chars().count() >= 2 {
        out.push(token);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticSearchOptions {
    pub limit: usize,
    pub repo: Option<String>,
    pub language: Option<String>,
    pub kind: Option<NodeKind>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SemanticSearchHit {
    pub node_id: String,
    pub label: String,
    pub kind: NodeKind,
    pub language: String,
    pub source_file: String,
    pub line: usize,
    pub score: f32,
    pub matched_terms: Vec<String>,
    pub degree: usize,
    pub git_commits: Option<u64>,
    pub repo: Option<String>,
}

#[derive(Debug, Clone)]
struct IndexedDoc {
    node_id: String,
    label: String,
    kind: NodeKind,
    language: String,
    source_file: String,
    line: usize,
    doc_len: usize,
    degree: usize,
    git_commits: Option<u64>,
    repo: Option<String>,
}

/// Deterministic pure-Rust BM25 + structural-centrality index over a [`GraphSnapshot`].
#[derive(Debug, Clone)]
pub struct SemanticIndex {
    docs: Vec<IndexedDoc>,
    postings: BTreeMap<String, Vec<(usize, u32)>>,
    avg_doc_len: f32,
}

impl SemanticIndex {
    pub fn build(snap: &GraphSnapshot) -> Self {
        let mut sorted_nodes: Vec<&Node> = snap.nodes.iter().collect();
        sorted_nodes.sort_by(|a, b| {
            a.id.cmp(&b.id)
                .then_with(|| a.source_file.cmp(&b.source_file))
                .then_with(|| a.line.cmp(&b.line))
        });

        let mut index_by_id: BTreeMap<&str, usize> = BTreeMap::new();
        for (idx, node) in sorted_nodes.iter().enumerate() {
            index_by_id.entry(node.id.as_str()).or_insert(idx);
        }

        let mut degrees = vec![0usize; sorted_nodes.len()];
        for edge in &snap.links {
            if let (Some(&u), Some(&v)) = (
                index_by_id.get(edge.source.as_str()),
                index_by_id.get(edge.target.as_str()),
            ) {
                degrees[u] += 1;
                degrees[v] += 1;
            }
        }

        let mut docs = Vec::with_capacity(sorted_nodes.len());
        let mut postings: BTreeMap<String, Vec<(usize, u32)>> = BTreeMap::new();
        let mut total_doc_len: usize = 0;

        for (doc_idx, node) in sorted_nodes.into_iter().enumerate() {
            let (tf_map, doc_len) = extract_weighted_terms(node);
            total_doc_len += doc_len;

            for (term, tf) in tf_map {
                postings.entry(term).or_default().push((doc_idx, tf));
            }

            let git_commits = node.meta.get("git_commits").and_then(|v| v.as_u64());
            let repo = node
                .meta
                .get("repo")
                .and_then(|v| v.as_str())
                .map(str::to_string);

            docs.push(IndexedDoc {
                node_id: node.id.clone(),
                label: node.label.clone(),
                kind: node.kind,
                language: node.language.clone(),
                source_file: node.source_file.clone(),
                line: node.line,
                doc_len,
                degree: degrees[doc_idx],
                git_commits,
                repo,
            });
        }

        let avg_doc_len = if docs.is_empty() || total_doc_len == 0 {
            1.0
        } else {
            total_doc_len as f32 / docs.len() as f32
        };

        Self {
            docs,
            postings,
            avg_doc_len,
        }
    }

    pub fn search(&self, query: &str, opts: &SemanticSearchOptions) -> Vec<SemanticSearchHit> {
        if self.docs.is_empty() {
            return Vec::new();
        }
        let query_terms: BTreeSet<String> = split_identifier_tokens(query).into_iter().collect();
        if query_terms.is_empty() {
            return Vec::new();
        }

        let n_docs = self.docs.len() as f32;
        let mut accum: BTreeMap<usize, (f32, Vec<String>)> = BTreeMap::new();

        for term in query_terms {
            let Some(posting_list) = self.postings.get(&term) else {
                continue;
            };
            let df = posting_list.len() as f32;
            let idf = (((n_docs - df + 0.5) / (df + 0.5)) + 1.0).ln();

            for &(doc_idx, tf_raw) in posting_list {
                let doc = &self.docs[doc_idx];
                if !doc_matches_filters(doc, opts) {
                    continue;
                }

                let tf = tf_raw as f32;
                let dl = doc.doc_len as f32;
                let denom = tf + BM25_K1 * (1.0 - BM25_B + BM25_B * (dl / self.avg_doc_len));
                let bm25_part = idf * (tf * (BM25_K1 + 1.0)) / denom;

                let entry = accum
                    .entry(doc_idx)
                    .or_insert_with(|| (0.0_f32, Vec::new()));
                entry.0 += bm25_part;
                entry.1.push(term.clone());
            }
        }

        let mut hits: Vec<SemanticSearchHit> = accum
            .into_iter()
            .map(|(doc_idx, (bm25_score, matched_terms))| {
                let doc = &self.docs[doc_idx];
                let centrality_boost = 1.0 + 0.1 * (1.0 + doc.degree as f32).ln();
                let score = bm25_score * centrality_boost;

                SemanticSearchHit {
                    node_id: doc.node_id.clone(),
                    label: doc.label.clone(),
                    kind: doc.kind,
                    language: doc.language.clone(),
                    source_file: doc.source_file.clone(),
                    line: doc.line,
                    score,
                    matched_terms,
                    degree: doc.degree,
                    git_commits: doc.git_commits,
                    repo: doc.repo.clone(),
                }
            })
            .collect();

        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.node_id.cmp(&b.node_id))
        });
        let limit = if opts.limit == 0 { 20 } else { opts.limit };
        hits.truncate(limit);
        hits
    }
}

fn doc_matches_filters(doc: &IndexedDoc, opts: &SemanticSearchOptions) -> bool {
    if let Some(ref repo) = opts.repo {
        if doc.repo.as_deref() != Some(repo.as_str()) {
            return false;
        }
    }
    if let Some(ref lang) = opts.language {
        if !doc.language.eq_ignore_ascii_case(lang) {
            return false;
        }
    }
    if let Some(kind) = opts.kind {
        if doc.kind != kind {
            return false;
        }
    }
    true
}

fn add_field_tokens(tf: &mut BTreeMap<String, u32>, doc_len: &mut usize, text: &str, weight: u32) {
    if text.trim().is_empty() {
        return;
    }
    for tok in split_identifier_tokens(text) {
        *tf.entry(tok).or_insert(0) += weight;
        *doc_len += weight as usize;
    }
}

fn node_kind_str(kind: NodeKind) -> &'static str {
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

fn extract_weighted_terms(node: &Node) -> (BTreeMap<String, u32>, usize) {
    let mut tf = BTreeMap::new();
    let mut doc_len = 0usize;

    add_field_tokens(&mut tf, &mut doc_len, &node.label, 3);
    add_field_tokens(&mut tf, &mut doc_len, &node.source_file, 2);

    if let Some(sig) = node.signature.as_deref() {
        add_field_tokens(&mut tf, &mut doc_len, sig, 1);
    }
    for key in ["scip_symbol", "package_name", "repo"] {
        if let Some(val) = node.meta.get(key).and_then(|v| v.as_str()) {
            add_field_tokens(&mut tf, &mut doc_len, val, 1);
        }
    }
    add_field_tokens(&mut tf, &mut doc_len, node_kind_str(node.kind), 1);
    add_field_tokens(&mut tf, &mut doc_len, &node.language, 1);

    (tf, doc_len)
}

/// Identifies git churn hotspots weighted by structural graph degree.
#[derive(Debug, Clone, Copy)]
pub struct ChurnHotspotsPass {
    pub limit: usize,
}

impl Default for ChurnHotspotsPass {
    fn default() -> Self {
        Self { limit: 15 }
    }
}

struct HotspotRow<'a> {
    id: &'a str,
    label: &'a str,
    source_file: &'a str,
    commits: u64,
    degree: usize,
    risk_score: f32,
    repo: Option<&'a str>,
}

impl AnalysisPass for ChurnHotspotsPass {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "graph.analysis.churn_hotspots".to_string(),
            kind: ServiceKind::Analysis,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 50,
            capabilities: vec!["churn_hotspots".to_string(), "git".to_string()],
        }
    }

    fn run(&self, graph: &IndexedGraph<'_>) -> Result<PassOutput> {
        let mut degree = vec![0usize; graph.nodes.len()];
        for e in graph.edges {
            if let (Some(&u), Some(&v)) = (
                graph.index_by_id.get(&e.source),
                graph.index_by_id.get(&e.target),
            ) {
                degree[u] += 1;
                degree[v] += 1;
            }
        }

        let mut rows: Vec<HotspotRow<'_>> = graph
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| {
                let commits = n
                    .meta
                    .get("git_commits")
                    .and_then(|v| v.as_u64())
                    .filter(|&c| c > 0)?;
                let deg = degree[i];
                let risk_score = (commits as f32) * (2.0 + deg as f32).ln();
                let repo = n.meta.get("repo").and_then(|v| v.as_str());
                Some(HotspotRow {
                    id: n.id.as_str(),
                    label: n.label.as_str(),
                    source_file: n.source_file.as_str(),
                    commits,
                    degree: deg,
                    risk_score,
                    repo,
                })
            })
            .collect();

        rows.sort_by(|a, b| {
            b.risk_score
                .total_cmp(&a.risk_score)
                .then_with(|| a.id.cmp(b.id))
        });
        rows.truncate(self.limit);

        let hotspots: Vec<serde_json::Value> = rows
            .into_iter()
            .map(|r| {
                json!({
                    "id": r.id,
                    "label": r.label,
                    "source_file": r.source_file,
                    "commits": r.commits,
                    "degree": r.degree,
                    "risk_score": r.risk_score,
                    "repo": r.repo,
                })
            })
            .collect();

        Ok(PassOutput::Extension {
            key: "churn_hotspots".to_string(),
            value: json!({ "hotspots": hotspots }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::{Confidence, Edge, EdgeKind, GraphStats};
    use std::collections::HashMap;

    fn make_node(
        id: &str,
        label: &str,
        kind: NodeKind,
        language: &str,
        source_file: &str,
        signature: Option<&str>,
        meta_pairs: &[(&str, serde_json::Value)],
    ) -> Node {
        let mut meta = BTreeMap::new();
        for (k, v) in meta_pairs {
            meta.insert((*k).to_string(), v.clone());
        }
        Node {
            id: id.to_string(),
            label: label.to_string(),
            kind,
            language: language.to_string(),
            source_file: source_file.to_string(),
            line: 1,
            end_line: Some(10),
            community: None,
            signature: signature.map(str::to_string),
            meta,
        }
    }

    fn make_edge(src: &str, dst: &str, file: &str) -> Edge {
        Edge {
            source: src.to_string(),
            target: dst.to_string(),
            relation: EdgeKind::Calls,
            confidence: Confidence::Extracted,
            confidence_score: 1.0,
            source_file: file.to_string(),
            line: 1,
            meta: BTreeMap::new(),
        }
    }

    fn make_snapshot(nodes: Vec<Node>, links: Vec<Edge>) -> GraphSnapshot {
        GraphSnapshot {
            directed: true,
            multigraph: false,
            schema_version: GRAPH_SCHEMA_VERSION.to_string(),
            root: ".".to_string(),
            stats: GraphStats {
                total_files: 1,
                total_nodes: nodes.len(),
                total_edges: links.len(),
                extracted_edges: links.len(),
                inferred_edges: 0,
                ambiguous_edges: 0,
                communities: 0,
                languages: BTreeMap::new(),
            },
            nodes,
            links,
            communities: Vec::new(),
            god_nodes: Vec::new(),
            surprising_bridges: Vec::new(),
            import_cycles: Vec::new(),
            diagnostics: Vec::new(),
            extensions: BTreeMap::new(),
            meta: BTreeMap::new(),
        }
    }

    #[test]
    fn splits_identifier_tokens_across_conventions() {
        assert_eq!(split_identifier_tokens("fooBar"), vec!["foo", "bar"]);
        assert_eq!(
            split_identifier_tokens("HTTPServer"),
            vec!["http", "server"]
        );
        assert_eq!(
            split_identifier_tokens("GraphPipelineBuilder"),
            vec!["graph", "pipeline", "builder"]
        );
        assert_eq!(
            split_identifier_tokens("snake_case-kebab/path:mod.rs"),
            vec!["snake", "case", "kebab", "path", "mod", "rs"]
        );
        assert_eq!(split_identifier_tokens("sha256Hex"), vec!["sha256", "hex"]);
        assert_eq!(split_identifier_tokens("a_b_x_ok"), vec!["ok"]);
        assert!(split_identifier_tokens("a").is_empty());
    }

    #[test]
    fn semantic_index_ranks_bm25_applies_filters_and_is_deterministic() {
        let n_builder = make_node(
            "sym:apps/alpha/src/pipeline.rs::GraphPipelineBuilder@1",
            "GraphPipelineBuilder",
            NodeKind::Struct,
            "rust",
            "apps/alpha/src/pipeline.rs",
            Some("pub struct GraphPipelineBuilder"),
            &[
                ("repo", json!("apps/alpha")),
                ("git_commits", json!(5)),
                ("package_name", json!("lattice_graph")),
                (
                    "scip_symbol",
                    json!("rust-analyzer cargo lattice 0.1.0 telemetry/Collector#"),
                ),
            ],
        );
        let n_helper = make_node(
            "sym:apps/alpha/src/other.rs::helper@1",
            "helper",
            NodeKind::Function,
            "rust",
            "apps/alpha/src/other.rs",
            None,
            &[
                ("repo", json!("apps/alpha")),
                ("package_name", json!("pipeline_utils")),
            ],
        );
        let n_py = make_node(
            "sym:services/beta/graph.py::GraphRunner@1",
            "GraphRunner",
            NodeKind::Class,
            "python",
            "services/beta/graph.py",
            None,
            &[("repo", json!("services/beta"))],
        );
        let n_file = make_node(
            "file:apps/alpha/src/main.rs",
            "main.rs",
            NodeKind::File,
            "rust",
            "apps/alpha/src/main.rs",
            None,
            &[("repo", json!("apps/alpha"))],
        );

        let links = vec![
            make_edge(&n_helper.id, &n_builder.id, "apps/alpha/src/other.rs"),
            make_edge(&n_file.id, &n_builder.id, "apps/alpha/src/main.rs"),
        ];
        let snap = make_snapshot(
            vec![
                n_builder.clone(),
                n_helper.clone(),
                n_py.clone(),
                n_file.clone(),
            ],
            links.clone(),
        );
        let idx = SemanticIndex::build(&snap);

        let hits = idx.search("graph pipeline builder", &SemanticSearchOptions::default());
        assert!(!hits.is_empty());
        assert_eq!(hits[0].node_id, n_builder.id);
        assert_eq!(hits[0].matched_terms, vec!["builder", "graph", "pipeline"]);
        assert_eq!(hits[0].degree, 2);
        assert_eq!(hits[0].git_commits, Some(5));
        assert_eq!(hits[0].repo.as_deref(), Some("apps/alpha"));
        assert!(hits[0].score > hits[1].score);

        // SCIP metadata field search
        let scip_hits = idx.search("telemetry collector", &SemanticSearchOptions::default());
        assert_eq!(scip_hits.len(), 1);
        assert_eq!(scip_hits[0].node_id, n_builder.id);

        // Repo filter
        let beta_opts = SemanticSearchOptions {
            repo: Some("services/beta".to_string()),
            ..SemanticSearchOptions::default()
        };
        let beta_hits = idx.search("graph", &beta_opts);
        assert_eq!(beta_hits.len(), 1);
        assert_eq!(beta_hits[0].node_id, n_py.id);

        // Case-insensitive language filter
        let py_opts = SemanticSearchOptions {
            language: Some("PYTHON".to_string()),
            ..SemanticSearchOptions::default()
        };
        let py_hits = idx.search("graph", &py_opts);
        assert_eq!(py_hits.len(), 1);
        assert_eq!(py_hits[0].node_id, n_py.id);

        // NodeKind filter
        let fn_opts = SemanticSearchOptions {
            kind: Some(NodeKind::Function),
            ..SemanticSearchOptions::default()
        };
        let fn_hits = idx.search("pipeline", &fn_opts);
        assert_eq!(fn_hits.len(), 1);
        assert_eq!(fn_hits[0].node_id, n_helper.id);

        // Permutation invariance check
        let rev_snap = make_snapshot(
            vec![n_file, n_py, n_helper, n_builder],
            links.into_iter().rev().collect(),
        );
        let rev_idx = SemanticIndex::build(&rev_snap);
        let rev_hits = rev_idx.search("graph pipeline builder", &SemanticSearchOptions::default());
        assert_eq!(format!("{hits:?}"), format!("{rev_hits:?}"));

        assert!(idx
            .search("a", &SemanticSearchOptions::default())
            .is_empty());
    }

    #[test]
    fn churn_hotspots_pass_ranks_by_commits_and_degree_and_handles_empty() {
        let plain_node = make_node(
            "file:src/plain.rs",
            "plain.rs",
            NodeKind::File,
            "rust",
            "src/plain.rs",
            None,
            &[],
        );
        let plain = vec![plain_node];
        let plain_idx: HashMap<String, usize> = plain
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i))
            .collect();
        let plain_ig = IndexedGraph::new(&plain, &[], &plain_idx);
        match ChurnHotspotsPass::default().run(&plain_ig).unwrap() {
            PassOutput::Extension { key, value } => {
                assert_eq!(key, "churn_hotspots");
                assert!(value["hotspots"].as_array().unwrap().is_empty());
            }
            other => panic!("unexpected pass output: {other:?}"),
        }

        let n_hot = make_node(
            "file:src/hot.rs",
            "hot.rs",
            NodeKind::File,
            "rust",
            "src/hot.rs",
            None,
            &[("git_commits", json!(10)), ("repo", json!("core"))],
        );
        let n_hub = make_node(
            "file:src/hub.rs",
            "hub.rs",
            NodeKind::File,
            "rust",
            "src/hub.rs",
            None,
            &[("git_commits", json!(5))],
        );
        let n_leaf = make_node(
            "file:src/leaf.rs",
            "leaf.rs",
            NodeKind::File,
            "rust",
            "src/leaf.rs",
            None,
            &[("git_commits", json!(5))],
        );
        let n_clean = make_node(
            "file:src/clean.rs",
            "clean.rs",
            NodeKind::File,
            "rust",
            "src/clean.rs",
            None,
            &[],
        );

        let nodes = vec![
            n_hot.clone(),
            n_hub.clone(),
            n_leaf.clone(),
            n_clean.clone(),
        ];
        let edges = vec![
            make_edge(&n_hot.id, &n_hub.id, "src/hot.rs"),
            make_edge(&n_clean.id, &n_hub.id, "src/clean.rs"),
            make_edge(&n_leaf.id, &n_hub.id, "src/leaf.rs"),
        ];
        let index_by_id: HashMap<String, usize> = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i))
            .collect();
        let ig = IndexedGraph::new(&nodes, &edges, &index_by_id);

        let pass = ChurnHotspotsPass { limit: 2 };
        let desc = pass.descriptor();
        assert_eq!(desc.id, "graph.analysis.churn_hotspots");
        assert_eq!(desc.kind, ServiceKind::Analysis);
        assert_eq!(desc.priority, 50);
        assert_eq!(desc.capabilities, vec!["churn_hotspots", "git"]);

        match pass.run(&ig).unwrap() {
            PassOutput::Extension { key, value } => {
                assert_eq!(key, "churn_hotspots");
                let items = value["hotspots"].as_array().unwrap();
                assert_eq!(items.len(), 2);
                assert_eq!(items[0]["id"], n_hot.id);
                assert_eq!(items[0]["commits"], 10);
                assert_eq!(items[0]["degree"], 1);
                assert_eq!(items[0]["repo"], "core");
                assert_eq!(items[1]["id"], n_hub.id);
                assert_eq!(items[1]["commits"], 5);
                assert_eq!(items[1]["degree"], 3);
                assert!(items[1]["repo"].is_null());
                let r0 = items[0]["risk_score"].as_f64().unwrap();
                let r1 = items[1]["risk_score"].as_f64().unwrap();
                assert!(r0 > r1);
            }
            other => panic!("unexpected pass output: {other:?}"),
        }
    }
}
