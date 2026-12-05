use crate::index::IndexedGraph;
use lattice_core::{
    normalize_rel, Community, EdgeKind, Node, ServiceDescriptor, ServiceKind, GRAPH_SCHEMA_VERSION,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Community partition assignment produced by a [`ClusteringStrategy`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partition {
    pub assignment: Vec<usize>,
    pub labels: BTreeMap<usize, String>,
}

/// Pluggable community-detection / graph-partitioning microservice contract.
pub trait ClusteringStrategy: Send + Sync {
    fn descriptor(&self) -> ServiceDescriptor;
    fn cluster(&self, graph: &IndexedGraph<'_>) -> Partition;
}

impl<T: ClusteringStrategy + ?Sized> ClusteringStrategy for Box<T> {
    fn descriptor(&self) -> ServiceDescriptor {
        (**self).descriptor()
    }

    fn cluster(&self, graph: &IndexedGraph<'_>) -> Partition {
        (**self).cluster(graph)
    }
}

/// Greedy Louvain Phase 1 modularity optimization over canonical sorted nodes.
#[derive(Debug, Default, Clone, Copy)]
pub struct LouvainPhase1Strategy;

impl ClusteringStrategy for LouvainPhase1Strategy {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "graph.cluster.louvain_phase1".to_string(),
            kind: ServiceKind::Clustering,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 10,
            capabilities: vec!["louvain".to_string(), "phase1".to_string()],
        }
    }

    fn cluster(&self, graph: &IndexedGraph<'_>) -> Partition {
        let n = graph.nodes.len();
        if n == 0 {
            return Partition {
                assignment: Vec::new(),
                labels: BTreeMap::new(),
            };
        }

        let weighted = WeightedGraph::from_indexed(graph);
        let raw_comm = louvain_phase1_pass(&weighted);
        canonicalize_partition(graph.nodes, &raw_comm, &BTreeMap::new())
    }
}

/// Multi-level Louvain clustering: runs Phase 1 followed by coarsening rounds while modularity improves.
#[derive(Debug, Default, Clone, Copy)]
pub struct MultiLevelLouvainStrategy;

impl ClusteringStrategy for MultiLevelLouvainStrategy {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "graph.cluster.louvain_multilevel".to_string(),
            kind: ServiceKind::Clustering,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 20,
            capabilities: vec!["louvain".to_string(), "multilevel".to_string()],
        }
    }

    fn cluster(&self, graph: &IndexedGraph<'_>) -> Partition {
        let n = graph.nodes.len();
        if n == 0 {
            return Partition {
                assignment: Vec::new(),
                labels: BTreeMap::new(),
            };
        }

        let mut current_graph = WeightedGraph::from_indexed(graph);
        if current_graph.two_m == 0.0 {
            let raw: Vec<usize> = (0..n).collect();
            return canonicalize_partition(graph.nodes, &raw, &BTreeMap::new());
        }

        let mut orig_to_current: Vec<usize> = (0..n).collect();
        let mut current_comm = louvain_phase1_pass(&current_graph);
        let mut best_global: Vec<usize> =
            (0..n).map(|u| current_comm[orig_to_current[u]]).collect();
        let mut best_q = current_graph.modularity(&current_comm);

        for _level in 0..10 {
            let (coarsened, cur_to_super) = current_graph.coarsen(&current_comm);
            if coarsened.n >= current_graph.n || coarsened.n <= 1 {
                break;
            }
            let super_comm = louvain_phase1_pass(&coarsened);
            let coarse_q = coarsened.modularity(&super_comm);
            if coarse_q > best_q + 1e-9 {
                orig_to_current = (0..n).map(|u| cur_to_super[orig_to_current[u]]).collect();
                best_global = (0..n).map(|u| super_comm[orig_to_current[u]]).collect();
                best_q = coarse_q;
                current_comm = super_comm;
                current_graph = coarsened;
            } else {
                break;
            }
        }

        canonicalize_partition(graph.nodes, &best_global, &BTreeMap::new())
    }
}

/// Deterministic boundary clustering grouping nodes by crate/package/directory boundary.
#[derive(Debug, Default, Clone, Copy)]
pub struct BoundaryClusteringStrategy;

