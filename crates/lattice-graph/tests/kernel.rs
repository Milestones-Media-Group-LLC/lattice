//! Benign and adversarial kernel fixtures ported from AgentKit `crates/agentkit-core/tests/graph.rs`.
//! AgentKit-specific cases (`secret_to_network`, catalog `links`) stay in AgentKit.
use lattice_graph::kernel::{
    strategy::{DependencyOrder, Direction, ImpactSet, InducedView, Neighbors, Strategy},
    Graph, GraphError, Limits, ShortestPath, MAX_EDGES, MAX_NODES,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Edge {
    Requires,
    Related,
}

#[test]
fn deterministic_closure_and_cycle_separation() {
    let mut g = Graph::new([4, 2, 1, 3]).unwrap();
    for (a, b) in [(1, 3), (1, 2), (2, 4), (3, 4)] {
        g.add_edge(a, Edge::Requires, b).unwrap();
    }
    g.add_edge(4, Edge::Related, 1).unwrap();
    assert_eq!(
        g.dependency_order([1, 1], Edge::Requires).unwrap(),
        vec![4, 2, 3, 1]
    );
    assert_eq!(g.path(&1, &4, Edge::Requires).unwrap(), Some(vec![1, 2, 4]));
    assert_eq!(g.path(&4, &1, Edge::Requires).unwrap(), None);
    assert_eq!(
        g.reverse_impact([4], Edge::Requires).unwrap(),
        vec![4, 2, 3, 1]
    );
    g.add_edge(4, Edge::Requires, 1).unwrap();
    assert!(matches!(
        g.dependency_order([1], Edge::Requires),
        Err(GraphError::Cycle(_))
    ));
    assert_eq!(
        (ImpactSet {
            roots: vec![4],
            relation: Edge::Requires,
            max_nodes: 10,
        })
        .execute(&g)
        .unwrap(),
        vec![4, 2, 3, 1]
    );
    assert_eq!(
        (ImpactSet {
            roots: vec![4],
            relation: Edge::Requires,
            max_nodes: 2,
        })
        .execute(&g),
        Err(GraphError::Limit)
    );
}

#[test]
fn neighbors_strategy_respects_depth_direction_and_caps() {
    let mut g = Graph::new([1, 2, 3, 4]).unwrap();
    g.add_edge(1, Edge::Requires, 2).unwrap();
    g.add_edge(2, Edge::Requires, 3).unwrap();
    g.add_edge(4, Edge::Requires, 2).unwrap();
    g.add_edge(2, Edge::Related, 1).unwrap();

    let one_hop_both = (Neighbors {
        root: 2,
        direction: Direction::Both,
        relations: [Edge::Requires].into_iter().collect(),
        max_depth: 1,
        max_nodes: 10,
        max_edges: 10,
    })
    .execute(&g)
    .unwrap();
    assert_eq!(one_hop_both.nodes, vec![1, 2, 3, 4]);
    assert_eq!(
        one_hop_both.edges,
        vec![
            (1, Edge::Requires, 2),
            (2, Edge::Requires, 3),
            (4, Edge::Requires, 2)
        ]
    );

    let limited = Neighbors {
        root: 1,
        direction: Direction::Outgoing,
        relations: [Edge::Requires].into_iter().collect(),
        max_depth: 2,
        max_nodes: 2,
        max_edges: 10,
    };
    assert_eq!(limited.execute(&g), Err(GraphError::Limit));

    let unknown = Neighbors {
        root: 99,
        direction: Direction::Incoming,
        relations: [Edge::Requires].into_iter().collect(),
        max_depth: 1,
        max_nodes: 10,
        max_edges: 10,
    };
    assert_eq!(unknown.execute(&g), Err(GraphError::UnknownNode(99)));
}

#[test]
fn graph_rejects_invalid_inputs_and_handles_deep_chains() {
    assert!(matches!(
        Graph::<_, Edge>::new([1, 1]),
        Err(GraphError::DuplicateNode(1))
    ));
    assert!(matches!(
        Graph::<_, Edge>::new(0..=MAX_NODES),
        Err(GraphError::Limit)
    ));
    let mut g = Graph::new(0..MAX_NODES).unwrap();
    assert_eq!(
        g.add_edge(0, Edge::Requires, MAX_NODES),
        Err(GraphError::UnknownNode(MAX_NODES))
    );
    assert_eq!(
        g.add_edge(MAX_NODES, Edge::Requires, 0),
        Err(GraphError::UnknownNode(MAX_NODES))
    );
    for i in 1..MAX_NODES {
        g.add_edge(i - 1, Edge::Requires, i).unwrap();
    }
    let order = g.dependency_order([0], Edge::Requires).unwrap();
    assert_eq!(order.len(), MAX_NODES);
    assert_eq!(order[0], MAX_NODES - 1);
    assert_eq!(order[MAX_NODES - 1], 0);
    assert_eq!(
        g.reverse_impact([99_999], Edge::Requires),
        Err(GraphError::UnknownNode(99_999))
    );
    assert_eq!(
        g.path(&0, &99_999, Edge::Requires),
        Err(GraphError::UnknownNode(99_999))
    );
}

#[test]
fn graph_view_is_induced_relation_filtered_and_bounded() {
    let mut g = Graph::new([3, 1, 2]).unwrap();
    g.add_edge(1, Edge::Requires, 2).unwrap();
    g.add_edge(2, Edge::Requires, 3).unwrap();
    g.add_edge(2, Edge::Related, 1).unwrap();
    let view = |max_edges| InducedView {
        nodes: [1, 2].into_iter().collect(),
        relations: [Edge::Requires].into_iter().collect(),
        max_nodes: 2,
        max_edges,
    };
    let projected = view(1).execute(&g).unwrap();
    // Never widens scope: node 3 is reachable but not authorized.
    assert_eq!(projected.nodes, vec![1, 2]);
    assert_eq!(projected.edges, vec![(1, Edge::Requires, 2)]);
    assert_eq!(view(0).execute(&g), Err(GraphError::Limit));
    assert_eq!(
        DependencyOrder {
            roots: vec![1],
            relation: Edge::Requires
        }
        .execute(&g)
        .unwrap(),
        vec![3, 2, 1]
    );
    let invalid = InducedView {
        nodes: [99].into_iter().collect(),
        ..view(1)
    };
    assert_eq!(invalid.execute(&g), Err(GraphError::UnknownNode(99)));
}

#[test]
fn shortest_path_strategy_is_stable() {
    let mut g = Graph::new([1, 2, 3, 4]).unwrap();
    g.add_edge(1, Edge::Requires, 3).unwrap();
    g.add_edge(1, Edge::Requires, 2).unwrap();
    g.add_edge(2, Edge::Requires, 4).unwrap();
    g.add_edge(3, Edge::Requires, 4).unwrap();
    let path = ShortestPath {
        from: 1,
        to: 4,
        relation: Edge::Requires,
    }
    .execute(&g)
    .unwrap();
    assert_eq!(path, Some(vec![1, 2, 4]));
    assert_eq!(
        ShortestPath {
            from: 1,
            to: 4,
            relation: Edge::Related,
        }
        .execute(&g)
        .unwrap(),
        None
    );
}

#[test]
fn default_limits_match_agentkit_and_custom_limits_fail_closed() {
    assert_eq!(Limits::default(), Limits::DEFAULT);
    assert_eq!(Limits::DEFAULT.max_nodes, 4096);
    assert_eq!(Limits::DEFAULT.max_edges, 32768);
    assert_eq!(MAX_EDGES, 32768);
    assert_eq!(
        Graph::<u32, Edge>::new([]).unwrap().limits(),
        Limits::DEFAULT
    );

    let small = Limits {
        max_nodes: 3,
        max_edges: 2,
    };
    assert_eq!(
        Graph::<_, Edge>::with_limits(0..4, small).unwrap_err(),
        GraphError::Limit
    );
    let mut g = Graph::with_limits(0..3, small).unwrap();
    g.add_edge(0, Edge::Requires, 1).unwrap();
    g.add_edge(1, Edge::Requires, 2).unwrap();
    // Duplicate edges are idempotent and do not consume budget.
    g.add_edge(1, Edge::Requires, 2).unwrap();
    assert_eq!(g.edge_count(), 2);
    assert_eq!(g.add_edge(2, Edge::Requires, 0), Err(GraphError::Limit));
    assert_eq!(g.edge_count(), 2);

    // Strategy caps are clamped to the graph's limits.
    assert_eq!(
        DependencyOrder {
            roots: vec![0, 1, 2, 0],
            relation: Edge::Requires
        }
        .execute(&g),
        Err(GraphError::Limit)
    );
    let wide = Neighbors {
        root: 0,
        direction: Direction::Outgoing,
        relations: [Edge::Requires].into_iter().collect(),
        max_depth: 5,
        max_nodes: usize::MAX,
        max_edges: 1,
    };
    assert_eq!(wide.execute(&g), Err(GraphError::Limit));

    // Larger-than-default limits are allowed for repo-scale graphs.
    let big = Limits {
        max_nodes: MAX_NODES + 1,
        max_edges: MAX_EDGES,
    };
    assert_eq!(
        Graph::<_, Edge>::with_limits(0..=MAX_NODES, big)
            .unwrap()
            .node_count(),
        MAX_NODES + 1
    );
}

#[test]
fn graph_error_displays_without_panicking() {
    let err: GraphError<u32> = GraphError::Cycle(7);
    assert_eq!(err.to_string(), "cycle detected at graph node 7");
    assert_eq!(GraphError::<u32>::Limit.to_string(), "graph limit exceeded");
}
