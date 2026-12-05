use anyhow::Result;
use lattice_core::{EdgeKind, GraphSnapshot, Node};
use lattice_graph::{boundary_key, DefaultDiffStrategy, QueryEngine, SnapshotDiffStrategy};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::fmt::Write as _;
use std::path::PathBuf;

/// Overall architectural risk rating computed from a PR graph diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

impl RiskLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "LOW",
            Self::Medium => "MEDIUM",
            Self::High => "HIGH",
        }
    }
}

/// Request parameters for comparing two persisted `graph.json` snapshots.
#[derive(Debug, Clone)]
pub struct PrImpactRequest {
    pub old_graph: PathBuf,
    pub new_graph: PathBuf,
    pub depth: usize,
    pub max_items: usize,
}

impl Default for PrImpactRequest {
    fn default() -> Self {
        Self {
            old_graph: PathBuf::new(),
            new_graph: PathBuf::new(),
            depth: 3,
            max_items: 25,
        }
    }
}

/// Single downstream symbol reached within the blast radius of a PR diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImpactedSymbol {
    pub id: String,
    pub label: String,
    pub source_file: String,
    pub repo: Option<String>,
    pub distance: usize,
}

/// Deterministic PR impact report summarizing structural diffs, cycles, cross-boundary drift,
/// affected repositories, and ranked blast-radius symbols (`INV-02`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrImpactReport {
    pub risk: RiskLevel,
    pub risk_reasons: Vec<String>,
    pub added_nodes: usize,
    pub removed_nodes: usize,
    pub added_edges: usize,
    pub removed_edges: usize,
    pub added_cycles: Vec<Vec<String>>,
    pub resolved_cycles: Vec<Vec<String>>,
    pub cross_boundary_delta: i64,
    pub touched_repos: Vec<String>,
    pub impacted_repos: Vec<String>,
    pub blast_radius_count: usize,
    pub top_impacted: Vec<ImpactedSymbol>,
}

/// Load `old_graph` and `new_graph` JSON snapshots from disk and compute PR impact.
pub fn compute_pr_impact(req: &PrImpactRequest) -> Result<PrImpactReport> {
    let old = GraphSnapshot::load_json(&req.old_graph)?;
    let new = GraphSnapshot::load_json(&req.new_graph)?;
    Ok(compute_pr_impact_snapshots(
        &old,
        &new,
        req.depth,
        req.max_items,
    ))
}

