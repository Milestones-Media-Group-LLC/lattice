//! Pure-Rust SCIP (`index.scip`) corpus extractor.
//!
//! Decodes the official `scip.proto` binary wire format with a minimal, panic-free protobuf
//! reader (zero extra dependencies) and enriches AST extractions with precise SCIP symbol
//! identities (`Node.meta["scip_symbol"]`), relationship edges, and SCIP-symbol pending refs
//! that `lattice-graph`'s `ScipRefResolver` resolves exactly.

use anyhow::{anyhow, bail, Context, Result};
use lattice_core::{
    file_node_id, normalize_rel, safe_io, sha256_hex, symbol_node_id, Confidence, CorpusExtractor,
    Edge, EdgeKind, FileExtraction, Node, NodeKind, PendingRef, ServiceDescriptor, ServiceKind,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use super::file_stem_or_name;

/// `SymbolRole.Definition` bit.
pub const SCIP_ROLE_DEFINITION: i32 = 0x1;
/// `SymbolRole.Import` bit.
pub const SCIP_ROLE_IMPORT: i32 = 0x2;
/// `SymbolRole.WriteAccess` bit.
pub const SCIP_ROLE_WRITE_ACCESS: i32 = 0x4;
/// `SymbolRole.ReadAccess` bit.
pub const SCIP_ROLE_READ_ACCESS: i32 = 0x8;

// ---------------------------------------------------------------------------------------------
// Decoded SCIP model (subset of the official scip.proto)
// ---------------------------------------------------------------------------------------------

/// `scip.Index` (only `documents = 2` is retained).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScipIndex {
    pub documents: Vec<ScipDocument>,
}

/// `scip.Document`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScipDocument {
    pub relative_path: String,
    pub occurrences: Vec<ScipOccurrence>,
    pub symbols: Vec<ScipSymbolInformation>,
    pub language: String,
}

/// `scip.SymbolInformation`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScipSymbolInformation {
    pub symbol: String,
    pub documentation: Vec<String>,
    pub relationships: Vec<ScipRelationship>,
    pub kind: i32,
    pub display_name: String,
    pub enclosing_symbol: String,
}

/// `scip.Relationship`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScipRelationship {
    pub symbol: String,
    pub is_reference: bool,
    pub is_implementation: bool,
    pub is_type_definition: bool,
    pub is_definition: bool,
}

/// `scip.Occurrence`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScipOccurrence {
    /// `[startLine, startChar, endLine, endChar]` or `[startLine, startChar, endChar]` (0-based).
    pub range: Vec<i32>,
    pub symbol: String,
    pub symbol_roles: i32,
}

impl ScipOccurrence {
    /// 1-indexed start line, or `None` when the range is empty/negative.
    pub fn line(&self) -> Option<usize> {
        let start = *self.range.first()?;
        usize::try_from(start).ok().map(|l| l + 1)
    }

    fn column(&self) -> usize {
        self.range
            .get(1)
            .and_then(|c| usize::try_from(*c).ok())
            .unwrap_or(0)
    }

    pub fn is_definition(&self) -> bool {
        self.symbol_roles & SCIP_ROLE_DEFINITION != 0
    }

    pub fn is_import(&self) -> bool {
        self.symbol_roles & SCIP_ROLE_IMPORT != 0
    }
}

// ---------------------------------------------------------------------------------------------
// Minimal protobuf wire decoder
// ---------------------------------------------------------------------------------------------

const WIRE_VARINT: u8 = 0;
const WIRE_FIXED64: u8 = 1;
const WIRE_LEN: u8 = 2;
const WIRE_FIXED32: u8 = 5;

struct WireReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> WireReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.buf.len()
    }

    fn varint(&mut self) -> Result<u64> {
        let mut out: u64 = 0;
        for i in 0..10u32 {
            let Some(&b) = self.buf.get(self.pos) else {
                bail!("truncated varint at byte {}", self.pos);
            };
            self.pos += 1;
            if i == 9 && b > 0x01 {
                bail!("varint overflow at byte {}", self.pos - 1);
            }
            out |= u64::from(b & 0x7f) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(out);
            }
        }
        bail!("varint longer than 10 bytes at byte {}", self.pos)
    }

    fn key(&mut self) -> Result<(u32, u8)> {
        let raw = self.varint()?;
        let field = u32::try_from(raw >> 3).map_err(|_| anyhow!("field number overflow"))?;
        if field == 0 {
            bail!("invalid protobuf field number 0 at byte {}", self.pos);
        }
        Ok((field, (raw & 0x7) as u8))
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.buf.len())
            .ok_or_else(|| {
                anyhow!(
                    "truncated field: need {n} bytes at byte {} of {}",
                    self.pos,
                    self.buf.len()
                )
            })?;
        let out = &self.buf[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    fn len_delimited(&mut self) -> Result<&'a [u8]> {
        let len = self.varint()?;
        let len = usize::try_from(len).map_err(|_| anyhow!("length overflow"))?;
        self.take(len)
    }

    fn skip(&mut self, wire: u8) -> Result<()> {
        match wire {
            WIRE_VARINT => self.varint().map(|_| ()),
            WIRE_FIXED64 => self.take(8).map(|_| ()),
            WIRE_LEN => self.len_delimited().map(|_| ()),
            WIRE_FIXED32 => self.take(4).map(|_| ()),
            other => bail!(
                "unsupported protobuf wire type {other} at byte {}",
                self.pos
            ),
        }
    }
}

fn expect_wire(field: u32, wire: u8, expected: u8, msg: &str) -> Result<()> {
    if wire != expected {
        bail!("{msg} field {field}: wire type {wire}, expected {expected}");
    }
    Ok(())
}

fn read_string(r: &mut WireReader<'_>, field: u32, wire: u8, msg: &str) -> Result<String> {
    expect_wire(field, wire, WIRE_LEN, msg)?;
    let bytes = r.len_delimited()?;
    String::from_utf8(bytes.to_vec()).with_context(|| format!("{msg} field {field}: invalid UTF-8"))
}

