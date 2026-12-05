//! Core domain models, deterministic normalization, in-memory inverted index,
//! and multi-field fuzzy scoring engine for VeloxMatch.
//!
//! This crate is pure domain logic with zero IO, HTTP, or database dependencies.

pub mod index;
pub mod model;
pub mod normalize;
pub mod scoring;

pub use index::{IndexStats, WatchlistIndex};
pub use model::{
    Decision, EntityType, Identifier, IdentifierType, MatchCandidate, MatchExplanation,
    NormalizedName, ScreeningConfig, ScreeningQuery, ScreeningResult, WatchlistEntity,
};
pub use normalize::{
    normalize_country, normalize_identifier, normalize_name, parse_birth_year,
};
