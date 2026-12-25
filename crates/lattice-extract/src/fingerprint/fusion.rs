//! Dempster-Shafer Belief/Plausibility + Precision-Weighted Multi-Ridge Signal Fusion Engine.

use super::dempster::DsMass;
use super::profiles::builtin_fingerprints;
use super::ridges::{extract_input_ridges, ExtractedRidge, InputRidges};
use lattice_core::{LanguageFingerprint, RidgeScoreCard, RidgeVector, SignalFusionResult};
use std::collections::{BTreeMap, BTreeSet};

/// Calibration thresholds governing abstention, conflict alarms, and quorum consensus.
#[derive(Debug, Clone)]
pub struct FusionConfig {
    pub min_belief: f32,
    pub max_conflict_k: f32,
    pub min_margin: f32,
    pub min_quorum: u32,
    pub min_active_energy: f32,
}

impl Default for FusionConfig {
    fn default() -> Self {
        Self {
            min_belief: 0.30,
            max_conflict_k: 0.72,
            min_margin: 0.06,
            min_quorum: 2,
            min_active_energy: 0.45,
        }
    }
}

/// Pairwise mathematical separability summary between two languages in the fingerprint registry.
#[derive(Debug, Clone)]
pub struct PairwiseSeparation {
    pub lang_a: String,
    pub lang_b: String,
    pub separating_ridges: usize,
    pub min_ridge_distance: f32,
}

/// Extensible multi-ridge signal-fusion language identifier.
#[derive(Debug, Clone)]
pub struct RidgeIdentifier {
    fingerprints: Vec<LanguageFingerprint>,
    config: FusionConfig,
}

impl Default for RidgeIdentifier {
    fn default() -> Self {
        Self::builtin()
    }
}

impl RidgeIdentifier {
    pub fn builtin() -> Self {
        Self {
            fingerprints: builtin_fingerprints(),
            config: FusionConfig::default(),
        }
    }

    pub fn with_config(mut self, config: FusionConfig) -> Self {
        self.config = config;
        self
    }

    /// Register or replace a custom [`LanguageFingerprint`] (e.g., supplied by a Tier-2 plugin).
    pub fn register_fingerprint(&mut self, fp: LanguageFingerprint) {
        if let Some(slot) = self
            .fingerprints
            .iter_mut()
            .find(|existing| existing.language == fp.language)
        {
            *slot = fp;
        } else {
            self.fingerprints.push(fp);
        }
    }

    pub fn fingerprints(&self) -> &[LanguageFingerprint] {
        &self.fingerprints
    }

    /// Identify the language of `(rel_path, source)` using 6-ridge Dempster-Shafer + precision
    /// consensus fusion. Never silently guesses when conflict is high or evidence is insufficient.
    pub fn identify(&self, rel_path: Option<&str>, source: &str) -> SignalFusionResult {
        let obs = extract_input_ridges(rel_path, source);
        let boundary = self.boundary_bpa(&obs);
        let evals: Vec<LangRidgeEval> = self
            .fingerprints
            .iter()
            .map(|fp| eval_language_ridges(fp, &obs.ridges))
            .collect();
        self.fuse_signals(&obs, boundary, &evals)
    }

    /// Compute pairwise ridge separability across all registered languages (Proof Obligation 1).
    pub fn pairwise_separations(&self) -> Vec<PairwiseSeparation> {
        let mut out = Vec::new();
        for i in 0..self.fingerprints.len() {
            for j in (i + 1)..self.fingerprints.len() {
                out.push(compare_pair(&self.fingerprints[i], &self.fingerprints[j]));
            }
        }
        out
    }

    fn match_indices(&self, pred: impl Fn(&LanguageFingerprint) -> bool) -> BTreeSet<usize> {
        self.fingerprints
            .iter()
            .enumerate()
            .filter(|(_, fp)| pred(fp))
            .map(|(i, _)| i)
            .collect()
    }

    fn boundary_bpa(&self, obs: &InputRidges) -> BoundaryBpa {
        if let Some(sb) = obs.shebang.as_deref() {
            let hits = self.match_indices(|fp| fp.shebang_interpreters.iter().any(|s| s == sb));
            if !hits.is_empty() {
                return BoundaryBpa::new(hits, 0.94, true);
            }
        }
        if let Some(fname) = obs.filename.as_deref() {
            let hits = self.match_indices(|fp| fp.filenames.iter().any(|f| f == fname));
            if !hits.is_empty() {
                return BoundaryBpa::new(hits, 0.95, true);
            }
        }
        self.extension_bpa(obs.extension.as_deref())
    }

