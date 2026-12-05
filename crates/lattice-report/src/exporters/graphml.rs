use anyhow::Result;
use lattice_core::{
    Confidence, Edge, EdgeKind, ExportBundle, ExportOptions, GraphExporter, GraphSnapshot, Node,
    NodeKind, ServiceDescriptor, ServiceKind,
};
use std::fmt::Write as _;

/// Exports a [`GraphSnapshot`] as a GraphML XML document (`graph.graphml`).
#[derive(Debug, Default, Clone, Copy)]
pub struct GraphMlExporter;

impl GraphExporter for GraphMlExporter {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "exporter.graphml".to_string(),
            kind: ServiceKind::Exporter,
            version: "0.1.0".to_string(),
            contract_req: "^1.0".to_string(),
            priority: 50,
            capabilities: vec!["graphml".to_string(), "xml".to_string()],
        }
    }

    fn format_id(&self) -> &'static str {
        "graphml"
    }

    fn export(&self, snap: &GraphSnapshot, _opts: &ExportOptions) -> Result<ExportBundle> {
        let mut nodes: Vec<&Node> = snap.nodes.iter().collect();
        nodes.sort_by(|a, b| a.id.cmp(&b.id));

        let mut edges: Vec<&Edge> = snap.links.iter().collect();
        edges.sort_by(|a, b| {
            a.source
                .cmp(&b.source)
                .then_with(|| a.target.cmp(&b.target))
                .then_with(|| a.relation.cmp(&b.relation))
                .then_with(|| a.source_file.cmp(&b.source_file))
                .then_with(|| a.line.cmp(&b.line))
        });

        let mut xml = String::new();
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        xml.push_str(
            "<graphml xmlns=\"http://graphml.graphdrawing.org/xmlns\"\n\
             \x20        xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n\
             \x20        xsi:schemaLocation=\"http://graphml.graphdrawing.org/xmlns http://graphml.graphdrawing.org/xmlns/1.0/graphml.xsd\">\n",
        );

        // Node attribute keys
        xml.push_str(
            "  <key id=\"d_label\" for=\"node\" attr.name=\"label\" attr.type=\"string\"/>\n",
        );
        xml.push_str(
            "  <key id=\"d_kind\" for=\"node\" attr.name=\"kind\" attr.type=\"string\"/>\n",
        );
        xml.push_str(
            "  <key id=\"d_language\" for=\"node\" attr.name=\"language\" attr.type=\"string\"/>\n",
        );
        xml.push_str(
            "  <key id=\"d_node_source_file\" for=\"node\" attr.name=\"source_file\" attr.type=\"string\"/>\n",
        );
        xml.push_str(
            "  <key id=\"d_node_line\" for=\"node\" attr.name=\"line\" attr.type=\"int\"/>\n",
        );

        // Edge provenance attribute keys (INV-01)
        xml.push_str(
            "  <key id=\"d_relation\" for=\"edge\" attr.name=\"relation\" attr.type=\"string\"/>\n",
        );
        xml.push_str(
            "  <key id=\"d_confidence\" for=\"edge\" attr.name=\"confidence\" attr.type=\"string\"/>\n",
        );
        xml.push_str(
            "  <key id=\"d_confidence_score\" for=\"edge\" attr.name=\"confidence_score\" attr.type=\"double\"/>\n",
        );
        xml.push_str(
            "  <key id=\"d_edge_source_file\" for=\"edge\" attr.name=\"source_file\" attr.type=\"string\"/>\n",
        );
        xml.push_str(
            "  <key id=\"d_edge_line\" for=\"edge\" attr.name=\"line\" attr.type=\"int\"/>\n",
        );

        let edgedefault = if snap.directed {
            "directed"
        } else {
            "undirected"
        };
        let _ = writeln!(
            xml,
            "  <graph id=\"lattice\" edgedefault=\"{edgedefault}\">"
        );

        for n in nodes {
            let _ = writeln!(xml, "    <node id=\"{}\">", xml_escape(&n.id));
            let _ = writeln!(
                xml,
                "      <data key=\"d_label\">{}</data>",
                xml_escape(&n.label)
            );
            let _ = writeln!(
                xml,
                "      <data key=\"d_kind\">{}</data>",
                node_kind_str(n.kind)
            );
            let _ = writeln!(
                xml,
                "      <data key=\"d_language\">{}</data>",
                xml_escape(&n.language)
            );
            let _ = writeln!(
                xml,
                "      <data key=\"d_node_source_file\">{}</data>",
                xml_escape(&n.source_file)
            );
            let _ = writeln!(xml, "      <data key=\"d_node_line\">{}</data>", n.line);
            xml.push_str("    </node>\n");
        }

        for (idx, e) in edges.into_iter().enumerate() {
            let _ = writeln!(
                xml,
                "    <edge id=\"e{idx}\" source=\"{}\" target=\"{}\">",
                xml_escape(&e.source),
                xml_escape(&e.target)
            );
            let _ = writeln!(
                xml,
                "      <data key=\"d_relation\">{}</data>",
                edge_kind_str(e.relation)
            );
            let _ = writeln!(
                xml,
                "      <data key=\"d_confidence\">{}</data>",
                confidence_str(e.confidence)
            );
            let _ = writeln!(
                xml,
                "      <data key=\"d_confidence_score\">{:.4}</data>",
                e.confidence_score
            );
            let _ = writeln!(
                xml,
                "      <data key=\"d_edge_source_file\">{}</data>",
                xml_escape(&e.source_file)
            );
            let _ = writeln!(xml, "      <data key=\"d_edge_line\">{}</data>", e.line);
            xml.push_str("    </edge>\n");
        }

        xml.push_str("  </graph>\n</graphml>\n");

        Ok(ExportBundle::Single {
            filename: "graph.graphml".to_string(),
            bytes: xml.into_bytes(),
        })
    }
}

/// Pure-Rust XML text/attribute escaping.
pub fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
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
