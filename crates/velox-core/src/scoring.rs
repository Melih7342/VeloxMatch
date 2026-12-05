use rapidfuzz::distance::{jaro_winkler, levenshtein};

use crate::model::{MatchExplanation, NormalizedName, WatchlistEntity};

pub const BIRTH_YEAR_MATCH_BOOST: f64 = 0.15;
pub const BIRTH_YEAR_MISMATCH_PENALTY: f64 = -0.20;
pub const COUNTRY_MATCH_BOOST: f64 = 0.10;
pub const COUNTRY_MISMATCH_PENALTY: f64 = -0.10;

/// Precompiled fuzzy comparators for a single screening query so Stage 2 scoring
/// avoids rebuilding pattern bitmasks for every candidate.
pub struct QueryScorer<'a> {
    pub query_name: &'a NormalizedName,
    pub birth_year: Option<u16>,
    pub country: Option<&'a str>,
    pub normalized_identifier: Option<&'a str>,
    jw_orig: jaro_winkler::BatchComparator<u8>,
    lev_orig: levenshtein::BatchComparator<u8>,
    jw_sorted: jaro_winkler::BatchComparator<u8>,
    lev_sorted: levenshtein::BatchComparator<u8>,
}

impl<'a> QueryScorer<'a> {
    pub fn new(
        query_name: &'a NormalizedName,
        birth_year: Option<u16>,
        country: Option<&'a str>,
        normalized_identifier: Option<&'a str>,
    ) -> Self {
        Self {
            query_name,
            birth_year,
            country,
            normalized_identifier,
            jw_orig: jaro_winkler::BatchComparator::new(query_name.normalized.bytes()),
            lev_orig: levenshtein::BatchComparator::new(query_name.normalized.bytes()),
            jw_sorted: jaro_winkler::BatchComparator::new(query_name.sorted_tokens.bytes()),
            lev_sorted: levenshtein::BatchComparator::new(query_name.sorted_tokens.bytes()),
        }
    }

    /// Score a specific normalized name of a watchlist entity against this query,
    /// skipping explanation allocations if the score falls below `min_score` and
    /// no exact identifier override occurred.
    pub fn score_name_filtered(
        &self,
        entity: &WatchlistEntity,
        candidate_name: &NormalizedName,
        min_score: f64,
    ) -> Option<(f64, MatchExplanation)> {
        let matched_identifier = self.find_exact_identifier_match(entity);
        let exact_identifier_override = matched_identifier.is_some();

        let (original_order_score, sorted_order_score) =
            if self.query_name.normalized.is_empty() || candidate_name.normalized.is_empty() {
                (0.0, 0.0)
            } else {
                let orig_sim = self.pair_similarity_orig(&candidate_name.normalized);
                let same_order = self.query_name.normalized == self.query_name.sorted_tokens
                    && candidate_name.normalized == candidate_name.sorted_tokens;
                let sorted_sim = if same_order {
                    orig_sim
                } else {
                    self.pair_similarity_sorted(&candidate_name.sorted_tokens)
                };
                (orig_sim, sorted_sim)
            };

        let name_score = original_order_score.max(sorted_order_score);
        let birth_year_delta = compute_birth_year_delta(self.birth_year, &entity.birth_years);
        let country_delta = compute_country_delta(self.country, &entity.countries);

        let final_score = if exact_identifier_override {
            1.0
        } else {
            (name_score + birth_year_delta + country_delta).clamp(0.0, 1.0)
        };

        let rounded_final = round4(final_score);
        if rounded_final < min_score && !exact_identifier_override {
            return None;
        }

        let token_overlap = compute_token_overlap(&self.query_name.tokens, &candidate_name.tokens);

        let explanation = MatchExplanation {
            name_score: round4(name_score),
            original_order_score: round4(original_order_score),
            sorted_order_score: round4(sorted_order_score),
            token_overlap: round4(token_overlap),
            birth_year_delta,
            country_delta,
            exact_identifier_override,
            matched_identifier,
            legal_forms_stripped: candidate_name.legal_forms.clone(),
        };

        Some((rounded_final, explanation))
    }

    /// Score a specific normalized name of a watchlist entity against this query.
    pub fn score_name(
        &self,
        entity: &WatchlistEntity,
        candidate_name: &NormalizedName,
    ) -> (f64, MatchExplanation) {
        self.score_name_filtered(entity, candidate_name, f64::NEG_INFINITY)
            .expect("unfiltered score_name always returns Some")
    }

    #[inline]
    fn pair_similarity_orig(&self, candidate: &str) -> f64 {
        if self.query_name.normalized == candidate {
            return 1.0;
        }
        let jw = self.jw_orig.normalized_similarity(candidate.bytes());
        let lev = self.lev_orig.normalized_similarity(candidate.bytes());
        0.5 * jw + 0.5 * lev
    }

    #[inline]
    fn pair_similarity_sorted(&self, candidate_sorted: &str) -> f64 {
        if self.query_name.sorted_tokens == candidate_sorted {
            return 1.0;
        }
        let jw = self.jw_sorted.normalized_similarity(candidate_sorted.bytes());
        let lev = self.lev_sorted.normalized_similarity(candidate_sorted.bytes());
        0.5 * jw + 0.5 * lev
    }

