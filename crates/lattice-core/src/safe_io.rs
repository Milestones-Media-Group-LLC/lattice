use anyhow::{anyhow, bail, Context, Result};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg(unix)]
const O_NOFOLLOW_FLAG: i32 = {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(target_arch = "aarch64", target_arch = "arm")
    ))]
    {
        0x10000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "x86",
            target_arch = "x86_64",
            target_arch = "riscv64",
            target_arch = "riscv32",
            target_arch = "s390x",
            target_arch = "loongarch64"
        )
    ))]
    {
        0x20000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "openbsd",
        target_os = "netbsd",
        all(
            any(target_os = "linux", target_os = "android"),
            any(
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "x86",
                target_arch = "x86_64",
                target_arch = "riscv64",
                target_arch = "riscv32",
                target_arch = "s390x",
                target_arch = "loongarch64"
            )
        )
    )))]
    {
        0
    }
};

#[cfg(unix)]
fn open_read_nofollow(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;

    let mut opts = OpenOptions::new();
    opts.read(true);
    if O_NOFOLLOW_FLAG != 0 {
        opts.custom_flags(O_NOFOLLOW_FLAG);
    }
    opts.open(path)
}

#[cfg(not(unix))]
fn open_read_nofollow(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).open(path)
}

#[cfg(unix)]
fn open_create_new_nofollow(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    if O_NOFOLLOW_FLAG != 0 {
        opts.custom_flags(O_NOFOLLOW_FLAG);
    }
    opts.open(path)
}

#[cfg(not(unix))]
fn open_create_new_nofollow(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

fn collect_normal_relative_components(rel_path: &Path) -> Option<Vec<&std::ffi::OsStr>> {
    if rel_path.as_os_str().is_empty() || rel_path.is_absolute() {
        return None;
    }
    let mut parts = Vec::new();
    for comp in rel_path.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => parts.push(seg),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts)
}

/// Returns `true` iff `rel_path` is a non-empty relative path under `root_canonical` where:
/// - no component is a symbolic link (`fs::symlink_metadata`),
/// - the leaf entry is a regular file, and
/// - the canonicalized leaf path starts with `root_canonical`.
pub fn is_confined_regular_file(root_canonical: &Path, rel_path: &Path) -> bool {
    let Some(parts) = collect_normal_relative_components(rel_path) else {
        return false;
    };

    let mut cur = root_canonical.to_path_buf();
    let last_idx = parts.len() - 1;
    for (idx, seg) in parts.into_iter().enumerate() {
        cur.push(seg);
        let Ok(meta) = fs::symlink_metadata(&cur) else {
            return false;
        };
        if meta.file_type().is_symlink() {
            return false;
        }
        if idx == last_idx {
            if !meta.is_file() {
                return false;
            }
        } else if !meta.is_dir() {
            return false;
        }
    }

    match fs::canonicalize(&cur) {
        Ok(canonical) => canonical.starts_with(root_canonical),
        Err(_) => false,
    }
}

/// Safely reads a regular file at `rel_path` under `root_canonical`.
///
/// Returns `Ok(None)` if the path is invalid, missing, a symlink (at any component), not a
/// regular file, escapes `root_canonical`, or exceeds `max_bytes`.
/// On Unix, opens the file with `O_NOFOLLOW` to prevent TOCTOU symlink swaps.
pub fn read_confined_file(
    root_canonical: &Path,
    rel_path: &Path,
    max_bytes: Option<u64>,
) -> Result<Option<Vec<u8>>> {
    let Some(parts) = collect_normal_relative_components(rel_path) else {
        return Ok(None);
    };

    let mut cur = root_canonical.to_path_buf();
    let last_idx = parts.len() - 1;
    for (idx, seg) in parts.into_iter().enumerate() {
        cur.push(seg);
        let meta = match fs::symlink_metadata(&cur) {
            Ok(m) => m,
            Err(_) => return Ok(None),
        };
        if meta.file_type().is_symlink() {
            return Ok(None);
        }
        if idx == last_idx {
            if !meta.is_file() {
                return Ok(None);
            }
            if let Some(limit) = max_bytes {
                if meta.len() > limit {
                    return Ok(None);
                }
            }
        } else if !meta.is_dir() {
            return Ok(None);
        }
    }

    let Ok(canonical) = fs::canonicalize(&cur) else {
        return Ok(None);
    };
    if !canonical.starts_with(root_canonical) {
        return Ok(None);
    }

    let mut file = match open_read_nofollow(&cur) {
        Ok(f) => f,
        Err(_) => return Ok(None),
    };
    let fd_meta = match file.metadata() {
        Ok(m) => m,
        Err(_) => return Ok(None),
    };
    if !fd_meta.is_file() {
        return Ok(None);
    }
    if let Some(limit) = max_bytes {
        if fd_meta.len() > limit {
            return Ok(None);
        }
    }

    let mut buf = Vec::new();
    if let Some(limit) = max_bytes {
        let mut handle = file.take(limit.saturating_add(1));
        handle
            .read_to_end(&mut buf)
            .with_context(|| format!("failed to read {}", cur.display()))?;
        if (buf.len() as u64) > limit {
            return Ok(None);
        }
    } else {
        file.read_to_end(&mut buf)
            .with_context(|| format!("failed to read {}", cur.display()))?;
    }

    Ok(Some(buf))
}

