//! Bounded, deterministic, dependency-free graph kernel shared by typed graph projections.
//!
//! Ported from AgentKit's `agentkit_core::graph` (same public names and semantics) so that
//! library consumers can re-export it instead of maintaining a second implementation.
//!
//! A graph stores relations, not authority. Callers own provenance and trust.
//! Invariants:
//! - Adjacency is kept in `BTreeMap`/`BTreeSet`, so every traversal is deterministic.
//! - Node and edge counts are hard-limited by [`Limits`]; overruns fail with
//!   [`GraphError::Limit`] instead of returning partial results.
//! - Unknown node IDs are typed errors ([`GraphError::UnknownNode`]), never silently skipped.
//!
//! This module intentionally does not use `petgraph` or any other dependency.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub mod strategy;

pub use strategy::{
    DependencyOrder, Direction, GraphView, ImpactSet, InducedView, Neighbors, ShortestPath,
    Strategy,
};

/// Default node limit used by [`Graph::new`].
pub const MAX_NODES: usize = 4096;
/// Default edge limit used by [`Graph::new`].
pub const MAX_EDGES: usize = 32768;

/// Typed graph failure. `Limit` means a hard bound was hit; no partial output is returned.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GraphError<K> {
    DuplicateNode(K),
    UnknownNode(K),
    Cycle(K),
    Limit,
}

impl<K: std::fmt::Debug> std::fmt::Display for GraphError<K> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DuplicateNode(k) => write!(f, "duplicate graph node {k:?}"),
            Self::UnknownNode(k) => write!(f, "unknown graph node {k:?}"),
            Self::Cycle(k) => write!(f, "cycle detected at graph node {k:?}"),
            Self::Limit => f.write_str("graph limit exceeded"),
        }
    }
}

impl<K: std::fmt::Debug> std::error::Error for GraphError<K> {}

/// Hard node/edge bounds for a [`Graph`]. Strategies never exceed these bounds either.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub max_nodes: usize,
    pub max_edges: usize,
}

impl Limits {
    /// AgentKit-compatible defaults: [`MAX_NODES`] nodes and [`MAX_EDGES`] edges.
    pub const DEFAULT: Self = Self {
        max_nodes: MAX_NODES,
        max_edges: MAX_EDGES,
    };
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Typed directed multi-relation graph with outgoing and incoming adjacency.
#[derive(Clone, Debug)]
pub struct Graph<K, R> {
    outgoing: BTreeMap<K, BTreeSet<(R, K)>>,
    incoming: BTreeMap<K, BTreeSet<(R, K)>>,
    edges: usize,
    limits: Limits,
}

impl<K: Ord + Clone, R: Ord + Copy> Graph<K, R> {
    /// Create a graph with the default [`Limits`] (4096 nodes, 32768 edges).
    pub fn new(nodes: impl IntoIterator<Item = K>) -> Result<Self, GraphError<K>> {
        Self::with_limits(nodes, Limits::DEFAULT)
    }

