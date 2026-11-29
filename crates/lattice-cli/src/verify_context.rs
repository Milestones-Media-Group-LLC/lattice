use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_yaml::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyContextReport {
    pub ok: bool,
    pub yaml_files_checked: usize,
    pub markdown_files_checked: usize,
    pub errors: Vec<String>,
}

pub fn run_verify_context(root: &Path) -> Result<VerifyContextReport> {
    let mut errors = Vec::new();
    let context_dir = root.join(".context");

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
        let parsed: Value = match serde_yaml::from_str(&raw) {
            Ok(v) => v,
            Err(e) => {
                errors.push(format!("{rel}: invalid YAML: {e}"));
                continue;
            }
        };
        let fname = yaml_path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let keys: &[&str] = match fname {
            "registry.yaml" => &["authority", "implementation", "verification"],
            "knowledge_graph.yaml" => &["path", "files", "tests"],
            "board.yaml" => &["scope"],
            _ => &[],
        };
        if !keys.is_empty() {
            walk_yaml(root, &parsed, keys, &rel, &mut errors);
        }
    }

    let mut md_files = BTreeSet::new();
    for top in ["AGENTS.md", "GEMINI.md", "CLAUDE.md", "README.md"] {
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
            if target.starts_with('#')
                || target.contains("://")
                || target.starts_with("mailto:")
                || target.starts_with("git@")
            {
                continue;
            }
            let clean = target
                .split('#')
                .next()
                .unwrap_or(&target)
                .split('?')
                .next()
                .unwrap_or(&target);
            if !clean.is_empty() && !parent.join(clean).exists() {
                errors.push(format!("{rel}: broken link '{target}'"));
            }
        }
    }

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

fn display_rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}
