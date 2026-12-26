use anyhow::{anyhow, bail, Context, Result};
use lattice_core::safe_io;
use lattice_core::VerifyContextReport;
use serde_yaml_ng::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

const MAX_TRAVERSAL_DEPTH: usize = 64;
const MAX_CONTEXT_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// Validates `.context/` YAML syntax & repository-relative paths, local Markdown links
/// across root shims/docs and `.context/`, and `git diff --check`.
pub fn run_verify_context(root: &Path) -> Result<VerifyContextReport> {
    let canonical_root = fs::canonicalize(root)
        .map_err(|_| anyhow!("workspace root does not exist or cannot be accessed"))?;
    if !canonical_root.is_dir() {
        bail!("workspace root must be a directory");
    }

    let mut errors = Vec::new();
    let context_dir = canonical_root.join(".context");

    // 1. Inspect `.context/` without following symlinks and collect confined YAML/Markdown files.
    let mut yaml_files = Vec::new();
    let mut ctx_md_files = Vec::new();
    match fs::symlink_metadata(&context_dir) {
        Ok(meta) if meta.file_type().is_symlink() => {
            errors.push(".context: symlink is not allowed".to_string());
        }
        Ok(meta) if meta.is_dir() => {
            collect_context_files(
                &canonical_root,
                &context_dir,
                0,
                &mut yaml_files,
                &mut ctx_md_files,
                &mut errors,
            );
            yaml_files.sort();
            ctx_md_files.sort();
        }
        Ok(_) | Err(_) => {
            errors.push("missing .context directory".to_string());
        }
    }

    for yaml_rel in &yaml_files {
        let rel = format_rel_posix(yaml_rel);
        let raw = match read_confined_utf8(&canonical_root, yaml_rel, &rel) {
            Ok(s) => s,
            Err(msg) => {
                errors.push(msg);
                continue;
            }
        };
        let parsed: Value = match serde_yaml_ng::from_str(&raw) {
            Ok(v) => v,
            Err(e) => {
                errors.push(format!("{rel}: invalid YAML: {e}"));
                continue;
            }
        };
        let fname = yaml_rel.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let keys: &[&str] = match fname {
            "registry.yaml" => &["authority", "implementation", "verification"],
            "knowledge_graph.yaml" => &["path", "files", "tests", "context_entrypoint"],
            "board.yaml" => &["scope"],
            _ => &[],
        };
        if !keys.is_empty() {
            walk_yaml(&canonical_root, &parsed, keys, &rel, &mut errors);
        }
    }

    // 2. Validate relative Markdown links in root shims/docs and `.context/**/*.md`
    let mut md_files = BTreeSet::new();
    for top in [
        "AGENTS.md",
        "GEMINI.md",
        "CLAUDE.md",
        "README.md",
        "MCP_README.md",
    ] {
        let top_rel = Path::new(top);
        let p = canonical_root.join(top_rel);
        if let Ok(meta) = fs::symlink_metadata(&p) {
            if meta.file_type().is_symlink() {
                errors.push(format!("{top}: symlink is not allowed"));
            } else if safe_io::is_confined_regular_file(&canonical_root, top_rel) {
                md_files.insert(top_rel.to_path_buf());
            }
        }
    }
    for p in ctx_md_files {
        md_files.insert(p);
    }

    for md_rel in &md_files {
        let rel = format_rel_posix(md_rel);
        let raw = match read_confined_utf8(&canonical_root, md_rel, &rel) {
            Ok(s) => s,
            Err(msg) => {
                errors.push(msg);
                continue;
            }
        };
        let stripped = strip_fences(&raw);
        for target in extract_md_links(&stripped) {
            if is_external_or_anchor(&target) {
                continue;
            }
            let clean = strip_query_and_fragment(&target);
            if clean.is_empty() {
                continue;
            }
            let decoded = percent_decode(clean);
            if !is_confined_md_link_target(&canonical_root, md_rel, &decoded) {
                errors.push(format!("{rel}: broken link '{target}'"));
            }
        }
    }

    // 3. Check for whitespace errors / conflict markers when inside a git repo
    if fs::symlink_metadata(canonical_root.join(".git"))
        .map(|m| !m.file_type().is_symlink())
        .unwrap_or(false)
    {
        let out = Command::new("git")
            .current_dir(&canonical_root)
            .args(["diff", "--check"])
            .output()
            .context("failed to run `git diff --check`")?;
        if !out.status.success() {
            errors.push(format!(
                "git diff --check failed: {}",
                String::from_utf8_lossy(&out.stdout).trim()
            ));
        }
    }

    Ok(VerifyContextReport {
        ok: errors.is_empty(),
        yaml_files_checked: yaml_files.len(),
        markdown_files_checked: md_files.len(),
        errors,
    })
}

