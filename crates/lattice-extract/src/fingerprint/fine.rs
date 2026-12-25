//! Layer 3 (Fine): Targeted declarative [`TieBreakerRule`] evaluator for close Medium races.
//!
//! Runs only when Layer 2 (Medium) multi-ridge fusion produces a low margin, elevated conflict,
//! or borderline score among top contenders.

use super::dempster::DsMass;
use lattice_core::{LanguageFingerprint, TieBreakerRule};
use std::collections::BTreeSet;

/// Output of evaluating Layer 3 fine tie-breaker rules over the top Medium contenders.
pub(crate) struct FineOutcome {
    pub(crate) boosts: Vec<f32>,
    pub(crate) applied_rules: Vec<String>,
}

/// Evaluate declarative `tie_breakers` on top Medium contenders plus any Coarse shortlist.
pub(crate) fn evaluate_fine_tie_breakers(
    fingerprints: &[LanguageFingerprint],
    ranked: &[(usize, f32, f32)],
    prior_focal: &BTreeSet<usize>,
    source: &str,
    ds: &mut DsMass,
) -> FineOutcome {
    let mut top_set: BTreeSet<usize> = ranked.iter().take(3).map(|(i, _, _)| *i).collect();
    top_set.extend(prior_focal.iter().copied());
    let top_indices: Vec<usize> = top_set.into_iter().collect();
    let contender_langs: BTreeSet<&str> = top_indices
        .iter()
        .map(|&i| fingerprints[i].language.as_str())
        .collect();

    let mut boosts = vec![0.0f32; fingerprints.len()];
    let mut applied_rules = Vec::new();
    let mut ds_incoming = vec![0.0f32; fingerprints.len()];
    let mut ds_sum = 0.0f32;

    for &idx in &top_indices {
        let fp = &fingerprints[idx];
        for rule in &fp.tie_breakers {
            if !rule_applies_to_contenders(rule, &fp.language, &contender_langs) {
                continue;
            }
            if !rule_matches_source(rule, source) {
                continue;
            }
            let b = rule.boost.clamp(0.0, 0.75);
            if b <= 0.0 {
                continue;
            }
            boosts[idx] += b;
            ds_incoming[idx] += b;
            ds_sum += b;
            applied_rules.push(rule.id.clone());
        }
    }

    if ds_sum > 0.01 {
        let target_mass = (0.45 + ds_sum).clamp(0.45, 0.88);
        for v in &mut ds_incoming {
            *v = (*v / ds_sum) * target_mass;
        }
        let _ = ds.combine_singletons(&ds_incoming, target_mass);
    }

    FineOutcome {
        boosts,
        applied_rules,
    }
}

fn rule_applies_to_contenders(
    rule: &TieBreakerRule,
    owner: &str,
    contenders: &BTreeSet<&str>,
) -> bool {
    if rule.competitor_languages.is_empty() {
        return true;
    }
    rule.competitor_languages
        .iter()
        .any(|c| c != owner && contenders.contains(c.as_str()))
}

fn rule_matches_source(rule: &TieBreakerRule, source: &str) -> bool {
    if !rule
        .required_patterns
        .iter()
        .all(|pat| source.contains(pat.as_str()))
    {
        return false;
    }
    if !rule.any_patterns.is_empty()
        && !rule
            .any_patterns
            .iter()
            .any(|pat| source.contains(pat.as_str()))
    {
        return false;
    }
    !rule
        .forbidden_patterns
        .iter()
        .any(|pat| source.contains(pat.as_str()))
}