impl ClusteringStrategy for BoundaryClusteringStrategy {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "graph.cluster.boundary".to_string(),
            kind: ServiceKind::Clustering,
            version: env!("CARGO_PKG_VERSION").to_string(),
            contract_req: format!("^{GRAPH_SCHEMA_VERSION}"),
            priority: 30,
            capabilities: vec!["boundary".to_string()],
        }
    }

    fn cluster(&self, graph: &IndexedGraph<'_>) -> Partition {
        if graph.nodes.is_empty() {
            return Partition {
                assignment: Vec::new(),
                labels: BTreeMap::new(),
            };
        }

        let mut id_by_boundary: BTreeMap<String, usize> = BTreeMap::new();
        let mut raw_labels: BTreeMap<usize, String> = BTreeMap::new();
        let mut raw_assignment = Vec::with_capacity(graph.nodes.len());

        for node in graph.nodes {
            let key = boundary_key(&node.source_file);
            let next_id = id_by_boundary.len();
            let cid = *id_by_boundary.entry(key.clone()).or_insert(next_id);
            raw_labels.entry(cid).or_insert(key);
            raw_assignment.push(cid);
        }

        canonicalize_partition(graph.nodes, &raw_assignment, &raw_labels)
    }
}

/// Canonical boundary key for a repository-relative path (e.g. `crates/<name>` or top directory).
pub fn boundary_key(source_file: &str) -> String {
    let norm = normalize_rel(source_file);
    let parts: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    match parts.len() {
        0 => "root".to_string(),
        1 => "root".to_string(),
        2 => parts[0].to_string(),
        _ => format!("{}/{}", parts[0], parts[1]),
    }
}

/// Renumber communities deterministically by `(-member_count, min_node_id)` (`INV-02`).
pub fn canonicalize_partition(
    nodes: &[Node],
    raw_assignment: &[usize],
    raw_labels: &BTreeMap<usize, String>,
) -> Partition {
    let n = nodes.len();
    if n == 0 || raw_assignment.len() != n {
        return Partition {
            assignment: Vec::new(),
            labels: BTreeMap::new(),
        };
    }

    let mut members: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (u, &c) in raw_assignment.iter().enumerate() {
        members.entry(c).or_default().push(u);
    }

    let mut groups: Vec<(usize, &str, Vec<usize>)> = members
        .into_iter()
        .map(|(old_c, idxs)| {
            let min_id = idxs
                .iter()
                .map(|&i| nodes[i].id.as_str())
                .min()
                .unwrap_or("");
            (old_c, min_id, idxs)
        })
        .collect();

    groups.sort_by(|a, b| b.2.len().cmp(&a.2.len()).then_with(|| a.1.cmp(b.1)));

    let mut assignment = vec![0usize; n];
    let mut labels = BTreeMap::new();
    for (new_id, (old_id, _, idxs)) in groups.into_iter().enumerate() {
        if let Some(lbl) = raw_labels.get(&old_id) {
            labels.insert(new_id, lbl.clone());
        }
        for u in idxs {
            assignment[u] = new_id;
        }
    }

    Partition { assignment, labels }
}

/// Summarize assigned communities on an [`IndexedGraph`].
pub fn summarize_communities(
    graph: &IndexedGraph<'_>,
    labels: &BTreeMap<usize, String>,
) -> Vec<Community> {
    let mut by_comm: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (idx, n) in graph.nodes.iter().enumerate() {
        if let Some(c) = n.community {
            by_comm.entry(c).or_default().push(idx);
        }
    }

    let mut internal_edges: BTreeMap<usize, usize> = BTreeMap::new();
    let mut total_incident: BTreeMap<usize, usize> = BTreeMap::new();
    for e in graph.edges {
        let (Some(&u), Some(&v)) = (
            graph.index_by_id.get(&e.source),
            graph.index_by_id.get(&e.target),
        ) else {
            continue;
        };
        let (Some(cu), Some(cv)) = (graph.nodes[u].community, graph.nodes[v].community) else {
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
        let mut dir_counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut langs: BTreeSet<String> = BTreeSet::new();
        for &idx in &members {
            let n = &graph.nodes[idx];
            langs.insert(n.language.clone());
            let prefix = n
                .source_file
                .split('/')
                .take(2)
                .collect::<Vec<_>>()
                .join("/");
            *dir_counts.entry(prefix).or_insert(0) += 1;
        }
        let label = labels.get(&cid).cloned().unwrap_or_else(|| {
            dir_counts
                .into_iter()
                .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
                .map(|(k, _)| k)
                .unwrap_or_else(|| format!("community-{cid}"))
        });
        let languages: Vec<String> = langs.into_iter().collect();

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
            node_ids: members
                .into_iter()
                .map(|i| graph.nodes[i].id.clone())
                .collect(),
            cohesion,
            languages,
        });
    }
    result
}

struct WeightedGraph {
    n: usize,
    adj: Vec<Vec<(usize, f64)>>,
    self_loops: Vec<f64>,
    degree: Vec<f64>,
    two_m: f64,
}