fn read_bool(r: &mut WireReader<'_>, field: u32, wire: u8, msg: &str) -> Result<bool> {
    expect_wire(field, wire, WIRE_VARINT, msg)?;
    Ok(r.varint()? != 0)
}

fn read_int32(r: &mut WireReader<'_>, field: u32, wire: u8, msg: &str) -> Result<i32> {
    expect_wire(field, wire, WIRE_VARINT, msg)?;
    // int32 values are sign-extended to 64 bits on the wire; truncation is the proto semantics.
    Ok(r.varint()? as i64 as i32)
}

/// Decode a binary `scip.Index` protobuf payload. Never panics; corrupt/truncated input errors.
pub fn decode_scip_index(bytes: &[u8]) -> Result<ScipIndex> {
    let mut r = WireReader::new(bytes);
    let mut index = ScipIndex::default();
    while !r.is_eof() {
        let (field, wire) = r.key()?;
        match field {
            2 => {
                expect_wire(field, wire, WIRE_LEN, "Index")?;
                index.documents.push(decode_document(r.len_delimited()?)?);
            }
            _ => r.skip(wire)?,
        }
    }
    Ok(index)
}

fn decode_document(bytes: &[u8]) -> Result<ScipDocument> {
    let mut r = WireReader::new(bytes);
    let mut doc = ScipDocument::default();
    while !r.is_eof() {
        let (field, wire) = r.key()?;
        match field {
            1 => doc.relative_path = read_string(&mut r, field, wire, "Document")?,
            2 => {
                expect_wire(field, wire, WIRE_LEN, "Document")?;
                doc.occurrences.push(decode_occurrence(r.len_delimited()?)?);
            }
            3 => {
                expect_wire(field, wire, WIRE_LEN, "Document")?;
                doc.symbols.push(decode_symbol_info(r.len_delimited()?)?);
            }
            4 => doc.language = read_string(&mut r, field, wire, "Document")?,
            _ => r.skip(wire)?,
        }
    }
    Ok(doc)
}

fn decode_symbol_info(bytes: &[u8]) -> Result<ScipSymbolInformation> {
    let mut r = WireReader::new(bytes);
    let mut info = ScipSymbolInformation::default();
    while !r.is_eof() {
        let (field, wire) = r.key()?;
        match field {
            1 => info.symbol = read_string(&mut r, field, wire, "SymbolInformation")?,
            3 => info
                .documentation
                .push(read_string(&mut r, field, wire, "SymbolInformation")?),
            4 => {
                expect_wire(field, wire, WIRE_LEN, "SymbolInformation")?;
                info.relationships
                    .push(decode_relationship(r.len_delimited()?)?);
            }
            5 => info.kind = read_int32(&mut r, field, wire, "SymbolInformation")?,
            6 => info.display_name = read_string(&mut r, field, wire, "SymbolInformation")?,
            8 => info.enclosing_symbol = read_string(&mut r, field, wire, "SymbolInformation")?,
            _ => r.skip(wire)?,
        }
    }
    Ok(info)
}

fn decode_relationship(bytes: &[u8]) -> Result<ScipRelationship> {
    let mut r = WireReader::new(bytes);
    let mut rel = ScipRelationship::default();
    while !r.is_eof() {
        let (field, wire) = r.key()?;
        match field {
            1 => rel.symbol = read_string(&mut r, field, wire, "Relationship")?,
            2 => rel.is_reference = read_bool(&mut r, field, wire, "Relationship")?,
            3 => rel.is_implementation = read_bool(&mut r, field, wire, "Relationship")?,
            4 => rel.is_type_definition = read_bool(&mut r, field, wire, "Relationship")?,
            5 => rel.is_definition = read_bool(&mut r, field, wire, "Relationship")?,
            _ => r.skip(wire)?,
        }
    }
    Ok(rel)
}

fn decode_occurrence(bytes: &[u8]) -> Result<ScipOccurrence> {
    let mut r = WireReader::new(bytes);
    let mut occ = ScipOccurrence::default();
    while !r.is_eof() {
        let (field, wire) = r.key()?;
        match field {
            1 => match wire {
                WIRE_LEN => {
                    let mut packed = WireReader::new(r.len_delimited()?);
                    while !packed.is_eof() {
                        occ.range.push(packed.varint()? as i64 as i32);
                    }
                }
                WIRE_VARINT => occ.range.push(r.varint()? as i64 as i32),
                other => bail!("Occurrence field 1: unexpected wire type {other}"),
            },
            2 => occ.symbol = read_string(&mut r, field, wire, "Occurrence")?,
            3 => occ.symbol_roles = read_int32(&mut r, field, wire, "Occurrence")?,
            _ => r.skip(wire)?,
        }
    }
    Ok(occ)
}