/// Reads a standalone file to a UTF-8 string only if it exists and is a regular non-symlink file.
///
/// Returns `Ok(None)` if the file does not exist or is a symbolic link or non-file.
pub fn read_non_symlink_to_string(path: &Path) -> Result<Option<String>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Ok(None),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(None);
    }
    let mut file = match open_read_nofollow(path) {
        Ok(f) => f,
        Err(_) => return Ok(None),
    };
    let fd_meta = match file.metadata() {
        Ok(m) => m,
        Err(_) => return Ok(None),
    };
    if !fd_meta.is_file() {
        return Ok(None);
    }
    let mut out = String::new();
    file.read_to_string(&mut out)
        .with_context(|| format!("failed to read {}", path.display()))?;
    Ok(Some(out))
}

/// Reads all bytes from `path`, rejecting symbolic links and non-regular files.
///
/// On Unix, opens the file with `O_NOFOLLOW` to prevent TOCTOU symlink swaps.
pub fn read_non_symlink_bytes(path: &Path) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)
        .with_context(|| format!("failed to inspect {}", path.display()))?;
    if meta.file_type().is_symlink() {
        bail!("refusing to read symlink: {}", path.display());
    }
    if !meta.is_file() {
        bail!("refusing to read non-regular file: {}", path.display());
    }
    let mut file =
        open_read_nofollow(path).with_context(|| format!("failed to open {}", path.display()))?;
    let fd_meta = file
        .metadata()
        .with_context(|| format!("failed to inspect opened file {}", path.display()))?;
    if !fd_meta.is_file() {
        bail!("refusing to read non-regular file: {}", path.display());
    }
    let mut out = Vec::new();
    file.read_to_end(&mut out)
        .with_context(|| format!("failed to read {}", path.display()))?;
    Ok(out)
}

/// Reads up to `max_bytes` from `path`, rejecting symbolic links, non-regular files, and oversized files.
pub fn read_non_symlink_bytes_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)
        .with_context(|| format!("failed to inspect {}", path.display()))?;
    if meta.file_type().is_symlink() {
        bail!("refusing to read symlink: {}", path.display());
    }
    if !meta.is_file() {
        bail!("refusing to read non-regular file: {}", path.display());
    }
    if meta.len() > max_bytes {
        bail!(
            "refusing to read file exceeding {} bytes ({} bytes): {}",
            max_bytes,
            meta.len(),
            path.display()
        );
    }
    let file =
        open_read_nofollow(path).with_context(|| format!("failed to open {}", path.display()))?;
    let fd_meta = file
        .metadata()
        .with_context(|| format!("failed to inspect opened file {}", path.display()))?;
    if !fd_meta.is_file() {
        bail!("refusing to read non-regular file: {}", path.display());
    }
    if fd_meta.len() > max_bytes {
        bail!(
            "refusing to read file exceeding {} bytes ({} bytes): {}",
            max_bytes,
            fd_meta.len(),
            path.display()
        );
    }
    let mut out = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut out)
        .with_context(|| format!("failed to read {}", path.display()))?;
    if out.len() as u64 > max_bytes {
        bail!(
            "refusing to read file exceeding {} bytes: {}",
            max_bytes,
            path.display()
        );
    }
    Ok(out)
}

