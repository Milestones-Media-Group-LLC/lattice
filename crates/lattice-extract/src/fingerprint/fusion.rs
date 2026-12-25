//! Layered Signal Processing Engine (`Coarse -> Medium -> Fine`):
//! - **Layer 1 (Coarse):** O(1) boundary & magic-header gate (`coarse.rs`).
//! - **Layer 2 (Medium):** 5-ridge Dempster-Shafer + precision consensus (`medium.rs`).
//! - **Layer 3 (Fine):** Declarative `TieBreakerRule` disambiguation (`fine.rs`).

use super::coarse::{evaluate_coarse, CoarseVerdict};
use super::dempster::DsMass;
use super::fine::evaluate_fine_tie_breakers;
pub use super::medium::PairwiseSeparation;
use super::medium::{
    compare_pair, compute_quorum, eval_language_ridges, fuse_content_ridges, rank_candidates,
    LangRidgeEval,
};
use super::profiles::builtin_fingerprints;
use super::ridges::{extract_input_ridges, InputRidges};
use lattice_core::{
    FingerprintBundle, LanguageFingerprint, SignalFusionResult, SignalLayer, TextProtoError,
    LANGUAGE_FINGERPRINT_SCHEMA_VERSION,
};
use prost::Message as _;
use std::collections::BTreeSet;

/// Calibration thresholds governing layered cascade escalation, abstention, and quorum.
#[derive(Debug, Clone)]
pub struct FusionConfig {
    pub min_belief: f32,
    pub max_conflict_k: f32,
    pub min_margin: f32,
    pub min_quorum: u32,
    pub min_active_energy: f32,
    /// Margin below which Layer 2 (Medium) escalates to Layer 3 (Fine) tie-breakers.
    pub fine_trigger_margin: f32,
    /// Conflict `K` at or above which Layer 2 (Medium) escalates to Layer 3 (Fine).
    pub fine_trigger_conflict_k: f32,
    /// When true, bypasses Layer 1 (Coarse) fast-path and verifies with Layer 2 (Medium).
    pub always_verify_medium: bool,
}

impl Default for FusionConfig {
    fn default() -> Self {
        Self {
            min_belief: 0.30,
            max_conflict_k: 0.72,
            min_margin: 0.06,
            min_quorum: 2,
            min_active_energy: 0.45,
            fine_trigger_margin: 0.16,
            fine_trigger_conflict_k: 0.35,
            always_verify_medium: false,
        }
    }
}

