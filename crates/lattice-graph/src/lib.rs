use lattice_core::{
    file_node_id, Community, Confidence, Edge, EdgeKind, FileExtraction, GodNode, GraphSnapshot,
    GraphStats, Node, NodeKind, PendingRef, SurprisingBridge, GRAPH_SCHEMA_VERSION,
};
use petgraph::algo::{astar, tarjan_scc};
use petgraph::graph::{DiGraph, NodeIndex};
use petgraph::visit::EdgeRef;
use petgraph::Direction;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Build a complete [`GraphSnapshot`] from per-file extractions:
/// resolves cross-file references, runs Louvain modularity clustering, computes god nodes,
/// surprising cross-community bridges, and import cycles.
pub fn build_snapshot(root: &str, extractions: &[FileExtraction]) -> GraphSnapshot {
    let mut nodes: Vec<Node> = Vec::new();
    let mut node_index_by_id: HashMap<String, usize> = HashMap::new();
    let mut file_id_by_path: HashMap<String, String> = HashMap::new();
    let mut file_id_by_stem: HashMap<String, Vec<String>> = HashMap::new();
    let mut symbol_ids_by_label: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut languages: BTreeMap<String, usize> = BTreeMap::new();

    for ext in extractions {
        *languages.entry(ext.language.clone()).or_insert(0) += 1;
        let f_id = file_node_id(&ext.source_file);
        file_id_by_path.insert(ext.source_file.clone(), f_id.clone());
        if let Some(stem) = std::path::Path::new(&ext.source_file)
            .file_stem()
            .and_then(|s| s.to_str())
        {
            file_id_by_stem
                .entry(stem.to_string())
                .or_default()
                .push(f_id);
        }

        for node in &ext.nodes {
            if !node_index_by_id.contains_key(&node.id) {
                let idx = nodes.len();
                node_index_by_id.insert(node.id.clone(), idx);
                if !matches!(node.kind, NodeKind::File | NodeKind::Document) {
                    symbol_ids_by_label
                        .entry(node.label.clone())
                        .or_default()
                        .push((node.id.clone(), node.source_file.clone()));
                }
                nodes.push(node.clone());
            }
        }
    }

    let mut edges: Vec<Edge> = Vec::new();
    let mut seen_edges: HashSet<(String, String, EdgeKind)> = HashSet::new();

    for ext in extractions {
        for e in &ext.edges {
            if node_index_by_id.contains_key(&e.source)
                && node_index_by_id.contains_key(&e.target)
                && e.source != e.target
                && seen_edges.insert((e.source.clone(), e.target.clone(), e.relation))
            {
                edges.push(e.clone());
            }
        }
    }

    // Resolve cross-file pending references with explicit confidence tags.
    for ext in extractions {
        for pref in &ext.pending_refs {
            if !node_index_by_id.contains_key(&pref.from_id) {
                continue;
            }
            if let Some((target_id, confidence, score)) = resolve_ref(
                pref,
                &file_id_by_path,
                &file_id_by_stem,
                &symbol_ids_by_label,
            ) {
                if target_id != pref.from_id
                    && seen_edges.insert((pref.from_id.clone(), target_id.clone(), pref.relation))
                {
                    edges.push(Edge {
                        source: pref.from_id.clone(),
                        target: target_id,
                        relation: pref.relation,
                        confidence,
                        confidence_score: score,
                        source_file: pref.source_file.clone(),
                        line: pref.line,
                    });
                }
            }
        }
    }

    // Community detection via greedy modularity optimization (Louvain phase 1).
    let community_map = detect_communities(&nodes, &edges, &node_index_by_id);
    for (idx, node) in nodes.iter_mut().enumerate() {
        node.community = community_map.get(&idx).copied();
    }

    let communities = summarize_communities(&nodes, &edges, &node_index_by_id);
    let god_nodes = compute_god_nodes(&nodes, &edges, &node_index_by_id, 15);
    let surprising_bridges = compute_surprising_bridges(&nodes, &edges, &node_index_by_id, 20);
    let import_cycles = find_import_cycles(&nodes, &edges, &node_index_by_id);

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
        total_files: extractions.len(),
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
    }
}

