use anyhow::{anyhow, Context, Result};
use lattice_core::{
    normalize_rel, validate_provenance, FileExtraction, FileExtractor, FileInput,
    ServiceDescriptor, ServiceKind,
};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct SubprocessExtractor {
    pub id: String,
    pub version: String,
    pub priority: u16,
    pub extensions: Vec<String>,
    pub program: String,
    pub args: Vec<String>,
}

impl SubprocessExtractor {
    pub fn new(
        id: impl Into<String>,
        version: impl Into<String>,
        extensions: Vec<String>,
        program: impl Into<String>,
        args: Vec<String>,
    ) -> Self {
        Self {
            id: id.into(),
            version: version.into(),
            priority: 50,
            extensions,
            program: program.into(),
            args,
        }
    }

    pub fn with_priority(mut self, priority: u16) -> Self {
        self.priority = priority;
        self
    }
}

impl FileExtractor for SubprocessExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: self.id.clone(),
            kind: ServiceKind::Extractor,
            version: self.version.clone(),
            contract_req: "^1.0".to_string(),
            priority: self.priority,
            capabilities: self
                .extensions
                .iter()
                .map(|e| e.trim_start_matches('.').to_string())
                .collect(),
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        let Some(ext) = Path::new(rel_path).extension().and_then(|s| s.to_str()) else {
            return false;
        };
        self.extensions
            .iter()
            .any(|configured| configured.trim_start_matches('.') == ext)
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        let source = std::str::from_utf8(input.bytes)
            .with_context(|| format!("non-UTF-8 source file {}", input.rel_path))?;

        let payload = serde_json::json!({
            "rel_path": input.rel_path,
            "content_hash": input.content_hash,
            "source": source,
        });
        let mut line = serde_json::to_string(&payload)?;
        line.push('\n');

        let mut child = Command::new(&self.program)
            .args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| {
                format!(
                    "failed to spawn subprocess extractor '{}' ({})",
                    self.id, self.program
                )
            })?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(line.as_bytes()).with_context(|| {
                format!("failed writing stdin to subprocess extractor '{}'", self.id)
            })?;
        }

        let output = child
            .wait_with_output()
            .with_context(|| format!("failed waiting on subprocess extractor '{}'", self.id))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(anyhow!(
                "subprocess extractor '{}' exited with {}: {}",
                self.id,
                output.status,
                stderr.trim()
            ));
        }

        let mut extraction: FileExtraction =
            serde_json::from_slice(&output.stdout).with_context(|| {
                format!(
                    "invalid FileExtraction JSON from subprocess extractor '{}'",
                    self.id
                )
            })?;

        for edge in &extraction.edges {
            validate_provenance(edge)?;
        }

        if extraction.source_file.trim().is_empty() {
            extraction.source_file = normalize_rel(input.rel_path);
        } else {
            extraction.source_file = normalize_rel(&extraction.source_file);
        }
        if extraction.content_hash.trim().is_empty() {
            extraction.content_hash = input.content_hash.to_string();
        }
        extraction.extractor_id = self.id.clone();
        extraction.extractor_version = self.version.clone();

        Ok(extraction)
    }
}
