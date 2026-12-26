use anyhow::{Context, Result};
use ignore::WalkBuilder;
use lattice_core::{
    file_node_id, normalize_rel, safe_io, sha256_hex, symbol_node_id, validate_provenance,
    Confidence, CorpusExtractor, Edge, EdgeKind, FileExtraction, Node, NodeKind, PendingRef,
    ServiceDescriptor, ServiceKind,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use super::file_stem_or_name;

/// Corpus-level extractor for `Cargo.toml`, `pubspec.yaml`, `go.mod`, and `.proto` manifests.
#[derive(Debug, Default, Clone, Copy)]
pub struct ManifestCorpusExtractor;

impl ManifestCorpusExtractor {
    pub const ID: &'static str = "extractor.corpus.manifests";
    pub const VERSION: &'static str = "0.1.0";
}

impl CorpusExtractor for ManifestCorpusExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::CorpusExtractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 40,
            capabilities: vec![
                "cargo".to_string(),
                "dart".to_string(),
                "go".to_string(),
                "proto".to_string(),
                "manifests".to_string(),
            ],
        }
    }

    fn extract_corpus(&self, root: &Path, _base: &[FileExtraction]) -> Result<Vec<FileExtraction>> {
        let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let manifests = collect_manifest_files(root);
        let mut out = Vec::new();

        for (rel_path, (kind, abs_path)) in manifests {
            let Some(bytes) =
                safe_io::read_confined_file(&canonical_root, Path::new(&rel_path), None)
                    .with_context(|| format!("failed to read manifest {}", abs_path.display()))?
            else {
                continue;
            };
            let Ok(content) = std::str::from_utf8(&bytes) else {
                continue;
            };
            let content_hash = sha256_hex(&bytes);

            let extraction = match kind {
                ManifestKind::Cargo => {
                    let Some(parsed) = parse_cargo_toml(content) else {
                        continue;
                    };
                    build_package_extraction(
                        &rel_path,
                        "cargo",
                        &content_hash,
                        content,
                        parsed.package_name,
                        parsed.package_line,
                        parsed.dependencies,
                    )?
                }
                ManifestKind::Pubspec => {
                    let Some(parsed) = parse_pubspec_yaml(content) else {
                        continue;
                    };
                    build_package_extraction(
                        &rel_path,
                        "dart",
                        &content_hash,
                        content,
                        parsed.package_name,
                        parsed.package_line,
                        parsed.dependencies,
                    )?
                }
                ManifestKind::GoMod => {
                    let Some(parsed) = parse_go_mod(content) else {
                        continue;
                    };
                    build_package_extraction(
                        &rel_path,
                        "go",
                        &content_hash,
                        content,
                        parsed.module_path,
                        parsed.module_line,
                        parsed.dependencies,
                    )?
                }
                ManifestKind::Proto => {
                    let parsed = parse_proto_manifest(content);
                    let normalized_imports: Vec<(String, usize)> = parsed
                        .imports
                        .into_iter()
                        .filter_map(|(imp, line)| {
                            let clean = normalize_proto_import(&rel_path, &imp);
                            if clean.is_empty() {
                                None
                            } else {
                                Some((clean, line))
                            }
                        })
                        .collect();

                    if let (Some(pkg_name), Some(pkg_line)) =
                        (parsed.package_name, parsed.package_line)
                    {
                        build_package_extraction(
                            &rel_path,
                            "proto",
                            &content_hash,
                            content,
                            pkg_name,
                            pkg_line,
                            normalized_imports,
                        )?
                    } else {
                        build_proto_file_only_extraction(
                            &rel_path,
                            &content_hash,
                            content,
                            normalized_imports,
                        )
                    }
                }
            };

            out.push(extraction);
        }

        Ok(out)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ManifestKind {
    Cargo,
    Pubspec,
    GoMod,
    Proto,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CargoManifest {
    pub package_name: String,
    pub package_line: usize,
    pub dependencies: Vec<(String, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PubspecManifest {
    pub package_name: String,
    pub package_line: usize,
    pub dependencies: Vec<(String, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoModManifest {
    pub module_path: String,
    pub module_line: usize,
    pub dependencies: Vec<(String, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProtoManifest {
    pub package_name: Option<String>,
    pub package_line: Option<usize>,
    pub imports: Vec<(String, usize)>,
}

/// Normalize package names across ecosystems into canonical lookup keys.
pub fn normalize_pkg_key(ecosystem: &str, name: &str) -> String {
    match ecosystem.trim().to_ascii_lowercase().as_str() {
        "cargo" => name.trim().to_ascii_lowercase().replace('-', "_"),
        "dart" => name.trim().to_ascii_lowercase(),
        "go" | "proto" => name
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .trim()
            .to_string(),
        _ => name.trim().to_ascii_lowercase(),
    }
}

fn collect_manifest_files(root: &Path) -> BTreeMap<String, (ManifestKind, PathBuf)> {
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut out = BTreeMap::new();
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .filter_entry(|entry| {
            if entry.depth() > 0 && entry.file_type().map(|t| t.is_symlink()).unwrap_or(false) {
                return false;
            }
            let name = entry.file_name().to_str().unwrap_or("");
            if entry.depth() > 0 && entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                return !matches!(
                    name,
                    ".git"
                        | "target"
                        | "node_modules"
                        | ".lattice"
                        | ".dart_tool"
                        | "build"
                        | ".scratch"
                        | "vendor"
                );
            }
            true
        })
        .build();

    for entry in walker.flatten() {
        if entry.depth() == 0 {
            continue;
        }
        if entry.file_type().map(|t| t.is_symlink()).unwrap_or(false) {
            continue;
        }
        let path = entry.path();
        let Some(kind) = classify_manifest_path(path) else {
            continue;
        };
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        if !safe_io::is_confined_regular_file(&canonical_root, rel) {
            continue;
        }
        let norm = normalize_rel(&rel.to_string_lossy());
        if !norm.is_empty() {
            out.insert(norm, (kind, path.to_path_buf()));
        }
    }
    out
}

fn classify_manifest_path(path: &Path) -> Option<ManifestKind> {
    match path.file_name().and_then(|s| s.to_str()) {
        Some("Cargo.toml") => Some(ManifestKind::Cargo),
        Some("pubspec.yaml") => Some(ManifestKind::Pubspec),
        Some("go.mod") => Some(ManifestKind::GoMod),
        _ => match path.extension().and_then(|s| s.to_str()) {
            Some("proto") => Some(ManifestKind::Proto),
            _ => None,
        },
    }
}

fn manifest_package_root(rel_path: &str) -> String {
    match Path::new(rel_path).parent().and_then(|p| p.to_str()) {
        Some(parent) => normalize_rel(parent),
        None => String::new(),
    }
}

fn build_package_extraction(
    rel_path: &str,
    eco: &str,
    content_hash: &str,
    content: &str,
    pkg_name: String,
    pkg_line: usize,
    deps: Vec<(String, usize)>,
) -> Result<FileExtraction> {
    let rel = normalize_rel(rel_path);
    let file_id = file_node_id(&rel);
    let pkg_id = symbol_node_id(&rel, None, &format!("pkg:{eco}:{pkg_name}"), pkg_line);
    let package_root = manifest_package_root(&rel);

    let mut pkg_meta = BTreeMap::new();
    pkg_meta.insert("package_ecosystem".to_string(), json!(eco));
    pkg_meta.insert("package_name".to_string(), json!(pkg_name));
    pkg_meta.insert(
        "package_name_norm".to_string(),
        json!(normalize_pkg_key(eco, &pkg_name)),
    );
    pkg_meta.insert("package_root".to_string(), json!(package_root));
    pkg_meta.insert("manifest_path".to_string(), json!(rel));

    let mut nodes = vec![
        Node {
            id: file_id.clone(),
            label: file_stem_or_name(&rel),
            kind: NodeKind::File,
            language: eco.to_string(),
            source_file: rel.clone(),
            line: 1,
            end_line: Some(content.lines().count().max(1)),
            community: None,
            signature: None,
            meta: BTreeMap::new(),
        },
        Node {
            id: pkg_id.clone(),
            label: pkg_name,
            kind: NodeKind::Module,
            language: eco.to_string(),
            source_file: rel.clone(),
            line: pkg_line,
            end_line: None,
            community: None,
            signature: None,
            meta: pkg_meta,
        },
    ];
    nodes.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.id.cmp(&b.id)));

    let contains_edge = Edge {
        source: file_id,
        target: pkg_id.clone(),
        relation: EdgeKind::Contains,
        confidence: Confidence::Extracted,
        confidence_score: 1.0,
        source_file: rel.clone(),
        line: pkg_line,
        meta: BTreeMap::new(),
    };
    validate_provenance(&contains_edge)?;

    let mut pending_refs: Vec<PendingRef> = deps
        .into_iter()
        .filter_map(|(dep_name, dep_line)| {
            let norm = normalize_pkg_key(eco, &dep_name);
            if norm.is_empty() {
                return None;
            }
            Some(PendingRef {
                from_id: pkg_id.clone(),
                target_name: format!("manifest:{eco}:{norm}"),
                relation: EdgeKind::Imports,
                source_file: rel.clone(),
                line: dep_line.max(1),
            })
        })
        .collect();
    sort_and_dedup_pending_refs(&mut pending_refs);

    Ok(FileExtraction {
        source_file: rel,
        language: eco.to_string(),
        content_hash: content_hash.to_string(),
        extractor_id: ManifestCorpusExtractor::ID.to_string(),
        extractor_version: ManifestCorpusExtractor::VERSION.to_string(),
        nodes,
        edges: vec![contains_edge],
        pending_refs,
    })
}

fn build_proto_file_only_extraction(
    rel_path: &str,
    content_hash: &str,
    content: &str,
    imports: Vec<(String, usize)>,
) -> FileExtraction {
    let rel = normalize_rel(rel_path);
    let file_id = file_node_id(&rel);

    let nodes = vec![Node {
        id: file_id.clone(),
        label: file_stem_or_name(&rel),
        kind: NodeKind::File,
        language: "proto".to_string(),
        source_file: rel.clone(),
        line: 1,
        end_line: Some(content.lines().count().max(1)),
        community: None,
        signature: None,
        meta: BTreeMap::new(),
    }];

    let mut pending_refs: Vec<PendingRef> = imports
        .into_iter()
        .filter_map(|(imp, line)| {
            let norm = normalize_pkg_key("proto", &imp);
            if norm.is_empty() {
                return None;
            }
            Some(PendingRef {
                from_id: file_id.clone(),
                target_name: format!("manifest:proto:{norm}"),
                relation: EdgeKind::Imports,
                source_file: rel.clone(),
                line: line.max(1),
            })
        })
        .collect();
    sort_and_dedup_pending_refs(&mut pending_refs);

    FileExtraction {
        source_file: rel,
        language: "proto".to_string(),
        content_hash: content_hash.to_string(),
        extractor_id: ManifestCorpusExtractor::ID.to_string(),
        extractor_version: ManifestCorpusExtractor::VERSION.to_string(),
        nodes,
        edges: Vec::new(),
        pending_refs,
    }
}

fn sort_and_dedup_pending_refs(pending_refs: &mut Vec<PendingRef>) {
    pending_refs.sort_by(|a, b| {
        a.line
            .cmp(&b.line)
            .then_with(|| a.from_id.cmp(&b.from_id))
            .then_with(|| a.target_name.cmp(&b.target_name))
            .then_with(|| a.relation.cmp(&b.relation))
    });
    pending_refs.dedup();
}

fn normalize_proto_import(rel_path: &str, imp_path: &str) -> String {
    let clean = imp_path
        .trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .trim()
        .replace('\\', "/");
    if clean.is_empty() {
        return String::new();
    }
    if clean.starts_with("./") || clean.starts_with("../") {
        let base = Path::new(rel_path)
            .parent()
            .unwrap_or_else(|| Path::new(""));
        let mut stack: Vec<String> = base
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        for seg in clean.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    stack.pop();
                }
                other => stack.push(other.to_string()),
            }
        }
        stack.join("/")
    } else {
        normalize_rel(&clean)
    }
}

// -------------------------------------------------------------------------------------------------
// 1. Cargo.toml parser
// -------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CargoSection {
    Package,
    Dependencies,
    DepSubsection,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TomlMultiline {
    Double,
    Single,
}

pub fn parse_cargo_toml(content: &str) -> Option<CargoManifest> {
    let content = content.trim_start_matches('\u{feff}');
    let mut package_name: Option<(String, usize)> = None;
    let mut deps: Vec<(String, usize)> = Vec::new();
    let mut seen_deps: BTreeSet<String> = BTreeSet::new();

    let mut section = CargoSection::Other;
    let mut multiline: Option<TomlMultiline> = None;
    let mut brace_depth: i32 = 0;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let started_in_multiline = multiline.is_some();
        let (stripped, depth_delta) = process_toml_line(raw_line, &mut multiline);

        if started_in_multiline {
            continue;
        }

        let trimmed = stripped.trim();
        if trimmed.is_empty() {
            brace_depth = (brace_depth + depth_delta).max(0);
            continue;
        }

        if brace_depth == 0 {
            if trimmed.starts_with("[[") {
                section = CargoSection::Other;
                brace_depth = 0;
                continue;
            }
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                let inner = &trimmed[1..trimmed.len() - 1];
                section = classify_cargo_header(inner, line_no, &mut deps, &mut seen_deps);
                brace_depth = 0;
                continue;
            }

            if let Some((lhs, rhs)) = split_unquoted_eq(trimmed) {
                match section {
                    CargoSection::Package => {
                        if let Some(key) = first_toml_key_segment(lhs, false) {
                            if key == "name" {
                                if let Some(val) = parse_toml_string(rhs) {
                                    let clean = val.trim().to_string();
                                    if !clean.is_empty() && package_name.is_none() {
                                        package_name = Some((clean, line_no));
                                    }
                                }
                            }
                        }
                    }
                    CargoSection::Dependencies => {
                        if let Some(dep_name) = first_toml_key_segment(lhs, true) {
                            if !dep_name.is_empty() && seen_deps.insert(dep_name.clone()) {
                                deps.push((dep_name, line_no));
                            }
                        }
                    }
                    CargoSection::DepSubsection | CargoSection::Other => {}
                }
            }
        }

        brace_depth = (brace_depth + depth_delta).max(0);
    }

    let (name, line) = package_name?;
    Some(CargoManifest {
        package_name: name,
        package_line: line,
        dependencies: deps,
    })
}

