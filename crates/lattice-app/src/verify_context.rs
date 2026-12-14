use anyhow::{Context, Result};
use lattice_core::VerifyContextReport;
use serde_yaml_ng::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Validates `.context/` YAML syntax & repository-relative paths, local Markdown links
/// across root shims/docs and `.context/`, and `git diff --check`.
pub fn run_verify_context(root: &Path) -> Result<VerifyContextReport> {
    let mut errors = Vec::new();
    let context_dir = root.join(".context");

    // 1. Validate `.context/**/*.yaml` syntax and path references
    let mut yaml_files = Vec::new();
    if context_dir.is_dir() {
        collect_ext(&context_dir, "yaml", &mut yaml_files)?;
        collect_ext(&context_dir, "yml", &mut yaml_files)?;
        yaml_files.sort();
    } else {
        errors.push("missing .context directory".to_string());
    }

    for yaml_path in &yaml_files {
        let rel = display_rel(root, yaml_path);
        let raw = match fs::read_to_string(yaml_path) {
            Ok(s) => s,
            Err(e) => {
                errors.push(format!("{rel}: read error: {e}"));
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
        let fname = yaml_path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let keys: &[&str] = match fname {
            "registry.yaml" => &["authority", "implementation", "verification"],
            "knowledge_graph.yaml" => &["path", "files", "tests", "context_entrypoint"],
            "board.yaml" => &["scope"],
            _ => &[],
        };
        if !keys.is_empty() {
            walk_yaml(root, &parsed, keys, &rel, &mut errors);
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
        let p = root.join(top);
        if p.is_file() {
            md_files.insert(p);
        }
    }
    if context_dir.is_dir() {
        let mut ctx_md = Vec::new();
        collect_ext(&context_dir, "md", &mut ctx_md)?;
        for p in ctx_md {
            md_files.insert(p);
        }
    }

    for md_path in &md_files {
        let rel = display_rel(root, md_path);
        let raw = match fs::read_to_string(md_path) {
            Ok(s) => s,
            Err(e) => {
                errors.push(format!("{rel}: read error: {e}"));
                continue;
            }
        };
        let stripped = strip_fences(&raw);
        let parent = md_path.parent().unwrap_or(root);
        for target in extract_md_links(&stripped) {
            if is_external_or_anchor(&target) {
                continue;
            }
            let clean = strip_query_and_fragment(&target);
            if clean.is_empty() {
                continue;
            }
            let decoded = percent_decode(clean);
            let resolved = parent.join(&decoded);
            if !resolved.exists() {
                errors.push(format!("{rel}: broken link '{target}'"));
            }
        }
    }

    // 3. Check for whitespace errors / conflict markers when inside a git repo
    if root.join(".git").exists() {
        let out = Command::new("git")
            .current_dir(root)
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

fn collect_ext(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_ext(&path, ext, out)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some(ext) {
            out.push(path);
        }
    }
    Ok(())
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

fn check_path_val(root: &Path, v: &Value, src: &str, errs: &mut Vec<String>) {
    match v {
        Value::String(s) if !s.is_empty() => {
            if !root.join(s).exists() {
                errs.push(format!("{src}: missing path '{s}'"));
            }
        }
        Value::Sequence(seq) => {
            for item in seq {
                if let Value::String(s) = item {
                    if !s.is_empty() && !root.join(s).exists() {
                        errs.push(format!("{src}: missing path '{s}'"));
                    }
                }
            }
        }
        _ => {}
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
                    .trim()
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

fn display_rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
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
}
