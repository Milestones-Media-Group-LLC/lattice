use lattice_core::{file_node_id, normalize_rel, Edge, FileExtraction, Node, NodeKind};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Uniqueness state for precomputed suffix lookup maps.
#[derive(Debug, Clone, PartialEq, Eq)]
enum UniqueSlot {
    Unique(String),
    Ambiguous,
}

fn insert_unique_slot(map: &mut HashMap<String, UniqueSlot>, key: &str, id: &str) {
    if key.is_empty() {
        return;
    }
    match map.get_mut(key) {
        None => {
            map.insert(key.to_string(), UniqueSlot::Unique(id.to_string()));
        }
        Some(slot @ UniqueSlot::Unique(_)) => {
            if let UniqueSlot::Unique(existing) = slot {
                if existing.as_str() != id {
                    *slot = UniqueSlot::Ambiguous;
                }
            }
        }
        Some(UniqueSlot::Ambiguous) => {}
    }
}

fn insert_path_suffixes(map: &mut HashMap<String, UniqueSlot>, path: &str, id: &str) {
    if path.is_empty() {
        return;
    }
    insert_unique_slot(map, path, id);
    for (idx, b) in path.bytes().enumerate() {
        if b == b'/' {
            let suffix = &path[idx + 1..];
            if !suffix.is_empty() {
                insert_unique_slot(map, suffix, id);
            }
        }
    }
}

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
    unique_file_by_suffix: HashMap<String, UniqueSlot>,
    go_files_by_dir: HashMap<String, Vec<(String, String)>>,
    unique_go_file_by_dir_suffix: HashMap<String, UniqueSlot>,
    package_node_indices: Vec<usize>,
    go_module_by_path: HashMap<String, Vec<usize>>,
    unique_repo_file_by_suffix: HashMap<String, HashMap<String, UniqueSlot>>,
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

            for node in &ext.nodes {
                let mut node = node.clone();
                if matches!(node.kind, NodeKind::File | NodeKind::Document)
                    && !ext.content_hash.trim().is_empty()
                {
                    node.meta
                        .entry("content_hash".to_string())
                        .or_insert_with(|| serde_json::Value::String(ext.content_hash.clone()));
                }
                raw_nodes.push(node);
            }
        }

        let mut unique_file_by_suffix: HashMap<String, UniqueSlot> =
            HashMap::with_capacity(file_id_by_path.len() * 2);
        let mut go_files_by_dir: HashMap<String, Vec<(String, String)>> = HashMap::new();
        let mut unique_go_file_by_dir_suffix: HashMap<String, UniqueSlot> = HashMap::new();

        for (path, file_id) in &file_id_by_path {
            insert_path_suffixes(&mut unique_file_by_suffix, path, file_id);
            if path.ends_with(".go") && !path.ends_with("_test.go") {
                let (dir, file) = match path.rsplit_once('/') {
                    Some((d, f)) => (d, f),
                    None => ("", path.as_str()),
                };
                go_files_by_dir
                    .entry(dir.to_string())
                    .or_default()
                    .push((file.to_string(), file_id.clone()));
                if !dir.is_empty() {
                    insert_path_suffixes(&mut unique_go_file_by_dir_suffix, dir, file_id);
                }
            }
        }
        for files in go_files_by_dir.values_mut() {
            files.sort();
            files.dedup();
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
        let mut package_node_indices: Vec<usize> = Vec::new();
        let mut go_module_by_path: HashMap<String, Vec<usize>> = HashMap::new();
        let mut unique_repo_file_by_suffix: HashMap<String, HashMap<String, UniqueSlot>> =
            HashMap::new();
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
            if node.meta.contains_key("package_ecosystem") {
                package_node_indices.push(idx);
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
                if eco == "go" {
                    let mod_path = node
                        .meta
                        .get("package_name")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&node.label)
                        .trim();
                    if !mod_path.is_empty() {
                        go_module_by_path
                            .entry(mod_path.to_string())
                            .or_default()
                            .push(idx);
                    }
                }
            }
            if node.meta.contains_key("repo") {
                has_repo_meta = true;
                if matches!(node.kind, NodeKind::File | NodeKind::Document) {
                    if let Some(repo) = node.meta.get("repo").and_then(|v| v.as_str()) {
                        let repo_map = unique_repo_file_by_suffix
                            .entry(repo.to_string())
                            .or_default();
                        insert_path_suffixes(repo_map, &node.source_file, &node.id);
                    }
                }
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
            unique_file_by_suffix,
            go_files_by_dir,
            unique_go_file_by_dir_suffix,
            package_node_indices,
            go_module_by_path,
            unique_repo_file_by_suffix,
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

    pub fn unique_file_by_suffix(&self, suffix: &str) -> Option<&str> {
        if suffix.is_empty() {
            return None;
        }
        if !suffix.contains('\\') && !suffix.starts_with("./") {
            return match self.unique_file_by_suffix.get(suffix) {
                Some(UniqueSlot::Unique(id)) => Some(id.as_str()),
                _ => None,
            };
        }
        let norm = normalize_rel(suffix);
        if norm.is_empty() {
            return None;
        }
        match self.unique_file_by_suffix.get(&norm) {
            Some(UniqueSlot::Unique(id)) => Some(id.as_str()),
            _ => None,
        }
    }

    pub fn go_files_in_dir(&self, dir: &str) -> Option<&[(String, String)]> {
        self.go_files_by_dir.get(dir).map(Vec::as_slice)
    }

    pub fn unique_go_file_by_dir_suffix(&self, dir_suffix: &str) -> Option<&str> {
        if dir_suffix.is_empty() {
            return None;
        }
        match self.unique_go_file_by_dir_suffix.get(dir_suffix) {
            Some(UniqueSlot::Unique(id)) => Some(id.as_str()),
            _ => None,
        }
    }

    pub fn unique_go_module_for_import<'a, 'b>(
        &'a self,
        import_path: &'b str,
    ) -> Option<(&'a Node, &'b str)> {
        if self.go_module_by_path.is_empty() || import_path.is_empty() {
            return None;
        }
        let mut prefix = import_path;
        loop {
            if let Some(indices) = self.go_module_by_path.get(prefix) {
                if indices.len() == 1 {
                    return Some((&self.nodes[indices[0]], prefix));
                }
                return None;
            }
            match prefix.rsplit_once('/') {
                Some((parent, _)) if !parent.is_empty() => prefix = parent,
                _ => return None,
            }
        }
    }

    pub fn unique_repo_file_by_suffix(&self, repo: &str, suffix: &str) -> Option<&str> {
        if repo.is_empty() || suffix.is_empty() {
            return None;
        }
        let repo_map = self.unique_repo_file_by_suffix.get(repo)?;
        match repo_map.get(suffix) {
            Some(UniqueSlot::Unique(id)) => Some(id.as_str()),
            _ => None,
        }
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
        self.package_node_indices
            .iter()
            .map(|&idx| &self.nodes[idx])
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

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::symbol_node_id;
    use serde_json::json;

    fn file_node(path: &str, lang: &str) -> Node {
        Node {
            id: file_node_id(path),
            label: path.rsplit('/').next().unwrap_or(path).to_string(),
            kind: NodeKind::File,
            language: lang.to_string(),
            source_file: path.to_string(),
            line: 1,
            end_line: Some(10),
            community: None,
            signature: None,
            meta: BTreeMap::new(),
        }
    }

    fn ext(path: &str, lang: &str, nodes: Vec<Node>) -> FileExtraction {
        FileExtraction {
            source_file: path.to_string(),
            language: lang.to_string(),
            content_hash: "h".to_string(),
            extractor_id: "test".to_string(),
            extractor_version: "0.1.0".to_string(),
            nodes,
            edges: vec![],
            pending_refs: vec![],
        }
    }

    #[test]
    fn suffix_map_handles_unique_single_segment_and_ambiguous_suffixes() {
        let idx = GraphIndex::build(&[
            ext(
                "./packages/a/src/shared/utils.ts",
                "typescript",
                vec![file_node("packages/a/src/shared/utils.ts", "typescript")],
            ),
            ext(
                "packages/b/src/shared/utils.ts",
                "typescript",
                vec![file_node("packages/b/src/shared/utils.ts", "typescript")],
            ),
            ext(
                "packages/a/src/unique_leaf.ts",
                "typescript",
                vec![file_node("packages/a/src/unique_leaf.ts", "typescript")],
            ),
        ]);

        // Single-segment unique suffix matches with or without leading `./` or backslashes.
        assert_eq!(
            idx.unique_file_by_suffix("unique_leaf.ts"),
            Some(file_node_id("packages/a/src/unique_leaf.ts").as_str())
        );
        assert_eq!(
            idx.unique_file_by_suffix("./src\\unique_leaf.ts"),
            Some(file_node_id("packages/a/src/unique_leaf.ts").as_str())
        );

        // Ambiguous single-segment and multi-segment suffixes return None.
        assert_eq!(idx.unique_file_by_suffix("utils.ts"), None);
        assert_eq!(idx.unique_file_by_suffix("shared/utils.ts"), None);
        assert_eq!(idx.unique_file_by_suffix("src/shared/utils.ts"), None);

        // Longer disambiguating suffix resolves uniquely.
        assert_eq!(
            idx.unique_file_by_suffix("a/src/shared/utils.ts"),
            Some(file_node_id("packages/a/src/shared/utils.ts").as_str())
        );
        assert_eq!(
            idx.unique_file_by_suffix("b/src/shared/utils.ts"),
            Some(file_node_id("packages/b/src/shared/utils.ts").as_str())
        );

        // Empty or dot-slash-only suffixes return None.
        assert_eq!(idx.unique_file_by_suffix(""), None);
        assert_eq!(idx.unique_file_by_suffix("./"), None);

        // Non-Go and single-repo workloads keep optional domain maps empty.
        assert!(!idx.has_repo_meta);
        assert!(idx.go_files_by_dir.is_empty());
        assert!(idx.unique_go_file_by_dir_suffix.is_empty());
        assert!(idx.go_module_by_path.is_empty());
        assert!(idx.unique_repo_file_by_suffix.is_empty());
    }

    #[test]
    fn go_directory_and_module_maps_handle_uniqueness_and_longest_prefix() {
        let mut root_mod = Node {
            id: symbol_node_id("svc/go.mod", None, "pkg:go:example.com/acme", 1),
            label: "example.com/acme".to_string(),
            kind: NodeKind::Module,
            language: "go".to_string(),
            source_file: "svc/go.mod".to_string(),
            line: 1,
            end_line: None,
            community: None,
            signature: None,
            meta: BTreeMap::new(),
        };
        root_mod
            .meta
            .insert("package_ecosystem".into(), json!("go"));
        root_mod
            .meta
            .insert("package_name".into(), json!("example.com/acme"));

        let mut sub_mod_a = Node {
            id: symbol_node_id("svc/sub/go.mod", None, "pkg:go:example.com/acme/sub", 1),
            label: "example.com/acme/sub".to_string(),
            kind: NodeKind::Module,
            language: "go".to_string(),
            source_file: "svc/sub/go.mod".to_string(),
            line: 1,
            end_line: None,
            community: None,
            signature: None,
            meta: BTreeMap::new(),
        };
        sub_mod_a
            .meta
            .insert("package_ecosystem".into(), json!("go"));
        sub_mod_a
            .meta
            .insert("package_name".into(), json!("example.com/acme/sub"));

        let mut dup_mod_a = sub_mod_a.clone();
        dup_mod_a.id = symbol_node_id("svc/dup_a/go.mod", None, "pkg:go:example.com/acme/dup", 1);
        dup_mod_a.label = "example.com/acme/dup".to_string();
        dup_mod_a.source_file = "svc/dup_a/go.mod".to_string();
        dup_mod_a
            .meta
            .insert("package_name".into(), json!("example.com/acme/dup"));

        let mut dup_mod_b = dup_mod_a.clone();
        dup_mod_b.id = symbol_node_id("svc/dup_b/go.mod", None, "pkg:go:example.com/acme/dup", 1);
        dup_mod_b.source_file = "svc/dup_b/go.mod".to_string();

        let idx = GraphIndex::build(&[
            ext(
                "svc/go.mod",
                "go",
                vec![file_node("svc/go.mod", "go"), root_mod.clone()],
            ),
            ext(
                "svc/sub/go.mod",
                "go",
                vec![file_node("svc/sub/go.mod", "go"), sub_mod_a.clone()],
            ),
            ext(
                "svc/dup_a/go.mod",
                "go",
                vec![file_node("svc/dup_a/go.mod", "go"), dup_mod_a],
            ),
            ext(
                "svc/dup_b/go.mod",
                "go",
                vec![file_node("svc/dup_b/go.mod", "go"), dup_mod_b],
            ),
            ext(
                "svc/internal/solo/solo.go",
                "go",
                vec![file_node("svc/internal/solo/solo.go", "go")],
            ),
            ext(
                "svc/internal/solo/solo_test.go",
                "go",
                vec![file_node("svc/internal/solo/solo_test.go", "go")],
            ),
            ext(
                "svc/internal/multi/a.go",
                "go",
                vec![file_node("svc/internal/multi/a.go", "go")],
            ),
            ext(
                "svc/internal/multi/b.go",
                "go",
                vec![file_node("svc/internal/multi/b.go", "go")],
            ),
        ]);

        // package_nodes returns all 4 package nodes from cached indices.
        assert_eq!(idx.package_nodes().len(), 4);

        // Test files are excluded so `solo` resolves uniquely by directory suffix.
        assert_eq!(
            idx.unique_go_file_by_dir_suffix("solo"),
            Some(file_node_id("svc/internal/solo/solo.go").as_str())
        );
        assert_eq!(
            idx.unique_go_file_by_dir_suffix("internal/solo"),
            Some(file_node_id("svc/internal/solo/solo.go").as_str())
        );
        // Directory with multiple non-test `.go` files is ambiguous for suffix lookup
        // but exposes sorted `(filename, file_id)` pairs via `go_files_in_dir`.
        assert_eq!(idx.unique_go_file_by_dir_suffix("multi"), None);
        assert_eq!(
            idx.go_files_in_dir("svc/internal/multi"),
            Some(
                vec![
                    ("a.go".to_string(), file_node_id("svc/internal/multi/a.go")),
                    ("b.go".to_string(), file_node_id("svc/internal/multi/b.go")),
                ]
                .as_slice()
            )
        );

        // Longest Go module prefix wins.
        let (matched, prefix) = idx
            .unique_go_module_for_import("example.com/acme/sub/pkg")
            .unwrap();
        assert_eq!(matched.id, sub_mod_a.id);
        assert_eq!(prefix, "example.com/acme/sub");

        // Ambiguous longest prefix returns None (does not fall back to shorter `example.com/acme`).
        assert!(idx
            .unique_go_module_for_import("example.com/acme/dup/pkg")
            .is_none());
    }
}
