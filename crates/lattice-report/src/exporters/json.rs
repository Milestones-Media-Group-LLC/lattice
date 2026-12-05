use anyhow::Result;
use lattice_core::{
    ExportBundle, ExportOptions, GraphExporter, GraphSnapshot, ServiceDescriptor, ServiceKind,
};

/// Exports a [`GraphSnapshot`] as Graphify/NetworkX-compatible pretty JSON (`graph.json`).
#[derive(Debug, Default, Clone, Copy)]
pub struct JsonExporter;

impl GraphExporter for JsonExporter {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: "exporter.json".to_string(),
            kind: ServiceKind::Exporter,
            version: "0.1.0".to_string(),
            contract_req: "^1.0".to_string(),
            priority: 10,
            capabilities: vec!["json".to_string(), "graphify".to_string()],
        }
    }

    fn format_id(&self) -> &'static str {
        "json"
    }

    fn export(&self, snap: &GraphSnapshot, _opts: &ExportOptions) -> Result<ExportBundle> {
        let encoded = snap.to_json_pretty()?;
        Ok(ExportBundle::Single {
            filename: "graph.json".to_string(),
            bytes: encoded.into_bytes(),
        })
    }
}