/// Compute a deterministic PR impact report directly from two in-memory [`GraphSnapshot`]s.
pub fn compute_pr_impact_snapshots(
    old: &GraphSnapshot,
    new: &GraphSnapshot,
    depth: usize,
    max_items: usize,
) -> PrImpactReport {
    let diff = DefaultDiffStrategy.diff(old, new);
    let max_depth = depth.max(1);
    let item_limit = max_items.max(1);

    let new_node_by_id: BTreeMap<&str, &Node> =
        new.nodes.iter().map(|n| (n.id.as_str(), n)).collect();

    let mut changed_new_ids: BTreeSet<String> = BTreeSet::new();
    for node in &diff.added_nodes {
        if new_node_by_id.contains_key(node.id.as_str()) {
            changed_new_ids.insert(node.id.clone());
        }
    }
    for edge in diff.added_edges.iter().chain(diff.removed_edges.iter()) {
        if new_node_by_id.contains_key(edge.source.as_str()) {
            changed_new_ids.insert(edge.source.clone());
        }
        if new_node_by_id.contains_key(edge.target.as_str()) {
            changed_new_ids.insert(edge.target.clone());
        }
    }

    let mut touched_repos_set: BTreeSet<String> = BTreeSet::new();
    for id in &changed_new_ids {
        if let Some(node) = new_node_by_id.get(id.as_str()) {
            if let Some(repo) = node_repo(node) {
                touched_repos_set.insert(repo);
            }
        }
    }
    for node in &diff.removed_nodes {
        if let Some(repo) = node_repo(node) {
            touched_repos_set.insert(repo);
        }
    }

    let engine = QueryEngine::from_snapshot(new.clone());

    let mut incoming: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for edge in &new.links {
        if new_node_by_id.contains_key(edge.source.as_str())
            && new_node_by_id.contains_key(edge.target.as_str())
        {
            incoming
                .entry(edge.target.as_str())
                .or_default()
                .push(edge.source.as_str());
        }
    }
    for preds in incoming.values_mut() {
        preds.sort();
        preds.dedup();
    }

    let mut min_distances: BTreeMap<String, usize> = BTreeMap::new();
    for seed_id in &changed_new_ids {
        let Some(impact) = engine.impact(seed_id, max_depth) else {
            continue;
        };
        let exact_dists = if max_depth > 2 && !impact.transitively_affected.is_empty() {
            Some(reverse_bfs_distances(seed_id, &incoming, max_depth))
        } else {
            None
        };

        for node in impact.directly_affected {
            if changed_new_ids.contains(&node.id) {
                continue;
            }
            record_min_distance(&mut min_distances, node.id, 1);
        }
        for node in impact.transitively_affected {
            if changed_new_ids.contains(&node.id) {
                continue;
            }
            let dist = exact_dists
                .as_ref()
                .and_then(|m| m.get(node.id.as_str()).copied())
                .unwrap_or(2);
            record_min_distance(&mut min_distances, node.id, dist);
        }
    }

    let mut impacted_repos_set = touched_repos_set.clone();
    let mut top_impacted: Vec<ImpactedSymbol> = Vec::with_capacity(min_distances.len());
    for (id, dist) in &min_distances {
        if let Some(node) = new_node_by_id.get(id.as_str()) {
            let repo = node_repo(node);
            if let Some(ref r) = repo {
                impacted_repos_set.insert(r.clone());
            }
            top_impacted.push(ImpactedSymbol {
                id: node.id.clone(),
                label: node.label.clone(),
                source_file: node.source_file.clone(),
                repo,
                distance: *dist,
            });
        }
    }
    top_impacted.sort_by(|a, b| {
        a.distance
            .cmp(&b.distance)
            .then_with(|| a.source_file.cmp(&b.source_file))
            .then_with(|| a.id.cmp(&b.id))
    });
    let blast_radius_count = top_impacted.len();
    top_impacted.truncate(item_limit);

    let cross_boundary_delta = match (
        extension_cross_boundary_edges(new),
        extension_cross_boundary_edges(old),
    ) {
        (Some(new_cb), Some(old_cb)) => new_cb - old_cb,
        _ => count_cross_boundary_edges(new) - count_cross_boundary_edges(old),
    };

    let is_high = !diff.added_cycles.is_empty()
        || blast_radius_count >= 25
        || impacted_repos_set.len() >= 3
        || cross_boundary_delta >= 10;
    let is_medium = !is_high
        && (blast_radius_count >= 5 || impacted_repos_set.len() >= 2 || cross_boundary_delta > 0);
    let risk = if is_high {
        RiskLevel::High
    } else if is_medium {
        RiskLevel::Medium
    } else {
        RiskLevel::Low
    };

    let mut risk_reasons = Vec::new();
    if !diff.added_cycles.is_empty() {
        risk_reasons.push(format!(
            "introduced {} new import cycle(s)",
            diff.added_cycles.len()
        ));
    }
    if blast_radius_count >= 25 {
        risk_reasons.push(format!(
            "large blast radius: {blast_radius_count} impacted symbol(s) (>= 25)"
        ));
    } else if blast_radius_count >= 5 {
        risk_reasons.push(format!(
            "moderate blast radius: {blast_radius_count} impacted symbol(s) (>= 5)"
        ));
    }
    if impacted_repos_set.len() >= 3 {
        risk_reasons.push(format!(
            "wide cross-repository impact across {} repositories (>= 3)",
            impacted_repos_set.len()
        ));
    } else if impacted_repos_set.len() >= 2 {
        risk_reasons.push(format!(
            "cross-repository impact spans {} repositories (>= 2)",
            impacted_repos_set.len()
        ));
    }
    if cross_boundary_delta >= 10 {
        risk_reasons.push(format!(
            "significant cross-boundary coupling increase ({cross_boundary_delta:+} >= 10)"
        ));
    } else if cross_boundary_delta > 0 {
        risk_reasons.push(format!(
            "cross-boundary coupling increased ({cross_boundary_delta:+})"
        ));
    }

    if risk_reasons.is_empty() {
        let no_diff = diff.added_nodes.is_empty()
            && diff.removed_nodes.is_empty()
            && diff.added_edges.is_empty()
            && diff.removed_edges.is_empty()
            && diff.added_cycles.is_empty()
            && diff.resolved_cycles.is_empty();
        if no_diff {
            risk_reasons.push("no structural graph changes detected".to_string());
        } else {
            risk_reasons.push(format!(
                "contained structural change ({blast_radius_count} impacted symbol(s), cross-boundary delta {cross_boundary_delta:+})"
            ));
        }
    }

    PrImpactReport {
        risk,
        risk_reasons,
        added_nodes: diff.added_nodes.len(),
        removed_nodes: diff.removed_nodes.len(),
        added_edges: diff.added_edges.len(),
        removed_edges: diff.removed_edges.len(),
        added_cycles: diff.added_cycles,
        resolved_cycles: diff.resolved_cycles,
        cross_boundary_delta,
        touched_repos: touched_repos_set.into_iter().collect(),
        impacted_repos: impacted_repos_set.into_iter().collect(),
        blast_radius_count,
        top_impacted,
    }
}

