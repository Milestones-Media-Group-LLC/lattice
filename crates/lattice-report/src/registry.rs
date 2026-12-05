use crate::exporters::{
    CypherExporter, GraphMlExporter, HtmlExporter, JsonExporter, MarkdownExporter, MermaidExporter,
    ObsidianExporter,
};
use anyhow::{anyhow, Context, Result};
use lattice_core::{
    contract_version_satisfies, ExportBundle, ExportOptions, GraphExporter, GraphSnapshot,
    ServiceBoundary, ServiceDescriptor, ServiceKind, GRAPH_SCHEMA_VERSION,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Registry and factory for zero-I/O [`GraphExporter`] plugins.
#[derive(Default, Clone)]
pub struct ExporterRegistry {
    exporters: BTreeMap<&'static str, Arc<dyn GraphExporter>>,
}

impl ExporterRegistry {
    pub fn new() -> Self {
        Self {
            exporters: BTreeMap::new(),
        }
    }

    /// Construct a registry populated with all built-in exporters:
    /// `json`, `markdown`, `html`, `obsidian`, `graphml`, `cypher`, and `mermaid`.
    pub fn default_builtin() -> Self {
        let mut reg = Self::new();
        let builtins: [Arc<dyn GraphExporter>; 7] = [
            Arc::new(JsonExporter),
            Arc::new(MarkdownExporter),
            Arc::new(HtmlExporter),
            Arc::new(ObsidianExporter),
            Arc::new(GraphMlExporter),
            Arc::new(CypherExporter),
            Arc::new(MermaidExporter),
        ];
        for exporter in builtins {
            reg.register(exporter)
                .expect("built-in GraphExporter must satisfy schema contract and have unique id");
        }
        reg
    }

    /// Register an exporter plugin after validating its `format_id` uniqueness and `contract_req`.
    pub fn register(&mut self, exporter: Arc<dyn GraphExporter>) -> Result<()> {
        let format_id = exporter.format_id();
        if format_id.trim().is_empty() {
            return Err(anyhow!("exporter format_id must not be empty"));
        }
        let desc = exporter.descriptor();
        if desc.id.trim().is_empty() {
            return Err(anyhow!("exporter descriptor id must not be empty"));
        }
        if desc.kind != ServiceKind::Exporter {
            return Err(anyhow!(
                "exporter '{}' has invalid ServiceKind::{:?}, expected Exporter",
                desc.id,
                desc.kind
            ));
        }
        if !contract_version_satisfies(GRAPH_SCHEMA_VERSION, &desc.contract_req) {
            return Err(anyhow!(
                "exporter '{}' requires schema contract '{}', incompatible with '{}'",
                desc.id,
                desc.contract_req,
                GRAPH_SCHEMA_VERSION
            ));
        }
        if self.exporters.contains_key(format_id) {
            return Err(anyhow!("duplicate exporter format_id '{format_id}'"));
        }
        self.exporters.insert(format_id, exporter);
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Arc<dyn GraphExporter>> {
        self.exporters.get(id)
    }

    /// Deterministically sorted registered format IDs.
    pub fn ids(&self) -> Vec<&'static str> {
        self.exporters.keys().copied().collect()
    }

    /// Deterministically sorted service descriptors ordered by `(priority, id)`.
    pub fn descriptors(&self) -> Vec<ServiceDescriptor> {
        let mut out: Vec<ServiceDescriptor> =
            self.exporters.values().map(|e| e.descriptor()).collect();
        out.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// Execute the requested exporter inside a [`ServiceBoundary`] fault containment boundary.
    pub fn export(
        &self,
        id: &str,
        snap: &GraphSnapshot,
        opts: &ExportOptions,
    ) -> Result<ExportBundle> {
        let exporter = self
            .get(id)
            .ok_or_else(|| anyhow!("unknown export format '{id}'"))?;
        let service_id = exporter.descriptor().id;
        ServiceBoundary::run(&service_id, None, || exporter.export(snap, opts))
            .map_err(|diag| anyhow!("exporter '{}' failed: {}", diag.service_id, diag.message))
    }

    /// Materialize an [`ExportBundle`] onto disk under `out_dir` in deterministic order.
    pub fn write_bundle(bundle: &ExportBundle, out_dir: &Path) -> Result<Vec<PathBuf>> {
        match bundle {
            ExportBundle::Single { filename, bytes } => {
                let rel = validate_relative_path(Path::new(filename))?;
                let target = out_dir.join(rel);
                if let Some(parent) = target.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent)?;
                    }
                }
                fs::write(&target, bytes)
                    .with_context(|| format!("failed to write {}", target.display()))?;
                Ok(vec![target])
            }
            ExportBundle::Multi(files) => {
                let mut written = Vec::with_capacity(files.len());
                for (rel_path, bytes) in files {
                    let rel = validate_relative_path(rel_path)?;
                    let target = out_dir.join(rel);
                    if let Some(parent) = target.parent() {
                        if !parent.as_os_str().is_empty() {
                            fs::create_dir_all(parent)?;
                        }
                    }
                    fs::write(&target, bytes)
                        .with_context(|| format!("failed to write {}", target.display()))?;
                    written.push(target);
                }
                Ok(written)
            }
        }
    }
}

fn validate_relative_path(path: &Path) -> Result<&Path> {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return Err(anyhow!(
            "export bundle path '{}' must be a non-empty relative path",
            path.display()
        ));
    }
    for comp in path.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err(anyhow!(
                "export bundle path '{}' contains forbidden traversal component",
                path.display()
            ));
        }
    }
    Ok(path)
}
