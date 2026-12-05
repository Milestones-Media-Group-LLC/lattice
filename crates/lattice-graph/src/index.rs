use lattice_core::{file_node_id, normalize_rel, Edge, FileExtraction, Node, NodeKind};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Canonical, permutation-invariant index built from per-file extractions (`INV-02`).
#[derive(Debug, Clone)]
pub struct GraphIndex {
    pub nodes: Vec<Node>,
    pub file_id_by_path: BTreeMap<String, String>,
    pub file_id_by_stem: BTreeMap<String, Vec<String>>,
    pub symbol_ids_by_label: BTreeMap<String, Vec<(String, String)>>,
    pub node_by_id: HashMap<String, usize>,
    pub scip_by_symbol: BTreeMap<String, String>,
    pub package_by_key: BTreeMap<String, Vec<String>>,
    pub languages: BTreeMap<String, usize>,
    pub total_files: usize,
    pub has_repo_meta: bool,
}

impl GraphIndex {
    /// Build a canonical index by sorting input extractions by `source_file` and
    /// deduplicating/sorting all nodes by `node.id` first (`INV-02`).
    pub fn build(extractions: &[FileExtraction]) -> Self {
        let mut sorted_exts: Vec<&FileExtraction> = extractions.iter().collect();
        sorted_exts.sort_by(|a, b| {
            a.source_file
                .cmp(&b.source_file)
                .then_with(|| a.language.cmp(&b.language))
                .then_with(|| a.content_hash.cmp(&b.content_hash))
                .then_with(|| a.extractor_id.cmp(&b.extractor_id))
        });

        let mut file_id_by_path: BTreeMap<String, String> = BTreeMap::new();
        let mut file_id_by_stem: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut languages: BTreeMap<String, usize> = BTreeMap::new();
        let mut raw_nodes: Vec<Node> = Vec::new();

        for ext in &sorted_exts {
            *languages.entry(ext.language.clone()).or_insert(0) += 1;
            let f_id = file_node_id(&ext.source_file);
            file_id_by_path.insert(ext.source_file.clone(), f_id.clone());
            let norm = normalize_rel(&ext.source_file);
            if norm != ext.source_file {
                file_id_by_path.entry(norm).or_insert_with(|| f_id.clone());
            }

            if let Some(stem) = Path::new(&ext.source_file)
                .file_stem()
                .and_then(|s| s.to_str())
            {
                file_id_by_stem
                    .entry(stem.to_string())
                    .or_default()
                    .push(f_id);
            }

            raw_nodes.extend(ext.nodes.iter().cloned());
        }

        // Canonical node sort + deduplication by `node.id` guarantees permutation invariance.
        raw_nodes.sort_by(|a, b| {
            a.id.cmp(&b.id)
                .then_with(|| a.source_file.cmp(&b.source_file))
                .then_with(|| a.line.cmp(&b.line))
                .then_with(|| a.kind.cmp(&b.kind))
                .then_with(|| a.label.cmp(&b.label))
        });
        raw_nodes.dedup_by(|a, b| a.id == b.id);

        let mut node_by_id: HashMap<String, usize> = HashMap::with_capacity(raw_nodes.len());
        let mut symbol_ids_by_label: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        let mut scip_by_symbol: BTreeMap<String, String> = BTreeMap::new();
        let mut package_by_key: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut has_repo_meta = false;

        for (idx, node) in raw_nodes.iter().enumerate() {
            node_by_id.insert(node.id.clone(), idx);
            if !matches!(node.kind, NodeKind::File | NodeKind::Document) {
                symbol_ids_by_label
                    .entry(node.label.clone())
                    .or_default()
                    .push((node.id.clone(), node.source_file.clone()));
            }
            if let Some(scip) = node.meta.get("scip_symbol").and_then(|v| v.as_str()) {
                scip_by_symbol
                    .entry(scip.to_string())
                    .or_insert_with(|| node.id.clone());
            }
            if let Some(eco) = node.meta.get("package_ecosystem").and_then(|v| v.as_str()) {
                if let Some(name) = node
                    .meta
                    .get("package_name_norm")
                    .or_else(|| node.meta.get("package_name"))
                    .and_then(|v| v.as_str())
                {
                    let key = format!("{eco}:{name}");
                    package_by_key.entry(key).or_default().push(node.id.clone());
                }
            }
            if node.meta.contains_key("repo") {
                has_repo_meta = true;
            }
        }

        for ids in file_id_by_stem.values_mut() {
            ids.sort();
            ids.dedup();
        }
        for cands in symbol_ids_by_label.values_mut() {
            cands.sort();
            cands.dedup();
        }
        for ids in package_by_key.values_mut() {
            ids.sort();
            ids.dedup();
        }

        Self {
            nodes: raw_nodes,
            file_id_by_path,
            file_id_by_stem,
            symbol_ids_by_label,
            node_by_id,
            scip_by_symbol,
            package_by_key,
            languages,
            total_files: extractions.len(),
            has_repo_meta,
        }
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        self.node_by_id.get(id).map(|&idx| &self.nodes[idx])
    }

    pub fn node_index(&self, id: &str) -> Option<usize> {
        self.node_by_id.get(id).copied()
    }

    pub fn file_id(&self, path: &str) -> Option<&str> {
        if let Some(id) = self.file_id_by_path.get(path) {
            return Some(id.as_str());
        }
        let norm = normalize_rel(path);
        self.file_id_by_path.get(&norm).map(String::as_str)
    }

    pub fn file_ids_by_stem(&self, stem: &str) -> Option<&[String]> {
        self.file_id_by_stem.get(stem).map(Vec::as_slice)
    }

    pub fn symbol_ids_by_label(&self, label: &str) -> Option<&[(String, String)]> {
        self.symbol_ids_by_label.get(label).map(Vec::as_slice)
    }

    pub fn scip_target(&self, scip_symbol: &str) -> Option<&str> {
        self.scip_by_symbol.get(scip_symbol).map(String::as_str)
    }

    pub fn package_targets(&self, key: &str) -> Option<&[String]> {
        self.package_by_key.get(key).map(Vec::as_slice)
    }

    pub fn package_nodes(&self) -> Vec<&Node> {
        self.nodes
            .iter()
            .filter(|n| n.meta.contains_key("package_ecosystem"))
            .collect()
    }

    pub fn index_by_id(&self) -> &HashMap<String, usize> {
        &self.node_by_id
    }

    pub fn into_parts(
        self,
    ) -> (
        Vec<Node>,
        HashMap<String, usize>,
        BTreeMap<String, usize>,
        usize,
    ) {
        (
            self.nodes,
            self.node_by_id,
            self.languages,
            self.total_files,
        )
    }
}

/// Borrowed canonical graph view passed to clustering strategies and analysis passes.
#[derive(Debug, Clone, Copy)]
pub struct IndexedGraph<'a> {
    pub nodes: &'a [Node],
    pub edges: &'a [Edge],
    pub index_by_id: &'a HashMap<String, usize>,
}

impl<'a> IndexedGraph<'a> {
    pub fn new(
        nodes: &'a [Node],
        edges: &'a [Edge],
        index_by_id: &'a HashMap<String, usize>,
    ) -> Self {
        Self {
            nodes,
            edges,
            index_by_id,
        }
    }

    pub fn node_index(&self, id: &str) -> Option<usize> {
        self.index_by_id.get(id).copied()
    }

    pub fn node(&self, id: &str) -> Option<&'a Node> {
        self.node_index(id).map(|idx| &self.nodes[idx])
    }
}