impl PrImpactReport {
    /// Render a GitHub-Flavored Markdown PR comment summarizing impact, cycles, and blast radius.
    pub fn render_markdown(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "## Lattice PR Impact — `{}`\n", self.risk.as_str());

        let _ = writeln!(out, "**Risk Reasons**");
        for reason in &self.risk_reasons {
            let _ = writeln!(out, "- {reason}");
        }
        out.push('\n');

        let _ = writeln!(out, "### Structural Diff Summary\n");
        let _ = writeln!(out, "| Metric | Value |");
        let _ = writeln!(out, "| --- | ---: |");
        let _ = writeln!(out, "| Risk Level | `{}` |", self.risk.as_str());
        let _ = writeln!(out, "| Added Nodes | {} |", self.added_nodes);
        let _ = writeln!(out, "| Removed Nodes | {} |", self.removed_nodes);
        let _ = writeln!(out, "| Added Edges | {} |", self.added_edges);
        let _ = writeln!(out, "| Removed Edges | {} |", self.removed_edges);
        let _ = writeln!(out, "| Added Import Cycles | {} |", self.added_cycles.len());
        let _ = writeln!(
            out,
            "| Resolved Import Cycles | {} |",
            self.resolved_cycles.len()
        );
        let _ = writeln!(
            out,
            "| Cross-Boundary Edge Delta | {:+} |",
            self.cross_boundary_delta
        );
        let _ = writeln!(
            out,
            "| Blast Radius Symbols | {} |\n",
            self.blast_radius_count
        );

        let _ = writeln!(out, "### Import Cycles\n");
        let _ = writeln!(out, "**New Cycles**");
        if self.added_cycles.is_empty() {
            let _ = writeln!(out, "- _None_");
        } else {
            for cycle in &self.added_cycles {
                let formatted = cycle
                    .iter()
                    .map(|p| format!("`{p}`"))
                    .collect::<Vec<_>>()
                    .join(" -> ");
                let _ = writeln!(out, "- {formatted}");
            }
        }
        out.push('\n');

        let _ = writeln!(out, "**Resolved Cycles**");
        if self.resolved_cycles.is_empty() {
            let _ = writeln!(out, "- _None_");
        } else {
            for cycle in &self.resolved_cycles {
                let formatted = cycle
                    .iter()
                    .map(|p| format!("`{p}`"))
                    .collect::<Vec<_>>()
                    .join(" -> ");
                let _ = writeln!(out, "- {formatted}");
            }
        }
        out.push('\n');

        let _ = writeln!(out, "### Repositories\n");
        let touched = format_repo_list(&self.touched_repos);
        let impacted = format_repo_list(&self.impacted_repos);
        let _ = writeln!(out, "- **Touched:** {touched}");
        let _ = writeln!(out, "- **Impacted:** {impacted}\n");

