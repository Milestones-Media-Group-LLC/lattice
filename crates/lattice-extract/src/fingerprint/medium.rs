//! Layer 2 (Medium): 5-ridge cosine similarity, Dempster-Shafer content fusion, quorum
//! consensus, and pairwise ridge separability.

use super::dempster::DsMass;
use super::ridges::{ExtractedRidge, InputRidges};
use lattice_core::{LanguageFingerprint, RidgeScoreCard, RidgeVector};
use std::collections::BTreeMap;

/// Pairwise mathematical separability summary between two languages in the fingerprint registry.
#[derive(Debug, Clone)]
pub struct PairwiseSeparation {
    pub lang_a: String,
    pub lang_b: String,
    pub separating_ridges: usize,
    pub min_ridge_distance: f32,
}

pub(crate) struct LangRidgeEval {
    pub(crate) sims: Vec<f32>,
    pub(crate) consensus: f32,
    pub(crate) cards: Vec<RidgeScoreCard>,
}

pub(crate) fn compare_pair(a: &LanguageFingerprint, b: &LanguageFingerprint) -> PairwiseSeparation {
    let mut sep_count = 0usize;
    let mut min_dist = f32::MAX;
    for ra in &a.ridges {
        let Some(rb) = b.ridges.iter().find(|r| r.kind == ra.kind) else {
            continue;
        };
        let dist = (1.0 - proto_cosine(ra, rb)).clamp(0.0, 2.0);
        if dist > 0.15 {
            sep_count += 1;
        }
        min_dist = min_dist.min(dist);
    }
    PairwiseSeparation {
        lang_a: a.language.clone(),
        lang_b: b.language.clone(),
        separating_ridges: sep_count,
        min_ridge_distance: if min_dist == f32::MAX { 0.0 } else { min_dist },
    }
}

pub(crate) fn fuse_content_ridges(n: usize, obs: &InputRidges, evals: &[LangRidgeEval]) -> DsMass {
    let mut ds = DsMass::vacuous(n);
    for (r_idx, r) in obs.ridges.iter().enumerate() {
        if r.observability <= 0.05 {
            continue;
        }
        let (masses, sum) = ridge_bpa_from_sims(evals, r_idx, r.observability);
        if sum > 0.02 {
            let _ = ds.combine_singletons(&masses, sum);
        }
    }
    ds
}

pub(crate) fn rank_candidates(
    n: usize,
    ds: &DsMass,
    evals: &[LangRidgeEval],
    fine_boosts: Option<&[f32]>,
) -> Vec<(usize, f32, f32)> {
    let mut ranked: Vec<(usize, f32, f32)> = (0..n)
        .map(|i| {
            let bel = ds.belief(i);
            let boost = fine_boosts.map_or(0.0, |b| b[i]);
            let score = 0.60 * bel + 0.40 * evals[i].consensus.max(0.0) + boost;
            (i, bel, score)
        })
        .collect();
    ranked.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    ranked
}

pub(crate) fn eval_language_ridges(
    fp: &LanguageFingerprint,
    obs: &[ExtractedRidge],
) -> LangRidgeEval {
    let mut sims = Vec::with_capacity(obs.len());
    let mut cards = Vec::with_capacity(obs.len());
    let (mut num, mut den, mut contradiction) = (0.0f32, 0.0f32, 0.0f32);
    for r in obs {
        let (sim, prec) = fp
            .ridges
            .iter()
            .find(|p| p.kind == r.kind)
            .map_or((0.0, 1.0), |p| {
                (ridge_cosine(r, p), p.precision_weight.max(0.1))
            });
        let w = prec * r.observability;
        num += w * sim;
        den += w;
        if r.observability > 0.35 && sim < 0.05 {
            contradiction += 0.12 * r.observability;
        }
        sims.push(sim);
        cards.push(RidgeScoreCard {
            kind: r.kind,
            custom_name: String::new(),
            similarity: sim,
            observability: r.observability,
            weighted_contribution: w * sim,
        });
    }
    let consensus = if den > 1e-6 {
        (num / den) - contradiction
    } else {
        0.0
    };
    LangRidgeEval {
        sims,
        consensus,
        cards,
    }
}

pub(crate) fn compute_quorum(evals: &[LangRidgeEval], best_i: usize, obs: &InputRidges) -> u32 {
    obs.ridges
        .iter()
        .enumerate()
        .filter(|(_, r)| r.observability > 0.05)
        .filter(|&(r_idx, _)| {
            let best_s = evals[best_i].sims[r_idx];
            let max_s = evals.iter().map(|e| e.sims[r_idx]).fold(0.0f32, f32::max);
            best_s > 0.12 && best_s >= max_s * 0.70
        })
        .count() as u32
}

fn ridge_cosine(obs: &ExtractedRidge, proto: &RidgeVector) -> f32 {
    if obs.weights.is_empty() || proto.features.is_empty() {
        return 0.0;
    }
    let (mut dot, mut p_sq) = (0.0f32, 0.0f32);
    for f in &proto.features {
        p_sq += f.weight * f.weight;
        if let Some(&ov) = obs.weights.get(&f.key) {
            dot += ov * f.weight;
        }
    }
    (dot / p_sq.sqrt().max(1e-6)).clamp(-1.0, 1.0)
}

fn proto_cosine(a: &RidgeVector, b: &RidgeVector) -> f32 {
    let map_a: BTreeMap<&str, f32> = a
        .features
        .iter()
        .map(|f| (f.key.as_str(), f.weight))
        .collect();
    let na: f32 = a.features.iter().map(|f| f.weight * f.weight).sum();
    let (mut dot, mut nb) = (0.0f32, 0.0f32);
    for f in &b.features {
        nb += f.weight * f.weight;
        if let Some(&wa) = map_a.get(f.key.as_str()) {
            dot += wa * f.weight;
        }
    }
    if na <= 1e-6 || nb <= 1e-6 {
        return 0.0;
    }
    (dot / (na.sqrt() * nb.sqrt())).clamp(-1.0, 1.0)
}

fn ridge_bpa_from_sims(evals: &[LangRidgeEval], r_idx: usize, energy: f32) -> (Vec<f32>, f32) {
    let max_sim = evals.iter().map(|e| e.sims[r_idx]).fold(0.0f32, f32::max);
    if max_sim <= 0.05 {
        return (vec![0.0; evals.len()], 0.0);
    }
    let exps: Vec<f32> = evals
        .iter()
        .map(|e| {
            let s = e.sims[r_idx].max(0.0);
            if s > 0.05 {
                ((s - max_sim) * 4.5).exp() * s
            } else {
                0.0
            }
        })
        .collect();
    let sum: f32 = exps.iter().sum();
    if sum <= 1e-6 {
        return (vec![0.0; evals.len()], 0.0);
    }
    let rel = (0.72 * energy * max_sim.clamp(0.0, 1.0)).clamp(0.0, 0.78);
    (exps.into_iter().map(|v| (v / sum) * rel).collect(), rel)
}