// ---------------------------------------------------------------------------------------------
// SCIP symbol descriptor parsing
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DescKind {
    Namespace,
    Type,
    Term,
    Method,
    Meta,
    Macro,
    TypeParameter,
    Parameter,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Descriptor {
    name: String,
    kind: DescKind,
}

fn is_local_symbol(symbol: &str) -> bool {
    symbol.starts_with("local ")
}

/// Return the descriptor suffix of a global SCIP symbol (after scheme + 3 package tokens).
fn descriptor_part(symbol: &str) -> Option<&str> {
    let bytes = symbol.as_bytes();
    let mut i = 0usize;
    let mut tokens = 0usize;
    while tokens < 4 {
        let rel = bytes.get(i..)?.iter().position(|&b| b == b' ')?;
        let sp = i + rel;
        if bytes.get(sp + 1) == Some(&b' ') {
            // Escaped space inside a token.
            i = sp + 2;
            continue;
        }
        tokens += 1;
        i = sp + 1;
    }
    symbol.get(i..).filter(|s| !s.is_empty())
}

fn parse_descriptors(symbol: &str) -> Option<Vec<Descriptor>> {
    let part = descriptor_part(symbol)?;
    let chars: Vec<char> = part.chars().collect();
    let mut i = 0usize;
    let mut out = Vec::new();

    let read_until = |i: &mut usize, close: char| -> Option<String> {
        let mut s = String::new();
        while *i < chars.len() {
            let c = chars[*i];
            *i += 1;
            if c == close {
                return Some(s);
            }
            s.push(c);
        }
        None
    };

    while i < chars.len() {
        match chars[i] {
            '[' => {
                i += 1;
                let name = read_until(&mut i, ']')?;
                out.push(Descriptor {
                    name,
                    kind: DescKind::TypeParameter,
                });
                continue;
            }
            '(' => {
                i += 1;
                let name = read_until(&mut i, ')')?;
                out.push(Descriptor {
                    name,
                    kind: DescKind::Parameter,
                });
                continue;
            }
            _ => {}
        }

        let mut name = String::new();
        if chars[i] == '`' {
            i += 1;
            loop {
                let c = *chars.get(i)?;
                i += 1;
                if c == '`' {
                    if chars.get(i) == Some(&'`') {
                        name.push('`');
                        i += 1;
                        continue;
                    }
                    break;
                }
                name.push(c);
            }
        } else {
            while let Some(&c) = chars.get(i) {
                if c.is_alphanumeric() || matches!(c, '_' | '+' | '-' | '$') {
                    name.push(c);
                    i += 1;
                } else {
                    break;
                }
            }
        }

        let suffix = *chars.get(i)?;
        i += 1;
        let kind = match suffix {
            '/' => DescKind::Namespace,
            '#' => DescKind::Type,
            '.' => DescKind::Term,
            ':' => DescKind::Meta,
            '!' => DescKind::Macro,
            '(' => {
                let _disambiguator = read_until(&mut i, ')')?;
                if chars.get(i) != Some(&'.') {
                    return None;
                }
                i += 1;
                DescKind::Method
            }
            _ => return None,
        };
        out.push(Descriptor { name, kind });
    }

    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Map `SymbolInformation.Kind` (scip.proto enum) to a `NodeKind`, best-effort.
fn node_kind_from_scip_kind(kind: i32) -> Option<NodeKind> {
    Some(match kind {
        7 | 75 => NodeKind::Class,
        11 => NodeKind::Enum,
        17 => NodeKind::Function,
        21 | 42 => NodeKind::Interface,
        9 | 18 | 26 | 45 | 66..=71 | 74 | 76 | 80 => NodeKind::Method,
        28 => NodeKind::Message,
        29 | 30 | 35 | 36 => NodeKind::Module,
        49 => NodeKind::Struct,
        53 | 56 => NodeKind::Trait,
        _ => return None,
    })
}

fn node_kind_from_descriptors(descs: &[Descriptor]) -> Option<NodeKind> {
    let last = descs.last()?;
    let parent_is_type = descs.len() >= 2 && descs[descs.len() - 2].kind == DescKind::Type;
    match last.kind {
        DescKind::Type => Some(NodeKind::Class),
        DescKind::Namespace => Some(NodeKind::Module),
        DescKind::Method if parent_is_type => Some(NodeKind::Method),
        DescKind::Method => Some(NodeKind::Function),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Corpus extractor
// ---------------------------------------------------------------------------------------------

/// Corpus-level extractor that decodes SCIP indexes and enriches AST extractions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScipCorpusExtractor {
    /// Index paths, resolved relative to the corpus root (absolute paths are used verbatim).
    pub paths: Vec<PathBuf>,
}

impl Default for ScipCorpusExtractor {
    fn default() -> Self {
        Self {
            paths: vec![
                PathBuf::from("index.scip"),
                PathBuf::from(".lattice").join("index.scip"),
            ],
        }
    }
}

impl ScipCorpusExtractor {
    pub const ID: &'static str = "extractor.corpus.scip";
    pub const VERSION: &'static str = "0.1.0";

    pub fn with_paths(paths: Vec<PathBuf>) -> Self {
        Self { paths }
    }
}

impl CorpusExtractor for ScipCorpusExtractor {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            id: Self::ID.to_string(),
            kind: ServiceKind::CorpusExtractor,
            version: Self::VERSION.to_string(),
            contract_req: "^1.0".to_string(),
            priority: 50,
            capabilities: vec!["scip".to_string()],
        }
    }

    fn extract_corpus(&self, root: &Path, files: &[FileExtraction]) -> Result<Vec<FileExtraction>> {
        let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let mut documents: Vec<ScipDocument> = Vec::new();
        for configured in &self.paths {
            let rel: &Path = if configured.is_absolute() {
                match configured
                    .strip_prefix(root)
                    .or_else(|_| configured.strip_prefix(&canonical_root))
                {
                    Ok(r) => r,
                    Err(_) => continue,
                }
            } else {
                configured.as_path()
            };
            let display_path = root.join(rel);
            let Some(bytes) = safe_io::read_confined_file(&canonical_root, rel, None)
                .with_context(|| format!("failed to read SCIP index {}", display_path.display()))?
            else {
                continue;
            };
            let index = decode_scip_index(&bytes).with_context(|| {
                format!("failed to decode SCIP index {}", display_path.display())
            })?;
            documents.extend(index.documents);
        }
        if documents.is_empty() {
            return Ok(Vec::new());
        }
        Ok(build_extractions(&canonical_root, files, &documents))
    }
}

/// Planned definition node for one SCIP symbol in one document.
struct DefPlan {
    node: Node,
    reused: bool,
    column: usize,
}

fn safe_rel_path(raw: &str) -> Option<String> {
    let norm = normalize_rel(raw.trim());
    if norm.is_empty() {
        return None;
    }
    let p = Path::new(&norm);
    if p.components()
        .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    Some(norm)
}

fn build_extractions(
    root: &Path,
    base: &[FileExtraction],
    documents: &[ScipDocument],
) -> Vec<FileExtraction> {
    let base_by_file: BTreeMap<&str, &FileExtraction> =
        base.iter().map(|f| (f.source_file.as_str(), f)).collect();

    // Group documents by normalized path (sharded indexes may repeat a path), deterministic.
    let mut docs_by_path: BTreeMap<String, Vec<&ScipDocument>> = BTreeMap::new();
    for doc in documents {
        if let Some(norm) = safe_rel_path(&doc.relative_path) {
            docs_by_path.entry(norm).or_default().push(doc);
        }
    }

    // Pass 1: plan definition nodes for every file; build the global symbol -> node id map.
    let mut defs_by_path: BTreeMap<String, Vec<DefPlan>> = BTreeMap::new();
    let mut symbol_to_id: BTreeMap<String, String> = BTreeMap::new();
    let mut language_by_path: BTreeMap<String, String> = BTreeMap::new();

    for (norm, docs) in &docs_by_path {
        let base_file = base_by_file.get(norm.as_str()).copied();
        let language = base_file
            .map(|f| f.language.clone())
            .filter(|l| !l.trim().is_empty())
            .or_else(|| {
                docs.iter()
                    .map(|d| d.language.trim().to_ascii_lowercase())
                    .find(|l| !l.is_empty())
            })
            .unwrap_or_else(|| "scip".to_string());
        language_by_path.insert(norm.clone(), language.clone());

        let mut infos: BTreeMap<&str, &ScipSymbolInformation> = BTreeMap::new();
        for doc in docs {
            for info in &doc.symbols {
                infos.entry(info.symbol.as_str()).or_insert(info);
            }
        }

        let mut plans: Vec<DefPlan> = Vec::new();
        let mut seen_symbols: BTreeSet<&str> = BTreeSet::new();
        for doc in docs {
            for occ in &doc.occurrences {
                if !occ.is_definition() || occ.symbol.is_empty() || is_local_symbol(&occ.symbol) {
                    continue;
                }
                let Some(line) = occ.line() else { continue };
                if !seen_symbols.insert(occ.symbol.as_str()) {
                    continue;
                }
                let info = infos.get(occ.symbol.as_str()).copied();
                let Some(plan) = plan_definition(norm, &language, line, occ, info, base_file)
                else {
                    continue;
                };
                symbol_to_id
                    .entry(occ.symbol.clone())
                    .or_insert_with(|| plan.node.id.clone());
                plans.push(plan);
            }
        }
        plans.sort_by(|a, b| {
            (a.node.line, a.column, &a.node.id).cmp(&(b.node.line, b.column, &b.node.id))
        });
        defs_by_path.insert(norm.clone(), plans);
    }

    // Pass 2: emit nodes, edges, and pending refs per file.
    let mut out = Vec::with_capacity(docs_by_path.len());
    for (norm, docs) in &docs_by_path {
        let base_file = base_by_file.get(norm.as_str()).copied();
        let language = language_by_path
            .get(norm)
            .cloned()
            .unwrap_or_else(|| "scip".to_string());
        let plans = defs_by_path.remove(norm).unwrap_or_default();
        let file_id = file_node_id(norm);

        let mut nodes: BTreeMap<String, Node> = BTreeMap::new();
        let mut edges: Vec<Edge> = Vec::new();
        let mut pending: BTreeSet<(usize, String, String, EdgeKind)> = BTreeSet::new();

        nodes.insert(
            file_id.clone(),
            Node {
                id: file_id.clone(),
                label: file_stem_or_name(norm),
                kind: NodeKind::File,
                language: language.clone(),
                source_file: norm.clone(),
                line: 1,
                end_line: None,
                community: None,
                signature: None,
                meta: BTreeMap::new(),
            },
        );

        let symbol_of: BTreeMap<&str, &str> = plans
            .iter()
            .filter_map(|p| {
                p.node
                    .meta
                    .get("scip_symbol")
                    .and_then(|v| v.as_str())
                    .map(|s| (p.node.id.as_str(), s))
            })
            .collect();

        for plan in &plans {
            if !plan.reused {
                edges.push(extracted_edge(
                    &file_id,
                    &plan.node.id,
                    EdgeKind::Contains,
                    norm,
                    plan.node.line,
                ));
            }
            nodes
                .entry(plan.node.id.clone())
                .or_insert_with(|| plan.node.clone());
        }

        // Relationship edges from SymbolInformation of symbols defined in this file.
        let mut seen_infos: BTreeSet<&str> = BTreeSet::new();
        for doc in docs {
            for info in &doc.symbols {
                if !seen_infos.insert(info.symbol.as_str()) {
                    continue;
                }
                let Some(plan) = plans
                    .iter()
                    .find(|p| symbol_of.get(p.node.id.as_str()) == Some(&info.symbol.as_str()))
                else {
                    continue;
                };
                for rel in &info.relationships {
                    if rel.symbol.is_empty() || is_local_symbol(&rel.symbol) {
                        continue;
                    }
                    let relation = if rel.is_implementation {
                        EdgeKind::Implements
                    } else if rel.is_reference {
                        EdgeKind::References
                    } else {
                        continue;
                    };
                    match symbol_to_id.get(&rel.symbol) {
                        Some(target) if *target == plan.node.id => {}
                        Some(target) => edges.push(extracted_edge(
                            &plan.node.id,
                            target,
                            relation,
                            norm,
                            plan.node.line,
                        )),
                        None => {
                            pending.insert((
                                plan.node.line,
                                plan.node.id.clone(),
                                rel.symbol.clone(),
                                relation,
                            ));
                        }
                    }
                }
            }
        }

        // Non-definition occurrences -> SCIP-symbol pending refs from the enclosing definition.
        for doc in docs {
            for occ in &doc.occurrences {
                if occ.is_definition() || occ.symbol.is_empty() || is_local_symbol(&occ.symbol) {
                    continue;
                }
                let Some(line) = occ.line() else { continue };
                let col = occ.column();
                let from = plans
                    .iter()
                    .rev()
                    .find(|p| (p.node.line, p.column) <= (line, col))
                    .map(|p| p.node.id.clone())
                    .unwrap_or_else(|| file_id.clone());
                if symbol_of.get(from.as_str()) == Some(&occ.symbol.as_str()) {
                    continue;
                }
                let relation = if occ.is_import() {
                    EdgeKind::Imports
                } else if occ.symbol.ends_with(").") {
                    EdgeKind::Calls
                } else {
                    EdgeKind::References
                };
                pending.insert((line, from, occ.symbol.clone(), relation));
            }
        }

        edges.sort_by(|a, b| {
            a.line
                .cmp(&b.line)
                .then_with(|| a.source.cmp(&b.source))
                .then_with(|| a.target.cmp(&b.target))
                .then_with(|| a.relation.cmp(&b.relation))
        });
        edges.dedup();

        let mut node_vec: Vec<Node> = nodes.into_values().collect();
        node_vec.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.id.cmp(&b.id)));

        let content_hash = base_file
            .map(|f| f.content_hash.clone())
            .filter(|h| !h.is_empty())
            .or_else(|| {
                safe_io::read_confined_file(root, Path::new(norm), None)
                    .ok()
                    .flatten()
                    .map(|b| sha256_hex(&b))
            })
            .unwrap_or_default();

        out.push(FileExtraction {
            source_file: norm.clone(),
            language,
            content_hash,
            extractor_id: ScipCorpusExtractor::ID.to_string(),
            extractor_version: ScipCorpusExtractor::VERSION.to_string(),
            nodes: node_vec,
            edges,
            pending_refs: pending
                .into_iter()
                .map(|(line, from_id, target_name, relation)| PendingRef {
                    from_id,
                    target_name,
                    relation,
                    source_file: norm.clone(),
                    line,
                })
                .collect(),
        });
    }
    out
}