        let _ = writeln!(out, "### Top Blast-Radius Symbols\n");
        if self.top_impacted.is_empty() {
            let _ = writeln!(out, "_No downstream impacted symbols detected._");
        } else {
            let _ = writeln!(out, "| Distance | Symbol | File | Repo | ID |");
            let _ = writeln!(out, "| ---: | --- | --- | --- | --- |");
            for sym in &self.top_impacted {
                let repo = sym.repo.as_deref().unwrap_or("-");
                let _ = writeln!(
                    out,
                    "| {} | `{}` | `{}` | `{}` | `{}` |",
                    sym.distance,
                    escape_md_cell(&sym.label),
                    escape_md_cell(&sym.source_file),
                    escape_md_cell(repo),
                    escape_md_cell(&sym.id),
                );
            }
        }

        out
    }
}

fn node_repo(node: &Node) -> Option<String> {
    node.meta
        .get("repo")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn record_min_distance(map: &mut BTreeMap<String, usize>, id: String, dist: usize) {
    map.entry(id)
        .and_modify(|existing| {
            if dist < *existing {
                *existing = dist;
            }
        })
        .or_insert(dist);
}

fn reverse_bfs_distances<'a>(
    seed_id: &'a str,
    incoming: &BTreeMap<&'a str, Vec<&'a str>>,
    max_depth: usize,
) -> BTreeMap<&'a str, usize> {
    let mut dists: BTreeMap<&'a str, usize> = BTreeMap::new();
    let mut visited: HashSet<&'a str> = HashSet::new();
    let mut queue: VecDeque<(&'a str, usize)> = VecDeque::new();
    visited.insert(seed_id);
    queue.push_back((seed_id, 0));

    while let Some((cur, depth)) = queue.pop_front() {
        if depth >= max_depth {
            continue;
        }
        if let Some(preds) = incoming.get(cur) {
            for &prev in preds {
                if visited.insert(prev) {
                    let next_depth = depth + 1;
                    dists.insert(prev, next_depth);
                    queue.push_back((prev, next_depth));
                }
            }
        }
    }
    dists
}

fn extension_cross_boundary_edges(snap: &GraphSnapshot) -> Option<i64> {
    snap.extensions
        .get("boundary_audit")
        .and_then(|v| v.get("cross_boundary_edges"))
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_u64().and_then(|u| i64::try_from(u).ok()))
        })
}

fn count_cross_boundary_edges(snap: &GraphSnapshot) -> i64 {
    let node_boundaries: BTreeMap<&str, String> = snap
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), boundary_key(&n.source_file)))
        .collect();

    let mut count: i64 = 0;
    for edge in &snap.links {
        if matches!(edge.relation, EdgeKind::Contains) {
            continue;
        }
        if let (Some(src_b), Some(dst_b)) = (
            node_boundaries.get(edge.source.as_str()),
            node_boundaries.get(edge.target.as_str()),
        ) {
            if src_b != dst_b {
                count += 1;
            }
        }
    }
    count
}