fn read_confined_utf8(
    canonical_root: &Path,
    rel_path: &Path,
    rel_display: &str,
) -> std::result::Result<String, String> {
    let bytes = match safe_io::read_confined_file(
        canonical_root,
        rel_path,
        Some(MAX_CONTEXT_FILE_BYTES),
    ) {
        Ok(Some(b)) => b,
        Ok(None) => {
            return Err(format!(
                "{rel_display}: read rejected (symlink, non-regular file, out of workspace, or exceeds size limit)"
            ));
        }
        Err(_) => return Err(format!("{rel_display}: read error")),
    };
    String::from_utf8(bytes).map_err(|_| format!("{rel_display}: read error: invalid UTF-8"))
}

fn collect_context_files(
    canonical_root: &Path,
    dir: &Path,
    depth: usize,
    yaml_out: &mut Vec<PathBuf>,
    md_out: &mut Vec<PathBuf>,
    errors: &mut Vec<String>,
) {
    if depth > MAX_TRAVERSAL_DEPTH {
        let rel = display_rel(canonical_root, dir);
        errors.push(format!(
            "{rel}: directory traversal exceeded maximum depth ({MAX_TRAVERSAL_DEPTH})"
        ));
        return;
    }

    let read_dir = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(_) => {
            let rel = display_rel(canonical_root, dir);
            errors.push(format!("{rel}: unable to read directory"));
            return;
        }
    };

    let mut paths = Vec::new();
    for entry in read_dir {
        match entry {
            Ok(e) => paths.push(e.path()),
            Err(_) => {
                let rel = display_rel(canonical_root, dir);
                errors.push(format!("{rel}: unable to inspect directory entry"));
            }
        }
    }
    paths.sort();

    for path in paths {
        let rel_path = match path.strip_prefix(canonical_root) {
            Ok(r) => r.to_path_buf(),
            Err(_) => continue,
        };
        let rel_str = format_rel_posix(&rel_path);
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => {
                errors.push(format!("{rel_str}: unable to inspect entry"));
                continue;
            }
        };
        if meta.file_type().is_symlink() {
            errors.push(format!("{rel_str}: symlink is not allowed"));
            continue;
        }
        if meta.is_dir() {
            collect_context_files(canonical_root, &path, depth + 1, yaml_out, md_out, errors);
        } else if meta.is_file() {
            match path.extension().and_then(|s| s.to_str()) {
                Some("yaml") | Some("yml") => yaml_out.push(rel_path),
                Some("md") => md_out.push(rel_path),
                _ => {}
            }
        }
    }
}

fn walk_yaml(root: &Path, v: &Value, keys: &[&str], src: &str, errs: &mut Vec<String>) {
    match v {
        Value::Mapping(m) => {
            for (k, val) in m {
                let ks = k.as_str().unwrap_or("");
                if keys.contains(&ks) {
                    check_path_val(root, val, src, errs);
                } else {
                    walk_yaml(root, val, keys, src, errs);
                }
            }
        }
        Value::Sequence(seq) => {
            for item in seq {
                walk_yaml(root, item, keys, src, errs);
            }
        }
        _ => {}
    }
}

fn check_path_val(canonical_root: &Path, v: &Value, src: &str, errs: &mut Vec<String>) {
    match v {
        Value::String(s) if !s.is_empty() => {
            if !is_confined_yaml_target(canonical_root, s) {
                errs.push(format!("{src}: missing path '{s}'"));
            }
        }
        Value::Sequence(seq) => {
            for item in seq {
                if let Value::String(s) = item {
                    if !s.is_empty() && !is_confined_yaml_target(canonical_root, s) {
                        errs.push(format!("{src}: missing path '{s}'"));
                    }
                }
            }
        }
        _ => {}
    }
}

fn is_confined_yaml_target(canonical_root: &Path, raw: &str) -> bool {
    if raw.is_empty() || raw.contains('\0') {
        return false;
    }
    let target = Path::new(raw);
    if target.is_absolute() || raw.starts_with('/') || raw.starts_with('\\') {
        return false;
    }

    let mut parts = Vec::new();
    for comp in target.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => parts.push(seg),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }

    let mut cur = canonical_root.to_path_buf();
    let last_idx = parts.len().saturating_sub(1);
    for (idx, seg) in parts.into_iter().enumerate() {
        cur.push(seg);
        let Ok(meta) = fs::symlink_metadata(&cur) else {
            return false;
        };
        if meta.file_type().is_symlink() {
            return false;
        }
        if idx < last_idx && !meta.is_dir() {
            return false;
        }
    }

    match fs::canonicalize(&cur) {
        Ok(canonical) => canonical.starts_with(canonical_root),
        Err(_) => false,
    }
}