fn resolve_ref(
    pref: &PendingRef,
    file_id_by_path: &HashMap<String, String>,
    file_id_by_stem: &HashMap<String, Vec<String>>,
    symbol_ids_by_label: &HashMap<String, Vec<(String, String)>>,
) -> Option<(String, Confidence, f32)> {
    // 1. Exact repository-relative file path match (highest confidence: EXTRACTED)
    if let Some(fid) = file_id_by_path.get(&pref.target_name) {
        return Some((fid.clone(), Confidence::Extracted, 1.0));
    }

    // 2. Suffix path match for relative imports like `foo/bar.proto` or `models/user`
    if pref.target_name.contains('/') {
        let suffix = format!("/{}", pref.target_name);
        let matches: Vec<&String> = file_id_by_path
            .iter()
            .filter(|(p, _)| *p == &pref.target_name || p.ends_with(&suffix))
            .map(|(_, id)| id)
            .collect();
        if matches.len() == 1 {
            return Some((matches[0].clone(), Confidence::Extracted, 0.95));
        }
    }

    // 3. Exact symbol label match
    if let Some(cands) = symbol_ids_by_label.get(&pref.target_name) {
        if cands.len() == 1 {
            let conf = match pref.relation {
                EdgeKind::Inherits | EdgeKind::Implements => Confidence::Extracted,
                _ => Confidence::Inferred,
            };
            return Some((cands[0].0.clone(), conf, 0.9));
        }
        // Prefer same-file symbol when multiple files share a symbol name
        let same_file: Vec<&String> = cands
            .iter()
            .filter(|(_, f)| f == &pref.source_file)
            .map(|(id, _)| id)
            .collect();
        if same_file.len() == 1 {
            return Some((same_file[0].clone(), Confidence::Extracted, 0.95));
        }
        // Multiple cross-file candidates: pick deterministic first as AMBIGUOUS (low score)
        if !cands.is_empty() && cands.len() <= 3 {
            return Some((cands[0].0.clone(), Confidence::Ambiguous, 0.45));
        }
    }

    // 4. Module/file stem match for imports (e.g., `use crate::backend` -> `backend.rs`)
    if matches!(pref.relation, EdgeKind::Imports) {
        let leaf = pref
            .target_name
            .rsplit(|c| c == '/' || c == '.' || c == ':')
            .find(|s| !s.is_empty())
            .unwrap_or(&pref.target_name);
        if let Some(fids) = file_id_by_stem.get(leaf) {
            if fids.len() == 1 {
                return Some((fids[0].clone(), Confidence::Inferred, 0.8));
            }
        }
    }

    None
}

