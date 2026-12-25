use crate::{Edge, FileExtraction, GraphDiff, GraphSnapshot, GRAPH_SCHEMA_VERSION};
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceKind {
    Extractor,
    CorpusExtractor,
    Resolver,
    Clustering,
    Analysis,
    Diff,
    Exporter,
    Transport,
    Host,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ServiceDescriptor {
    pub id: String,
    pub kind: ServiceKind,
    pub version: String,
    pub contract_req: String,
    pub priority: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ServiceDiagnostic {
    pub service_id: String,
    pub severity: DiagnosticSeverity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_file: Option<String>,
    pub message: String,
}

/// Pure semver checker supporting `^M.m[.p]`, `>=M.m[.p]`, or exact `M.m[.p]`.
pub fn contract_version_satisfies(current: &str, req: &str) -> bool {
    let parse = |s: &str| -> Option<(u64, u64, u64, usize)> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return None;
        }
        let parts: Vec<&str> = trimmed.split('.').collect();
        if parts.is_empty() || parts.len() > 3 {
            return None;
        }
        let major = parts[0].parse::<u64>().ok()?;
        let minor = if parts.len() >= 2 {
            parts[1].parse::<u64>().ok()?
        } else {
            0
        };
        let patch = if parts.len() == 3 {
            parts[2].parse::<u64>().ok()?
        } else {
            0
        };
        Some((major, minor, patch, parts.len()))
    };

    let Some((cmaj, cmin, cpat, _)) = parse(current) else {
        return false;
    };
    let req = req.trim();
    if let Some(rest) = req.strip_prefix('^') {
        let Some((rmaj, rmin, rpat, _)) = parse(rest) else {
            return false;
        };
        if cmaj != rmaj {
            return false;
        }
        if rmaj > 0 {
            (cmin, cpat) >= (rmin, rpat)
        } else {
            cmin == rmin && cpat >= rpat
        }
    } else if let Some(rest) = req.strip_prefix(">=") {
        let Some((rmaj, rmin, rpat, _)) = parse(rest) else {
            return false;
        };
        (cmaj, cmin, cpat) >= (rmaj, rmin, rpat)
    } else {
        let Some((rmaj, rmin, rpat, nparts)) = parse(req) else {
            return false;
        };
        match nparts {
            1 => cmaj == rmaj,
            2 => (cmaj, cmin) == (rmaj, rmin),
            _ => (cmaj, cmin, cpat) == (rmaj, rmin, rpat),
        }
    }
}

/// Validates epistemic edge provenance (`INV-01`).
pub fn validate_provenance(edge: &Edge) -> Result<()> {
    if edge.source_file.trim().is_empty() {
        return Err(anyhow!(
            "edge {} -> {} missing source_file provenance (INV-01)",
            edge.source,
            edge.target
        ));
    }
    if edge.line == 0 {
        return Err(anyhow!(
            "edge {} -> {} in {} has invalid line 0 (INV-01)",
            edge.source,
            edge.target,
            edge.source_file
        ));
    }
    if !edge.confidence_score.is_finite() || !(0.0..=1.0).contains(&edge.confidence_score) {
        return Err(anyhow!(
            "edge {} -> {} in {}:{} has invalid confidence_score {}",
            edge.source,
            edge.target,
            edge.source_file,
            edge.line,
            edge.confidence_score
        ));
    }
    Ok(())
}

/// Fault-containment boundary catching panics and `Err` values (`INV-07`).
pub struct ServiceBoundary;

impl ServiceBoundary {
    pub fn run<T, F>(
        service_id: &str,
        source_file: Option<&str>,
        f: F,
    ) -> std::result::Result<T, ServiceDiagnostic>
    where
        F: FnOnce() -> Result<T>,
    {
        match catch_unwind(AssertUnwindSafe(f)) {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(err)) => Err(ServiceDiagnostic {
                service_id: service_id.to_string(),
                severity: DiagnosticSeverity::Error,
                source_file: source_file.map(str::to_string),
                message: format!("{err:#}"),
            }),
            Err(payload) => {
                let panic_msg = if let Some(s) = payload.downcast_ref::<&str>() {
                    (*s).to_string()
                } else if let Some(s) = payload.downcast_ref::<String>() {
                    s.clone()
                } else {
                    "non-string panic payload".to_string()
                };
                Err(ServiceDiagnostic {
                    service_id: service_id.to_string(),
                    severity: DiagnosticSeverity::Error,
                    source_file: source_file.map(str::to_string),
                    message: format!("service panic captured by ServiceBoundary: {panic_msg}"),
                })
            }
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct ServiceRegistry {
    services: BTreeMap<String, ServiceDescriptor>,
}

impl ServiceRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, desc: ServiceDescriptor) -> Result<()> {
        if desc.id.trim().is_empty() {
            return Err(anyhow!("service descriptor id must not be empty"));
        }
        if !contract_version_satisfies(GRAPH_SCHEMA_VERSION, &desc.contract_req) {
            return Err(anyhow!(
                "service '{}' requires schema contract '{}', incompatible with '{}'",
                desc.id,
                desc.contract_req,
                GRAPH_SCHEMA_VERSION
            ));
        }
        if self.services.contains_key(&desc.id) {
            return Err(anyhow!("duplicate service descriptor id '{}'", desc.id));
        }
        self.services.insert(desc.id.clone(), desc);
        Ok(())
    }

    pub fn descriptors(&self) -> Vec<&ServiceDescriptor> {
        let mut out: Vec<&ServiceDescriptor> = self.services.values().collect();
        out.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
        out
    }

    pub fn get(&self, id: &str) -> Option<&ServiceDescriptor> {
        self.services.get(id)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FileInput<'a> {
    pub rel_path: &'a str,
    pub content_hash: &'a str,
    pub bytes: &'a [u8],
}

pub trait FileExtractor: Send + Sync {
    fn descriptor(&self) -> ServiceDescriptor;
    fn matches(&self, rel_path: &str) -> bool;
    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction>;

    fn runtime(&self) -> crate::AdapterRuntime {
        crate::AdapterRuntime::BuiltinAst
    }

    fn capabilities(&self) -> Vec<crate::AdapterCapability> {
        vec![crate::AdapterCapability::Graph]
    }

    fn analyze(
        &self,
        input: &FileInput<'_>,
        _requested: &[crate::AdapterCapability],
    ) -> Result<crate::FileAnalysis> {
        let extraction = self.extract(input)?;
        Ok(crate::FileAnalysis {
            extraction,
            mode: self.runtime(),
            unknown_edges: Vec::new(),
            complexity: None,
        })
    }
}

pub trait CorpusExtractor: Send + Sync {
    fn descriptor(&self) -> ServiceDescriptor;
    fn extract_corpus(&self, root: &Path, files: &[FileExtraction]) -> Result<Vec<FileExtraction>>;
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ExportOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_html_nodes: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<GraphDiff>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportBundle {
    Single { filename: String, bytes: Vec<u8> },
    Multi(BTreeMap<PathBuf, Vec<u8>>),
}

pub trait GraphExporter: Send + Sync {
    fn descriptor(&self) -> ServiceDescriptor;
    fn format_id(&self) -> &'static str;
    fn export(&self, snap: &GraphSnapshot, opts: &ExportOptions) -> Result<ExportBundle>;
}