fn is_confined_md_link_target(canonical_root: &Path, md_rel: &Path, decoded: &str) -> bool {
    if decoded.is_empty() || decoded.contains('\0') {
        return false;
    }
    let target = Path::new(decoded);
    if target.is_absolute() || decoded.starts_with('/') || decoded.starts_with('\\') {
        return false;
    }

    let mut cur = canonical_root.to_path_buf();
    let mut depth = 0usize;
    if let Some(parent_rel) = md_rel.parent() {
        for comp in parent_rel.components() {
            match comp {
                Component::CurDir => {}
                Component::Normal(seg) => {
                    cur.push(seg);
                    depth += 1;
                    let Ok(meta) = fs::symlink_metadata(&cur) else {
                        return false;
                    };
                    if meta.file_type().is_symlink() || !meta.is_dir() {
                        return false;
                    }
                }
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
            }
        }
    }

    for comp in target.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                cur.push(seg);
                depth += 1;
                let Ok(meta) = fs::symlink_metadata(&cur) else {
                    return false;
                };
                if meta.file_type().is_symlink() {
                    return false;
                }
            }
            Component::ParentDir => {
                if depth == 0 {
                    return false;
                }
                let Ok(meta) = fs::symlink_metadata(&cur) else {
                    return false;
                };
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return false;
                }
                if !cur.pop() {
                    return false;
                }
                depth -= 1;
            }
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }

    if decoded.ends_with('/') {
        let Ok(meta) = fs::symlink_metadata(&cur) else {
            return false;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return false;
        }
    }

    match fs::canonicalize(&cur) {
        Ok(canonical) => canonical.starts_with(canonical_root),
        Err(_) => false,
    }
}