    fn find_exact_identifier_match(&self, entity: &WatchlistEntity) -> Option<String> {
        let q_id = self.normalized_identifier?;
        if q_id.is_empty() {
            return None;
        }
        entity
            .identifiers
            .iter()
            .find(|ident| ident.normalized_value == q_id)
            .map(|ident| ident.value.clone())
    }
}

/// Dice token overlap coefficient in `[0.0, 1.0]` with zero-allocation bitmask fast path.
pub fn compute_token_overlap(a: &[String], b: &[String]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut matched = 0usize;
    if b.len() <= 64 {
        let mut used_mask: u64 = 0;
        for ta in a {
            for (idx, tb) in b.iter().enumerate() {
                let bit = 1u64 << idx;
                if (used_mask & bit) == 0 && ta == tb {
                    used_mask |= bit;
                    matched += 1;
                    break;
                }
            }
        }
    } else {
        let mut used = vec![false; b.len()];
        for ta in a {
            for (idx, tb) in b.iter().enumerate() {
                if !used[idx] && ta == tb {
                    used[idx] = true;
                    matched += 1;
                    break;
                }
            }
        }
    }
    (2.0 * matched as f64) / (a.len() + b.len()) as f64
}

#[inline]
pub fn compute_birth_year_delta(query_year: Option<u16>, entity_years: &[u16]) -> f64 {
    match query_year {
        Some(qy) if !entity_years.is_empty() => {
            if entity_years.contains(&qy) {
                BIRTH_YEAR_MATCH_BOOST
            } else {
                BIRTH_YEAR_MISMATCH_PENALTY
            }
        }
        _ => 0.0,
    }
}

#[inline]
pub fn compute_country_delta(query_country: Option<&str>, entity_countries: &[String]) -> f64 {
    match query_country {
        Some(qc) if !qc.is_empty() && !entity_countries.is_empty() => {
            if entity_countries.iter().any(|c| c.eq_ignore_ascii_case(qc)) {
                COUNTRY_MATCH_BOOST
            } else {
                COUNTRY_MISMATCH_PENALTY
            }
        }
        _ => 0.0,
    }
}

#[inline]
fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EntityType, Identifier};
    use crate::normalize::normalize_name;

    fn sample_person() -> WatchlistEntity {
        WatchlistEntity::new(
            "EU-1",
            "EU_FSF",
            EntityType::Person,
            "Ivan Petrov",
            vec!["Petrov, Ivan".to_string()],
            vec![1975],
            vec!["RU".to_string()],
            vec![Identifier::passport("RU-998877")],
        )
    }

    #[test]
    fn reordered_name_scores_one() {
        let entity = sample_person();
        let q = normalize_name("Petrov, Ivan", Some(EntityType::Person));
        let scorer = QueryScorer::new(&q, None, None, None);
        let (score, expl) = scorer.score_name(&entity, &entity.normalized_names[0]);
        assert_eq!(score, 1.0);
        assert_eq!(expl.sorted_order_score, 1.0);
        assert_eq!(expl.token_overlap, 1.0);
    }

    #[test]
    fn birth_year_and_country_modifiers_apply_and_clamp() {
        let entity = sample_person();
        // Slight typo so name_score < 1.0 and boosts/penalties are observable
        let q = normalize_name("Ivan Petroff", Some(EntityType::Person));

        let scorer_neutral = QueryScorer::new(&q, None, None, None);
        let (neutral_score, _) = scorer_neutral.score_name(&entity, &entity.normalized_names[0]);

        let scorer_boost = QueryScorer::new(&q, Some(1975), Some("RU"), None);
        let (boost_score, boost_expl) =
            scorer_boost.score_name(&entity, &entity.normalized_names[0]);
        assert_eq!(boost_expl.birth_year_delta, 0.15);
        assert_eq!(boost_expl.country_delta, 0.10);
        assert!(boost_score > neutral_score);
        assert!(boost_score <= 1.0);

        let scorer_penalty = QueryScorer::new(&q, Some(1999), Some("DE"), None);
        let (penalty_score, pen_expl) =
            scorer_penalty.score_name(&entity, &entity.normalized_names[0]);
        assert_eq!(pen_expl.birth_year_delta, -0.20);
        assert_eq!(pen_expl.country_delta, -0.10);
        assert!(penalty_score < neutral_score);
        assert!(penalty_score >= 0.0);
    }

    #[test]
    fn exact_identifier_overrides_to_one() {
        let entity = sample_person();
        let q = normalize_name("Completely Different Name", Some(EntityType::Person));
        let scorer = QueryScorer::new(&q, Some(1999), Some("US"), Some("RU998877"));
        let (score, expl) = scorer.score_name(&entity, &entity.normalized_names[0]);
        assert_eq!(score, 1.0);
        assert!(expl.exact_identifier_override);
        assert_eq!(expl.matched_identifier.as_deref(), Some("RU-998877"));
    }
}