/// Extensible Coarse -> Medium -> Fine layered signal-fusion language identifier.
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

    /// Parse and register a single `mmg.graph.v1.LanguageFingerprint` from `.textproto`.
    pub fn register_textproto(&mut self, raw: &str) -> Result<(), TextProtoError> {
        let fp = LanguageFingerprint::from_textproto(raw)?;
        self.register_fingerprint(fp);
        Ok(())
    }

    /// Register every fingerprint contained in a `mmg.graph.v1.FingerprintBundle`.
    pub fn register_bundle(&mut self, bundle: FingerprintBundle) {
        for fp in bundle.fingerprints {
            self.register_fingerprint(fp);
        }
    }

    /// Decode and register a binary Protobuf (`.pb`) `mmg.graph.v1.FingerprintBundle`.
    pub fn register_bundle_pb(&mut self, bytes: &[u8]) -> Result<(), prost::DecodeError> {
        let bundle = FingerprintBundle::decode(bytes)?;
        self.register_bundle(bundle);
        Ok(())
    }

    /// Parse and register a `.textproto` `mmg.graph.v1.FingerprintBundle`.
    pub fn register_bundle_textproto(&mut self, raw: &str) -> Result<(), TextProtoError> {
        let bundle = FingerprintBundle::from_textproto(raw)?;
        self.register_bundle(bundle);
        Ok(())
    }

    /// Export the active registry as a portable `mmg.graph.v1.FingerprintBundle` (`.pb`/`.textproto`).
    pub fn export_bundle(&self) -> FingerprintBundle {
        FingerprintBundle {
            schema_version: LANGUAGE_FINGERPRINT_SCHEMA_VERSION,
            fingerprints: self.fingerprints.clone(),
        }
    }

    pub fn fingerprints(&self) -> &[LanguageFingerprint] {
        &self.fingerprints
    }

    /// Identify `(rel_path, source)` through the Coarse -> Medium -> Fine layered signal cascade.
    pub fn identify(&self, rel_path: Option<&str>, source: &str) -> SignalFusionResult {
        match evaluate_coarse(
            &self.fingerprints,
            rel_path,
            source,
            self.config.always_verify_medium,
        ) {
            CoarseVerdict::FastPath {
                lang_idx,
                belief,
                candidate,
            } => self.coarse_fast_result(lang_idx, belief, candidate),
            CoarseVerdict::Shortlist {
                focal,
                mass,
                hard_prior,
                candidate,
            } => self.run_medium_and_fine(
                rel_path,
                source,
                Prior {
                    focal,
                    mass,
                    hard_prior,
                    candidate,
                },
            ),
            CoarseVerdict::EscalateAll { candidate } => self.run_medium_and_fine(
                rel_path,
                source,
                Prior {
                    focal: BTreeSet::new(),
                    mass: 0.0,
                    hard_prior: false,
                    candidate,
                },
            ),
        }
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

    fn coarse_fast_result(
        &self,
        lang_idx: usize,
        belief: f32,
        candidate: String,
    ) -> SignalFusionResult {
        SignalFusionResult {
            language: self.fingerprints[lang_idx].language.clone(),
            belief,
            plausibility: (belief + 0.06).min(1.0),
            conflict_k: 0.0,
            margin: belief,
            quorum_count: 1,
            active_ridges: 1,
            abstained: false,
            runner_up_language: String::new(),
            runner_up_score: 0.0,
            ridges: Vec::new(),
            decided_layer: SignalLayer::Coarse as i32,
            layers_executed: vec![SignalLayer::Coarse as i32],
            applied_tie_breakers: Vec::new(),
            coarse_candidate: candidate,
        }
    }

    fn run_medium_and_fine(
        &self,
        rel_path: Option<&str>,
        source: &str,
        prior: Prior,
    ) -> SignalFusionResult {
        let obs = extract_input_ridges(rel_path, source);
        let evals: Vec<LangRidgeEval> = self
            .fingerprints
            .iter()
            .map(|fp| eval_language_ridges(fp, &obs.ridges))
            .collect();
        let mut ds = fuse_content_ridges(self.fingerprints.len(), &obs, &evals);
        let conflict_k = if prior.focal.is_empty() {
            0.0
        } else {
            ds.combine_subset(&prior.focal, prior.mass)
        };
        let mut pass = CascadePass {
            prior,
            obs,
            evals,
            ranked: Vec::new(),
            ds,
            conflict_k,
            active_energy: 0.0,
            active_ridges: 0,
            layers: vec![SignalLayer::Coarse as i32, SignalLayer::Medium as i32],
            applied_tie_breakers: Vec::new(),
            decided_layer: SignalLayer::Unspecified as i32,
        };
        pass.active_energy = pass.obs.ridges.iter().map(|r| r.observability).sum();
        pass.active_ridges = pass
            .obs
            .ridges
            .iter()
            .filter(|r| r.observability > 0.05)
            .count() as u32;
        pass.ranked = rank_candidates(self.fingerprints.len(), &pass.ds, &pass.evals, None);
        self.apply_fine_if_needed(source, &mut pass);
        self.finalize_layered_result(pass)
    }

    fn apply_fine_if_needed(&self, source: &str, pass: &mut CascadePass) {
        let (best_i, best_bel, best_score) = pass.ranked.first().copied().unwrap_or((0, 0.0, 0.0));
        let (_, _, second_score) = pass.ranked.get(1).copied().unwrap_or((0, 0.0, 0.0));
        let margin = (best_score - second_score).max(0.0);
        let quorum = compute_quorum(&pass.evals, best_i, &pass.obs);
        let medium_ok = self.accepts(
            &pass.prior,
            best_i,
            (best_bel, pass.conflict_k, margin, pass.active_energy),
            (quorum, pass.active_ridges),
        );
        if medium_ok {
            pass.decided_layer = SignalLayer::Medium as i32;
        }
        let needs_fine = pass.prior.focal.len() >= 2
            || (pass.active_energy >= 0.20
                && (!medium_ok
                    || margin < self.config.fine_trigger_margin
                    || pass.conflict_k >= self.config.fine_trigger_conflict_k));
        if !needs_fine {
            return;
        }
        pass.layers.push(SignalLayer::Fine as i32);
        let fine = evaluate_fine_tie_breakers(
            &self.fingerprints,
            &pass.ranked,
            &pass.prior.focal,
            source,
            &mut pass.ds,
        );
        if !fine.applied_rules.is_empty() {
            pass.applied_tie_breakers = fine.applied_rules;
            pass.ranked = rank_candidates(
                self.fingerprints.len(),
                &pass.ds,
                &pass.evals,
                Some(&fine.boosts),
            );
            pass.decided_layer = SignalLayer::Fine as i32;
        }
    }

    fn finalize_layered_result(&self, mut pass: CascadePass) -> SignalFusionResult {
        let (best_i, best_bel, best_score) = pass.ranked.first().copied().unwrap_or((0, 0.0, 0.0));
        let (second_i, _, second_score) = pass.ranked.get(1).copied().unwrap_or((0, 0.0, 0.0));
        let margin = (best_score - second_score).max(0.0);
        let quorum = compute_quorum(&pass.evals, best_i, &pass.obs);
        let mut accepted = self.accepts(
            &pass.prior,
            best_i,
            (best_bel, pass.conflict_k, margin, pass.active_energy),
            (quorum, pass.active_ridges),
        );
        let fine_energy_ok = pass.prior.focal.contains(&best_i)
            || pass.active_energy >= self.config.min_active_energy;
        if !accepted
            && !pass.applied_tie_breakers.is_empty()
            && best_bel >= self.config.min_belief
            && margin >= self.config.min_margin
            && fine_energy_ok
        {
            accepted = true;
            pass.decided_layer = SignalLayer::Fine as i32;
        }
        if !accepted {
            pass.decided_layer = SignalLayer::Unspecified as i32;
        }

        SignalFusionResult {
            language: if accepted {
                self.fingerprints[best_i].language.clone()
            } else {
                "generic".to_string()
            },
            belief: best_bel,
            plausibility: pass.ds.plausibility(best_i),
            conflict_k: pass.conflict_k,
            margin,
            quorum_count: quorum,
            active_ridges: pass.active_ridges,
            abstained: !accepted,
            runner_up_language: self.fingerprints[second_i].language.clone(),
            runner_up_score: second_score,
            ridges: pass.evals[best_i].cards.clone(),
            decided_layer: pass.decided_layer,
            layers_executed: pass.layers,
            applied_tie_breakers: pass.applied_tie_breakers,
            coarse_candidate: pass.prior.candidate,
        }
    }

    fn accepts(
        &self,
        prior: &Prior,
        best_i: usize,
        scores: (f32, f32, f32, f32),
        counts: (u32, u32),
    ) -> bool {
        let (bel, conflict_k, margin, active_energy) = scores;
        let (quorum, active_ridges) = counts;
        if prior.focal.len() == 1 {
            return prior.focal.contains(&best_i) && conflict_k < self.config.max_conflict_k;
        }
        let strong_content = bel >= self.config.min_belief && margin >= self.config.min_margin;
        if prior.focal.len() >= 2 {
            return !prior.hard_prior && strong_content && quorum >= self.config.min_quorum;
        }
        let req_q = self.config.min_quorum.min(active_ridges.max(1));
        active_energy >= self.config.min_active_energy && strong_content && quorum >= req_q
    }
}

struct CascadePass {
    prior: Prior,
    obs: InputRidges,
    evals: Vec<LangRidgeEval>,
    ranked: Vec<(usize, f32, f32)>,
    ds: DsMass,
    conflict_k: f32,
    active_energy: f32,
    active_ridges: u32,
    layers: Vec<i32>,
    applied_tie_breakers: Vec<String>,
    decided_layer: i32,
}

struct Prior {
    focal: BTreeSet<usize>,
    mass: f32,
    hard_prior: bool,
    candidate: String,
}