fn strip_fences(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_fence = false;
    for line in input.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn extract_md_links(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let b = input.as_bytes();
    let mut i = 0;
    while i + 2 < b.len() {
        if b[i] == b']' && b[i + 1] == b'(' {
            let start = i + 2;
            let mut end = start;
            let mut depth = 1usize;
            while end < b.len() {
                match b[end] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    b'\n' | b'\r' => break,
                    _ => {}
                }
                end += 1;
            }
            if depth == 0 && end > start {
                let target = input[start..end]
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_matches(|c| c == '<' || c == '>');
                if !target.is_empty() {
                    out.push(target.to_string());
                }
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }
    out
}

fn is_external_or_anchor(target: &str) -> bool {
    target.starts_with('#')
        || target.contains("://")
        || target.starts_with("mailto:")
        || target.starts_with("git@")
}

fn strip_query_and_fragment(target: &str) -> &str {
    let without_frag = target.split('#').next().unwrap_or(target);
    without_frag.split('?').next().unwrap_or(without_frag)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn format_rel_posix(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn display_rel(root: &Path, path: &Path) -> String {
    format_rel_posix(path.strip_prefix(root).unwrap_or(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn validates_context_entrypoint_mcp_readme_and_percent_decoded_links() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join(".context/graph")).unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("sub/README.md"), "# sub\n").unwrap();
        fs::write(root.join("docs/my guide.md"), "# guide\n").unwrap();

        fs::write(
            root.join(".context/graph/knowledge_graph.yaml"),
            "version: 1\nnodes:\n  - id: sub\n    path: sub\n    context_entrypoint: sub/README.md\n",
        )
        .unwrap();
        fs::write(
            root.join(".context/index.md"),
            "# Index\nSee [guide](../docs/my%20guide.md#top) and [ext](https://example.com).\n```md\n[ignored](does/not/exist.md)\n```\n",
        )
        .unwrap();
        fs::write(root.join("AGENTS.md"), "See [index](.context/index.md).\n").unwrap();
        fs::write(
            root.join("MCP_README.md"),
            "See [guide](docs/my%20guide.md).\n",
        )
        .unwrap();

        let report = run_verify_context(root).unwrap();
        assert!(report.ok, "unexpected errors: {:?}", report.errors);
        assert_eq!(report.yaml_files_checked, 1);
        assert_eq!(report.markdown_files_checked, 3);
    }

    #[test]
    fn catches_missing_context_entrypoint_and_broken_mcp_readme_link() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join(".context/graph")).unwrap();
        fs::write(
            root.join(".context/graph/knowledge_graph.yaml"),
            "version: 1\nnodes:\n  - id: sub\n    context_entrypoint: sub/MISSING.md\n",
        )
        .unwrap();
        fs::write(root.join("MCP_README.md"), "[broken](nope.md)\n").unwrap();

        let report = run_verify_context(root).unwrap();
        assert!(!report.ok);
        assert_eq!(report.errors.len(), 2);
        assert!(report.errors.iter().any(|e| e.contains("sub/MISSING.md")));
        assert!(report
            .errors
            .iter()
            .any(|e| e.contains("MCP_README.md") && e.contains("nope.md")));
    }

    #[test]
    fn rejects_traversal_and_absolute_paths_in_yaml_and_markdown_uniformly() {
        let dir = tempdir().unwrap();
        let ws = dir.path().join("workspace");
        let outside = dir.path().join("outside");
        fs::create_dir_all(ws.join(".context/graph")).unwrap();
        fs::create_dir_all(ws.join("docs")).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let outside_existing = outside.join("canary.txt");
        let outside_missing = outside.join("nonexistent.txt");
        fs::write(&outside_existing, "SECRET_CANARY\n").unwrap();
        fs::write(ws.join("docs/my guide.md"), "# guide\n").unwrap();

        let existing_abs = outside_existing.display().to_string();
        let missing_abs = outside_missing.display().to_string();
        let encoded_abs = existing_abs.replace('/', "%2F");

        fs::write(
            ws.join(".context/graph/knowledge_graph.yaml"),
            format!(
                "version: 1\nnodes:\n  - id: ok\n    path: docs\n    files:\n      - docs/my guide.md\n      - ../outside/canary.txt\n      - ../outside/nonexistent.txt\n      - {existing_abs}\n      - {missing_abs}\n"
            ),
        )
        .unwrap();

        fs::write(
            ws.join(".context/index.md"),
            format!(
                "# Index\n\
                 - [valid](../docs/my%20guide.md#top)\n\
                 - [rel-exist](../../outside/canary.txt)\n\
                 - [rel-miss](../../outside/nonexistent.txt)\n\
                 - [enc-rel](%2E%2E/%2E%2E/outside/canary.txt)\n\
                 - [abs-exist]({existing_abs})\n\
                 - [abs-miss]({missing_abs})\n\
                 - [enc-abs]({encoded_abs})\n"
            ),
        )
        .unwrap();

        let report = run_verify_context(&ws).unwrap();
        assert!(!report.ok);

        // Valid in-repo relative link must NOT be reported.
        assert!(
            !report.errors.iter().any(|e| e.contains("my%20guide.md")),
            "valid in-repo link was rejected: {:?}",
            report.errors
        );

        // Both existing and missing outside YAML paths get the exact same error shape.
        assert!(report.errors.contains(
            &".context/graph/knowledge_graph.yaml: missing path '../outside/canary.txt'"
                .to_string()
        ));
        assert!(report.errors.contains(
            &".context/graph/knowledge_graph.yaml: missing path '../outside/nonexistent.txt'"
                .to_string()
        ));
        assert!(report.errors.contains(&format!(
            ".context/graph/knowledge_graph.yaml: missing path '{existing_abs}'"
        )));
        assert!(report.errors.contains(&format!(
            ".context/graph/knowledge_graph.yaml: missing path '{missing_abs}'"
        )));

        // Both existing and missing outside Markdown links (including percent-encoded) get the exact same error shape.
        assert!(report
            .errors
            .contains(&".context/index.md: broken link '../../outside/canary.txt'".to_string()));
        assert!(report.errors.contains(
            &".context/index.md: broken link '../../outside/nonexistent.txt'".to_string()
        ));
        assert!(report.errors.contains(
            &".context/index.md: broken link '%2E%2E/%2E%2E/outside/canary.txt'".to_string()
        ));
        assert!(report
            .errors
            .contains(&format!(".context/index.md: broken link '{existing_abs}'")));
        assert!(report
            .errors
            .contains(&format!(".context/index.md: broken link '{missing_abs}'")));
        assert!(report
            .errors
            .contains(&format!(".context/index.md: broken link '{encoded_abs}'")));
    }

    #[cfg(unix)]
    #[test]
    fn blocks_symlinks_cyclic_dirs_and_allows_symlinked_workspace_parent() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let real_ws = dir.path().join("real_workspace");
        let outside = dir.path().join("outside");
        fs::create_dir_all(real_ws.join(".context/graph")).unwrap();
        fs::create_dir_all(real_ws.join("docs")).unwrap();
        fs::create_dir_all(&outside).unwrap();

        fs::write(real_ws.join("docs/my guide.md"), "# guide\n").unwrap();
        fs::write(outside.join("canary.txt"), "SECRET_CANARY\n").unwrap();
        fs::write(
            outside.join("outside_invalid.yaml"),
            "invalid: [unterminated\n",
        )
        .unwrap();

        // Symlinked YAML inside .context pointing to outside invalid YAML.
        symlink(
            outside.join("outside_invalid.yaml"),
            real_ws.join(".context/escaped.yaml"),
        )
        .unwrap();
        // Cyclic directory symlink inside .context.
        symlink(real_ws.join(".context"), real_ws.join(".context/loop_dir")).unwrap();
        // Symlinked root shim.
        symlink(outside.join("canary.txt"), real_ws.join("AGENTS.md")).unwrap();
        // Symlinked file inside workspace referenced from YAML and Markdown.
        symlink(outside.join("canary.txt"), real_ws.join("docs/linked.txt")).unwrap();

        fs::write(
            real_ws.join(".context/graph/knowledge_graph.yaml"),
            "version: 1\nnodes:\n  - id: docs\n    path: docs\n    files:\n      - docs/linked.txt\n",
        )
        .unwrap();
        fs::write(
            real_ws.join(".context/index.md"),
            "# Index\nSee [guide](../docs/my%20guide.md) and [linked](../docs/linked.txt).\n",
        )
        .unwrap();

        let report = run_verify_context(&real_ws).unwrap();
        assert!(!report.ok);
        assert_eq!(report.yaml_files_checked, 1);
        assert_eq!(report.markdown_files_checked, 1);

        // Escaped YAML symlink must be reported as a symlink and NEVER parsed.
        assert!(report
            .errors
            .contains(&".context/escaped.yaml: symlink is not allowed".to_string()));
        assert!(
            !report
                .errors
                .iter()
                .any(|e| e.contains("escaped.yaml") && e.contains("invalid YAML")),
            "outside YAML was parsed: {:?}",
            report.errors
        );

        // Cyclic directory symlink and root shim symlink rejected cleanly.
        assert!(report
            .errors
            .contains(&".context/loop_dir: symlink is not allowed".to_string()));
        assert!(report
            .errors
            .contains(&"AGENTS.md: symlink is not allowed".to_string()));

        // Symlinked target referenced in YAML and Markdown is treated as missing/broken.
        assert!(report.errors.contains(
            &".context/graph/knowledge_graph.yaml: missing path 'docs/linked.txt'".to_string()
        ));
        assert!(report
            .errors
            .contains(&".context/index.md: broken link '../docs/linked.txt'".to_string()));

        // Valid in-repo relative link still passes.
        assert!(!report.errors.iter().any(|e| e.contains("my%20guide.md")));

        // Verify symlinked `.context` directory itself is rejected.
        let sym_ctx_ws = dir.path().join("sym_ctx_ws");
        fs::create_dir_all(&sym_ctx_ws).unwrap();
        symlink(&outside, sym_ctx_ws.join(".context")).unwrap();
        let sym_ctx_report = run_verify_context(&sym_ctx_ws).unwrap();
        assert!(!sym_ctx_report.ok);
        assert!(sym_ctx_report
            .errors
            .contains(&".context: symlink is not allowed".to_string()));

        // Verify accessing a clean workspace through a symlinked parent directory (e.g. macOS /var -> /private/var) works.
        let clean_ws = dir.path().join("clean_ws");
        fs::create_dir_all(clean_ws.join(".context/graph")).unwrap();
        fs::create_dir_all(clean_ws.join("docs")).unwrap();
        fs::write(clean_ws.join("docs/my guide.md"), "# guide\n").unwrap();
        fs::write(
            clean_ws.join(".context/graph/knowledge_graph.yaml"),
            "version: 1\nnodes:\n  - id: docs\n    path: docs\n",
        )
        .unwrap();
        fs::write(
            clean_ws.join(".context/index.md"),
            "See [guide](../docs/my%20guide.md).\n",
        )
        .unwrap();
        let ws_alias = dir.path().join("var_link_ws");
        symlink(&clean_ws, &ws_alias).unwrap();

        let alias_report = run_verify_context(&ws_alias).unwrap();
        assert!(
            alias_report.ok,
            "unexpected errors via symlinked workspace parent: {:?}",
            alias_report.errors
        );
        assert_eq!(alias_report.yaml_files_checked, 1);
        assert_eq!(alias_report.markdown_files_checked, 1);
    }
}
