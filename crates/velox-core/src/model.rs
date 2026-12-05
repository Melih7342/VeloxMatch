use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

use crate::normalize::{normalize_country, normalize_identifier, normalize_name};

/// Classification of a watchlist or queried entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EntityType {
    Person,
    Organization,
    Vessel,
    #[default]
    Unknown,
}

impl fmt::Display for EntityType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EntityType::Person => write!(f, "person"),
            EntityType::Organization => write!(f, "organization"),
            EntityType::Vessel => write!(f, "vessel"),
            EntityType::Unknown => write!(f, "unknown"),
        }
    }
}

impl FromStr for EntityType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "person" | "individual" | "p" => Ok(EntityType::Person),
            "organization" | "organisation" | "enterprise" | "entity" | "org" | "company" | "o" => {
                Ok(EntityType::Organization)
            }
            "vessel" | "ship" | "aircraft" | "v" => Ok(EntityType::Vessel),
            "unknown" | "" => Ok(EntityType::Unknown),
            other => Err(format!("unknown entity type: '{other}'")),
        }
    }
}

/// Category of an official or financial identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentifierType {
    Bic,
    Passport,
    TaxId,
    NationalId,
    Imo,
    RegistrationNumber,
    Other(String),
}

impl IdentifierType {
    pub fn from_code(code: &str) -> Self {
        let lower = code.trim().to_ascii_lowercase();
        if lower.contains("bic") || lower.contains("swift") {
            Self::Bic
        } else if lower.contains("passport") {
            Self::Passport
        } else if lower.contains("tax") || lower.contains("tin") || lower.contains("inn") {
            Self::TaxId
        } else if lower.contains("national") || lower.contains("identity") || lower == "id" {
            Self::NationalId
        } else if lower.contains("imo") {
            Self::Imo
        } else if lower.contains("reg") || lower.contains("company") {
            Self::RegistrationNumber
        } else if lower.is_empty() {
            Self::Other("unknown".to_string())
        } else {
            Self::Other(lower)
        }
    }
}

/// Strongly typed identifier attached to a watchlist entity.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Identifier {
    pub id_type: IdentifierType,
    pub value: String,
    #[serde(default)]
    pub normalized_value: String,
}

impl Identifier {
    pub fn new(id_type: IdentifierType, value: impl Into<String>) -> Self {
        let value = value.into();
        let normalized_value = normalize_identifier(&value);
        Self {
            id_type,
            value,
            normalized_value,
        }
    }

    pub fn bic(value: impl Into<String>) -> Self {
        Self::new(IdentifierType::Bic, value)
    }

    pub fn passport(value: impl Into<String>) -> Self {
        Self::new(IdentifierType::Passport, value)
    }

    pub fn tax_id(value: impl Into<String>) -> Self {
        Self::new(IdentifierType::TaxId, value)
    }

    pub fn normalized(&self) -> String {
        if !self.normalized_value.is_empty() {
            self.normalized_value.clone()
        } else {
            normalize_identifier(&self.value)
        }
    }
}

/// Result of running the deterministic normalization pipeline on a name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalizedName {
    pub original: String,
    pub normalized: String,
    pub sorted_tokens: String,
    pub tokens: Vec<String>,
    pub legal_forms: Vec<String>,
}

/// Unified, normalized watchlist entity stored inside the in-memory index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchlistEntity {
    pub id: String,
    pub source_list: String,
    pub entity_type: EntityType,
    pub primary_name: String,
    pub aliases: Vec<String>,
    pub normalized_names: Vec<NormalizedName>,
    pub birth_years: Vec<u16>,
    pub countries: Vec<String>,
    pub identifiers: Vec<Identifier>,
}