impl WeightedGraph {
    fn from_indexed(graph: &IndexedGraph<'_>) -> Self {
        let n = graph.nodes.len();
        let mut adj_map: Vec<BTreeMap<usize, f64>> = vec![BTreeMap::new(); n];
        let mut self_loops = vec![0.0_f64; n];
        let mut degree = vec![0.0_f64; n];
        let mut two_m = 0.0_f64;

        for e in graph.edges {
            let (Some(&u), Some(&v)) = (
                graph.index_by_id.get(&e.source),
                graph.index_by_id.get(&e.target),
            ) else {
                continue;
            };
            let w = match e.relation {
                EdgeKind::Contains => 2.0,
                EdgeKind::Calls | EdgeKind::Implements | EdgeKind::Inherits => 1.5,
                EdgeKind::Imports | EdgeKind::Documents | EdgeKind::References => 1.0,
            };
            if u == v {
                self_loops[u] += 2.0 * w;
                degree[u] += 2.0 * w;
                two_m += 2.0 * w;
            } else {
                *adj_map[u].entry(v).or_insert(0.0) += w;
                *adj_map[v].entry(u).or_insert(0.0) += w;
                degree[u] += w;
                degree[v] += w;
                two_m += 2.0 * w;
            }
        }

        let adj = adj_map
            .into_iter()
            .map(|m| m.into_iter().collect())
            .collect();

        Self {
            n,
            adj,
            self_loops,
            degree,
            two_m,
        }
    }

    fn modularity(&self, comm: &[usize]) -> f64 {
        if self.two_m == 0.0 {
            return 0.0;
        }
        let mut internal: BTreeMap<usize, f64> = BTreeMap::new();
        let mut tot_deg: BTreeMap<usize, f64> = BTreeMap::new();
        for u in 0..self.n {
            let cu = comm[u];
            *tot_deg.entry(cu).or_insert(0.0) += self.degree[u];
            *internal.entry(cu).or_insert(0.0) += self.self_loops[u];
            for &(v, w) in &self.adj[u] {
                if comm[v] == cu {
                    *internal.entry(cu).or_insert(0.0) += w;
                }
            }
        }
        let mut q = 0.0_f64;
        for (c, tot) in tot_deg {
            let inn = *internal.get(&c).unwrap_or(&0.0);
            q += (inn / self.two_m) - (tot / self.two_m).powi(2);
        }
        q
    }

    fn coarsen(&self, comm: &[usize]) -> (Self, Vec<usize>) {
        let mut remap: BTreeMap<usize, usize> = BTreeMap::new();
        let mut node_to_super = vec![0usize; self.n];
        for (u, &c) in comm.iter().enumerate() {
            let next = remap.len();
            let s = *remap.entry(c).or_insert(next);
            node_to_super[u] = s;
        }
        let sn = remap.len();
        let mut adj_map: Vec<BTreeMap<usize, f64>> = vec![BTreeMap::new(); sn];
        let mut self_loops = vec![0.0_f64; sn];
        let mut degree = vec![0.0_f64; sn];
        let mut two_m = 0.0_f64;

        for u in 0..self.n {
            let su = node_to_super[u];
            self_loops[su] += self.self_loops[u];
            degree[su] += self.self_loops[u];
            two_m += self.self_loops[u];

            for &(v, w) in &self.adj[u] {
                let sv = node_to_super[v];
                if su == sv {
                    self_loops[su] += w;
                    degree[su] += w;
                    two_m += w;
                } else {
                    // Each undirected edge (u, v) appears twice in adj (u->v and v->u),
                    // so divide by 2.0 when inserting into undirected super-graph?
                    // No: in `adj_map[su][sv]`, `u->v` adds `w` and `v->u` adds `w` to `adj_map[sv][su]`,
                    // which is exact symmetry without double counting!
                    *adj_map[su].entry(sv).or_insert(0.0) += w;
                    degree[su] += w;
                    two_m += w;
                }
            }
        }

        let adj = adj_map
            .into_iter()
            .map(|m| m.into_iter().collect())
            .collect();
        (
            Self {
                n: sn,
                adj,
                self_loops,
                degree,
                two_m,
            },
            node_to_super,
        )
    }
}