/// Greedy modularity optimization (Louvain Phase 1) on the undirected projection of the graph.
fn detect_communities(
    nodes: &[Node],
    edges: &[Edge],
    index_by_id: &HashMap<String, usize>,
) -> HashMap<usize, usize> {
    let n = nodes.len();
    if n == 0 {
        return HashMap::new();
    }

    let mut adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    let mut degree = vec![0.0_f64; n];
    let mut two_m = 0.0_f64;

    for e in edges {
        let (Some(&u), Some(&v)) = (index_by_id.get(&e.source), index_by_id.get(&e.target)) else {
            continue;
        };
        if u == v {
            continue;
        }
        let w = match e.relation {
            EdgeKind::Contains => 2.0,
            EdgeKind::Calls | EdgeKind::Implements | EdgeKind::Inherits => 1.5,
            EdgeKind::Imports | EdgeKind::Documents | EdgeKind::References => 1.0,
        };
        adj[u].push((v, w));
        adj[v].push((u, w));
        degree[u] += w;
        degree[v] += w;
        two_m += 2.0 * w;
    }

    if two_m == 0.0 {
        return (0..n).map(|i| (i, i)).collect();
    }

    let mut comm: Vec<usize> = (0..n).collect();
    let mut tot_deg: Vec<f64> = degree.clone();

    for _pass in 0..12 {
        let mut moved = false;
        for u in 0..n {
            let cur_c = comm[u];
            let k_i = degree[u];
            if k_i == 0.0 {
                continue;
            }

            let mut weights_to_comm: BTreeMap<usize, f64> = BTreeMap::new();
            for &(v, w) in &adj[u] {
                *weights_to_comm.entry(comm[v]).or_insert(0.0) += w;
            }

            tot_deg[cur_c] -= k_i;
            let mut best_c = cur_c;
            let mut best_gain = 0.0_f64;
            let k_i_cur = *weights_to_comm.get(&cur_c).unwrap_or(&0.0);

            for (cand_c, k_i_in) in weights_to_comm {
                let delta_q =
                    (k_i_in - k_i_cur) - (k_i * (tot_deg[cand_c] - tot_deg[cur_c])) / two_m;
                if delta_q > best_gain + 1e-9
                    || (cand_c < best_c && (delta_q - best_gain).abs() < 1e-12 && delta_q > 1e-9)
                {
                    best_gain = delta_q;
                    best_c = cand_c;
                }
            }

            comm[u] = best_c;
            tot_deg[best_c] += k_i;
            if best_c != cur_c {
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }

    // Re-number communities compactly by descending member count (deterministic tie-break).
    let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
    for (u, &c) in comm.iter().enumerate() {
        members.entry(c).or_default().push(u);
    }
    let mut groups: Vec<Vec<usize>> = members.into_values().collect();
    groups.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a[0].cmp(&b[0])));

    let mut out = HashMap::with_capacity(n);
    for (new_id, group) in groups.into_iter().enumerate() {
        for u in group {
            out.insert(u, new_id);
        }
    }
    out
}

fn summarize_communities(
    nodes: &[Node],
    edges: &[Edge],
    index_by_id: &HashMap<String, usize>,
) -> Vec<Community> {
    let mut by_comm: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (idx, n) in nodes.iter().enumerate() {
        if let Some(c) = n.community {
            by_comm.entry(c).or_default().push(idx);
        }
    }

    let mut internal_edges: HashMap<usize, usize> = HashMap::new();
    let mut total_incident: HashMap<usize, usize> = HashMap::new();
    for e in edges {
        let (Some(&u), Some(&v)) = (index_by_id.get(&e.source), index_by_id.get(&e.target)) else {
            continue;
        };
        let (Some(cu), Some(cv)) = (nodes[u].community, nodes[v].community) else {
            continue;
        };
        if cu == cv {
            *internal_edges.entry(cu).or_insert(0) += 1;
            *total_incident.entry(cu).or_insert(0) += 1;
        } else {
            *total_incident.entry(cu).or_insert(0) += 1;
            *total_incident.entry(cv).or_insert(0) += 1;
        }
    }

    let mut result = Vec::new();
    for (cid, members) in by_comm {
        let mut dir_counts: HashMap<String, usize> = HashMap::new();
        let mut langs: HashSet<String> = HashSet::new();
        for &idx in &members {
            let n = &nodes[idx];
            langs.insert(n.language.clone());
            let prefix = n
                .source_file
                .split('/')
                .take(2)
                .collect::<Vec<_>>()
                .join("/");
            *dir_counts.entry(prefix).or_insert(0) += 1;
        }
        let label = dir_counts
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
            .map(|(k, _)| k)
            .unwrap_or_else(|| format!("community-{cid}"));
        let mut languages: Vec<String> = langs.into_iter().collect();
        languages.sort();

        let int_e = *internal_edges.get(&cid).unwrap_or(&0) as f32;
        let tot_e = *total_incident.get(&cid).unwrap_or(&0) as f32;
        let cohesion = if tot_e > 0.0 {
            (int_e / tot_e * 100.0).round() / 100.0
        } else {
            1.0
        };

        result.push(Community {
            id: cid,
            label,
            node_ids: members.into_iter().map(|i| nodes[i].id.clone()).collect(),
            cohesion,
            languages,
        });
    }
    result
}