/// Ensures `dir` exists as a real (non-symlink) directory and returns its canonical path.
///
/// - If `dir` is relative, every existing component of `dir` is checked with `fs::symlink_metadata`.
/// - If `dir` exists, rejects it if it is a symlink or not a directory.
/// - If `dir` does not exist, locates the deepest existing ancestor, rejects it if it is a symlink
///   or not a directory, and creates each missing component one-by-one without traversing symlinks.
pub fn ensure_safe_dir(dir: &Path) -> Result<PathBuf> {
    if dir.as_os_str().is_empty() {
        bail!("output directory path must not be empty");
    }

    if dir.is_relative() {
        let mut prefix = PathBuf::new();
        for comp in dir.components() {
            match comp {
                Component::CurDir => continue,
                Component::ParentDir => prefix.push(".."),
                Component::Normal(seg) => {
                    prefix.push(seg);
                    match fs::symlink_metadata(&prefix) {
                        Ok(meta) => {
                            if meta.file_type().is_symlink() {
                                bail!(
                                    "refusing to traverse symlinked directory: {}",
                                    prefix.display()
                                );
                            }
                            if !meta.is_dir() {
                                bail!("path is not a directory: {}", prefix.display());
                            }
                        }
                        Err(err) if err.kind() == io::ErrorKind::NotFound => {
                            create_dir_checked(&prefix)?;
                        }
                        Err(err) => {
                            return Err(err).with_context(|| {
                                format!("failed to inspect directory {}", prefix.display())
                            });
                        }
                    }
                }
                Component::RootDir | Component::Prefix(_) => {}
            }
        }
        return fs::canonicalize(dir)
            .with_context(|| format!("failed to canonicalize directory {}", dir.display()));
    }

    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                bail!(
                    "refusing to write to symlinked directory: {}",
                    dir.display()
                );
            }
            if !meta.is_dir() {
                bail!("output path is not a directory: {}", dir.display());
            }
            fs::canonicalize(dir)
                .with_context(|| format!("failed to canonicalize directory {}", dir.display()))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let mut existing = dir;
            let mut missing_tail = Vec::new();
            loop {
                match fs::symlink_metadata(existing) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            bail!(
                                "refusing to traverse symlinked directory: {}",
                                existing.display()
                            );
                        }
                        if !meta.is_dir() {
                            bail!("parent path is not a directory: {}", existing.display());
                        }
                        break;
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        let name = existing.file_name().ok_or_else(|| {
                            anyhow!(
                                "cannot resolve existing ancestor for directory {}",
                                dir.display()
                            )
                        })?;
                        missing_tail.push(name.to_os_string());
                        existing = existing.parent().ok_or_else(|| {
                            anyhow!(
                                "cannot resolve existing ancestor for directory {}",
                                dir.display()
                            )
                        })?;
                    }
                    Err(e) => {
                        return Err(e).with_context(|| {
                            format!("failed to inspect directory {}", existing.display())
                        });
                    }
                }
            }

            let mut cur = fs::canonicalize(existing).with_context(|| {
                format!("failed to canonicalize directory {}", existing.display())
            })?;
            for seg in missing_tail.into_iter().rev() {
                cur.push(seg);
                create_dir_checked(&cur)?;
            }
            fs::canonicalize(&cur)
                .with_context(|| format!("failed to canonicalize directory {}", cur.display()))
        }
        Err(err) => {
            Err(err).with_context(|| format!("failed to inspect directory {}", dir.display()))
        }
    }
}

/// Ensures `rel_dir` under `base_canonical` exists without traversing any symlinks.
///
/// Rejects absolute paths, `..` traversal components, and any symlinked component under
/// `base_canonical`.
pub fn ensure_safe_dir_under(base_canonical: &Path, rel_dir: &Path) -> Result<PathBuf> {
    let mut cur = base_canonical.to_path_buf();
    for comp in rel_dir.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                cur.push(seg);
                match fs::symlink_metadata(&cur) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            bail!(
                                "refusing to traverse symlinked directory: {}",
                                cur.display()
                            );
                        }
                        if !meta.is_dir() {
                            bail!("path is not a directory: {}", cur.display());
                        }
                    }
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {
                        create_dir_checked(&cur)?;
                    }
                    Err(err) => {
                        return Err(err).with_context(|| {
                            format!("failed to inspect directory {}", cur.display())
                        });
                    }
                }
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!(
                    "directory path '{}' contains forbidden traversal component",
                    rel_dir.display()
                );
            }
        }
    }

    let canonical = fs::canonicalize(&cur)
        .with_context(|| format!("failed to canonicalize directory {}", cur.display()))?;
    if !canonical.starts_with(base_canonical) {
        bail!(
            "refusing to write outside base directory: {}",
            cur.display()
        );
    }
    Ok(canonical)
}

