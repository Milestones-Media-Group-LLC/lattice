//! Tier 2 Hardened Subprocess Plugin Strategy (`SubprocessPluginStrategy`) built on
//! [`SyntaxStrategy`] and [`AnalysisSpine`].
//!
//! Security & reliability invariants:
//! - Manifest validated fail-closed via `validate_adapter_manifest`
//! - Child environment cleared (`env_clear()`) with explicit `PATH` + `pass_env` allowlist
//! - Concurrent stdin writer thread + bounded stdout/stderr readers (`max_output_bytes`)
//! - Strict wall-clock `timeout_ms` enforcement with `ChildGuard` kill-on-drop

use crate::spine::SpineAdapter;
use anyhow::{anyhow, bail, Context, Result};
use lattice_core::{
    validate_adapter_manifest, AdapterCapability, AdapterManifest, AdapterRuntime, AnalysisBuilder,
    FileAnalysis, FileAnalysisRequest, FileExtraction, FileExtractor, FileInput, ProtoFileAnalysis,
    ServiceDescriptor, SpineInput, SyntaxStrategy, ADAPTER_MANIFEST_SCHEMA_VERSION,
    DEFAULT_PLUGIN_MAX_OUTPUT_BYTES, DEFAULT_PLUGIN_TIMEOUT_MS,
};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct ChildGuard(Option<Child>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Hardened manifest-driven external plugin strategy speaking `mmg.graph.v1.FileAnalysis` JSON.
#[derive(Debug, Clone)]
pub struct SubprocessPluginStrategy {
    manifest: AdapterManifest,
}

impl SubprocessPluginStrategy {
    pub fn from_manifest(manifest: AdapterManifest) -> Result<Self> {
        validate_adapter_manifest(&manifest)?;
        let runtime = AdapterRuntime::try_from(manifest.runtime)
            .map_err(|_| anyhow!("invalid runtime in manifest '{}'", manifest.id))?;
        if runtime != AdapterRuntime::Subprocess {
            bail!(
                "manifest '{}' has runtime {:?}, expected Subprocess",
                manifest.id,
                runtime
            );
        }
        Ok(Self { manifest })
    }

    fn from_unchecked(manifest: AdapterManifest) -> Self {
        Self { manifest }
    }

    fn timeout(&self) -> Duration {
        let ms = if self.manifest.timeout_ms == 0 {
            DEFAULT_PLUGIN_TIMEOUT_MS
        } else {
            self.manifest.timeout_ms
        };
        Duration::from_millis(u64::from(ms))
    }

    fn max_output_bytes(&self) -> usize {
        let b = if self.manifest.max_output_bytes == 0 {
            DEFAULT_PLUGIN_MAX_OUTPUT_BYTES
        } else {
            self.manifest.max_output_bytes
        };
        b as usize
    }

    fn spawn_scrubbed(&self) -> Result<Child> {
        let mut cmd = Command::new(&self.manifest.command);
        cmd.args(&self.manifest.args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(path) = std::env::var_os("PATH") {
            cmd.env("PATH", path);
        }
        for key in &self.manifest.pass_env {
            if let Some(val) = std::env::var_os(key) {
                cmd.env(key, val);
            }
        }
        cmd.spawn().with_context(|| {
            format!(
                "failed to spawn subprocess adapter '{}' ({})",
                self.manifest.id, self.manifest.command
            )
        })
    }

    fn invoke(&self, req_bytes: Vec<u8>) -> Result<Vec<u8>> {
        let mut guard = ChildGuard(Some(self.spawn_scrubbed()?));
        let child = guard
            .0
            .as_mut()
            .ok_or_else(|| anyhow!("missing spawned child"))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let max_out = self.max_output_bytes();

        let writer = std::thread::spawn(move || {
            if let Some(mut s) = stdin {
                let _ = s.write_all(&req_bytes);
            }
        });
        let out_reader = std::thread::spawn(move || read_capped(stdout, max_out));
        let err_reader = std::thread::spawn(move || read_capped(stderr, 16 * 1024));

        let status = wait_with_deadline(&mut guard, self.timeout(), &self.manifest.id)?;
        let _ = writer.join();
        let (stdout_bytes, out_truncated) = out_reader
            .join()
            .map_err(|_| anyhow!("stdout reader panicked for '{}'", self.manifest.id))??;
        let (stderr_bytes, _) = err_reader
            .join()
            .map_err(|_| anyhow!("stderr reader panicked for '{}'", self.manifest.id))??;

        if out_truncated {
            bail!(
                "subprocess adapter '{}' exceeded {} byte output cap",
                self.manifest.id,
                max_out
            );
        }
        if !status.success() {
            let err_msg = String::from_utf8_lossy(&stderr_bytes);
            bail!(
                "subprocess adapter '{}' exited with {}: {}",
                self.manifest.id,
                status,
                err_msg.trim()
            );
        }
        Ok(stdout_bytes)
    }
}

fn read_capped<R: Read>(stream: Option<R>, cap: usize) -> Result<(Vec<u8>, bool)> {
    let Some(reader) = stream else {
        return Ok((Vec::new(), false));
    };
    let mut buf = Vec::new();
    reader
        .take((cap as u64).saturating_add(1))
        .read_to_end(&mut buf)?;
    let truncated = buf.len() > cap;
    if truncated {
        buf.truncate(cap);
    }
    Ok((buf, truncated))
}

fn wait_with_deadline(
    guard: &mut ChildGuard,
    timeout: Duration,
    adapter_id: &str,
) -> Result<std::process::ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        let Some(child) = guard.0.as_mut() else {
            bail!("subprocess adapter '{adapter_id}' lost child handle");
        };
        if let Some(status) = child.try_wait()? {
            let _ = guard.0.take();
            return Ok(status);
        }
        if Instant::now() >= deadline {
            bail!(
                "subprocess adapter '{adapter_id}' timed out after {}ms",
                timeout.as_millis()
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn decode_plugin_response(stdout: &[u8], adapter_id: &str) -> Result<FileAnalysis> {
    if let Ok(proto) = serde_json::from_slice::<ProtoFileAnalysis>(stdout) {
        return FileAnalysis::from_proto(proto);
    }
    let legacy: FileExtraction = serde_json::from_slice(stdout).with_context(|| {
        format!(
            "invalid FileAnalysis or FileExtraction JSON from subprocess adapter '{adapter_id}'"
        )
    })?;
    Ok(FileAnalysis {
        extraction: legacy,
        mode: AdapterRuntime::Subprocess,
        unknown_edges: Vec::new(),
        complexity: None,
    })
}

impl SyntaxStrategy for SubprocessPluginStrategy {
    fn manifest(&self) -> AdapterManifest {
        self.manifest.clone()
    }

    fn matches(&self, rel_path: &str) -> bool {
        let Some(ext) = Path::new(rel_path).extension().and_then(|s| s.to_str()) else {
            return false;
        };
        self.manifest
            .extensions
            .iter()
            .any(|configured| configured.trim_start_matches('.').eq_ignore_ascii_case(ext))
    }

    fn analyze_into(
        &self,
        input: &SpineInput<'_>,
        out: &mut AnalysisBuilder,
        requested: &[AdapterCapability],
    ) -> Result<()> {
        let req = FileAnalysisRequest {
            rel_path: input.rel_path.clone(),
            content_hash: input.content_hash.clone(),
            language_hint: self.manifest.languages.first().cloned().unwrap_or_default(),
            source_utf8: input.source.to_string(),
            requested: requested.iter().map(|c| *c as i32).collect(),
        };
        let mut req_bytes = serde_json::to_vec(&req)?;
        req_bytes.push(b'\n');

        let stdout = self.invoke(req_bytes)?;
        let decoded = decode_plugin_response(&stdout, &self.manifest.id)?;
        if !decoded.extraction.language.trim().is_empty() {
            out.set_language(decoded.extraction.language);
        }
        if !decoded.extraction.nodes.is_empty() {
            out.nodes = decoded.extraction.nodes;
        }
        out.edges = decoded.extraction.edges;
        out.pending_refs = decoded.extraction.pending_refs;
        out.unknown_edges = decoded.unknown_edges;
        out.complexity = decoded.complexity;
        Ok(())
    }
}

/// Backward-compatible programmatic builder delegating to [`SubprocessPluginStrategy`] on
/// [`SpineAdapter`].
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

    fn to_spine(&self) -> SpineAdapter<SubprocessPluginStrategy> {
        let manifest = AdapterManifest {
            schema_version: ADAPTER_MANIFEST_SCHEMA_VERSION,
            id: self.id.clone(),
            version: self.version.clone(),
            contract_req: "^1.0".to_string(),
            runtime: AdapterRuntime::Subprocess as i32,
            priority: u32::from(self.priority),
            capabilities: vec![
                AdapterCapability::Graph as i32,
                AdapterCapability::Complexity as i32,
            ],
            extensions: self.extensions.clone(),
            languages: Vec::new(),
            command: self.program.clone(),
            args: self.args.clone(),
            pass_env: Vec::new(),
            timeout_ms: DEFAULT_PLUGIN_TIMEOUT_MS,
            max_output_bytes: DEFAULT_PLUGIN_MAX_OUTPUT_BYTES,
        };
        SpineAdapter::new(SubprocessPluginStrategy::from_unchecked(manifest))
    }
}

impl FileExtractor for SubprocessExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        self.to_spine().descriptor()
    }

    fn runtime(&self) -> AdapterRuntime {
        AdapterRuntime::Subprocess
    }

    fn capabilities(&self) -> Vec<AdapterCapability> {
        vec![AdapterCapability::Graph, AdapterCapability::Complexity]
    }

    fn matches(&self, rel_path: &str) -> bool {
        self.to_spine().matches(rel_path)
    }

    fn extract(&self, input: &FileInput<'_>) -> Result<FileExtraction> {
        self.to_spine().extract(input)
    }

    fn analyze(
        &self,
        input: &FileInput<'_>,
        requested: &[AdapterCapability],
    ) -> Result<FileAnalysis> {
        self.to_spine().analyze(input, requested)
    }
}