fn format_repo_list(repos: &[String]) -> String {
    if repos.is_empty() {
        "_None_".to_string()
    } else {
        repos
            .iter()
            .map(|r| format!("`{r}`"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn escape_md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace('`', "'")
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::{Confidence, Edge, GraphStats, NodeKind, GRAPH_SCHEMA_VERSION};
    use serde_json::json;
    use tempfile::tempdir;

    fn make_node(id: &str, label: &str, source_file: &str, repo: Option<&str>) -> Node {
        let mut meta = BTreeMap::new();
        if let Some(r) = repo {
            meta.insert("repo".to_string(), json!(r));
        }
        Node {
            id: id.to_string(),
            label: label.to_string(),
            kind: NodeKind::Function,
            language: "rust".to_string(),
            source_file: source_file.to_string(),
            line: 1,
            end_line: Some(5),
            community: None,
            signature: None,
            meta,
        }
    }

    fn make_edge(source: &str, target: &str, relation: EdgeKind, source_file: &str) -> Edge {
        Edge {
            source: source.to_string(),
            target: target.to_string(),
            relation,
            confidence: Confidence::Extracted,
            confidence_score: 1.0,
            source_file: source_file.to_string(),
            line: 2,
            meta: BTreeMap::new(),
        }
    }

    fn make_snapshot(
        nodes: Vec<Node>,
        links: Vec<Edge>,
        import_cycles: Vec<Vec<String>>,
    ) -> GraphSnapshot {
        let total_nodes = nodes.len();
        let total_edges = links.len();
        GraphSnapshot {
            directed: true,
            multigraph: false,
            schema_version: GRAPH_SCHEMA_VERSION.to_string(),
            root: ".".to_string(),
            stats: GraphStats {
                total_files: total_nodes,
                total_nodes,
                total_edges,
                extracted_edges: total_edges,
                inferred_edges: 0,
                ambiguous_edges: 0,
                communities: 0,
                languages: BTreeMap::from([("rust".to_string(), total_nodes)]),
            },
            nodes,
            links,
            communities: Vec::new(),
            god_nodes: Vec::new(),
            surprising_bridges: Vec::new(),
            import_cycles,
            diagnostics: Vec::new(),
            extensions: BTreeMap::new(),
            meta: BTreeMap::new(),
        }
    }

    #[test]
    fn identical_and_trivial_changes_report_low_risk() {
        let core_a = make_node("sym:core/a.rs::a@1", "a", "core/a.rs", Some("core"));
        let snap_old = make_snapshot(vec![core_a.clone()], vec![], vec![]);

        let identical = compute_pr_impact_snapshots(&snap_old, &snap_old, 3, 25);
        assert_eq!(identical.risk, RiskLevel::Low);
        assert_eq!(identical.added_nodes, 0);
        assert_eq!(identical.blast_radius_count, 0);
        assert_eq!(identical.cross_boundary_delta, 0);
        assert!(!identical.risk_reasons.is_empty());
        assert!(identical.render_markdown().contains("LOW"));

        let core_leaf = make_node("sym:core/a.rs::leaf@10", "leaf", "core/a.rs", Some("core"));
        let snap_new = make_snapshot(vec![core_a, core_leaf], vec![], vec![]);
        let trivial = compute_pr_impact_snapshots(&snap_old, &snap_new, 3, 25);
        assert_eq!(trivial.risk, RiskLevel::Low);
        assert_eq!(trivial.added_nodes, 1);
        assert_eq!(trivial.touched_repos, vec!["core"]);
        assert_eq!(trivial.impacted_repos, vec!["core"]);
        assert_eq!(trivial.blast_radius_count, 0);
        assert!(!trivial.risk_reasons.is_empty());
    }

    #[test]
    fn new_cycle_and_cross_repo_callers_report_high_risk_and_are_deterministic() {
        let core_fn = make_node(
            "sym:repos/core/lib.rs::core_fn@1",
            "core_fn",
            "repos/core/lib.rs",
            Some("repos/core"),
        );
        let app_fn = make_node(
            "sym:repos/app/main.rs::app_fn@1",
            "app_fn",
            "repos/app/main.rs",
            Some("repos/app"),
        );
        let cli_fn = make_node(
            "sym:repos/cli/cmd.rs::cli_fn@1",
            "cli_fn",
            "repos/cli/cmd.rs",
            Some("repos/cli"),
        );

        let base_links = vec![
            make_edge(
                &app_fn.id,
                &core_fn.id,
                EdgeKind::Calls,
                "repos/app/main.rs",
            ),
            make_edge(&cli_fn.id, &app_fn.id, EdgeKind::Calls, "repos/cli/cmd.rs"),
        ];

        let old_snap = make_snapshot(
            vec![core_fn.clone(), app_fn.clone(), cli_fn.clone()],
            base_links.clone(),
            vec![],
        );

        let core_helper = make_node(
            "sym:repos/core/helper.rs::helper@1",
            "helper",
            "repos/core/helper.rs",
            Some("repos/core"),
        );
        let mut new_links = base_links;
        new_links.push(make_edge(
            &core_fn.id,
            &core_helper.id,
            EdgeKind::Calls,
            "repos/core/lib.rs",
        ));

        let new_snap = make_snapshot(
            vec![core_fn, app_fn.clone(), cli_fn.clone(), core_helper],
            new_links,
            vec![vec![
                "repos/core/helper.rs".to_string(),
                "repos/core/lib.rs".to_string(),
            ]],
        );

        let report = compute_pr_impact_snapshots(&old_snap, &new_snap, 3, 25);
        assert_eq!(report.risk, RiskLevel::High);
        assert_eq!(report.added_nodes, 1);
        assert_eq!(report.added_edges, 1);
        assert_eq!(report.added_cycles.len(), 1);
        assert_eq!(report.touched_repos, vec!["repos/core"]);
        assert_eq!(
            report.impacted_repos,
            vec!["repos/app", "repos/cli", "repos/core"]
        );
        assert_eq!(report.blast_radius_count, 2);
        assert_eq!(report.top_impacted[0].id, app_fn.id);
        assert_eq!(report.top_impacted[0].distance, 1);
        assert_eq!(report.top_impacted[1].id, cli_fn.id);
        assert_eq!(report.top_impacted[1].distance, 2);

        let md = report.render_markdown();
        assert!(md.contains("HIGH"));
        assert!(md.contains("app_fn"));
        assert!(md.contains("cli_fn"));
        assert!(md.contains("repos/core/helper.rs"));

        // INV-02: reversing node and link order yields identical report and Markdown.
        let mut old_rev = old_snap;
        old_rev.nodes.reverse();
        old_rev.links.reverse();
        let mut new_rev = new_snap;
        new_rev.nodes.reverse();
        new_rev.links.reverse();
        let report_rev = compute_pr_impact_snapshots(&old_rev, &new_rev, 3, 25);
        assert_eq!(report, report_rev);
        assert_eq!(md, report_rev.render_markdown());
    }

    #[test]
    fn compute_pr_impact_loads_snapshots_from_disk_and_flags_medium_risk() {
        let dir = tempdir().unwrap();
        let old_path = dir.path().join("old.json");
        let new_path = dir.path().join("new.json");

        let core_fn = make_node(
            "sym:crates/core/lib.rs::core_fn@1",
            "core_fn",
            "crates/core/lib.rs",
            Some("crates/core"),
        );
        let app_fn = make_node(
            "sym:crates/app/main.rs::app_fn@1",
            "app_fn",
            "crates/app/main.rs",
            Some("crates/app"),
        );
        let helper = make_node(
            "sym:crates/core/helper.rs::helper@1",
            "helper",
            "crates/core/helper.rs",
            Some("crates/core"),
        );

        let old_snap = make_snapshot(
            vec![core_fn.clone(), app_fn.clone()],
            vec![make_edge(
                &app_fn.id,
                &core_fn.id,
                EdgeKind::Calls,
                "crates/app/main.rs",
            )],
            vec![],
        );
        let new_snap = make_snapshot(
            vec![core_fn.clone(), app_fn.clone(), helper.clone()],
            vec![
                make_edge(
                    &app_fn.id,
                    &core_fn.id,
                    EdgeKind::Calls,
                    "crates/app/main.rs",
                ),
                make_edge(
                    &core_fn.id,
                    &helper.id,
                    EdgeKind::Calls,
                    "crates/core/lib.rs",
                ),
            ],
            vec![],
        );

        old_snap.save_json(&old_path).unwrap();
        new_snap.save_json(&new_path).unwrap();

        let report = compute_pr_impact(&PrImpactRequest {
            old_graph: old_path,
            new_graph: new_path,
            ..Default::default()
        })
        .unwrap();

        assert_eq!(report.risk, RiskLevel::Medium);
        assert_eq!(report.touched_repos, vec!["crates/core"]);
        assert_eq!(report.impacted_repos, vec!["crates/app", "crates/core"]);
        assert_eq!(report.blast_radius_count, 1);
        assert_eq!(report.top_impacted[0].label, "app_fn");
    }
}