    /// Create a graph with explicit hard limits. Duplicate nodes and overruns fail closed.
    pub fn with_limits(
        nodes: impl IntoIterator<Item = K>,
        limits: Limits,
    ) -> Result<Self, GraphError<K>> {
        let mut outgoing = BTreeMap::new();
        let mut incoming = BTreeMap::new();
        for node in nodes {
            if outgoing.contains_key(&node) {
                return Err(GraphError::DuplicateNode(node));
            }
            if outgoing.len() == limits.max_nodes {
                return Err(GraphError::Limit);
            }
            incoming.insert(node.clone(), BTreeSet::new());
            outgoing.insert(node, BTreeSet::new());
        }
        Ok(Self {
            outgoing,
            incoming,
            edges: 0,
            limits,
        })
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    pub fn node_count(&self) -> usize {
        self.outgoing.len()
    }

    pub fn edge_count(&self) -> usize {
        self.edges
    }

    pub fn contains_node(&self, node: &K) -> bool {
        self.outgoing.contains_key(node)
    }

    pub fn nodes(&self) -> impl Iterator<Item = &K> {
        self.outgoing.keys()
    }

    /// Add a typed edge. Re-adding an existing `(from, relation, to)` edge is a no-op.
    pub fn add_edge(&mut self, from: K, relation: R, to: K) -> Result<(), GraphError<K>> {
        if !self.outgoing.contains_key(&to) {
            return Err(GraphError::UnknownNode(to));
        }
        let links = self
            .outgoing
            .get_mut(&from)
            .ok_or_else(|| GraphError::UnknownNode(from.clone()))?;
        if links.contains(&(relation, to.clone())) {
            return Ok(());
        }
        if self.edges == self.limits.max_edges {
            return Err(GraphError::Limit);
        }
        links.insert((relation, to.clone()));
        if let Some(rev) = self.incoming.get_mut(&to) {
            rev.insert((relation, from));
        }
        self.edges += 1;
        Ok(())
    }

    pub fn outgoing(&self, from: &K) -> Result<impl Iterator<Item = &(R, K)>, GraphError<K>> {
        Ok(self
            .outgoing
            .get(from)
            .ok_or_else(|| GraphError::UnknownNode(from.clone()))?
            .iter())
    }

    pub fn incoming(&self, to: &K) -> Result<impl Iterator<Item = &(R, K)>, GraphError<K>> {
        Ok(self
            .incoming
            .get(to)
            .ok_or_else(|| GraphError::UnknownNode(to.clone()))?
            .iter())
    }

    /// Iterative postorder closure: dependencies first; only the requested relation.
    /// Cycles in this relation fail closed; unrelated cycles are legal.
    pub fn dependency_order(
        &self,
        roots: impl IntoIterator<Item = K>,
        relation: R,
    ) -> Result<Vec<K>, GraphError<K>> {
        let roots: BTreeSet<_> = roots.into_iter().collect();
        let mut active = BTreeSet::new();
        let mut done = BTreeSet::new();
        let mut result = Vec::new();
        for root in roots {
            let mut stack = vec![(root, false)];
            while let Some((node, exiting)) = stack.pop() {
                if exiting {
                    active.remove(&node);
                    done.insert(node.clone());
                    result.push(node);
                    continue;
                }
                if done.contains(&node) {
                    continue;
                }
                if !active.insert(node.clone()) {
                    return Err(GraphError::Cycle(node));
                }
                let links = self
                    .outgoing
                    .get(&node)
                    .ok_or_else(|| GraphError::UnknownNode(node.clone()))?;
                stack.push((node, true));
                for (_, target) in links.iter().rev().filter(|(r, _)| *r == relation) {
                    stack.push((target.clone(), false));
                }
            }
        }
        Ok(result)
    }

    /// Deterministic reverse-impact closure: all nodes that transitively reach `roots`
    /// via `relation` (including `roots` themselves, roots first in BFS distance order).
    /// Cycles in reverse edges are tolerated safely via visited set without infinite loops.
    pub fn reverse_impact(
        &self,
        roots: impl IntoIterator<Item = K>,
        relation: R,
    ) -> Result<Vec<K>, GraphError<K>> {
        let roots: BTreeSet<_> = roots.into_iter().collect();
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();
        let mut order = Vec::new();
        for root in roots {
            if !self.incoming.contains_key(&root) {
                return Err(GraphError::UnknownNode(root));
            }
            if visited.insert(root.clone()) {
                queue.push_back(root);
            }
        }
        while let Some(node) = queue.pop_front() {
            order.push(node.clone());
            for (r, source) in &self.incoming[&node] {
                if *r == relation && visited.insert(source.clone()) {
                    queue.push_back(source.clone());
                }
            }
        }
        Ok(order)
    }

    /// Shortest relation-specific path, stable tie-breaking, bounded by graph size.
    /// A missing path is not evidence that an extractor captured every edge.
    pub fn path(&self, from: &K, to: &K, relation: R) -> Result<Option<Vec<K>>, GraphError<K>> {
        for key in [from, to] {
            if !self.outgoing.contains_key(key) {
                return Err(GraphError::UnknownNode(key.clone()));
            }
        }
        let mut queue = VecDeque::from([from.clone()]);
        let mut parents: BTreeMap<K, Option<K>> = BTreeMap::from([(from.clone(), None)]);
        while let Some(node) = queue.pop_front() {
            if &node == to {
                let mut path = vec![node.clone()];
                let mut current = node;
                while let Some(Some(parent)) = parents.get(&current) {
                    current = parent.clone();
                    path.push(current.clone());
                }
                path.reverse();
                return Ok(Some(path));
            }
            for (_, target) in self.outgoing[&node].iter().filter(|(r, _)| *r == relation) {
                if !parents.contains_key(target) {
                    parents.insert(target.clone(), Some(node.clone()));
                    queue.push_back(target.clone());
                }
            }
        }
        Ok(None)
    }
}
