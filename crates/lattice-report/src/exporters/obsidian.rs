use anyhow::Result;
use lattice_core::{
    Community, Confidence, Edge, EdgeKind, ExportBundle, ExportOptions, GraphExporter,
    GraphSnapshot, Node, NodeKind, ServiceDescriptor, ServiceKind,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Exports a [`GraphSnapshot`] as an Obsidian-compatible multi-file Markdown vault (`obsidian/`).
#[derive(Debug, Default, Clone, Copy)]
pub struct ObsidianExporter;

impl GraphExporter for ObsidianExporter {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "exporter.obsidian".to_string(),
            kind: ServiceKind::Exporter,
            version: "0.1.0".to_string(),
            contract_req: "^1.0".to_string(),
            priority: 40,
            capabilities: vec![
                "obsidian".to_string(),
                "markdown".to_string(),
                "wikilinks".to_string(),
            ],
        }
    }

    fn format_id(&self) -> &'static str {
        "obsidian"
    }

    fn export(&self, snap: &GraphSnapshot, _opts: &ExportOptions) -> Result<ExportBundle> {
        let mut files: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();

        let node_by_id: BTreeMap<&str, &Node> =
            snap.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        let mut node_comm: BTreeMap<&str, usize> = BTreeMap::new();
        for node in &snap.nodes {
            if let Some(cid) = node.community {
                node_comm.insert(node.id.as_str(), cid);
            }
        }
        let mut communities: Vec<&Community> = snap.communities.iter().collect();
        communities.sort_by_key(|c| c.id);
        for c in &communities {
            for nid in &c.node_ids {
                node_comm.entry(nid.as_str()).or_insert(c.id);
            }
        }

        // Build obsidian/INDEX.md
        let mut index = String::new();
        index.push_str("# Lattice Obsidian Knowledge Vault\n\n");
        index.push_str(&format!("- **Root:** `{}`\n", snap.root));
        index.push_str(&format!("- **Files:** {}\n", snap.stats.total_files));
        index.push_str(&format!("- **Nodes:** {}\n", snap.stats.total_nodes));
        index.push_str(&format!("- **Edges:** {}\n", snap.stats.total_edges));
        index.push_str(&format!(
            "- **Communities:** {}\n\n",
            snap.stats.communities
        ));

        index.push_str("## Communities\n\n");
        if communities.is_empty() {
            index.push_str("_No communities detected._\n\n");
        } else {
            for c in &communities {
                let langs = if c.languages.is_empty() {
                    "none".to_string()
                } else {
                    c.languages.join(", ")
                };
                index.push_str(&format!(
                    "- [[C{}]] — **{}** ({} nodes, cohesion {:.2}, languages: {})\n",
                    c.id,
                    c.label,
                    c.node_ids.len(),
                    c.cohesion,
                    langs
                ));
            }
            index.push('\n');
        }

        if !snap.god_nodes.is_empty() {
            index.push_str("## God Nodes\n\n");
            for g in &snap.god_nodes {
                let comm_link = node_comm
                    .get(g.id.as_str())
                    .map(|cid| format!(" in [[C{cid}]]"))
                    .unwrap_or_default();
                index.push_str(&format!(
                    "- `{}` (`{}`, `{}`){} — degree {} ({} in / {} out)\n",
                    g.label,
                    node_kind_str(g.kind),
                    g.source_file,
                    comm_link,
                    g.degree,
                    g.in_degree,
                    g.out_degree
                ));
            }
            index.push('\n');
        }

        if !snap.surprising_bridges.is_empty() {
            index.push_str("## Cross-Community Bridges\n\n");
            for b in &snap.surprising_bridges {
                index.push_str(&format!(
                    "- `{}` ([[C{}]]) --`{}`--> `{}` ([[C{}]]) [{}]\n",
                    b.source_label,
                    b.source_community,
                    edge_kind_str(b.relation),
                    b.target_label,
                    b.target_community,
                    confidence_str(b.confidence)
                ));
            }
            index.push('\n');
        }

        if !snap.import_cycles.is_empty() {
            index.push_str("## Import Cycles\n\n");
            for cycle in &snap.import_cycles {
                index.push_str(&format!("- {}\n", cycle.join(" ↔ ")));
            }
            index.push('\n');
        }

        files.insert(PathBuf::from("obsidian/INDEX.md"), index.into_bytes());

        // Build obsidian/communities/C{id}.md per community
        for c in &communities {
            let member_set: BTreeSet<&str> = c.node_ids.iter().map(String::as_str).collect();
            let mut members: Vec<&Node> = member_set
                .iter()
                .filter_map(|nid| node_by_id.get(nid).copied())
                .collect();
            members.sort_by(|a, b| {
                a.source_file
                    .cmp(&b.source_file)
                    .then_with(|| a.line.cmp(&b.line))
                    .then_with(|| a.id.cmp(&b.id))
            });

            let mut member_files: BTreeSet<&str> = BTreeSet::new();
            for m in &members {
                member_files.insert(m.source_file.as_str());
            }

            let mut internal_links: Vec<&Edge> = Vec::new();
            let mut bridge_links: Vec<(&Edge, Option<usize>)> = Vec::new();
            for e in &snap.links {
                let src_in = member_set.contains(e.source.as_str());
                let tgt_in = member_set.contains(e.target.as_str());
                match (src_in, tgt_in) {
                    (true, true) => internal_links.push(e),
                    (true, false) => {
                        bridge_links.push((e, node_comm.get(e.target.as_str()).copied()));
                    }
                    (false, true) => {
                        bridge_links.push((e, node_comm.get(e.source.as_str()).copied()));
                    }
                    (false, false) => {}
                }
            }
            internal_links.sort_by(|a, b| {
                a.source
                    .cmp(&b.source)
                    .then_with(|| a.target.cmp(&b.target))
                    .then_with(|| a.relation.cmp(&b.relation))
                    .then_with(|| a.line.cmp(&b.line))
            });
            bridge_links.sort_by(|(a, ca), (b, cb)| {
                ca.cmp(cb)
                    .then_with(|| a.source.cmp(&b.source))
                    .then_with(|| a.target.cmp(&b.target))
                    .then_with(|| a.relation.cmp(&b.relation))
                    .then_with(|| a.line.cmp(&b.line))
            });

            let mut page = String::new();
            page.push_str(&format!("# C{}: {}\n\n", c.id, c.label));
            page.push_str("Back to [[INDEX]]\n\n");
            page.push_str(&format!("- **Community ID:** `C{}`\n", c.id));
            page.push_str(&format!("- **Nodes:** {}\n", c.node_ids.len()));
            page.push_str(&format!("- **Cohesion:** {:.2}\n", c.cohesion));
            page.push_str(&format!(
                "- **Languages:** {}\n\n",
                if c.languages.is_empty() {
                    "none".to_string()
                } else {
                    c.languages.join(", ")
                }
            ));

            page.push_str("## Files\n\n");
            if member_files.is_empty() {
                page.push_str("_No source files recorded._\n\n");
            } else {
                for f in &member_files {
                    page.push_str(&format!("- `{f}`\n"));
                }
                page.push('\n');
            }

            page.push_str("## Member Nodes\n\n");
            if members.is_empty() {
                for nid in &member_set {
                    page.push_str(&format!("- `{nid}`\n"));
                }
            } else {
                for m in &members {
                    page.push_str(&format!(
                        "- `{}` (`{}`) — `{}:{}`\n",
                        m.label,
                        node_kind_str(m.kind),
                        m.source_file,
                        m.line
                    ));
                }
            }
            page.push('\n');

            page.push_str("## Internal Links\n\n");
            if internal_links.is_empty() {
                page.push_str("_No internal links._\n\n");
            } else {
                for e in internal_links.iter().take(200) {
                    page.push_str(&format!(
                        "- `{}` --`{}`--> `{}` (`{}`, {:.2}, `{}:{}`)\n",
                        e.source,
                        edge_kind_str(e.relation),
                        e.target,
                        confidence_str(e.confidence),
                        e.confidence_score,
                        e.source_file,
                        e.line
                    ));
                }
                page.push('\n');
            }

            page.push_str("## Bridge Links\n\n");
            if bridge_links.is_empty() {
                page.push_str("_No cross-community bridge links._\n");
            } else {
                for (e, other) in bridge_links.iter().take(200) {
                    let other_ref = match other {
                        Some(cid) => format!("[[C{cid}]]"),
                        None => "`unassigned`".to_string(),
                    };
                    page.push_str(&format!(
                        "- `{}` --`{}`--> `{}` (peer: {}, `{}`, `{}:{}`)\n",
                        e.source,
                        edge_kind_str(e.relation),
                        e.target,
                        other_ref,
                        confidence_str(e.confidence),
                        e.source_file,
                        e.line
                    ));
                }
            }

            files.insert(
                PathBuf::from(format!("obsidian/communities/C{}.md", c.id)),
                page.into_bytes(),
            );
        }

        Ok(ExportBundle::Multi(files))
    }
}

const fn node_kind_str(kind: NodeKind) -> &'static str {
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

const fn edge_kind_str(kind: EdgeKind) -> &'static str {
    match kind {
        EdgeKind::Contains => "contains",
        EdgeKind::Imports => "imports",
        EdgeKind::Calls => "calls",
        EdgeKind::Inherits => "inherits",
        EdgeKind::Implements => "implements",
        EdgeKind::References => "references",
        EdgeKind::Documents => "documents",
    }
}

const fn confidence_str(conf: Confidence) -> &'static str {
    match conf {
        Confidence::Extracted => "EXTRACTED",
        Confidence::Inferred => "INFERRED",
        Confidence::Ambiguous => "AMBIGUOUS",
    }
}
