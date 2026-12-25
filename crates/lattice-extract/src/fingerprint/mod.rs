//! Multi-Vector Fingerprint Ridge Matrix (`RidgeMatrix`) and Signal Fusion Language Identifier.
//!
//! Combines six independent signal ridges (`R0` Boundary/Prior, `R1` Lexical Keywords,
//! `R2` Operator Bigrams, `R3` Structural Geometry, `R4` Declaration & Type Syntax, and
//! `R5` Import & Error Idioms) via Dempster-Shafer belief/plausibility + conflict mass `K`
//! and precision-weighted ridge consensus with contradiction veto and honest abstention.

mod dempster;
pub mod fusion;
pub mod profiles;
mod ridge_tables;
pub mod ridges;

pub use fusion::{FusionConfig, PairwiseSeparation, RidgeIdentifier};
pub use profiles::{builtin_fingerprints, profile_for_language};
pub use ridges::{extract_input_ridges, InputRidges};