fn compute_god_nodes(
    nodes: &[Node],
    edges: &[Edge],
    index_by_id: &HashMap<String, usize>,
    limit: usize,
) -> Vec<GodNode> {
    let mut in_deg = vec![0usize; nodes.len()];
    let mut out_deg = vec![0usize; nodes.len()];
    for e in edges {
        if let (Some(&u), Some(&v)) = (index_by_id.get(&e.source), index_by_id.get(&e.target)) {
            out_deg[u] += 1;
            in_deg[v] += 1;
        }
    }

    let mut ranked: Vec<GodNode> = nodes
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
    ranked.truncate(limit);
    ranked
}

fn compute_surprising_bridges(
    nodes: &[Node],
    edges: &[Edge],
    index_by_id: &HashMap<String, usize>,
    limit: usize,
) -> Vec<SurprisingBridge> {
    let mut bridges = Vec::new();
    for e in edges {
        if matches!(e.relation, EdgeKind::Contains) {
            continue;
        }
        let (Some(&u), Some(&v)) = (index_by_id.get(&e.source), index_by_id.get(&e.target)) else {
            continue;
        };
        let (Some(cu), Some(cv)) = (nodes[u].community, nodes[v].community) else {
            continue;
        };
        if cu != cv {
            bridges.push(SurprisingBridge {
                source: nodes[u].id.clone(),
                source_label: nodes[u].label.clone(),
                target: nodes[v].id.clone(),
                target_label: nodes[v].label.clone(),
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
    });
    bridges.truncate(limit);
    bridges
}

fn find_import_cycles(
    nodes: &[Node],
    edges: &[Edge],
    index_by_id: &HashMap<String, usize>,
) -> Vec<Vec<String>> {
    let mut g: DiGraph<usize, ()> = DiGraph::new();
    let mut map: HashMap<usize, NodeIndex> = HashMap::new();
    for e in edges {
        if !matches!(e.relation, EdgeKind::Imports) {
            continue;
        }
        let (Some(&u), Some(&v)) = (index_by_id.get(&e.source), index_by_id.get(&e.target)) else {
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
                .map(|ni| nodes[g[ni]].source_file.clone())
                .collect();
            names.sort();
            names.dedup();
            if names.len() > 1 {
                cycles.push(names);
            }
        }
    }
    cycles.sort();
    cycles
}

/// Interactive query engine loaded from a [`GraphSnapshot`].
pub struct QueryEngine {
    snapshot: GraphSnapshot,
    graph: DiGraph<usize, usize>,
    node_idx_by_id: HashMap<String, NodeIndex>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryHit {
    pub node: Node,
    pub score: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImpactReport {
    pub target: Node,
    pub max_depth: usize,
    pub directly_affected: Vec<Node>,
    pub transitively_affected: Vec<Node>,
    pub affected_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExplainReport {
    pub node: Node,
    pub incoming: Vec<Edge>,
    pub outgoing: Vec<Edge>,
    pub community: Option<Community>,
}

impl QueryEngine {
    pub fn from_snapshot(snapshot: GraphSnapshot) -> Self {
        let mut graph = DiGraph::new();
        let mut node_idx_by_id = HashMap::with_capacity(snapshot.nodes.len());

        for (i, n) in snapshot.nodes.iter().enumerate() {
            let idx = graph.add_node(i);
            node_idx_by_id.insert(n.id.clone(), idx);
        }
        for (ei, e) in snapshot.links.iter().enumerate() {
            if let (Some(&u), Some(&v)) =
                (node_idx_by_id.get(&e.source), node_idx_by_id.get(&e.target))
            {
                graph.add_edge(u, v, ei);
            }
        }

        Self {
            snapshot,
            graph,
            node_idx_by_id,
        }
    }

    pub fn snapshot(&self) -> &GraphSnapshot {
        &self.snapshot
    }

    /// Case-insensitive ranked search across node IDs, labels, and source paths.
    pub fn query(&self, term: &str, limit: usize) -> Vec<QueryHit> {
        let q = term.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<QueryHit> = self
            .snapshot
            .nodes
            .iter()
            .filter_map(|n| {
                let label_l = n.label.to_lowercase();
                let id_l = n.id.to_lowercase();
                let file_l = n.source_file.to_lowercase();
                let score = if label_l == q || id_l == q || file_l == q {
                    100
                } else if label_l.starts_with(&q) {
                    80
                } else if label_l.contains(&q) {
                    60
                } else if file_l.contains(&q) {
                    40
                } else if id_l.contains(&q) {
                    20
                } else {
                    return None;
                };
                Some(QueryHit {
                    node: n.clone(),
                    score,
                })
            })
            .collect();

        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.node.id.cmp(&b.node.id))
        });
        hits.truncate(limit);
        hits
    }

    pub fn resolve_node(&self, symbol_or_id: &str) -> Option<NodeIndex> {
        if let Some(&idx) = self.node_idx_by_id.get(symbol_or_id) {
            return Some(idx);
        }
        let file_id = file_node_id(symbol_or_id);
        if let Some(&idx) = self.node_idx_by_id.get(&file_id) {
            return Some(idx);
        }
        self.query(symbol_or_id, 1)
            .first()
            .and_then(|h| self.node_idx_by_id.get(&h.node.id).copied())
    }

    /// Nodes with incoming `Calls` / `Imports` / `Implements` / `Inherits` / `References` edges to target.
    pub fn callers(&self, symbol_or_id: &str) -> Vec<(Node, Edge)> {
        let Some(target) = self.resolve_node(symbol_or_id) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for edge in self.graph.edges_directed(target, Direction::Incoming) {
            let e = &self.snapshot.links[*edge.weight()];
            if matches!(e.relation, EdgeKind::Contains) {
                continue;
            }
            let src = &self.snapshot.nodes[self.graph[edge.source()]];
            out.push((src.clone(), e.clone()));
        }
        out
    }

    /// Nodes that target calls, imports, inherits, implements, or references.
    pub fn callees(&self, symbol_or_id: &str) -> Vec<(Node, Edge)> {
        let Some(source) = self.resolve_node(symbol_or_id) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for edge in self.graph.edges_directed(source, Direction::Outgoing) {
            let e = &self.snapshot.links[*edge.weight()];
            if matches!(e.relation, EdgeKind::Contains) {
                continue;
            }
            let dst = &self.snapshot.nodes[self.graph[edge.target()]];
            out.push((dst.clone(), e.clone()));
        }
        out
    }

    /// Reverse-BFS blast-radius impact analysis up to `max_depth` hops.
    pub fn impact(&self, symbol_or_id: &str, max_depth: usize) -> Option<ImpactReport> {
        let start = self.resolve_node(symbol_or_id)?;
        let target_node = self.snapshot.nodes[self.graph[start]].clone();

        let mut visited: HashSet<NodeIndex> = HashSet::new();
        visited.insert(start);
        let mut queue: VecDeque<(NodeIndex, usize)> = VecDeque::new();
        queue.push_back((start, 0));

        let mut direct = Vec::new();
        let mut transitive = Vec::new();
        let mut files: HashSet<String> = HashSet::new();

        while let Some((cur, depth)) = queue.pop_front() {
            if depth >= max_depth {
                continue;
            }
            for edge in self.graph.edges_directed(cur, Direction::Incoming) {
                let src = edge.source();
                if visited.insert(src) {
                    let n = self.snapshot.nodes[self.graph[src]].clone();
                    files.insert(n.source_file.clone());
                    if depth == 0 {
                        direct.push(n);
                    } else {
                        transitive.push(n);
                    }
                    queue.push_back((src, depth + 1));
                }
            }
        }

        let mut affected_files: Vec<String> = files.into_iter().collect();
        affected_files.sort();

        Some(ImpactReport {
            target: target_node,
            max_depth,
            directly_affected: direct,
            transitively_affected: transitive,
            affected_files,
        })
    }

    /// Shortest directed path between two symbols (falls back to undirected search if needed).
    pub fn shortest_path(&self, from: &str, to: &str) -> Option<Vec<Node>> {
        let s = self.resolve_node(from)?;
        let t = self.resolve_node(to)?;
        if let Some((_, path)) = astar(&self.graph, s, |n| n == t, |_| 1usize, |_| 0usize) {
            return Some(
                path.into_iter()
                    .map(|ni| self.snapshot.nodes[self.graph[ni]].clone())
                    .collect(),
            );
        }
        None
    }

    pub fn explain(&self, symbol_or_id: &str) -> Option<ExplainReport> {
        let idx = self.resolve_node(symbol_or_id)?;
        let node = self.snapshot.nodes[self.graph[idx]].clone();
        let incoming = self
            .graph
            .edges_directed(idx, Direction::Incoming)
            .map(|e| self.snapshot.links[*e.weight()].clone())
            .collect();
        let outgoing = self
            .graph
            .edges_directed(idx, Direction::Outgoing)
            .map(|e| self.snapshot.links[*e.weight()].clone())
            .collect();
        let community = node.community.and_then(|cid| {
            self.snapshot
                .communities
                .iter()
                .find(|c| c.id == cid)
                .cloned()
        });

        Some(ExplainReport {
            node,
            incoming,
            outgoing,
            community,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::symbol_node_id;

    #[test]
    fn resolves_calls_detects_communities_and_computes_impact() {
        let f_a = file_node_id("src/a.rs");
        let fn_a = symbol_node_id("src/a.rs", None, "alpha", 1);
        let f_b = file_node_id("src/b.rs");
        let fn_b = symbol_node_id("src/b.rs", None, "beta", 1);

        let exts = vec![
            FileExtraction {
                source_file: "src/a.rs".into(),
                language: "rust".into(),
                content_hash: "h1".into(),
                nodes: vec![
                    Node {
                        id: f_a.clone(),
                        label: "a.rs".into(),
                        kind: NodeKind::File,
                        language: "rust".into(),
                        source_file: "src/a.rs".into(),
                        line: 1,
                        end_line: Some(10),
                        community: None,
                        signature: None,
                    },
                    Node {
                        id: fn_a.clone(),
                        label: "alpha".into(),
                        kind: NodeKind::Function,
                        language: "rust".into(),
                        source_file: "src/a.rs".into(),
                        line: 1,
                        end_line: Some(5),
                        community: None,
                        signature: None,
                    },
                ],
                edges: vec![Edge {
                    source: f_a,
                    target: fn_a.clone(),
                    relation: EdgeKind::Contains,
                    confidence: Confidence::Extracted,
                    confidence_score: 1.0,
                    source_file: "src/a.rs".into(),
                    line: 1,
                }],
                pending_refs: vec![PendingRef {
                    from_id: fn_a,
                    target_name: "beta".into(),
                    relation: EdgeKind::Calls,
                    source_file: "src/a.rs".into(),
                    line: 3,
                }],
            },
            FileExtraction {
                source_file: "src/b.rs".into(),
                language: "rust".into(),
                content_hash: "h2".into(),
                nodes: vec![
                    Node {
                        id: f_b.clone(),
                        label: "b.rs".into(),
                        kind: NodeKind::File,
                        language: "rust".into(),
                        source_file: "src/b.rs".into(),
                        line: 1,
                        end_line: Some(10),
                        community: None,
                        signature: None,
                    },
                    Node {
                        id: fn_b.clone(),
                        label: "beta".into(),
                        kind: NodeKind::Function,
                        language: "rust".into(),
                        source_file: "src/b.rs".into(),
                        line: 1,
                        end_line: Some(5),
                        community: None,
                        signature: None,
                    },
                ],
                edges: vec![Edge {
                    source: f_b,
                    target: fn_b,
                    relation: EdgeKind::Contains,
                    confidence: Confidence::Extracted,
                    confidence_score: 1.0,
                    source_file: "src/b.rs".into(),
                    line: 1,
                }],
                pending_refs: vec![],
            },
        ];

        let snap = build_snapshot(".", &exts);
        assert_eq!(snap.stats.total_nodes, 4);
        assert_eq!(snap.stats.total_edges, 3);
        assert!(!snap.communities.is_empty());

        let engine = QueryEngine::from_snapshot(snap);
        let callers = engine.callers("beta");
        assert_eq!(callers.len(), 1);
        assert_eq!(callers[0].0.label, "alpha");

        let impact = engine.impact("beta", 3).unwrap();
        assert!(impact.affected_files.contains(&"src/a.rs".to_string()));

        let path = engine.shortest_path("alpha", "beta").unwrap();
        assert_eq!(path.len(), 2);
    }
}