    fn extension_bpa(&self, ext_opt: Option<&str>) -> BoundaryBpa {
        let Some(ext) = ext_opt else {
            return BoundaryBpa::default();
        };
        let exact = self.match_indices(|fp| fp.extensions.iter().any(|e| e == ext));
        let ambig = self.match_indices(|fp| fp.ambiguous_extensions.iter().any(|e| e == ext));
        if !exact.is_empty() && ambig.is_empty() {
            return BoundaryBpa::new(exact, 0.88, false);
        }
        let union: BTreeSet<usize> = exact.union(&ambig).copied().collect();
        if union.is_empty() {
            BoundaryBpa::default()
        } else {
            BoundaryBpa::new(union, 0.80, false)
        }
    }

    fn fuse_signals(
        &self,
        obs: &InputRidges,
        boundary: BoundaryBpa,
        evals: &[LangRidgeEval],
    ) -> SignalFusionResult {
        let mut ds = fuse_content_ridges(self.fingerprints.len(), obs, evals);
        let conflict_k = if boundary.focal.is_empty() {
            0.0
        } else {
            ds.combine_subset(&boundary.focal, boundary.mass)
        };
        let ranked = rank_candidates(self.fingerprints.len(), &ds, evals);
        let (best_i, best_bel, best_score) = ranked.first().copied().unwrap_or((0, 0.0, 0.0));
        let (second_i, _, second_score) = ranked.get(1).copied().unwrap_or((0, 0.0, 0.0));
        let margin = (best_score - second_score).max(0.0);
        let quorum = compute_quorum(evals, best_i, obs);
        let active_ridges = obs.ridges.iter().filter(|r| r.observability > 0.05).count() as u32;
        let active_energy: f32 = obs.ridges.iter().map(|r| r.observability).sum();
        let accepted = self.accepts(
            &boundary,
            best_i,
            (best_bel, conflict_k, margin, active_energy),
            (quorum, active_ridges),
        );

        SignalFusionResult {
            language: if accepted {
                self.fingerprints[best_i].language.clone()
            } else {
                "generic".to_string()
            },
            belief: best_bel,
            plausibility: ds.plausibility(best_i),
            conflict_k,
            margin,
            quorum_count: quorum,
            active_ridges,
            abstained: !accepted,
            runner_up_language: self.fingerprints[second_i].language.clone(),
            runner_up_score: second_score,
            ridges: evals[best_i].cards.clone(),
        }
    }

    fn accepts(
        &self,
        boundary: &BoundaryBpa,
        best_i: usize,
        scores: (f32, f32, f32, f32),
        counts: (u32, u32),
    ) -> bool {
        let (bel, conflict_k, margin, active_energy) = scores;
        let (quorum, active_ridges) = counts;
        if boundary.focal.len() == 1 {
            return boundary.focal.contains(&best_i) && conflict_k < self.config.max_conflict_k;
        }
        let strong_content = bel >= self.config.min_belief && margin >= self.config.min_margin;
        if boundary.focal.len() >= 2 {
            return !boundary.hard_prior && strong_content && quorum >= self.config.min_quorum;
        }
        let req_q = self.config.min_quorum.min(active_ridges.max(1));
        active_energy >= self.config.min_active_energy && strong_content && quorum >= req_q
    }
}

#[derive(Default)]
struct BoundaryBpa {
    focal: BTreeSet<usize>,
    mass: f32,
    hard_prior: bool,
}

impl BoundaryBpa {
    fn new(focal: BTreeSet<usize>, mass: f32, hard_prior: bool) -> Self {
        Self {
            focal,
            mass,
            hard_prior,
        }
    }
}

struct LangRidgeEval {
    sims: Vec<f32>,
    consensus: f32,
    cards: Vec<RidgeScoreCard>,
}

fn compare_pair(a: &LanguageFingerprint, b: &LanguageFingerprint) -> PairwiseSeparation {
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

fn fuse_content_ridges(n: usize, obs: &InputRidges, evals: &[LangRidgeEval]) -> DsMass {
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

fn rank_candidates(n: usize, ds: &DsMass, evals: &[LangRidgeEval]) -> Vec<(usize, f32, f32)> {
    let mut ranked: Vec<(usize, f32, f32)> = (0..n)
        .map(|i| {
            let bel = ds.belief(i);
            (i, bel, 0.60 * bel + 0.40 * evals[i].consensus.max(0.0))
        })
        .collect();
    ranked.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    ranked
}

fn eval_language_ridges(fp: &LanguageFingerprint, obs: &[ExtractedRidge]) -> LangRidgeEval {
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

fn compute_quorum(evals: &[LangRidgeEval], best_i: usize, obs: &InputRidges) -> u32 {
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
