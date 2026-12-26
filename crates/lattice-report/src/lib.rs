pub mod exporters;
pub mod registry;

pub use exporters::{
    render_markdown, CypherExporter, GraphMlExporter, HtmlExporter, JsonExporter, MarkdownExporter,
    MermaidExporter, ObsidianExporter,
};
pub use registry::ExporterRegistry;

use anyhow::{bail, Context, Result};
use lattice_core::{safe_io, ExportBundle, ExportOptions, GraphExporter, GraphSnapshot};
use std::path::Path;

/// Render a Graphify-compatible `GRAPH_REPORT.md` architecture summary.
pub fn render_markdown_report(snap: &GraphSnapshot) -> String {
    render_markdown(snap)
}

/// Write `GRAPH_REPORT.md` to disk using [`MarkdownExporter`].
pub fn write_markdown_report(snap: &GraphSnapshot, path: &Path) -> Result<()> {
    write_single_export(&MarkdownExporter, snap, path)
}

/// Write a self-contained, zero-CDN interactive HTML explorer (`graph.html`) using [`HtmlExporter`].
pub fn write_interactive_html(snap: &GraphSnapshot, path: &Path) -> Result<()> {
    write_single_export(&HtmlExporter, snap, path)
}

fn write_single_export(
    exporter: &dyn GraphExporter,
    snap: &GraphSnapshot,
    path: &Path,
) -> Result<()> {
    match exporter.export(snap, &ExportOptions::default())? {
        ExportBundle::Single { bytes, .. } => safe_io::write_file_atomic(path, &bytes)
            .with_context(|| format!("failed to write {}", path.display())),
        ExportBundle::Multi(_) => bail!(
            "exporter '{}' produced multi-file bundle for single-file path {}",
            exporter.format_id(),
            path.display()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::{
        Community, Confidence, DiagnosticSeverity, Edge, EdgeKind, GodNode, GraphDiff, GraphStats,
        Node, NodeKind, ServiceDescriptor, ServiceDiagnostic, ServiceKind, SurprisingBridge,
        GRAPH_SCHEMA_VERSION,
    };
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;
    use tempfile::tempdir;

    fn sample_node(id: &str, label: &str, file: &str, line: usize, comm: Option<usize>) -> Node {
        Node {
            id: id.to_string(),
            label: label.to_string(),
            kind: NodeKind::Function,
            language: "rust".to_string(),
            source_file: file.to_string(),
            line,
            end_line: Some(line + 5),
            community: comm,
            signature: None,
            meta: BTreeMap::new(),
        }
    }

    fn sample_edge(
        source: &str,
        target: &str,
        relation: EdgeKind,
        confidence: Confidence,
        score: f32,
        file: &str,
        line: usize,
    ) -> Edge {
        Edge {
            source: source.to_string(),
            target: target.to_string(),
            relation,
            confidence,
            confidence_score: score,
            source_file: file.to_string(),
            line,
            meta: BTreeMap::new(),
        }
    }

    fn sample_snapshot() -> GraphSnapshot {
        let n1 = sample_node("n:alpha", "alpha", "src/a.rs", 10, Some(0));
        let n2 = sample_node("n:beta", "beta<T>", "src/b.rs", 20, Some(1));
        let n3 = sample_node("n:gamma", "O'Reilly & \"Co\"", "src/c.rs", 30, Some(0));
        let e1 = sample_edge(
            "n:alpha",
            "n:beta",
            EdgeKind::Calls,
            Confidence::Extracted,
            0.95,
            "src/a.rs",
            12,
        );
        let e2 = sample_edge(
            "n:alpha",
            "n:gamma",
            EdgeKind::References,
            Confidence::Inferred,
            0.75,
            "src/a.rs",
            14,
        );

        GraphSnapshot {
            directed: true,
            multigraph: false,
            schema_version: GRAPH_SCHEMA_VERSION.into(),
            root: ".".into(),
            stats: GraphStats {
                total_files: 3,
                total_nodes: 3,
                total_edges: 2,
                extracted_edges: 1,
                inferred_edges: 1,
                ambiguous_edges: 0,
                communities: 2,
                languages: BTreeMap::from([("rust".into(), 3)]),
            },
            nodes: vec![n1, n2, n3],
            links: vec![e1, e2],
            communities: vec![
                Community {
                    id: 0,
                    label: "core".into(),
                    node_ids: vec!["n:alpha".into(), "n:gamma".into()],
                    cohesion: 0.9,
                    languages: vec!["rust".into()],
                },
                Community {
                    id: 1,
                    label: "web".into(),
                    node_ids: vec!["n:beta".into()],
                    cohesion: 1.0,
                    languages: vec!["rust".into()],
                },
            ],
            god_nodes: vec![GodNode {
                id: "n:alpha".into(),
                label: "alpha".into(),
                kind: NodeKind::Function,
                source_file: "src/a.rs".into(),
                degree: 2,
                in_degree: 0,
                out_degree: 2,
            }],
            surprising_bridges: vec![SurprisingBridge {
                source: "n:alpha".into(),
                source_label: "alpha".into(),
                target: "n:beta".into(),
                target_label: "beta<T>".into(),
                source_community: 0,
                target_community: 1,
                relation: EdgeKind::Calls,
                confidence: Confidence::Extracted,
            }],
            import_cycles: vec![vec!["src/a.rs".into(), "src/b.rs".into()]],
            diagnostics: vec![],
            extensions: BTreeMap::new(),
            meta: BTreeMap::new(),
        }
    }

    #[test]
    fn writes_markdown_and_html_reports() {
        let snap = GraphSnapshot {
            directed: true,
            multigraph: false,
            schema_version: GRAPH_SCHEMA_VERSION.into(),
            root: ".".into(),
            stats: GraphStats {
                total_files: 1,
                total_nodes: 2,
                total_edges: 1,
                extracted_edges: 1,
                inferred_edges: 0,
                ambiguous_edges: 0,
                communities: 1,
                languages: BTreeMap::from([("rust".into(), 1)]),
            },
            nodes: vec![],
            links: vec![],
            communities: vec![],
            god_nodes: vec![],
            surprising_bridges: vec![],
            import_cycles: vec![],
            diagnostics: vec![],
            extensions: BTreeMap::new(),
            meta: BTreeMap::new(),
        };
        let dir = tempdir().unwrap();
        let md = dir.path().join("GRAPH_REPORT.md");
        let html = dir.path().join("graph.html");
        write_markdown_report(&snap, &md).unwrap();
        write_interactive_html(&snap, &html).unwrap();
        assert!(fs::read_to_string(md)
            .unwrap()
            .contains("Lattice Knowledge Graph Report"));
        assert!(fs::read_to_string(html).unwrap().contains("LATTICE GRAPH"));
    }

    #[test]
    fn registry_default_builtin_and_validation() {
        let mut reg = ExporterRegistry::default_builtin();
        assert_eq!(
            reg.ids(),
            vec!["cypher", "graphml", "html", "json", "markdown", "mermaid", "obsidian"]
        );
        let descs = reg.descriptors();
        assert_eq!(descs.len(), 7);
        for d in &descs {
            assert_eq!(d.kind, ServiceKind::Exporter);
        }

        // Duplicate format_id rejected
        assert!(reg.register(Arc::new(JsonExporter)).is_err());

        // Incompatible contract_req rejected
        struct BadContractExporter;
        impl GraphExporter for BadContractExporter {
            fn descriptor(&self) -> ServiceDescriptor {
                ServiceDescriptor {
                    id: "exporter.bad".into(),
                    kind: ServiceKind::Exporter,
                    version: "9.0.0".into(),
                    contract_req: "^9.0".into(),
                    priority: 99,
                    capabilities: vec![],
                }
            }
            fn format_id(&self) -> &'static str {
                "bad"
            }
            fn export(&self, _snap: &GraphSnapshot, _opts: &ExportOptions) -> Result<ExportBundle> {
                unreachable!()
            }
        }
        assert!(reg.register(Arc::new(BadContractExporter)).is_err());

        // Unknown format export fails cleanly
        let snap = sample_snapshot();
        assert!(reg
            .export("unknown", &snap, &ExportOptions::default())
            .is_err());
    }

    #[test]
    fn json_and_markdown_preserve_graphify_keys_and_diagnostics() {
        let reg = ExporterRegistry::default_builtin();
        let mut snap = sample_snapshot();
        snap.diagnostics.push(ServiceDiagnostic {
            service_id: "extractor.ast.rust".into(),
            severity: DiagnosticSeverity::Warning,
            source_file: Some("src/broken.rs".into()),
            message: "partial parse".into(),
        });

        let json_bundle = reg
            .export("json", &snap, &ExportOptions::default())
            .unwrap();
        let ExportBundle::Single { filename, bytes } = json_bundle else {
            panic!("expected single json bundle");
        };
        assert_eq!(filename, "graph.json");
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["directed"], true);
        assert_eq!(parsed["multigraph"], false);
        assert_eq!(parsed["schema_version"], GRAPH_SCHEMA_VERSION);
        assert!(parsed.get("nodes").is_some());
        assert!(parsed.get("links").is_some());
        assert!(parsed.get("communities").is_some());

        let md_bundle = reg
            .export("markdown", &snap, &ExportOptions::default())
            .unwrap();
        let ExportBundle::Single { filename, bytes } = md_bundle else {
            panic!("expected single markdown bundle");
        };
        assert_eq!(filename, "GRAPH_REPORT.md");
        let md = String::from_utf8(bytes).unwrap();
        assert!(md.contains("# Lattice Knowledge Graph Report"));
        assert!(md.contains("## Service Diagnostics"));
        assert!(md.contains("extractor.ast.rust"));
    }

    #[test]
    fn graphml_escapes_xml_and_emits_inv01_provenance() {
        let snap = sample_snapshot();
        let bundle = GraphMlExporter
            .export(&snap, &ExportOptions::default())
            .unwrap();
        let ExportBundle::Single { filename, bytes } = bundle else {
            panic!("expected single graphml bundle");
        };
        assert_eq!(filename, "graph.graphml");
        let xml = String::from_utf8(bytes).unwrap();
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(xml.contains("<graphml"));
        // Escaping checks for <, &, ", '
        assert!(xml.contains("beta&lt;T&gt;"));
        assert!(xml.contains("O&apos;Reilly &amp; &quot;Co&quot;"));
        // INV-01 edge provenance keys and values
        assert!(xml.contains("attr.name=\"confidence\""));
        assert!(xml.contains("attr.name=\"confidence_score\""));
        assert!(xml.contains("attr.name=\"source_file\""));
        assert!(xml.contains("attr.name=\"line\""));
        assert!(xml.contains("<data key=\"d_confidence\">EXTRACTED</data>"));
        assert!(xml.contains("<data key=\"d_confidence_score\">0.9500</data>"));
        assert!(xml.contains("<data key=\"d_edge_source_file\">src/a.rs</data>"));
        assert!(xml.contains("<data key=\"d_edge_line\">12</data>"));
    }

    #[test]
    fn cypher_escapes_quotes_and_emits_inv01_provenance() {
        let mut snap = sample_snapshot();
        snap.nodes.push(sample_node(
            "n:slash\\node",
            "it's\\here",
            "src/d.rs",
            5,
            None,
        ));
        let bundle = CypherExporter
            .export(&snap, &ExportOptions::default())
            .unwrap();
        let ExportBundle::Single { filename, bytes } = bundle else {
            panic!("expected single cypher bundle");
        };
        assert_eq!(filename, "graph.cypher");
        let cypher = String::from_utf8(bytes).unwrap();
        assert!(cypher.contains("MERGE (n:Node {id: 'n:slash\\\\node'})"));
        assert!(cypher.contains("n.label = 'it\\'s\\\\here'"));
        assert!(cypher.contains("MERGE (a)-[r:CALLS {source_file: 'src/a.rs', line: 12}]->(b)"));
        assert!(cypher.contains("r.confidence = 'EXTRACTED', r.confidence_score = 0.9500"));
        assert!(cypher.contains("r:REFERENCES"));
    }

    #[test]
    fn obsidian_emits_deterministic_multi_file_bundle_and_writes_to_disk() {
        let snap = sample_snapshot();
        let reg = ExporterRegistry::default_builtin();
        let bundle = reg
            .export("obsidian", &snap, &ExportOptions::default())
            .unwrap();

        let ExportBundle::Multi(ref map) = bundle else {
            panic!("expected multi-file obsidian bundle");
        };
        let keys: Vec<&PathBuf> = map.keys().collect();
        assert_eq!(
            keys,
            vec![
                &PathBuf::from("obsidian/INDEX.md"),
                &PathBuf::from("obsidian/communities/C0.md"),
                &PathBuf::from("obsidian/communities/C1.md"),
            ]
        );

        let index_md = std::str::from_utf8(&map[&PathBuf::from("obsidian/INDEX.md")]).unwrap();
        assert!(index_md.contains("[[C0]]"));
        assert!(index_md.contains("[[C1]]"));

        let c0_md =
            std::str::from_utf8(&map[&PathBuf::from("obsidian/communities/C0.md")]).unwrap();
        assert!(c0_md.contains("# C0: core"));
        assert!(c0_md.contains("src/a.rs"));
        assert!(c0_md.contains("## Internal Links"));
        assert!(c0_md.contains("## Bridge Links"));
        assert!(c0_md.contains("[[C1]]"));

        let dir = tempdir().unwrap();
        let written = ExporterRegistry::write_bundle(&bundle, dir.path()).unwrap();
        assert_eq!(written.len(), 3);
        for p in written {
            assert!(p.exists());
        }
    }

    #[test]
    fn html_exporter_degree_truncation_shadow_dom_mfe_and_fault_boundaries() {
        // Put two zero-degree nodes FIRST, and two high-degree nodes LAST,
        // then cap max_html_nodes = 2 to prove degree sorting (not naive Vec::truncate).
        let mut snap = sample_snapshot();
        snap.nodes = vec![
            sample_node("n:aaa_low1", "low1", "src/low1.rs", 1, Some(0)),
            sample_node("n:bbb_low2", "low2", "src/low2.rs", 2, Some(0)),
            sample_node("n:hub1", "hub1", "src/hub1.rs", 3, Some(1)),
            sample_node("n:hub2", "hub2", "src/hub2.rs", 4, Some(1)),
        ];
        snap.links = vec![
            sample_edge(
                "n:hub1",
                "n:hub2",
                EdgeKind::Calls,
                Confidence::Extracted,
                1.0,
                "src/hub1.rs",
                10,
            ),
            sample_edge(
                "n:hub2",
                "n:hub1",
                EdgeKind::References,
                Confidence::Inferred,
                0.8,
                "src/hub2.rs",
                11,
            ),
            // Edge touching low1 (degree 1 total, while hub1 & hub2 have degree 3 and 2)
            sample_edge(
                "n:hub1",
                "n:aaa_low1",
                EdgeKind::Imports,
                Confidence::Extracted,
                1.0,
                "src/hub1.rs",
                12,
            ),
        ];

        let opts = ExportOptions {
            max_html_nodes: Some(2),
            diff: Some(GraphDiff {
                old_root: "old".into(),
                new_root: "new".into(),
                added_nodes: vec![sample_node(
                    "</script>evil",
                    "</script>",
                    "src/x.rs",
                    1,
                    None,
                )],
                removed_nodes: vec![],
                added_edges: vec![],
                removed_edges: vec![],
                added_cycles: vec![],
                resolved_cycles: vec![],
            }),
        };

        let bundle = HtmlExporter.export(&snap, &opts).unwrap();
        let ExportBundle::Single { filename, bytes } = bundle else {
            panic!("expected single html bundle");
        };
        assert_eq!(filename, "graph.html");
        let html = String::from_utf8(bytes).unwrap();

        // Zero-CDN invariant
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));

        // Safe script tag escaping for embedded DATA
        assert!(!html.contains("</script>evil"));
        assert!(html.contains("<\\/script>evil"));

        // Degree-priority truncation kept hub1 & hub2 and dropped aaa_low1 & bbb_low2
        assert!(html.contains("\"n:hub1\""));
        assert!(html.contains("\"n:hub2\""));
        assert!(!html.contains("\"n:aaa_low1\""));
        assert!(!html.contains("\"n:bbb_low2\""));

        // MFE architecture: thin host shell, LatticeBus, 4 Shadow-DOM custom elements, fault boundaries
        assert!(html.contains("<h1>LATTICE GRAPH</h1>"));
        assert!(html.contains("class LatticeBus extends EventTarget"));
        assert!(html.contains("attachShadow({ mode: 'open' })"));
        assert!(html.contains("<lattice-canvas"));
        assert!(html.contains("<lattice-communities"));
        assert!(html.contains("<lattice-impact"));
        assert!(html.contains("<lattice-diff"));
        assert!(html.contains("class=\"fault-boundary\""));
        assert!(html.contains("select-node"));
        assert!(html.contains("focus-community"));
        assert!(html.contains("show-impact"));
        assert!(html.contains("show-diff"));
    }

    #[test]
    fn mermaid_caps_at_80_edges_and_all_exporters_are_deterministic() {
        let mut snap = sample_snapshot();
        // Generate > 80 edges across communities to exercise community-summary capping
        snap.links.clear();
        for i in 0..120 {
            let src = if i % 2 == 0 { "n:alpha" } else { "n:gamma" };
            snap.links.push(sample_edge(
                src,
                "n:beta",
                EdgeKind::Calls,
                Confidence::Extracted,
                1.0,
                "src/a.rs",
                i + 1,
            ));
        }

        let mmd_bundle = MermaidExporter
            .export(&snap, &ExportOptions::default())
            .unwrap();
        let ExportBundle::Single { filename, bytes } = mmd_bundle else {
            panic!("expected single mermaid bundle");
        };
        assert_eq!(filename, "graph.mmd");
        let mmd = String::from_utf8(bytes).unwrap();
        assert!(mmd.starts_with("flowchart LR\n"));
        assert!(mmd.contains("C0"));
        assert!(mmd.contains("C1"));
        assert!(mmd.lines().filter(|l| l.contains("-->")).count() <= 80);

        // INV-02: Every built-in exporter produces identical bytes on repeated runs
        let reg = ExporterRegistry::default_builtin();
        for id in reg.ids() {
            let a = reg.export(id, &snap, &ExportOptions::default()).unwrap();
            let b = reg.export(id, &snap, &ExportOptions::default()).unwrap();
            assert_eq!(a, b, "exporter '{id}' must be deterministic");
        }
    }

    #[cfg(unix)]
    #[test]
    fn write_bundle_and_single_writers_reject_symlinks_without_modifying_external_targets() {
        use std::fs;
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let out_dir = dir.path().join("out");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&out_dir).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let canary = outside.join("overwrite_target.txt");
        fs::write(&canary, "ORIGINAL_CANARY_CONTENT\n").unwrap();

        let snap = sample_snapshot();
        let reg = ExporterRegistry::default_builtin();
        let json_bundle = reg
            .export("json", &snap, &ExportOptions::default())
            .unwrap();
        let obsidian_bundle = reg
            .export("obsidian", &snap, &ExportOptions::default())
            .unwrap();

        // 1. Symlinked target file under out_dir
        let linked_graph = out_dir.join("graph.json");
        symlink(&canary, &linked_graph).unwrap();
        let err = ExporterRegistry::write_bundle(&json_bundle, &out_dir).unwrap_err();
        assert!(format!("{err:#}").contains("symlink"));
        assert_eq!(
            fs::read_to_string(&canary).unwrap(),
            "ORIGINAL_CANARY_CONTENT\n"
        );

        // 2. Symlinked out_dir itself
        let linked_out = dir.path().join("linked_out");
        symlink(&outside, &linked_out).unwrap();
        let err = ExporterRegistry::write_bundle(&json_bundle, &linked_out).unwrap_err();
        assert!(format!("{err:#}").contains("symlink"));
        assert!(!outside.join("graph.json").exists());

        // 3. Symlinked intermediate directory for multi-file Obsidian bundle
        let linked_obsidian = out_dir.join("obsidian");
        symlink(&outside, &linked_obsidian).unwrap();
        let err = ExporterRegistry::write_bundle(&obsidian_bundle, &out_dir).unwrap_err();
        assert!(format!("{err:#}").contains("symlink"));
        assert!(!outside.join("INDEX.md").exists());

        // 4. Direct markdown/html single-file helper rejects symlink target
        let linked_md = out_dir.join("GRAPH_REPORT.md");
        symlink(&canary, &linked_md).unwrap();
        let err = write_markdown_report(&snap, &linked_md).unwrap_err();
        assert!(format!("{err:#}").contains("symlink"));
        assert_eq!(
            fs::read_to_string(&canary).unwrap(),
            "ORIGINAL_CANARY_CONTENT\n"
        );
    }
}
