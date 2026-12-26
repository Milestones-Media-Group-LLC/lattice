use anyhow::{anyhow, bail, Result};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Enforces canonical workspace root confinement for MCP tool read and write paths.
///
/// Error messages intentionally omit host filesystem paths to avoid leaking directory
/// layout details over JSON-RPC or HTTP responses.
#[derive(Debug, Clone)]
pub struct WorkspacePathGuard {
    root: Arc<PathBuf>,
}

impl WorkspacePathGuard {
    /// Canonicalizes `root` once and verifies it is an existing directory.
    pub fn new(root: &Path) -> Result<Self> {
        let canonical = fs::canonicalize(root)
            .map_err(|_| anyhow!("workspace root does not exist or cannot be accessed"))?;
        if !canonical.is_dir() {
            bail!("workspace root must be a directory");
        }
        Ok(Self {
            root: Arc::new(canonical),
        })
    }

    /// Returns the canonicalized workspace root path.
    pub fn root(&self) -> &Path {
        self.root.as_path()
    }

    /// Resolves a read path (relative to workspace root or absolute), canonicalizes it,
    /// and verifies the canonical target resides inside the workspace root.
    pub fn resolve_read_path(&self, raw: &Path) -> Result<PathBuf> {
        if raw.as_os_str().is_empty() {
            bail!("path must not be empty");
        }
        let candidate = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            self.root.join(raw)
        };
        let canonical = fs::canonicalize(&candidate)
            .map_err(|_| anyhow!("path does not exist or cannot be accessed within workspace"))?;
        if !canonical.starts_with(self.root.as_path()) {
            bail!("path escapes workspace boundary");
        }
        Ok(canonical)
    }

    /// Resolves a write path (which may not exist yet):
    /// - Rejects any `..` traversal components.
    /// - Canonicalizes the deepest existing ancestor (detecting dangling symlinks).
    /// - Verifies the ancestor starts with the workspace root and no existing component
    ///   escapes the workspace via a symlink.
    pub fn resolve_write_path(&self, raw: &Path) -> Result<PathBuf> {
        if raw.as_os_str().is_empty() {
            bail!("path must not be empty");
        }
        for comp in raw.components() {
            if matches!(comp, Component::ParentDir) {
                bail!("write path must not contain '..' traversal components");
            }
        }

        let joined = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            self.root.join(raw)
        };

        // Strip `.` components while preserving prefixes/root/normal segments.
        let mut normalized = PathBuf::new();
        for comp in joined.components() {
            match comp {
                Component::CurDir => {}
                Component::ParentDir => {
                    bail!("write path must not contain '..' traversal components");
                }
                other => normalized.push(other.as_os_str()),
            }
        }

        let mut existing = normalized.as_path();
        let mut missing_tail = Vec::new();
        loop {
            match fs::symlink_metadata(existing) {
                Ok(_) => break,
                Err(_) => {
                    let Some(name) = existing.file_name() else {
                        bail!("path escapes workspace boundary");
                    };
                    missing_tail.push(name.to_os_string());
                    let Some(parent) = existing.parent() else {
                        bail!("path escapes workspace boundary");
                    };
                    if parent.as_os_str().is_empty() {
                        bail!("path escapes workspace boundary");
                    }
                    existing = parent;
                }
            }
        }

        // Canonicalize the deepest existing ancestor; fails on dangling symlinks as well.
        let canonical_existing = fs::canonicalize(existing)
            .map_err(|_| anyhow!("write path target cannot be resolved within workspace"))?;
        if !canonical_existing.starts_with(self.root.as_path()) {
            bail!("path escapes workspace boundary");
        }

        // Verify no existing intermediate component under the workspace root is a symlink
        // whose target escapes the workspace boundary.
        let mut cursor = existing;
        loop {
            if let Ok(meta) = fs::symlink_metadata(cursor) {
                if meta.file_type().is_symlink() {
                    let resolved = fs::canonicalize(cursor).map_err(|_| {
                        anyhow!("symlink target cannot be resolved within workspace")
                    })?;
                    if !resolved.starts_with(self.root.as_path()) {
                        bail!("symlink target escapes workspace boundary");
                    }
                }
            }
            if cursor == self.root.as_path() {
                break;
            }
            let Some(parent) = cursor.parent() else {
                break;
            };
            if parent == cursor || !parent.starts_with(self.root.as_path()) {
                break;
            }
            cursor = parent;
        }

        let mut out = canonical_existing;
        for seg in missing_tail.into_iter().rev() {
            out.push(seg);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn resolves_valid_relative_and_absolute_paths_inside_workspace() {
        let dir = tempdir().unwrap();
        let ws = dir.path().join("workspace");
        fs::create_dir_all(ws.join("src")).unwrap();
        let file = ws.join("src/lib.rs");
        fs::write(&file, "pub fn ok() {}\n").unwrap();

        let guard = WorkspacePathGuard::new(&ws).unwrap();

        let rel_read = guard.resolve_read_path(Path::new("src/lib.rs")).unwrap();
        assert_eq!(rel_read, fs::canonicalize(&file).unwrap());

        let abs_read = guard.resolve_read_path(&file).unwrap();
        assert_eq!(abs_read, fs::canonicalize(&file).unwrap());

        let rel_write = guard
            .resolve_write_path(Path::new(".lattice/nested/out"))
            .unwrap();
        assert!(rel_write.starts_with(guard.root()));
        assert!(rel_write.ends_with(".lattice/nested/out"));

        let abs_write = guard.resolve_write_path(&ws.join("reports/html")).unwrap();
        assert!(abs_write.starts_with(guard.root()));
        assert!(abs_write.ends_with("reports/html"));
    }

    #[test]
    fn rejects_traversal_and_outside_absolute_paths_without_leaking_host_paths() {
        let dir = tempdir().unwrap();
        let ws = dir.path().join("workspace");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let secret = outside.join("secret.yaml");
        fs::write(&secret, "key: val\n").unwrap();

        let guard = WorkspacePathGuard::new(&ws).unwrap();
        let ws_str = guard.root().display().to_string();
        let outside_str = fs::canonicalize(&outside).unwrap().display().to_string();

        for bad_read in [
            Path::new("../outside/secret.yaml"),
            secret.as_path(),
            Path::new(""),
        ] {
            let err = guard.resolve_read_path(bad_read).unwrap_err().to_string();
            assert!(!err.contains(&ws_str), "error leaked workspace root: {err}");
            assert!(
                !err.contains(&outside_str),
                "error leaked outside path: {err}"
            );
        }

        for bad_write in [
            Path::new("../outside/graph.json"),
            Path::new("sub/../../outside/graph.json"),
            outside.join("graph.json").as_path(),
            Path::new(""),
        ] {
            let err = guard.resolve_write_path(bad_write).unwrap_err().to_string();
            assert!(!err.contains(&ws_str), "error leaked workspace root: {err}");
            assert!(
                !err.contains(&outside_str),
                "error leaked outside path: {err}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_escaping_and_dangling_symlinks_but_allows_internal_symlinks() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let ws = dir.path().join("workspace");
        let outside = dir.path().join("outside");
        fs::create_dir_all(ws.join("real_dir")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(ws.join("real_dir/ok.rs"), "pub fn ok() {}\n").unwrap();
        fs::write(outside.join("secret.rs"), "pub fn secret() {}\n").unwrap();

        symlink(&outside, ws.join("escape_dir")).unwrap();
        symlink(outside.join("secret.rs"), ws.join("escape_file.rs")).unwrap();
        symlink(outside.join("nonexistent"), ws.join("dangling_escape")).unwrap();
        symlink(ws.join("real_dir"), ws.join("internal_link")).unwrap();

        let guard = WorkspacePathGuard::new(&ws).unwrap();

        assert!(guard
            .resolve_read_path(Path::new("escape_file.rs"))
            .is_err());
        assert!(guard
            .resolve_read_path(Path::new("escape_dir/secret.rs"))
            .is_err());
        assert!(guard
            .resolve_write_path(Path::new("escape_dir/new_dir/graph.json"))
            .is_err());
        assert!(guard
            .resolve_write_path(Path::new("dangling_escape/graph.json"))
            .is_err());
        assert!(guard
            .resolve_write_path(Path::new("dangling_escape"))
            .is_err());

        // Internal symlinks staying inside workspace remain valid.
        let ok_read = guard
            .resolve_read_path(Path::new("internal_link/ok.rs"))
            .unwrap();
        assert!(ok_read.starts_with(guard.root()));

        let ok_write = guard
            .resolve_write_path(Path::new("internal_link/new_out/graph.json"))
            .unwrap();
        assert!(ok_write.starts_with(guard.root()));
    }
}