fn create_dir_checked(path: &Path) -> Result<()> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => {
            return Err(err)
                .with_context(|| format!("failed to create directory {}", path.display()));
        }
    }
    let meta = fs::symlink_metadata(path)
        .with_context(|| format!("failed to inspect directory {}", path.display()))?;
    if meta.file_type().is_symlink() {
        bail!(
            "refusing to traverse symlinked directory: {}",
            path.display()
        );
    }
    if !meta.is_dir() {
        bail!("path is not a directory: {}", path.display());
    }
    Ok(())
}

/// Rejects `target` if it already exists as a symbolic link or non-regular file.
///
/// Missing paths and existing regular files are accepted.
pub fn reject_symlink_or_non_regular_file(target: &Path) -> Result<()> {
    reject_symlink_target_file(target)
}

fn reject_symlink_target_file(target: &Path) -> Result<()> {
    match fs::symlink_metadata(target) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                bail!("refusing to overwrite symlink target: {}", target.display());
            }
            if !meta.is_file() {
                bail!(
                    "refusing to overwrite non-regular file target: {}",
                    target.display()
                );
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => {
            Err(err).with_context(|| format!("failed to inspect target path {}", target.display()))
        }
    }
}

fn write_atomic_in_verified_dir(
    verified_parent: &Path,
    file_name: &std::ffi::OsStr,
    display_target: &Path,
    bytes: &[u8],
) -> Result<()> {
    let target = verified_parent.join(file_name);
    reject_symlink_target_file(&target)?;

    let pid = std::process::id();
    let mut created: Option<(PathBuf, File)> = None;
    for _ in 0..64 {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(".lattice-tmp-{pid}-{seq}");
        let tmp_path = verified_parent.join(tmp_name);
        match open_create_new_nofollow(&tmp_path) {
            Ok(file) => {
                created = Some((tmp_path, file));
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(err).with_context(|| {
                    format!(
                        "failed to create temporary file in {}",
                        verified_parent.display()
                    )
                });
            }
        }
    }

    let (tmp_path, mut file) = created.ok_or_else(|| {
        anyhow!(
            "failed to allocate temporary file in {}",
            verified_parent.display()
        )
    })?;

    let write_res = (|| -> Result<()> {
        file.write_all(bytes)
            .with_context(|| format!("failed to write temporary file {}", tmp_path.display()))?;
        file.flush()
            .with_context(|| format!("failed to flush temporary file {}", tmp_path.display()))?;
        drop(file);

        // Re-verify target is not a symlink right before atomic rename so we fail fast
        // instead of silently replacing a symlink.
        reject_symlink_target_file(&target)?;

        fs::rename(&tmp_path, &target)
            .with_context(|| format!("failed to write {}", display_target.display()))?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }

    write_res
}

/// Atomically writes `bytes` to `path`, rejecting any symlinked parent or target file.
pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let file_name = path
        .file_name()
        .ok_or_else(|| anyhow!("target path '{}' has no file name", path.display()))?;
    reject_symlink_target_file(path)?;

    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let verified_parent = ensure_safe_dir(parent)?;
    write_atomic_in_verified_dir(&verified_parent, file_name, path, bytes)
}

