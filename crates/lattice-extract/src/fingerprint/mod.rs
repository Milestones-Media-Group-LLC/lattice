//! Layered Signal Processing (`Coarse -> Medium -> Fine`) & Multi-Vector Ridge Matrix.
//!
//! - **Layer 1 (Coarse):** O(1) boundary & magic-header gate (`coarse.rs`).
//! - **Layer 2 (Medium):** 5-ridge Dempster-Shafer + precision-weighted fusion (`medium.rs`).
//! - **Layer 3 (Fine):** Targeted declarative `TieBreakerRule` disambiguation (`fine.rs`).

mod coarse;
mod dempster;
mod fine;
pub mod fusion;
mod medium;
pub mod profiles;
mod ridge_tables;
pub mod ridges;

pub use fusion::{FusionConfig, PairwiseSeparation, RidgeIdentifier};
pub use profiles::{builtin_fingerprint_bundle, builtin_fingerprints, profile_for_language};
pub use ridges::{extract_input_ridges, InputRidges};