fn process_toml_line(line: &str, multiline: &mut Option<TomlMultiline>) -> (String, i32) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut out = String::with_capacity(line.len());
    let mut depth_delta: i32 = 0;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    while i < bytes.len() {
        if let Some(ml) = *multiline {
            match ml {
                TomlMultiline::Double => {
                    if escaped {
                        escaped = false;
                        let ch = line[i..].chars().next().unwrap_or('\0');
                        out.push(ch);
                        i += ch.len_utf8();
                        continue;
                    }
                    if bytes[i] == b'\\' {
                        escaped = true;
                        out.push('\\');
                        i += 1;
                        continue;
                    }
                    if bytes[i..].starts_with(b"\"\"\"") {
                        *multiline = None;
                        out.push_str("\"\"\"");
                        i += 3;
                        continue;
                    }
                }
                TomlMultiline::Single => {
                    if bytes[i..].starts_with(b"'''") {
                        *multiline = None;
                        out.push_str("'''");
                        i += 3;
                        continue;
                    }
                }
            }
            let ch = line[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        if in_double {
            if escaped {
                escaped = false;
                let ch = line[i..].chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8();
                continue;
            }
            if bytes[i] == b'\\' {
                escaped = true;
                out.push('\\');
                i += 1;
                continue;
            }
            if bytes[i] == b'"' {
                in_double = false;
                out.push('"');
                i += 1;
                continue;
            }
            let ch = line[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        if in_single {
            if bytes[i] == b'\'' {
                in_single = false;
                out.push('\'');
                i += 1;
                continue;
            }
            let ch = line[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        if bytes[i] == b'#' {
            break;
        }
        if bytes[i..].starts_with(b"\"\"\"") {
            *multiline = Some(TomlMultiline::Double);
            out.push_str("\"\"\"");
            i += 3;
            continue;
        }
        if bytes[i..].starts_with(b"'''") {
            *multiline = Some(TomlMultiline::Single);
            out.push_str("'''");
            i += 3;
            continue;
        }
        if bytes[i] == b'"' {
            in_double = true;
            out.push('"');
            i += 1;
            continue;
        }
        if bytes[i] == b'\'' {
            in_single = true;
            out.push('\'');
            i += 1;
            continue;
        }

        if bytes[i] == b'{' || bytes[i] == b'[' {
            depth_delta += 1;
        } else if bytes[i] == b'}' || bytes[i] == b']' {
            depth_delta -= 1;
        }

        let ch = line[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }

    (out, depth_delta)
}

fn split_toml_dotted(s: &str) -> Vec<String> {
    let bytes = s.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    while i < bytes.len() {
        if in_double {
            if escaped {
                escaped = false;
            } else if bytes[i] == b'\\' {
                escaped = true;
            } else if bytes[i] == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            if bytes[i] == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' => in_double = true,
            b'\'' => in_single = true,
            b'.' => {
                if let Some(seg) = unquote_toml_key(&s[start..i]) {
                    parts.push(seg);
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }

    if let Some(seg) = unquote_toml_key(&s[start..]) {
        parts.push(seg);
    }
    parts
}

fn unquote_toml_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(s) = parse_toml_string(trimmed) {
        let s = s.trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    } else {
        Some(trimmed.to_string())
    }
}

fn first_toml_key_segment(lhs: &str, allow_dotted: bool) -> Option<String> {
    let parts = split_toml_dotted(lhs);
    if !allow_dotted && parts.len() != 1 {
        return None;
    }
    parts.into_iter().next()
}

fn classify_cargo_header(
    inner: &str,
    line_no: usize,
    deps: &mut Vec<(String, usize)>,
    seen_deps: &mut BTreeSet<String>,
) -> CargoSection {
    let parts = split_toml_dotted(inner);
    let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    match refs.as_slice() {
        ["package"] => CargoSection::Package,
        ["dependencies"]
        | ["dev-dependencies"]
        | ["build-dependencies"]
        | ["workspace", "dependencies"] => CargoSection::Dependencies,
        ["dependencies", dep]
        | ["dev-dependencies", dep]
        | ["build-dependencies", dep]
        | ["workspace", "dependencies", dep] => {
            if !dep.is_empty() && seen_deps.insert((*dep).to_string()) {
                deps.push(((*dep).to_string(), line_no));
            }
            CargoSection::DepSubsection
        }
        ["dependencies", ..]
        | ["dev-dependencies", ..]
        | ["build-dependencies", ..]
        | ["workspace", "dependencies", ..] => CargoSection::DepSubsection,
        ["target", _, "dependencies"]
        | ["target", _, "dev-dependencies"]
        | ["target", _, "build-dependencies"] => CargoSection::Dependencies,
        ["target", _, "dependencies", dep]
        | ["target", _, "dev-dependencies", dep]
        | ["target", _, "build-dependencies", dep] => {
            if !dep.is_empty() && seen_deps.insert((*dep).to_string()) {
                deps.push(((*dep).to_string(), line_no));
            }
            CargoSection::DepSubsection
        }
        ["target", _, "dependencies", ..]
        | ["target", _, "dev-dependencies", ..]
        | ["target", _, "build-dependencies", ..] => CargoSection::DepSubsection,
        _ => CargoSection::Other,
    }
}

fn split_unquoted_eq(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    while i < bytes.len() {
        if in_double {
            if escaped {
                escaped = false;
            } else if bytes[i] == b'\\' {
                escaped = true;
            } else if bytes[i] == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            if bytes[i] == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' => in_double = true,
            b'\'' => in_single = true,
            b'=' => return Some((&s[..i], &s[i + 1..])),
            _ => {}
        }
        i += 1;
    }
    None
}

fn parse_toml_string(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.len() >= 6 && s.starts_with("\"\"\"") && s.ends_with("\"\"\"") {
        return Some(unescape_double_quoted(&s[3..s.len() - 3]));
    }
    if s.len() >= 6 && s.starts_with("'''") && s.ends_with("'''") {
        return Some(s[3..s.len() - 3].to_string());
    }
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        return Some(unescape_double_quoted(&s[1..s.len() - 1]));
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        return Some(s[1..s.len() - 1].to_string());
    }
    None
}

fn unescape_double_quoted(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some(other) => out.push(other),
                None => break,
            }
        } else {
            out.push(c);
        }
    }
    out
}

// -------------------------------------------------------------------------------------------------
// 2. pubspec.yaml parser (pure indentation-based)
// -------------------------------------------------------------------------------------------------

pub fn parse_pubspec_yaml(content: &str) -> Option<PubspecManifest> {
    let content = content.trim_start_matches('\u{feff}');
    let mut package_name: Option<(String, usize)> = None;
    let mut deps: Vec<(String, usize)> = Vec::new();
    let mut seen_deps: BTreeSet<String> = BTreeSet::new();
    let mut in_deps_section = false;
    let mut child_indent: Option<usize> = None;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let stripped = strip_yaml_comment(raw_line);
        let no_trailing = stripped.trim_end();
        if no_trailing.trim().is_empty() {
            continue;
        }
        let trimmed = no_trailing.trim_start_matches(' ');
        if trimmed.starts_with('\t') {
            continue;
        }
        if trimmed == "---" || trimmed == "..." {
            in_deps_section = false;
            child_indent = None;
            continue;
        }

        let indent = no_trailing.len() - trimmed.len();
        if indent == 0 {
            in_deps_section = false;
            child_indent = None;
            if trimmed.starts_with('-') {
                continue;
            }
            if let Some((raw_key, raw_val)) = split_yaml_kv(trimmed) {
                let key = unquote_yaml(raw_key);
                match key.as_str() {
                    "name" => {
                        let val = unquote_yaml(raw_val);
                        if !val.is_empty() && package_name.is_none() {
                            package_name = Some((val, line_no));
                        }
                    }
                    "dependencies" | "dev_dependencies" => {
                        in_deps_section = true;
                        child_indent = None;
                    }
                    _ => {}
                }
            }
        } else if in_deps_section {
            if trimmed.starts_with('-') {
                continue;
            }
            let expected = match child_indent {
                Some(ci) => ci,
                None => {
                    child_indent = Some(indent);
                    indent
                }
            };
            if indent != expected {
                continue;
            }
            if let Some((raw_key, raw_val)) = split_yaml_kv(trimmed) {
                let key = unquote_yaml(raw_key);
                if key == "sdk" && unquote_yaml(raw_val) == "flutter" {
                    continue;
                }
                if !key.is_empty() && seen_deps.insert(key.clone()) {
                    deps.push((key, line_no));
                }
            }
        }
    }

    let (name, line) = package_name?;
    Some(PubspecManifest {
        package_name: name,
        package_line: line,
        dependencies: deps,
    })
}

fn strip_yaml_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    while i < bytes.len() {
        if in_double {
            if escaped {
                escaped = false;
            } else if bytes[i] == b'\\' {
                escaped = true;
            } else if bytes[i] == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            if bytes[i] == b'\'' {
                if bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' => in_double = true,
            b'\'' => in_single = true,
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                return &line[..i];
            }
            _ => {}
        }
        i += 1;
    }
    line
}

fn split_yaml_kv(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    while i < bytes.len() {
        if in_double {
            if escaped {
                escaped = false;
            } else if bytes[i] == b'\\' {
                escaped = true;
            } else if bytes[i] == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            if bytes[i] == b'\'' {
                if bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' => in_double = true,
            b'\'' => in_single = true,
            b':' if i + 1 == bytes.len() || bytes[i + 1].is_ascii_whitespace() => {
                return Some((&s[..i], &s[i + 1..]));
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn unquote_yaml(raw: &str) -> String {
    let s = raw.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        unescape_double_quoted(&s[1..s.len() - 1])
            .trim()
            .to_string()
    } else if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        s[1..s.len() - 1].replace("''", "'").trim().to_string()
    } else {
        s.to_string()
    }
}

// -------------------------------------------------------------------------------------------------
// 3. go.mod parser
// -------------------------------------------------------------------------------------------------

pub fn parse_go_mod(content: &str) -> Option<GoModManifest> {
    let content = content.trim_start_matches('\u{feff}');
    let mut module_path: Option<(String, usize)> = None;
    let mut deps: Vec<(String, usize)> = Vec::new();
    let mut seen_deps: BTreeSet<String> = BTreeSet::new();
    let mut in_require_block = false;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let stripped = strip_go_comment(raw_line);
        let trimmed = stripped.trim();
        if trimmed.is_empty() {
            continue;
        }

        if in_require_block {
            if trimmed.starts_with(')') {
                in_require_block = false;
                continue;
            }
            let entry = if let Some(before) = trimmed.strip_suffix(')') {
                in_require_block = false;
                before.trim()
            } else {
                trimmed
            };
            let tok = first_go_token(entry);
            if !tok.is_empty() && seen_deps.insert(tok.clone()) {
                deps.push((tok, line_no));
            }
            continue;
        }

        if let Some(rest) = strip_keyword(trimmed, "module") {
            let tok = first_go_token(rest);
            if !tok.is_empty() && module_path.is_none() {
                module_path = Some((tok, line_no));
            }
            continue;
        }

        let req_rest = strip_keyword(trimmed, "require").or_else(|| {
            trimmed
                .starts_with("require(")
                .then(|| trimmed["require".len()..].trim_start())
        });
        if let Some(rest) = req_rest {
            let rest = rest.trim_start();
            if let Some(after_open) = rest.strip_prefix('(') {
                if let Some(close_idx) = after_open.find(')') {
                    let inner = after_open[..close_idx].trim();
                    let tok = first_go_token(inner);
                    if !tok.is_empty() && seen_deps.insert(tok.clone()) {
                        deps.push((tok, line_no));
                    }
                } else {
                    in_require_block = true;
                    let inner = after_open.trim();
                    if !inner.is_empty() {
                        let tok = first_go_token(inner);
                        if !tok.is_empty() && seen_deps.insert(tok.clone()) {
                            deps.push((tok, line_no));
                        }
                    }
                }
            } else {
                let tok = first_go_token(rest);
                if !tok.is_empty() && seen_deps.insert(tok.clone()) {
                    deps.push((tok, line_no));
                }
            }
        }
    }

    let (path, line) = module_path?;
    Some(GoModManifest {
        module_path: path,
        module_line: line,
        dependencies: deps,
    })
}

fn strip_go_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut in_double = false;
    let mut in_raw = false;
    let mut escaped = false;

    while i < bytes.len() {
        if in_double {
            if escaped {
                escaped = false;
            } else if bytes[i] == b'\\' {
                escaped = true;
            } else if bytes[i] == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_raw {
            if bytes[i] == b'`' {
                in_raw = false;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'"' {
            in_double = true;
            i += 1;
            continue;
        }
        if bytes[i] == b'`' {
            in_raw = true;
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"//") {
            return &line[..i];
        }
        i += 1;
    }
    line
}

fn first_go_token(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let first = trimmed.as_bytes()[0];
    if first == b'"' || first == b'`' {
        let quote = first as char;
        let rest = &trimmed[1..];
        if let Some(end) = rest.find(quote) {
            return rest[..end].trim().to_string();
        }
    }
    trimmed
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c| c == '"' || c == '`')
        .trim()
        .to_string()
}

// -------------------------------------------------------------------------------------------------
// 4. .proto parser
// -------------------------------------------------------------------------------------------------

pub fn parse_proto_manifest(content: &str) -> ProtoManifest {
    let content = content.trim_start_matches('\u{feff}');
    let mut package_name: Option<String> = None;
    let mut package_line: Option<usize> = None;
    let mut imports: Vec<(String, usize)> = Vec::new();
    let mut seen_imports: BTreeSet<String> = BTreeSet::new();
    let mut in_block_comment = false;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let cleaned = strip_c_comments(raw_line, &mut in_block_comment);
        for stmt in split_unquoted_semicolons(&cleaned) {
            let trimmed = stmt.trim();
            if trimmed.is_empty() {
                continue;
            }

            if let Some(rest) = strip_keyword(trimmed, "package") {
                let pkg = rest.split_whitespace().next().unwrap_or("").trim();
                if !pkg.is_empty()
                    && !pkg.contains('=')
                    && !pkg.starts_with('"')
                    && !pkg.starts_with('\'')
                    && package_name.is_none()
                {
                    package_name = Some(pkg.to_string());
                    package_line = Some(line_no);
                }
                continue;
            }

            if let Some(rest) = strip_keyword(trimmed, "import") {
                let mut r = rest.trim_start();
                if let Some(after) = strip_keyword(r, "public").or_else(|| strip_keyword(r, "weak"))
                {
                    r = after.trim_start();
                }
                if let Some(imp) = extract_quoted_string(r) {
                    let clean = imp.trim().to_string();
                    if !clean.is_empty() && seen_imports.insert(clean.clone()) {
                        imports.push((clean, line_no));
                    }
                }
            }
        }
    }

    ProtoManifest {
        package_name,
        package_line,
        imports,
    }
}

fn strip_c_comments(line: &str, in_block: &mut bool) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0usize;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    while i < bytes.len() {
        if *in_block {
            if bytes[i..].starts_with(b"*/") {
                *in_block = false;
                out.push(' ');
                i += 2;
                continue;
            }
            let ch = line[i..].chars().next().unwrap_or('\0');
            i += ch.len_utf8();
            continue;
        }

        if in_double {
            let ch = line[i..].chars().next().unwrap_or('\0');
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        if in_single {
            let ch = line[i..].chars().next().unwrap_or('\0');
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                in_single = false;
            }
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        if bytes[i..].starts_with(b"//") {
            break;
        }
        if bytes[i..].starts_with(b"/*") {
            *in_block = true;
            out.push(' ');
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            in_double = true;
            out.push('"');
            i += 1;
            continue;
        }
        if bytes[i] == b'\'' {
            in_single = true;
            out.push('\'');
            i += 1;
            continue;
        }

        let ch = line[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn split_unquoted_semicolons(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    while i < bytes.len() {
        if in_double {
            if escaped {
                escaped = false;
            } else if bytes[i] == b'\\' {
                escaped = true;
            } else if bytes[i] == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_single {
            if escaped {
                escaped = false;
            } else if bytes[i] == b'\\' {
                escaped = true;
            } else if bytes[i] == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' => in_double = true,
            b'\'' => in_single = true,
            b';' => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

fn extract_quoted_string(s: &str) -> Option<String> {
    let trimmed = s.trim_start();
    let quote = trimmed.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for ch in trimmed[1..].chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

fn strip_keyword<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let rest = s.strip_prefix(kw)?;
    let first = rest.chars().next()?;
    if first.is_whitespace() {
        Some(rest.trim_start())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn normalizes_package_keys_per_ecosystem() {
        assert_eq!(
            normalize_pkg_key("cargo", "  Lattice-Core "),
            "lattice_core"
        );
        assert_eq!(normalize_pkg_key("dart", "  MFE_Core "), "mfe_core");
        assert_eq!(
            normalize_pkg_key("go", " \"github.com/Org/Repo/go\" "),
            "github.com/Org/Repo/go"
        );
        assert_eq!(normalize_pkg_key("proto", " 'Acme.V1' "), "Acme.V1");
        assert_eq!(normalize_pkg_key("npm", " @Scope/Pkg "), "@scope/pkg");
    }

    #[test]
    fn parses_cargo_toml_with_comments_subsections_and_tables() {
        let toml = r#"
[package]
name = "my-app" # inline comment
description = """
[dependencies]
not-a-dep = "1.0"
"""
version = "0.1.0"

[[bin]]
name = "my-bin"
path = "src/main.rs"

[workspace.package]
name = "ignored-workspace-pkg"

[features]
default = ["serde"]

[dependencies]
lattice-core.workspace = true # comment after workspace flag
"hash-tag" = { path = "../hash#tag", features = [
    "a",
    "b",
] }
tokio = "1.40"

[dependencies.serde]
version = "1.0"
features = ["derive"]

[dev-dependencies]
tempfile = "3.15"

[build-dependencies.cc]
version = "1.0"

[workspace.dependencies]
anyhow = "1.0"
"#;

        let parsed = parse_cargo_toml(toml).unwrap();
        assert_eq!(parsed.package_name, "my-app");
        assert_eq!(parsed.package_line, 3);
        assert_eq!(
            parsed.dependencies,
            vec![
                ("lattice-core".to_string(), 21),
                ("hash-tag".to_string(), 22),
                ("tokio".to_string(), 26),
                ("serde".to_string(), 28),
                ("tempfile".to_string(), 33),
                ("cc".to_string(), 35),
                ("anyhow".to_string(), 39),
            ]
        );

        let virtual_ws =
            "[workspace]\nmembers = [\"crates/a\"]\n[workspace.dependencies]\nanyhow = \"1.0\"\n";
        assert!(parse_cargo_toml(virtual_ws).is_none());

        let empty_name = "[package]\nname = \"   \"\n";
        assert!(parse_cargo_toml(empty_name).is_none());
    }

    #[test]
    fn parses_pubspec_yaml_indentation_and_ignores_nested_keys() {
        let yaml = r#"
# Top comment
name: mfe_shell
description: "Shell #1: demo"

environment:
  sdk: ">=3.0.0 <4.0.0"

dependencies:
  # indented comment
  flutter:
    sdk: flutter
  mfe_core: ^1.0.0 # inline comment
  acme_api:
    path: ../acme_api
  ui_kit:
    git:
      url: https://github.com/org/repo.git
      ref: main

dev_dependencies:
  flutter_test:
    sdk: flutter
  test: ^1.24.0

dependency_overrides:
  ignored_override: ^0.1.0
"#;

        let parsed = parse_pubspec_yaml(yaml).unwrap();
        assert_eq!(parsed.package_name, "mfe_shell");
        assert_eq!(parsed.package_line, 3);
        assert_eq!(
            parsed.dependencies,
            vec![
                ("flutter".to_string(), 11),
                ("mfe_core".to_string(), 13),
                ("acme_api".to_string(), 14),
                ("ui_kit".to_string(), 16),
                ("flutter_test".to_string(), 22),
                ("test".to_string(), 24),
            ]
        );

        assert!(parse_pubspec_yaml("dependencies:\n  test: ^1.0.0\n").is_none());
        assert!(parse_pubspec_yaml("name: \"\"\n").is_none());
    }

    #[test]
    fn parses_go_mod_single_and_block_requires() {
        let gomod = r#"
// header comment
module github.com/example/acme/go // inline

go 1.23

require (
	github.com/connectrpc/connect v1.16.0 // indirect
	"github.com/example/quoted" v0.2.0
)

require github.com/single/pkg v1.0.0 // comment
require(github.com/tight/paren v0.1.0)

replace (
	github.com/ignored/replace => ../local
)
"#;

        let parsed = parse_go_mod(gomod).unwrap();
        assert_eq!(parsed.module_path, "github.com/example/acme/go");
        assert_eq!(parsed.module_line, 3);
        assert_eq!(
            parsed.dependencies,
            vec![
                ("github.com/connectrpc/connect".to_string(), 8),
                ("github.com/example/quoted".to_string(), 9),
                ("github.com/single/pkg".to_string(), 12),
                ("github.com/tight/paren".to_string(), 13),
            ]
        );

        assert!(parse_go_mod("go 1.23\nrequire foo v1.0.0\n").is_none());
    }

    #[test]
    fn parses_proto_manifest_with_and_without_package() {
        let with_pkg = r#"
syntax = "proto3";
/* block comment
package ignored.pkg;
import "ignored.proto";
*/
package acme.v1; // trailing comment
option go_package = "github.com/org/repo/gen/v1;v1";

import "google/protobuf/timestamp.proto";
import public "acme/v1/common.proto";
import weak 'acme/v1/legacy.proto';
"#;

        let parsed = parse_proto_manifest(with_pkg);
        assert_eq!(parsed.package_name.as_deref(), Some("acme.v1"));
        assert_eq!(parsed.package_line, Some(7));
        assert_eq!(
            parsed.imports,
            vec![
                ("google/protobuf/timestamp.proto".to_string(), 10),
                ("acme/v1/common.proto".to_string(), 11),
                ("acme/v1/legacy.proto".to_string(), 12),
            ]
        );

        let without_pkg = "syntax = \"proto3\";\nimport \"other.proto\";\n";
        let no_pkg = parse_proto_manifest(without_pkg);
        assert_eq!(no_pkg.package_name, None);
        assert_eq!(no_pkg.package_line, None);
        assert_eq!(no_pkg.imports, vec![("other.proto".to_string(), 2)]);
    }

    #[test]
    fn corpus_extractor_walks_manifests_validates_provenance_and_is_deterministic() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        // Virtual workspace at root (should be skipped) + gitignore + ignored dirs.
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::create_dir_all(root.join("vendor/pkg")).unwrap();
        fs::create_dir_all(root.join("ignored_dir")).unwrap();
        fs::write(root.join(".gitignore"), "ignored_dir/\n").unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\n",
        )
        .unwrap();
        fs::write(
            root.join(".git/Cargo.toml"),
            "[package]\nname = \"git-ignored\"\n",
        )
        .unwrap();
        fs::write(
            root.join("target/Cargo.toml"),
            "[package]\nname = \"target-ignored\"\n",
        )
        .unwrap();
        fs::write(
            root.join("vendor/pkg/go.mod"),
            "module example.com/vendor/ignored\n",
        )
        .unwrap();
        fs::write(
            root.join("ignored_dir/Cargo.toml"),
            "[package]\nname = \"gitignore-ignored\"\n",
        )
        .unwrap();

        fs::create_dir_all(root.join("crates/core")).unwrap();
        fs::write(
            root.join("crates/core/Cargo.toml"),
            "[package]\nname = \"demo-core\"\n\n[dependencies]\nanyhow = \"1.0\"\n",
        )
        .unwrap();

        fs::create_dir_all(root.join("apps/ui")).unwrap();
        fs::write(
            root.join("apps/ui/pubspec.yaml"),
            "name: ui_app\ndependencies:\n  mfe_core: ^1.0.0\n",
        )
        .unwrap();

        fs::create_dir_all(root.join("services/api")).unwrap();
        fs::write(
            root.join("services/api/go.mod"),
            "module example.com/services/api\n\nrequire (\n\texample.com/shared/go v0.1.0\n)\n",
        )
        .unwrap();

        fs::create_dir_all(root.join("proto/v1")).unwrap();
        fs::write(
            root.join("proto/v1/service.proto"),
            "syntax = \"proto3\";\npackage demo.v1;\nimport \"./types.proto\";\n",
        )
        .unwrap();
        fs::write(
            root.join("proto/v1/nopkg.proto"),
            "syntax = \"proto3\";\nimport \"other.proto\";\n",
        )
        .unwrap();

        let ext = ManifestCorpusExtractor;
        let desc = ext.descriptor();
        assert_eq!(desc.id, "extractor.corpus.manifests");
        assert_eq!(desc.kind, ServiceKind::CorpusExtractor);
        assert_eq!(desc.priority, 40);

        let run1 = ext.extract_corpus(root, &[]).unwrap();
        let run2 = ext.extract_corpus(root, &[]).unwrap();
        assert_eq!(format!("{run1:?}"), format!("{run2:?}"));

        let paths: Vec<&str> = run1.iter().map(|e| e.source_file.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "apps/ui/pubspec.yaml",
                "crates/core/Cargo.toml",
                "proto/v1/nopkg.proto",
                "proto/v1/service.proto",
                "services/api/go.mod",
            ]
        );

        for fe in &run1 {
            assert!(!fe.content_hash.is_empty());
            for edge in &fe.edges {
                validate_provenance(edge).unwrap();
            }
        }

        let cargo = &run1[1];
        let pkg = cargo
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Module)
            .unwrap();
        assert_eq!(pkg.label, "demo-core");
        assert_eq!(pkg.meta["package_ecosystem"], "cargo");
        assert_eq!(pkg.meta["package_name"], "demo-core");
        assert_eq!(pkg.meta["package_name_norm"], "demo_core");
        assert_eq!(pkg.meta["package_root"], "crates/core");
        assert_eq!(pkg.meta["manifest_path"], "crates/core/Cargo.toml");
        assert_eq!(cargo.pending_refs[0].target_name, "manifest:cargo:anyhow");

        let proto_svc = &run1[3];
        assert_eq!(
            proto_svc.pending_refs[0].target_name,
            "manifest:proto:proto/v1/types.proto"
        );

        let proto_nopkg = &run1[2];
        assert_eq!(proto_nopkg.nodes.len(), 1);
        assert_eq!(proto_nopkg.nodes[0].id, "file:proto/v1/nopkg.proto");
        assert_eq!(
            proto_nopkg.pending_refs[0].from_id,
            "file:proto/v1/nopkg.proto"
        );
        assert_eq!(
            proto_nopkg.pending_refs[0].target_name,
            "manifest:proto:other.proto"
        );
    }

    #[cfg(unix)]
    #[test]
    fn manifest_extractor_skips_symlinked_manifests() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let root = dir.path().join("repo");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();

        fs::write(
            outside.join("Cargo.toml"),
            "[package]\nname = \"leaked-crate\"\n",
        )
        .unwrap();
        fs::write(outside.join("pubspec.yaml"), "name: leaked_dart\n").unwrap();
        fs::write(outside.join("go.mod"), "module example.com/leaked\n").unwrap();
        fs::write(outside.join("secret.proto"), "package leaked.v1;\n").unwrap();

        symlink(outside.join("Cargo.toml"), root.join("Cargo.toml")).unwrap();
        symlink(outside.join("pubspec.yaml"), root.join("pubspec.yaml")).unwrap();
        symlink(outside.join("go.mod"), root.join("go.mod")).unwrap();
        symlink(outside.join("secret.proto"), root.join("secret.proto")).unwrap();

        let extracted = ManifestCorpusExtractor.extract_corpus(&root, &[]).unwrap();
        assert!(extracted.is_empty());
    }
}
