use lattice_core::{file_node_id, Community, Edge, EdgeKind, GraphSnapshot, Node};
use petgraph::algo::astar;
use petgraph::graph::{DiGraph, NodeIndex};
use petgraph::visit::EdgeRef;
use petgraph::Direction;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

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
        out.sort_by(|a, b| {
            a.0.id
                .cmp(&b.0.id)
                .then_with(|| a.1.relation.cmp(&b.1.relation))
                .then_with(|| a.1.source_file.cmp(&b.1.source_file))
                .then_with(|| a.1.line.cmp(&b.1.line))
        });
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
        out.sort_by(|a, b| {
            a.0.id
                .cmp(&b.0.id)
                .then_with(|| a.1.relation.cmp(&b.1.relation))
                .then_with(|| a.1.source_file.cmp(&b.1.source_file))
                .then_with(|| a.1.line.cmp(&b.1.line))
        });
        out
    }

    /// Reverse-BFS blast-radius impact analysis up to `max_depth` hops.
    pub fn impact(&self, symbol_or_id: &str, max_depth: usize) -> Option<ImpactReport> {
        self.impact_filtered(symbol_or_id, max_depth, true)
    }

    /// Reverse-BFS blast-radius impact analysis with optional `Contains` edge traversal.
    pub fn impact_filtered(
        &self,
        symbol_or_id: &str,
        max_depth: usize,
        include_contains: bool,
    ) -> Option<ImpactReport> {
        let start = self.resolve_node(symbol_or_id)?;
        let target_node = self.snapshot.nodes[self.graph[start]].clone();

        let mut visited: HashSet<NodeIndex> = HashSet::new();
        visited.insert(start);
        let mut queue: VecDeque<(NodeIndex, usize)> = VecDeque::new();
        queue.push_back((start, 0));

        let mut direct = Vec::new();
        let mut transitive = Vec::new();
        let mut files: BTreeSet<String> = BTreeSet::new();

        while let Some((cur, depth)) = queue.pop_front() {
            if depth >= max_depth {
                continue;
            }
            let mut incoming_srcs: Vec<NodeIndex> = self
                .graph
                .edges_directed(cur, Direction::Incoming)
                .filter_map(|edge| {
                    let e = &self.snapshot.links[*edge.weight()];
                    if !include_contains && matches!(e.relation, EdgeKind::Contains) {
                        return None;
                    }
                    Some(edge.source())
                })
                .collect();
            incoming_srcs.sort_by(|&a, &b| {
                self.snapshot.nodes[self.graph[a]]
                    .id
                    .cmp(&self.snapshot.nodes[self.graph[b]].id)
            });

            for src in incoming_srcs {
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

        direct.sort_by(|a, b| a.id.cmp(&b.id));
        transitive.sort_by(|a, b| a.id.cmp(&b.id));
        let affected_files: Vec<String> = files.into_iter().collect();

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

        // Undirected BFS fallback when no directed path exists.
        let mut visited: HashSet<NodeIndex> = HashSet::new();
        let mut parent: HashMap<NodeIndex, NodeIndex> = HashMap::new();
        let mut queue: VecDeque<NodeIndex> = VecDeque::new();
        visited.insert(s);
        queue.push_back(s);

        while let Some(cur) = queue.pop_front() {
            if cur == t {
                let mut rev = vec![t];
                let mut p = t;
                while let Some(&prev) = parent.get(&p) {
                    rev.push(prev);
                    p = prev;
                }
                rev.reverse();
                return Some(
                    rev.into_iter()
                        .map(|ni| self.snapshot.nodes[self.graph[ni]].clone())
                        .collect(),
                );
            }

            let mut neighbors: Vec<NodeIndex> = self
                .graph
                .edges_directed(cur, Direction::Outgoing)
                .map(|e| e.target())
                .chain(
                    self.graph
                        .edges_directed(cur, Direction::Incoming)
                        .map(|e| e.source()),
                )
                .collect();
            neighbors.sort_by(|&a, &b| {
                self.snapshot.nodes[self.graph[a]]
                    .id
                    .cmp(&self.snapshot.nodes[self.graph[b]].id)
            });
            neighbors.dedup();

            for next in neighbors {
                if visited.insert(next) {
                    parent.insert(next, cur);
                    queue.push_back(next);
                }
            }
        }

        None
    }

    pub fn explain(&self, symbol_or_id: &str) -> Option<ExplainReport> {
        let idx = self.resolve_node(symbol_or_id)?;
        let node = self.snapshot.nodes[self.graph[idx]].clone();
        let mut incoming: Vec<Edge> = self
            .graph
            .edges_directed(idx, Direction::Incoming)
            .map(|e| self.snapshot.links[*e.weight()].clone())
            .collect();
        incoming.sort_by(|a, b| {
            a.source
                .cmp(&b.source)
                .then_with(|| a.target.cmp(&b.target))
                .then_with(|| a.relation.cmp(&b.relation))
                .then_with(|| a.source_file.cmp(&b.source_file))
                .then_with(|| a.line.cmp(&b.line))
        });

        let mut outgoing: Vec<Edge> = self
            .graph
            .edges_directed(idx, Direction::Outgoing)
            .map(|e| self.snapshot.links[*e.weight()].clone())
            .collect();
        outgoing.sort_by(|a, b| {
            a.source
                .cmp(&b.source)
                .then_with(|| a.target.cmp(&b.target))
                .then_with(|| a.relation.cmp(&b.relation))
                .then_with(|| a.source_file.cmp(&b.source_file))
                .then_with(|| a.line.cmp(&b.line))
        });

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