/// Atomically writes `bytes` to `out_dir.join(rel_path)`, rejecting any symlinked `out_dir`,
/// intermediate parent component of `rel_path`, or target file.
///
/// Returns `out_dir.join(rel_path)` on success.
pub fn write_file_under_dir(out_dir: &Path, rel_path: &Path, bytes: &[u8]) -> Result<PathBuf> {
    let Some(parts) = collect_normal_relative_components(rel_path) else {
        bail!(
            "output relative path '{}' must be a non-empty relative path without traversal",
            rel_path.display()
        );
    };

    let canonical_out = ensure_safe_dir(out_dir)?;
    let (dir_parts, file_name) = (&parts[..parts.len() - 1], parts[parts.len() - 1]);

    let mut rel_parent = PathBuf::new();
    for seg in dir_parts {
        rel_parent.push(seg);
    }
    let verified_parent = if rel_parent.as_os_str().is_empty() {
        canonical_out.clone()
    } else {
        ensure_safe_dir_under(&canonical_out, &rel_parent)?
    };

    let display_target = out_dir.join(rel_path);
    write_atomic_in_verified_dir(&verified_parent, file_name, &display_target, bytes)?;
    Ok(display_target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn atomic_write_creates_nested_dirs_and_overwrites_regular_file() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("nested/sub/out.json");
        write_file_atomic(&target, b"first").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first");

        write_file_atomic(&target, b"second").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_on_confined_read_and_allows_symlinked_root_boundary() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let real_root = dir.path().join("real_repo");
        let outside = dir.path().join("outside");
        fs::create_dir_all(real_root.join("src")).unwrap();
        fs::create_dir_all(&outside).unwrap();

        fs::write(real_root.join("src/ok.rs"), b"pub fn ok() {}\n").unwrap();
        fs::write(outside.join("secret.yaml"), b"CANARY: secret\n").unwrap();
        symlink(outside.join("secret.yaml"), real_root.join("escape.yaml")).unwrap();
        symlink(real_root.join("src/ok.rs"), real_root.join("internal.rs")).unwrap();
        symlink(&outside, real_root.join("escape_dir")).unwrap();

        // Access repo through a symlinked root boundary (like macOS /var -> /private/var).
        let symlinked_root = dir.path().join("var_link");
        symlink(&real_root, &symlinked_root).unwrap();
        let canonical_root = fs::canonicalize(&symlinked_root).unwrap();

        assert!(is_confined_regular_file(
            &canonical_root,
            Path::new("src/ok.rs")
        ));
        assert!(!is_confined_regular_file(
            &canonical_root,
            Path::new("escape.yaml")
        ));
        assert!(!is_confined_regular_file(
            &canonical_root,
            Path::new("internal.rs")
        ));
        assert!(!is_confined_regular_file(
            &canonical_root,
            Path::new("escape_dir/secret.yaml")
        ));

        let ok_bytes = read_confined_file(&canonical_root, Path::new("src/ok.rs"), Some(1024))
            .unwrap()
            .unwrap();
        assert_eq!(ok_bytes, b"pub fn ok() {}\n");

        assert!(
            read_confined_file(&canonical_root, Path::new("escape.yaml"), Some(1024))
                .unwrap()
                .is_none()
        );
        assert!(
            read_confined_file(&canonical_root, Path::new("internal.rs"), Some(1024))
                .unwrap()
                .is_none()
        );
        assert!(read_confined_file(
            &canonical_root,
            Path::new("escape_dir/secret.yaml"),
            Some(1024)
        )
        .unwrap()
        .is_none());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_output_dir_intermediate_dir_and_target_file() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let repo = dir.path().join("repo");
        let outside = dir.path().join("outside");
        fs::create_dir_all(repo.join(".lattice")).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let canary_file = outside.join("canary.txt");
        fs::write(&canary_file, b"ORIGINAL_CANARY\n").unwrap();

        // 1. Symlinked target file
        let linked_file = repo.join(".lattice/graph.json");
        symlink(&canary_file, &linked_file).unwrap();
        let err = write_file_atomic(&linked_file, b"OVERWRITTEN").unwrap_err();
        assert!(err.to_string().contains("symlink"));
        assert_eq!(fs::read(&canary_file).unwrap(), b"ORIGINAL_CANARY\n");

        // 2. Symlinked out_dir
        let linked_out_dir = repo.join("out_link");
        symlink(&outside, &linked_out_dir).unwrap();
        let err = write_file_under_dir(&linked_out_dir, Path::new("graph.json"), b"OVERWRITTEN")
            .unwrap_err();
        assert!(err.to_string().contains("symlink"));
        assert!(!outside.join("graph.json").exists());

        // 3. Symlinked intermediate directory under out_dir
        let sub_link = repo.join(".lattice/obsidian");
        symlink(&outside, &sub_link).unwrap();
        let err = write_file_under_dir(
            &repo.join(".lattice"),
            Path::new("obsidian/INDEX.md"),
            b"OVERWRITTEN",
        )
        .unwrap_err();
        assert!(err.to_string().contains("symlink"));
        assert!(!outside.join("INDEX.md").exists());

        // 4. read_non_symlink_bytes accepts regular files and rejects symlinks/directories
        let regular = repo.join(".lattice/regular.bin");
        fs::write(&regular, b"\x01\x02\x03").unwrap();
        assert_eq!(read_non_symlink_bytes(&regular).unwrap(), b"\x01\x02\x03");
        let err = read_non_symlink_bytes(&linked_file).unwrap_err();
        assert!(format!("{err:#}").contains("symlink"));
        let err = read_non_symlink_bytes(&repo.join(".lattice")).unwrap_err();
        assert!(format!("{err:#}").contains("non-regular file"));
    }
}