fn plan_definition(
    norm: &str,
    language: &str,
    line: usize,
    occ: &ScipOccurrence,
    info: Option<&ScipSymbolInformation>,
    base_file: Option<&FileExtraction>,
) -> Option<DefPlan> {
    let descs = parse_descriptors(&occ.symbol).unwrap_or_default();
    let display = info
        .map(|i| i.display_name.trim().to_string())
        .filter(|s| !s.is_empty());
    let name = descs
        .iter()
        .rev()
        .find(|d| !d.name.is_empty())
        .map(|d| d.name.clone())
        .or_else(|| display.clone())?;
    let label = display.unwrap_or_else(|| name.clone());

    let kind = info
        .and_then(|i| node_kind_from_scip_kind(i.kind))
        .or_else(|| node_kind_from_descriptors(&descs))?;

    let mut meta = BTreeMap::new();
    meta.insert(
        "scip_symbol".to_string(),
        serde_json::Value::String(occ.symbol.clone()),
    );

    // Reuse a same-file AST node on the same line with a matching name so merging enriches it.
    let reused = base_file.and_then(|f| {
        f.nodes.iter().find(|n| {
            n.line == line
                && !matches!(n.kind, NodeKind::File | NodeKind::Document)
                && (n.label == name || n.label == label)
        })
    });

    let node = match reused {
        Some(existing) => Node {
            id: existing.id.clone(),
            label: existing.label.clone(),
            kind: existing.kind,
            language: existing.language.clone(),
            source_file: norm.to_string(),
            line,
            end_line: existing.end_line,
            community: None,
            signature: existing.signature.clone(),
            meta,
        },
        None => {
            let scope = (descs.len() >= 2 && descs[descs.len() - 2].kind == DescKind::Type)
                .then(|| descs[descs.len() - 2].name.as_str())
                .filter(|s| !s.is_empty());
            Node {
                id: symbol_node_id(norm, scope, &name, line),
                label,
                kind,
                language: language.to_string(),
                source_file: norm.to_string(),
                line,
                end_line: None,
                community: None,
                signature: None,
                meta,
            }
        }
    };

    Some(DefPlan {
        node,
        reused: reused.is_some(),
        column: occ.column(),
    })
}