fn louvain_phase1_pass(g: &WeightedGraph) -> Vec<usize> {
    if g.two_m == 0.0 {
        return (0..g.n).collect();
    }

    let mut comm: Vec<usize> = (0..g.n).collect();
    let mut tot_deg: Vec<f64> = g.degree.clone();

    for _pass in 0..12 {
        let mut moved = false;
        for u in 0..g.n {
            let cur_c = comm[u];
            let k_i = g.degree[u];
            if k_i == 0.0 {
                continue;
            }

            let mut weights_to_comm: BTreeMap<usize, f64> = BTreeMap::new();
            for &(v, w) in &g.adj[u] {
                *weights_to_comm.entry(comm[v]).or_insert(0.0) += w;
            }

            tot_deg[cur_c] -= k_i;
            let mut best_c = cur_c;
            let mut best_gain = 0.0_f64;
            let k_i_cur = *weights_to_comm.get(&cur_c).unwrap_or(&0.0);

            for (cand_c, k_i_in) in weights_to_comm {
                let delta_q =
                    (k_i_in - k_i_cur) - (k_i * (tot_deg[cand_c] - tot_deg[cur_c])) / g.two_m;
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

    // Compact community IDs before returning.
    let mut remap: HashMap<usize, usize> = HashMap::new();
    for c in &mut comm {
        let next = remap.len();
        *c = *remap.entry(*c).or_insert(next);
    }
    comm
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::{Confidence, Edge, NodeKind};

    fn make_node(id: &str, file: &str) -> Node {
        Node {
            id: id.to_string(),
            label: id.to_string(),
            kind: NodeKind::Function,
            language: "rust".to_string(),
            source_file: file.to_string(),
            line: 1,
            end_line: Some(5),
            community: None,
            signature: None,
            meta: BTreeMap::new(),
        }
    }

    fn make_edge(src: &str, dst: &str, file: &str, rel: EdgeKind) -> Edge {
        Edge {
            source: src.to_string(),
            target: dst.to_string(),
            relation: rel,
            confidence: Confidence::Extracted,
            confidence_score: 1.0,
            source_file: file.to_string(),
            line: 1,
            meta: BTreeMap::new(),
        }
    }

    #[test]
    fn boundary_clustering_groups_by_crate_or_dir_and_populates_labels() {
        let mut nodes = vec![
            make_node("a1", "crates/core/src/lib.rs"),
            make_node("a2", "crates/core/src/model.rs"),
            make_node("b1", "crates/graph/src/lib.rs"),
        ];
        nodes.sort_by(|a, b| a.id.cmp(&b.id));
        let index_by_id: HashMap<String, usize> = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i))
            .collect();
        let ig = IndexedGraph::new(&nodes, &[], &index_by_id);

        let part = BoundaryClusteringStrategy.cluster(&ig);
        assert_eq!(part.assignment[0], part.assignment[1]);
        assert_ne!(part.assignment[0], part.assignment[2]);
        assert_eq!(
            part.labels.get(&part.assignment[0]).map(String::as_str),
            Some("crates/core")
        );
        assert_eq!(
            part.labels.get(&part.assignment[2]).map(String::as_str),
            Some("crates/graph")
        );
    }

    #[test]
    fn multilevel_louvain_and_phase1_produce_valid_canonical_partitions() {
        let nodes = vec![
            make_node("n0", "src/a.rs"),
            make_node("n1", "src/a.rs"),
            make_node("n2", "src/a.rs"),
            make_node("n3", "src/b.rs"),
            make_node("n4", "src/b.rs"),
            make_node("n5", "src/b.rs"),
        ];
        let edges = vec![
            make_edge("n0", "n1", "src/a.rs", EdgeKind::Calls),
            make_edge("n1", "n2", "src/a.rs", EdgeKind::Calls),
            make_edge("n2", "n0", "src/a.rs", EdgeKind::Calls),
            make_edge("n3", "n4", "src/b.rs", EdgeKind::Calls),
            make_edge("n4", "n5", "src/b.rs", EdgeKind::Calls),
            make_edge("n5", "n3", "src/b.rs", EdgeKind::Calls),
            make_edge("n0", "n3", "src/a.rs", EdgeKind::Imports),
        ];
        let index_by_id: HashMap<String, usize> = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i))
            .collect();
        let ig = IndexedGraph::new(&nodes, &edges, &index_by_id);

        let p1 = LouvainPhase1Strategy.cluster(&ig);
        let p2 = MultiLevelLouvainStrategy.cluster(&ig);
        assert_eq!(p1.assignment.len(), 6);
        assert_eq!(p2.assignment.len(), 6);
        assert_eq!(p1.assignment[0], p1.assignment[1]);
        assert_eq!(p2.assignment[0], p2.assignment[1]);
        assert_ne!(p2.assignment[0], p2.assignment[3]);
    }
}