impl WatchlistEntity {
    /// Construct a `WatchlistEntity` and deterministically normalize all names,
    /// countries, birth years, and identifiers once upon ingestion.
    pub fn new(
        id: impl Into<String>,
        source_list: impl Into<String>,
        entity_type: EntityType,
        primary_name: impl Into<String>,
        aliases: Vec<String>,
        mut birth_years: Vec<u16>,
        countries: Vec<String>,
        identifiers: Vec<Identifier>,
    ) -> Self {
        let id = id.into();
        let source_list = source_list.into();
        let primary_name = primary_name.into();

        let mut normalized_names = Vec::with_capacity(1 + aliases.len());
        let primary_norm = normalize_name(&primary_name, Some(entity_type));
        normalized_names.push(primary_norm);

        let mut dedup_aliases = Vec::with_capacity(aliases.len());
        for alias in aliases {
            let trimmed = alias.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(primary_name.trim()) {
                continue;
            }
            if !dedup_aliases
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
            {
                let norm = normalize_name(trimmed, Some(entity_type));
                if !norm.normalized.is_empty() {
                    normalized_names.push(norm);
                    dedup_aliases.push(trimmed.to_string());
                }
            }
        }

        birth_years.retain(|&y| (1850..=2100).contains(&y));
        birth_years.sort_unstable();
        birth_years.dedup();

        let mut norm_countries: Vec<String> = countries
            .into_iter()
            .filter_map(|c| normalize_country(&c))
            .collect();
        norm_countries.sort();
        norm_countries.dedup();

        let mut norm_identifiers = Vec::with_capacity(identifiers.len());
        for mut ident in identifiers {
            if ident.normalized_value.is_empty() {
                ident.normalized_value = normalize_identifier(&ident.value);
            }
            if !ident.normalized_value.is_empty()
                && !norm_identifiers
                    .iter()
                    .any(|e: &Identifier| e.normalized_value == ident.normalized_value)
            {
                norm_identifiers.push(ident);
            }
        }

        Self {
            id,
            source_list,
            entity_type,
            primary_name,
            aliases: dedup_aliases,
            normalized_names,
            birth_years,
            countries: norm_countries,
            identifiers: norm_identifiers,
        }
    }
}

/// Incoming screening request against the watchlist index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreeningQuery {
    pub name: String,
    pub entity_type: Option<EntityType>,
    pub birth_year: Option<u16>,
    pub country: Option<String>,
    pub identifier: Option<String>,
}

impl ScreeningQuery {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            entity_type: None,
            birth_year: None,
            country: None,
            identifier: None,
        }
    }

    pub fn with_entity_type(mut self, entity_type: EntityType) -> Self {
        self.entity_type = Some(entity_type);
        self
    }

    pub fn with_birth_year(mut self, birth_year: u16) -> Self {
        self.birth_year = Some(birth_year);
        self
    }

    pub fn with_country(mut self, country: impl Into<String>) -> Self {
        self.country = Some(country.into());
        self
    }

    pub fn with_identifier(mut self, identifier: impl Into<String>) -> Self {
        self.identifier = Some(identifier.into());
        self
    }
}

/// Risk decision derived from the top match score and configured thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Decision {
    Green,
    Yellow,
    Red,
}

impl fmt::Display for Decision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Decision::Green => write!(f, "GREEN"),
            Decision::Yellow => write!(f, "YELLOW"),
            Decision::Red => write!(f, "RED"),
        }
    }
}

/// Tunable thresholds and blocking parameters for screening.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreeningConfig {
    /// Minimum score to classify a check as `Yellow` (review).
    pub yellow_threshold: f64,
    /// Minimum score to classify a check as `Red` (hit/block).
    pub red_threshold: f64,
    /// Minimum candidate score included in `ScreeningResult::matches`.
    pub min_candidate_score: f64,
    /// Maximum number of match candidates returned per query.
    pub max_results: usize,
    /// Minimum fraction of query trigrams a candidate must share when no exact token matches.
    pub min_trigram_ratio: f64,
    /// Minimum length ratio (`min_len / max_len`) required for trigram-only candidates.
    pub min_length_ratio: f64,
    /// Maximum number of Stage 1 candidates promoted to Stage 2 fuzzy scoring.
    pub max_stage2_candidates: usize,
}

impl Default for ScreeningConfig {
    fn default() -> Self {
        Self {
            yellow_threshold: 0.72,
            red_threshold: 0.88,
            min_candidate_score: 0.60,
            max_results: 10,
            min_trigram_ratio: 0.40,
            min_length_ratio: 0.55,
            max_stage2_candidates: 96,
        }
    }
}

impl ScreeningConfig {
    pub fn decide(&self, top_score: Option<f64>) -> Decision {
        match top_score {
            Some(s) if s >= self.red_threshold => Decision::Red,
            Some(s) if s >= self.yellow_threshold => Decision::Yellow,
            _ => Decision::Green,
        }
    }
}

/// Transparent breakdown explaining how a match score was computed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchExplanation {
    pub name_score: f64,
    pub original_order_score: f64,
    pub sorted_order_score: f64,
    pub token_overlap: f64,
    pub birth_year_delta: f64,
    pub country_delta: f64,
    pub exact_identifier_override: bool,
    pub matched_identifier: Option<String>,
    pub legal_forms_stripped: Vec<String>,
}

/// Individual matched watchlist entity candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchCandidate {
    pub entity_id: String,
    pub matched_name: String,
    pub source_list: String,
    pub entity_type: EntityType,
    pub final_score: f64,
    pub explanation: MatchExplanation,
}

/// Complete output of a single screening check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreeningResult {
    pub decision: Decision,
    pub normalized_query: NormalizedName,
    pub matches: Vec<MatchCandidate>,
    pub duration_micros: u64,
}
