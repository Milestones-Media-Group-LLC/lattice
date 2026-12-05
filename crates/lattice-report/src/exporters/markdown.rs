use anyhow::Result;
use lattice_core::{
    DiagnosticSeverity, ExportBundle, ExportOptions, GraphExporter, GraphSnapshot,
    ServiceDescriptor, ServiceKind,
};

/// Exports a [`GraphSnapshot`] as a Graphify-compatible Markdown architecture report (`GRAPH_REPORT.md`).
#[derive(Debug, Default, Clone, Copy)]
pub struct MarkdownExporter;

impl GraphExporter for MarkdownExporter {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "exporter.markdown".to_string(),
            kind: ServiceKind::Exporter,
            version: "0.1.0".to_string(),
            contract_req: "^1.0".to_string(),
            priority: 20,
            capabilities: vec!["markdown".to_string(), "report".to_string()],
        }
    }

    fn format_id(&self) -> &'static str {
        "markdown"
    }

    fn export(&self, snap: &GraphSnapshot, _opts: &ExportOptions) -> Result<ExportBundle> {
        Ok(ExportBundle::Single {
            filename: "GRAPH_REPORT.md".to_string(),
            bytes: render_markdown(snap).into_bytes(),
        })
    }
}

/// Render a Graphify-compatible `GRAPH_REPORT.md` architecture summary.
pub fn render_markdown(snap: &GraphSnapshot) -> String {
    let mut out = String::new();
    out.push_str("# Lattice Knowledge Graph Report\n\n");
    out.push_str(&format!("- **Root:** `{}`\n", snap.root));
    out.push_str(&format!(
        "- **Files indexed:** {}\n",
        snap.stats.total_files
    ));
    out.push_str(&format!("- **Nodes:** {}\n", snap.stats.total_nodes));
    out.push_str(&format!(
        "- **Edges:** {} (`EXTRACTED`: {}, `INFERRED`: {}, `AMBIGUOUS`: {})\n",
        snap.stats.total_edges,
        snap.stats.extracted_edges,
        snap.stats.inferred_edges,
        snap.stats.ambiguous_edges
    ));
    out.push_str(&format!(
        "- **Communities:** {}\n\n",
        snap.stats.communities
    ));

    if !snap.stats.languages.is_empty() {
        out.push_str("## Languages\n\n| Language | Files |\n| --- | ---: |\n");
        for (lang, count) in &snap.stats.languages {
            out.push_str(&format!("| `{lang}` | {count} |\n"));
        }
        out.push('\n');
    }

    if !snap.god_nodes.is_empty() {
        out.push_str("## God Nodes (Highest Connectivity)\n\n");
        out.push_str("| Symbol | Kind | File | Degree (In / Out) |\n| --- | --- | --- | ---: |\n");
        for g in &snap.god_nodes {
            out.push_str(&format!(
                "| `{}` | `{:?}` | `{}` | {} ({} / {}) |\n",
                g.label, g.kind, g.source_file, g.degree, g.in_degree, g.out_degree
            ));
        }
        out.push('\n');
    }

    if !snap.communities.is_empty() {
        out.push_str("## Communities (Subsystems)\n\n");
        out.push_str(
            "| ID | Label | Nodes | Cohesion | Languages |\n| ---: | --- | ---: | ---: | --- |\n",
        );
        for c in snap.communities.iter().take(25) {
            out.push_str(&format!(
                "| {} | `{}` | {} | {:.2} | {} |\n",
                c.id,
                c.label,
                c.node_ids.len(),
                c.cohesion,
                c.languages.join(", ")
            ));
        }
        out.push('\n');
    }

    if !snap.surprising_bridges.is_empty() {
        out.push_str("## Cross-Community Bridges\n\n");
        out.push_str("| Source | Target | Relation | Communities | Confidence |\n| --- | --- | --- | --- | --- |\n");
        for b in &snap.surprising_bridges {
            out.push_str(&format!(
                "| `{}` | `{}` | `{:?}` | C{} → C{} | `{:?}` |\n",
                b.source_label,
                b.target_label,
                b.relation,
                b.source_community,
                b.target_community,
                b.confidence
            ));
        }
        out.push('\n');
    }

    if !snap.import_cycles.is_empty() {
        out.push_str("## Import Cycles\n\n");
        for cycle in &snap.import_cycles {
            out.push_str(&format!("- {}\n", cycle.join(" ↔ ")));
        }
        out.push('\n');
    }

    out.push_str("## Suggested Exploration Commands\n\n```bash\n");
    if let Some(top) = snap.god_nodes.first() {
        out.push_str(&format!("lattice explain \"{}\"\n", top.id));
        out.push_str(&format!("lattice impact \"{}\"\n", top.id));
    }
    if let Some(bridge) = snap.surprising_bridges.first() {
        out.push_str(&format!(
            "lattice path \"{}\" \"{}\"\n",
            bridge.source, bridge.target
        ));
    }
    out.push_str("```\n");

    if !snap.diagnostics.is_empty() {
        out.push_str("\n## Service Diagnostics\n\n");
        out.push_str("| Service | Severity | File | Message |\n| --- | --- | --- | --- |\n");
        for diag in &snap.diagnostics {
            let sev = match diag.severity {
                DiagnosticSeverity::Warning => "warning",
                DiagnosticSeverity::Error => "error",
            };
            let file = diag.source_file.as_deref().unwrap_or("-");
            let msg = diag.message.replace('\n', " ").replace('|', "\\|");
            out.push_str(&format!(
                "| `{}` | `{sev}` | `{file}` | {msg} |\n",
                diag.service_id
            ));
        }
    }

    out
}
