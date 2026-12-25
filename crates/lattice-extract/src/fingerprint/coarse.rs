//! Layer 1 (Coarse): O(1) boundary & magic-header gate (shebangs, exact filenames, extensions).
//!
//! Resolves unambiguous files immediately without paying for 5-ridge extraction, while
//! escalating ambiguous extensions (`.h`, `.ts`), extensionless files, and magic-header
//! contradictions (`<?xml`, `<?php`) to Layer 2 (Medium).

use lattice_core::LanguageFingerprint;
use std::collections::BTreeSet;
use std::path::Path;

/// Outcome of Layer 1 (Coarse) boundary evaluation.
pub(crate) enum CoarseVerdict {
    /// Unambiguous boundary match with zero header contradiction: short-circuit at Coarse.
    FastPath {
        lang_idx: usize,
        belief: f32,
        candidate: String,
    },
    /// Narrowed candidate subset (or forced Medium verification) with a Dempster-Shafer prior.
    Shortlist {
        focal: BTreeSet<usize>,
        mass: f32,
        hard_prior: bool,
        candidate: String,
    },
    /// No trustworthy Coarse prior (extensionless, unknown extension, or header contradiction).
    EscalateAll { candidate: String },
}

#[derive(Clone, Copy)]
struct CoarsePolicy {
    mass: f32,
    hard_prior: bool,
    magic: Option<&'static str>,
    always_verify_medium: bool,
}

pub(crate) fn evaluate_coarse(
    fingerprints: &[LanguageFingerprint],
    rel_path: Option<&str>,
    source: &str,
    always_verify_medium: bool,
) -> CoarseVerdict {
    let shebang = parse_shebang(source);
    let magic = detect_magic_header(source);
    if let Some(sb) = shebang.as_deref() {
        let hits = match_indices(fingerprints, |fp| {
            fp.shebang_interpreters.iter().any(|s| s == sb)
        });
        if !hits.is_empty() {
            return resolve_hits(
                fingerprints,
                hits,
                CoarsePolicy {
                    mass: 0.95,
                    hard_prior: true,
                    magic,
                    always_verify_medium,
                },
            );
        }
    }
    if let Some(fname) = rel_path.and_then(|p| Path::new(p).file_name().and_then(|n| n.to_str())) {
        let hits = match_indices(fingerprints, |fp| fp.filenames.iter().any(|f| f == fname));
        if !hits.is_empty() {
            return resolve_hits(
                fingerprints,
                hits,
                CoarsePolicy {
                    mass: 0.95,
                    hard_prior: true,
                    magic,
                    always_verify_medium,
                },
            );
        }
    }
    let ext = rel_path.and_then(|p| {
        Path::new(p)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
    });
    evaluate_extension(
        fingerprints,
        ext.as_deref(),
        CoarsePolicy {
            mass: 0.90,
            hard_prior: false,
            magic,
            always_verify_medium,
        },
    )
}

fn evaluate_extension(
    fingerprints: &[LanguageFingerprint],
    ext_opt: Option<&str>,
    pol: CoarsePolicy,
) -> CoarseVerdict {
    let Some(ext) = ext_opt else {
        return CoarseVerdict::EscalateAll {
            candidate: String::new(),
        };
    };
    let exact = match_indices(fingerprints, |fp| fp.extensions.iter().any(|e| e == ext));
    let ambig = match_indices(fingerprints, |fp| {
        fp.ambiguous_extensions.iter().any(|e| e == ext)
    });
    if !exact.is_empty() && ambig.is_empty() {
        return resolve_hits(fingerprints, exact, pol);
    }
    let union: BTreeSet<usize> = exact.union(&ambig).copied().collect();
    if union.is_empty() {
        CoarseVerdict::EscalateAll {
            candidate: String::new(),
        }
    } else {
        CoarseVerdict::Shortlist {
            focal: union,
            mass: 0.80,
            hard_prior: false,
            candidate: String::new(),
        }
    }
}

fn resolve_hits(
    fingerprints: &[LanguageFingerprint],
    hits: BTreeSet<usize>,
    pol: CoarsePolicy,
) -> CoarseVerdict {
    if hits.len() == 1 {
        let idx = *hits.iter().next().unwrap();
        let candidate = fingerprints[idx].language.clone();
        if let Some(m) = pol.magic {
            if m != candidate {
                return CoarseVerdict::EscalateAll { candidate };
            }
        }
        if !pol.always_verify_medium {
            return CoarseVerdict::FastPath {
                lang_idx: idx,
                belief: pol.mass,
                candidate,
            };
        }
        return CoarseVerdict::Shortlist {
            focal: hits,
            mass: pol.mass,
            hard_prior: pol.hard_prior,
            candidate,
        };
    }
    CoarseVerdict::Shortlist {
        focal: hits,
        mass: pol.mass,
        hard_prior: pol.hard_prior,
        candidate: String::new(),
    }
}

fn match_indices(
    fingerprints: &[LanguageFingerprint],
    pred: impl Fn(&LanguageFingerprint) -> bool,
) -> BTreeSet<usize> {
    fingerprints
        .iter()
        .enumerate()
        .filter(|(_, fp)| pred(fp))
        .map(|(i, _)| i)
        .collect()
}

fn parse_shebang(source: &str) -> Option<String> {
    let first = source.lines().next()?.trim();
    let body = first.strip_prefix("#!")?.trim();
    let mut parts = body.split_whitespace();
    let cmd = parts.next()?;
    let bin = cmd.rsplit('/').next().unwrap_or(cmd);
    let interp = if bin == "env" {
        parts.find(|tok| !tok.starts_with('-'))?
    } else {
        bin
    };
    Some(interp.to_ascii_lowercase())
}

fn detect_magic_header(source: &str) -> Option<&'static str> {
    let first = source
        .lines()
        .take(4)
        .map(str::trim_start)
        .find(|line| !line.is_empty())?;
    if first.starts_with("<?xml") || first.starts_with("<!DOCTYPE") {
        return Some("xml");
    }
    if first.starts_with("<?php") {
        return Some("php");
    }
    None
}