fn extracted_edge(source: &str, target: &str, relation: EdgeKind, file: &str, line: usize) -> Edge {
    Edge {
        source: source.to_string(),
        target: target.to_string(),
        relation,
        confidence: Confidence::Extracted,
        confidence_score: 1.0,
        source_file: file.to_string(),
        line: line.max(1),
        meta: BTreeMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::validate_provenance;
    use tempfile::tempdir;

    // ------------------------------- test-only encoder -------------------------------

    fn put_varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                return;
            }
            out.push(b | 0x80);
        }
    }

    fn put_key(out: &mut Vec<u8>, field: u32, wire: u8) {
        put_varint(out, (u64::from(field) << 3) | u64::from(wire));
    }

    fn put_bytes(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
        put_key(out, field, WIRE_LEN);
        put_varint(out, bytes.len() as u64);
        out.extend_from_slice(bytes);
    }

    fn put_str(out: &mut Vec<u8>, field: u32, s: &str) {
        if !s.is_empty() {
            put_bytes(out, field, s.as_bytes());
        }
    }

    fn put_int(out: &mut Vec<u8>, field: u32, v: i64) {
        if v != 0 {
            put_key(out, field, WIRE_VARINT);
            put_varint(out, v as u64);
        }
    }

    fn encode_occurrence(occ: &ScipOccurrence, packed: bool) -> Vec<u8> {
        let mut out = Vec::new();
        if packed {
            let mut inner = Vec::new();
            for v in &occ.range {
                put_varint(&mut inner, i64::from(*v) as u64);
            }
            put_bytes(&mut out, 1, &inner);
        } else {
            for v in &occ.range {
                put_key(&mut out, 1, WIRE_VARINT);
                put_varint(&mut out, i64::from(*v) as u64);
            }
        }
        put_str(&mut out, 2, &occ.symbol);
        put_int(&mut out, 3, i64::from(occ.symbol_roles));
        out
    }

    fn encode_relationship(rel: &ScipRelationship) -> Vec<u8> {
        let mut out = Vec::new();
        put_str(&mut out, 1, &rel.symbol);
        put_int(&mut out, 2, i64::from(rel.is_reference));
        put_int(&mut out, 3, i64::from(rel.is_implementation));
        put_int(&mut out, 4, i64::from(rel.is_type_definition));
        put_int(&mut out, 5, i64::from(rel.is_definition));
        out
    }

    fn encode_symbol(info: &ScipSymbolInformation) -> Vec<u8> {
        let mut out = Vec::new();
        put_str(&mut out, 1, &info.symbol);
        for d in &info.documentation {
            put_str(&mut out, 3, d);
        }
        for rel in &info.relationships {
            put_bytes(&mut out, 4, &encode_relationship(rel));
        }
        put_int(&mut out, 5, i64::from(info.kind));
        put_str(&mut out, 6, &info.display_name);
        put_str(&mut out, 8, &info.enclosing_symbol);
        out
    }

    /// Encode a `ScipIndex` into the official binary wire format (plus an unknown metadata field
    /// and fixed32/fixed64 noise to exercise skipping).
    fn encode_scip_index_for_test(index: &ScipIndex, packed: bool) -> Vec<u8> {
        let mut out = Vec::new();
        // Index.metadata (field 1) with an arbitrary nested payload: must be skipped.
        put_bytes(&mut out, 1, &[0x08, 0x01]);
        for doc in &index.documents {
            let mut d = Vec::new();
            put_str(&mut d, 1, &doc.relative_path);
            for occ in &doc.occurrences {
                put_bytes(&mut d, 2, &encode_occurrence(occ, packed));
            }
            for info in &doc.symbols {
                put_bytes(&mut d, 3, &encode_symbol(info));
            }
            put_str(&mut d, 4, &doc.language);
            // Unknown fixed32 + fixed64 fields.
            put_key(&mut d, 14, WIRE_FIXED32);
            d.extend_from_slice(&[1, 2, 3, 4]);
            put_key(&mut d, 15, WIRE_FIXED64);
            d.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
            put_bytes(&mut out, 2, &d);
        }
        out
    }

    // ------------------------------- fixtures -------------------------------

    const ENGINE: &str = "rust-analyzer cargo demo 0.1.0 engine/Engine#";
    const RUN: &str = "rust-analyzer cargo demo 0.1.0 engine/Engine#run().";
    const HELPER: &str = "rust-analyzer cargo demo 0.1.0 engine/helper().";
    const RUNNER: &str = "rust-analyzer cargo demo 0.1.0 engine/Runner#";
    const STORE: &str = "rust-analyzer cargo demo 0.1.0 store/Store#";
    const EXTERNAL: &str = "rust-analyzer cargo std 1.0.0 fmt/Debug#";

    fn occ(line: i32, col: i32, symbol: &str, roles: i32) -> ScipOccurrence {
        ScipOccurrence {
            range: vec![line, col, col + 3],
            symbol: symbol.to_string(),
            symbol_roles: roles,
        }
    }

    fn info(
        symbol: &str,
        kind: i32,
        display: &str,
        rels: Vec<ScipRelationship>,
    ) -> ScipSymbolInformation {
        ScipSymbolInformation {
            symbol: symbol.to_string(),
            documentation: vec!["docs".to_string()],
            relationships: rels,
            kind,
            display_name: display.to_string(),
            enclosing_symbol: String::new(),
        }
    }

    fn rel(symbol: &str, implementation: bool) -> ScipRelationship {
        ScipRelationship {
            symbol: symbol.to_string(),
            is_reference: !implementation,
            is_implementation: implementation,
            is_type_definition: false,
            is_definition: false,
        }
    }

    /// engine.rs:
    /// 1: pub struct Engine;
    /// 2: impl Engine {
    /// 3:     pub fn run(&self) { helper(); }
    /// 4: }
    /// 5: fn helper() {}
    fn fixture_index() -> ScipIndex {
        ScipIndex {
            documents: vec![
                ScipDocument {
                    relative_path: "./engine.rs".to_string(),
                    language: "Rust".to_string(),
                    occurrences: vec![
                        occ(
                            0,
                            0,
                            "rust-analyzer cargo std 1.0.0 crate/use_mod/",
                            SCIP_ROLE_IMPORT,
                        ),
                        occ(0, 11, ENGINE, SCIP_ROLE_DEFINITION),
                        occ(1, 5, ENGINE, SCIP_ROLE_READ_ACCESS),
                        occ(2, 11, RUN, SCIP_ROLE_DEFINITION),
                        occ(2, 24, HELPER, SCIP_ROLE_READ_ACCESS),
                        occ(2, 30, "local 3", SCIP_ROLE_WRITE_ACCESS),
                        occ(4, 3, HELPER, SCIP_ROLE_DEFINITION),
                        occ(4, 10, "local 4", SCIP_ROLE_DEFINITION),
                        occ(6, 7, RUNNER, SCIP_ROLE_DEFINITION),
                    ],
                    symbols: vec![
                        info(ENGINE, 49, "Engine", vec![rel(EXTERNAL, true)]),
                        info(RUN, 26, "run", vec![]),
                        info(HELPER, 17, "helper", vec![]),
                        info(
                            RUNNER,
                            53,
                            "Runner",
                            vec![rel(ENGINE, false), rel(STORE, true)],
                        ),
                    ],
                },
                ScipDocument {
                    relative_path: "store.rs".to_string(),
                    language: "rust".to_string(),
                    occurrences: vec![occ(0, 11, STORE, SCIP_ROLE_DEFINITION)],
                    symbols: vec![info(STORE, 0, "", vec![])],
                },
            ],
        }
    }

    // ------------------------------- tests -------------------------------

    #[test]
    fn decodes_packed_and_unpacked_ranges_identically() {
        let index = fixture_index();
        let packed = decode_scip_index(&encode_scip_index_for_test(&index, true)).unwrap();
        let unpacked = decode_scip_index(&encode_scip_index_for_test(&index, false)).unwrap();
        assert_eq!(packed, index);
        assert_eq!(unpacked, index);
        assert_eq!(packed.documents[0].occurrences[3].range, vec![2, 11, 14]);
        assert_eq!(packed.documents[0].occurrences[3].line(), Some(3));
    }

    #[test]
    fn corrupt_or_truncated_bytes_error_without_panicking() {
        let good = encode_scip_index_for_test(&fixture_index(), true);
        for cut in 1..good.len() {
            // Every strict prefix either decodes cleanly at a message boundary or errors.
            let _ = decode_scip_index(&good[..cut]);
        }
        assert!(decode_scip_index(&[0x12, 0x05, 0x0a]).is_err()); // length overruns buffer
        assert!(decode_scip_index(&[0x12, 0xff]).is_err()); // truncated varint
        assert!(decode_scip_index(&[0x13]).is_err()); // wire type 3 (groups) unsupported
        assert!(decode_scip_index(&[0x00]).is_err()); // field number 0
        assert!(decode_scip_index(&[0x10, 0x01]).is_err()); // documents with varint wire type
        assert!(decode_scip_index(&[0x12, 0x02, 0x0a, 0x80]).is_err()); // nested truncation
        assert!(decode_scip_index(&[0x12, 0x03, 0x0a, 0x01, 0xff]).is_err()); // invalid UTF-8
        assert!(decode_scip_index(&[0xff; 11]).is_err()); // varint overflow
        assert_eq!(decode_scip_index(&[]).unwrap(), ScipIndex::default());
    }

    #[test]
    fn parses_scip_descriptors() {
        let d = parse_descriptors(RUN).unwrap();
        assert_eq!(
            d.iter()
                .map(|x| (x.name.as_str(), x.kind))
                .collect::<Vec<_>>(),
            vec![
                ("engine", DescKind::Namespace),
                ("Engine", DescKind::Type),
                ("run", DescKind::Method)
            ]
        );
        let esc =
            parse_descriptors("scip-go gomod  x example.com/a  b v1 `a/b`/Foo#[T]bar(+1).(x)")
                .unwrap();
        assert_eq!(esc[0].name, "a/b");
        assert_eq!(esc[2].kind, DescKind::TypeParameter);
        assert_eq!(esc[3].name, "bar");
        assert_eq!(esc[4].kind, DescKind::Parameter);
        assert!(parse_descriptors("local 1").is_none());
        assert!(parse_descriptors("a b c d Foo").is_none());
    }

    #[test]
    fn missing_index_yields_empty_and_descriptor_is_valid() {
        let dir = tempdir().unwrap();
        let ext = ScipCorpusExtractor::default();
        assert!(ext.extract_corpus(dir.path(), &[]).unwrap().is_empty());
        let desc = ext.descriptor();
        assert_eq!(desc.id, "extractor.corpus.scip");
        assert_eq!(desc.kind, ServiceKind::CorpusExtractor);
        assert_eq!(desc.version, "0.1.0");
        assert_eq!(desc.contract_req, "^1.0");
        assert_eq!(
            ext.paths,
            vec![
                PathBuf::from("index.scip"),
                PathBuf::from(".lattice/index.scip")
            ]
        );
    }

    #[test]
    fn corrupt_index_file_is_an_error() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("index.scip"), [0x12, 0x7f, 0x01]).unwrap();
        let err = ScipCorpusExtractor::default()
            .extract_corpus(dir.path(), &[])
            .unwrap_err();
        assert!(format!("{err:#}").contains("SCIP"));
    }

    #[test]
    fn extracts_nodes_relationships_and_pending_refs_deterministically() {
        let dir = tempdir().unwrap();
        fs::create_dir_all(dir.path().join(".lattice")).unwrap();
        let bytes = encode_scip_index_for_test(&fixture_index(), false);
        fs::write(dir.path().join(".lattice/index.scip"), &bytes).unwrap();

        let ext = ScipCorpusExtractor::default();
        let out = ext.extract_corpus(dir.path(), &[]).unwrap();
        let again = ext.extract_corpus(dir.path(), &[]).unwrap();
        assert_eq!(format!("{out:?}"), format!("{again:?}"));

        assert_eq!(
            out.iter()
                .map(|f| f.source_file.as_str())
                .collect::<Vec<_>>(),
            vec!["engine.rs", "store.rs"]
        );
        let engine = &out[0];
        assert_eq!(engine.language, "rust");
        for e in &engine.edges {
            validate_provenance(e).unwrap();
        }

        let by_sym = |s: &str| {
            engine
                .nodes
                .iter()
                .find(|n| n.meta.get("scip_symbol").and_then(|v| v.as_str()) == Some(s))
                .unwrap_or_else(|| panic!("missing node for {s}"))
        };
        let eng = by_sym(ENGINE);
        assert_eq!(
            (eng.id.as_str(), eng.kind, eng.line),
            ("sym:engine.rs::Engine@1", NodeKind::Struct, 1)
        );
        let run = by_sym(RUN);
        assert_eq!(
            (run.id.as_str(), run.kind, run.line),
            ("sym:engine.rs::Engine.run@3", NodeKind::Method, 3)
        );
        let helper = by_sym(HELPER);
        assert_eq!(
            (helper.id.as_str(), helper.kind),
            ("sym:engine.rs::helper@5", NodeKind::Function)
        );
        let runner = by_sym(RUNNER);
        assert_eq!(runner.kind, NodeKind::Trait);
        assert!(engine
            .nodes
            .iter()
            .any(|n| n.id == "file:engine.rs" && n.kind == NodeKind::File));
        assert!(!engine.nodes.iter().any(|n| n.label.starts_with("local")));

        // Store (kind 0, no display name) falls back to descriptor kind + name.
        let store = &out[1]
            .nodes
            .iter()
            .find(|n| n.kind != NodeKind::File)
            .unwrap();
        assert_eq!(
            (store.label.as_str(), store.kind),
            ("Store", NodeKind::Class)
        );

        // Relationship edges: Runner -> Engine (reference) and Runner -> Store (implementation).
        assert!(engine.edges.iter().any(|e| e.source == runner.id
            && e.target == eng.id
            && e.relation == EdgeKind::References
            && e.line == 7
            && e.confidence == Confidence::Extracted));
        assert!(engine.edges.iter().any(|e| e.source == runner.id
            && e.target == store.id
            && e.relation == EdgeKind::Implements));
        assert!(engine.edges.iter().any(|e| e.source == "file:engine.rs"
            && e.target == eng.id
            && e.relation == EdgeKind::Contains));

        // External relationship -> pending ref carrying the SCIP symbol.
        let find_ref = |target: &str| {
            engine
                .pending_refs
                .iter()
                .find(|p| p.target_name == target)
                .unwrap_or_else(|| panic!("missing pending ref {target}"))
        };
        let ext_ref = find_ref(EXTERNAL);
        assert_eq!(
            (ext_ref.from_id.as_str(), ext_ref.relation, ext_ref.line),
            (eng.id.as_str(), EdgeKind::Implements, 1)
        );

        // Non-definition occurrences.
        let imp = find_ref("rust-analyzer cargo std 1.0.0 crate/use_mod/");
        assert_eq!(
            (imp.from_id.as_str(), imp.relation, imp.line),
            ("file:engine.rs", EdgeKind::Imports, 1)
        );
        let call = find_ref(HELPER);
        assert_eq!(
            (call.from_id.as_str(), call.relation, call.line),
            (run.id.as_str(), EdgeKind::Calls, 3)
        );
        // `impl Engine` on line 2 references Engine from the Engine definition itself -> skipped.
        assert!(!engine.pending_refs.iter().any(|p| p.target_name == ENGINE));
        assert!(!engine
            .pending_refs
            .iter()
            .any(|p| p.target_name.starts_with("local")));
        assert!(engine
            .pending_refs
            .windows(2)
            .all(|w| (w[0].line, &w[0].from_id) <= (w[1].line, &w[1].from_id)));
    }

    #[test]
    fn with_paths_and_registry_merge_enrich_nodes() {
        let dir = tempdir().unwrap();
        let bytes = encode_scip_index_for_test(&fixture_index(), true);
        fs::write(dir.path().join("custom.scip"), &bytes).unwrap();

        let ext = ScipCorpusExtractor::with_paths(vec![PathBuf::from("custom.scip")]);
        let base = vec![FileExtraction {
            source_file: "engine.rs".to_string(),
            language: "rust".to_string(),
            content_hash: "h".to_string(),
            extractor_id: "x".to_string(),
            extractor_version: "0".to_string(),
            nodes: vec![Node {
                id: "sym:engine.rs::Engine@1".to_string(),
                label: "Engine".to_string(),
                kind: NodeKind::Struct,
                language: "rust".to_string(),
                source_file: "engine.rs".to_string(),
                line: 1,
                end_line: Some(1),
                community: None,
                signature: None,
                meta: BTreeMap::new(),
            }],
            edges: vec![],
            pending_refs: vec![],
        }];
        let out = ext.extract_corpus(dir.path(), &base).unwrap();
        let engine = &out[0];
        assert_eq!(engine.content_hash, "h");
        let n = engine
            .nodes
            .iter()
            .find(|n| n.id == "sym:engine.rs::Engine@1")
            .unwrap();
        assert_eq!(n.meta["scip_symbol"], ENGINE);
        // Reused AST nodes do not get a duplicate Contains edge.
        assert!(!engine
            .edges
            .iter()
            .any(|e| e.target == n.id && e.relation == EdgeKind::Contains));
    }

    #[cfg(feature = "lang-rust")]
    #[test]
    fn enriches_rust_ast_nodes_via_extract_corpus_with() {
        use crate::{extract_corpus_with, ExtractorRegistry};
        use std::sync::Arc;

        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("engine.rs"),
            "pub struct Engine;\nimpl Engine {\n    pub fn run(&self) { helper(); }\n}\nfn helper() {}\n",
        )
        .unwrap();
        fs::write(
            root.join("index.scip"),
            encode_scip_index_for_test(&fixture_index(), true),
        )
        .unwrap();

        let mut reg = ExtractorRegistry::new();
        reg.register_file(Arc::new(crate::extractors::rust::RustExtractor))
            .unwrap();
        reg.register_corpus(Arc::new(ScipCorpusExtractor::default()))
            .unwrap();

        let corpus = extract_corpus_with(root, None, &reg).unwrap();
        assert!(corpus.diagnostics.is_empty(), "{:?}", corpus.diagnostics);
        let engine = corpus
            .extractions
            .iter()
            .find(|f| f.source_file == "engine.rs")
            .unwrap();
        assert_eq!(engine.extractor_id, "extractor.ast.rust");

        let eng: Vec<&Node> = engine
            .nodes
            .iter()
            .filter(|n| n.label == "Engine")
            .collect();
        assert_eq!(eng.len(), 1, "AST and SCIP Engine nodes must merge");
        assert_eq!(eng[0].id, "sym:engine.rs::Engine@1");
        assert_eq!(eng[0].kind, NodeKind::Struct);
        assert_eq!(eng[0].meta["scip_symbol"], ENGINE);

        let run = engine.nodes.iter().find(|n| n.label == "run").unwrap();
        assert_eq!(run.meta["scip_symbol"], RUN);
        let helper = engine.nodes.iter().find(|n| n.label == "helper").unwrap();
        assert_eq!(helper.meta["scip_symbol"], HELPER);
        assert_eq!(
            engine.nodes.iter().filter(|n| n.label == "helper").count(),
            1
        );

        assert!(engine.pending_refs.iter().any(|p| p.from_id == run.id
            && p.target_name == HELPER
            && p.relation == EdgeKind::Calls
            && p.line == 3));

        // Running the full pipeline twice is deterministic.
        let again = extract_corpus_with(root, None, &reg).unwrap();
        assert_eq!(
            format!("{:?}", corpus.extractions),
            format!("{:?}", again.extractions)
        );
    }

    #[cfg(unix)]
    #[test]
    fn scip_extractor_skips_symlinked_index_files() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let root = dir.path().join("repo");
        let outside = dir.path().join("outside");
        fs::create_dir_all(root.join(".lattice")).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let bytes = encode_scip_index_for_test(&fixture_index(), true);
        let external_scip = outside.join("index.scip");
        fs::write(&external_scip, &bytes).unwrap();
        symlink(&external_scip, root.join("index.scip")).unwrap();
        symlink(&external_scip, root.join(".lattice/index.scip")).unwrap();

        let extracted = ScipCorpusExtractor::default()
            .extract_corpus(&root, &[])
            .unwrap();
        assert!(extracted.is_empty());
    }
}
