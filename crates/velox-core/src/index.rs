use std::cell::RefCell;
use std::ops::Range;
use std::time::Instant;

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::model::{
    MatchCandidate, MatchExplanation, ScreeningConfig, ScreeningQuery, ScreeningResult,
    WatchlistEntity,
};
use crate::normalize::{normalize_country, normalize_identifier, normalize_name};
use crate::scoring::QueryScorer;

/// Boundary markers for per-token character trigrams so token reordering
/// preserves the exact same trigram set and short tokens (1-2 chars) stay indexed.
const TOKEN_START: u8 = 0x02;
const TOKEN_END: u8 = 0x03;

/// Compact descriptor for an indexed name (primary name or alias) belonging to an entity.
#[derive(Debug, Clone, Copy)]
struct IndexedName {
    entity_idx: u32,
    name_idx: u16,
    byte_len: u16,
    trigram_count: u16,
}

/// Summary metrics for an immutable `WatchlistIndex`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexStats {
    pub entity_count: usize,
    pub name_count: usize,
    pub unique_tokens: usize,
    pub unique_trigrams: usize,
    pub unique_identifiers: usize,
    pub estimated_memory_bytes: usize,
}

/// Packed per-name scratch slot (8 bytes = 1 single cache line fetch per posting).
#[derive(Debug, Clone, Copy, Default)]
struct ScratchSlot {
    epoch: u32,
    trigram_hits: u16,
    token_hits: u16,
}

/// Thread-local reusable buffers eliminating per-query heap allocations in Stage 1 blocking.
struct SearchScratch {
    epoch: u32,
    slots: Vec<ScratchSlot>,
    touched: Vec<u32>,
    stage1_candidates: Vec<(u32, f32)>,
    entity_epoch: u32,
    entity_marks: Vec<u32>,
    entity_best_idx: Vec<usize>,
    query_trigrams: Vec<u32>,
}

impl SearchScratch {
    fn new() -> Self {
        Self {
            epoch: 0,
            slots: Vec::new(),
            touched: Vec::new(),
            stage1_candidates: Vec::new(),
            entity_epoch: 0,
            entity_marks: Vec::new(),
            entity_best_idx: Vec::new(),
            query_trigrams: Vec::new(),
        }
    }

    fn prepare(&mut self, name_count: usize, entity_count: usize) {
        if self.slots.len() < name_count {
            self.slots.resize(name_count, ScratchSlot::default());
        }
        if self.epoch == u32::MAX {
            for slot in &mut self.slots {
                slot.epoch = 0;
            }
            self.epoch = 1;
        } else {
            self.epoch += 1;
        }
        self.touched.clear();
        self.stage1_candidates.clear();
        self.query_trigrams.clear();

        if self.entity_marks.len() < entity_count {
            self.entity_marks.resize(entity_count, 0);
            self.entity_best_idx.resize(entity_count, 0);
        }
        if self.entity_epoch == u32::MAX {
            self.entity_marks.fill(0);
            self.entity_epoch = 1;
        } else {
            self.entity_epoch += 1;
        }
    }
}

thread_local! {
    static SEARCH_SCRATCH: RefCell<SearchScratch> = RefCell::new(SearchScratch::new());
}

/// Immutable, read-only, lock-free in-memory watchlist search index using compact
/// CSR (Compressed Sparse Row) inverted posting lists for tokens, character 3-grams,
/// and normalized identifiers.
#[derive(Debug)]
pub struct WatchlistIndex {
    entities: Vec<WatchlistEntity>,
    names: Vec<IndexedName>,
    token_index: FxHashMap<Box<str>, Range<u32>>,
    token_postings: Vec<u32>,
    trigram_index: FxHashMap<u32, Range<u32>>,
    trigram_postings: Vec<u32>,
    identifier_index: FxHashMap<Box<str>, Range<u32>>,
    identifier_postings: Vec<u32>,
}

impl WatchlistIndex {
    /// Build an immutable in-memory index from normalized `WatchlistEntity` records.
    pub fn build(entities: Vec<WatchlistEntity>) -> Self {
        let mut names = Vec::with_capacity(entities.len() * 2);
        let mut temp_tokens: FxHashMap<Box<str>, Vec<u32>> = FxHashMap::default();
        let mut temp_trigrams: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
        let mut temp_identifiers: FxHashMap<Box<str>, Vec<u32>> = FxHashMap::default();
        let mut trigram_buf = Vec::with_capacity(64);

        for (entity_idx, entity) in entities.iter().enumerate() {
            let entity_idx_u32 = entity_idx as u32;

            for ident in &entity.identifiers {
                if !ident.normalized_value.is_empty() {
                    let list = temp_identifiers
                        .entry(ident.normalized_value.clone().into_boxed_str())
                        .or_default();
                    if list.last().copied() != Some(entity_idx_u32) {
                        list.push(entity_idx_u32);
                    }
                }
            }

            for (name_idx, norm) in entity.normalized_names.iter().enumerate() {
                if norm.normalized.is_empty() {
                    continue;
                }
                let entry_id = names.len() as u32;

                // Index unique tokens per name entry
                for tok in &norm.tokens {
                    if let Some(list) = temp_tokens.get_mut(tok.as_str()) {
                        if list.last().copied() != Some(entry_id) {
                            list.push(entry_id);
                        }
                    } else {
                        temp_tokens.insert(tok.clone().into_boxed_str(), vec![entry_id]);
                    }
                }

                // Extract unique per-token trigrams
                trigram_buf.clear();
                extract_unique_trigrams(&norm.tokens, &mut trigram_buf);
                for &tri in &trigram_buf {
                    let list = temp_trigrams.entry(tri).or_default();
                    if list.last().copied() != Some(entry_id) {
                        list.push(entry_id);
                    }
                }

                names.push(IndexedName {
                    entity_idx: entity_idx_u32,
                    name_idx: name_idx as u16,
                    byte_len: norm.normalized.len().min(u16::MAX as usize) as u16,
                    trigram_count: trigram_buf.len().min(u16::MAX as usize) as u16,
                });
            }
        }

        let (token_index, token_postings) = flatten_postings(temp_tokens);
        let (trigram_index, trigram_postings) = flatten_postings(temp_trigrams);
        let (identifier_index, identifier_postings) = flatten_postings(temp_identifiers);

        Self {
            entities,
            names,
            token_index,
            token_postings,
            trigram_index,
            trigram_postings,
            identifier_index,
            identifier_postings,
        }
    }

    /// Build an empty index (useful for initial server startup before loading a list).
    pub fn empty() -> Self {
        Self::build(Vec::new())
    }

    pub fn entity_count(&self) -> usize {
        self.entities.len()
    }

    pub fn name_count(&self) -> usize {
        self.names.len()
    }

    pub fn entities(&self) -> &[WatchlistEntity] {
        &self.entities
    }

    /// Compute index cardinality and estimated heap memory footprint in bytes.
    pub fn stats(&self) -> IndexStats {
        let mut bytes = std::mem::size_of::<Self>();

        // Entities heap usage
        bytes += self.entities.capacity() * std::mem::size_of::<WatchlistEntity>();
        for e in &self.entities {
            bytes += e.id.capacity() + e.source_list.capacity() + e.primary_name.capacity();
            bytes += e.aliases.capacity() * std::mem::size_of::<String>();
            for a in &e.aliases {
                bytes += a.capacity();
            }
            bytes += e.normalized_names.capacity() * std::mem::size_of::<crate::model::NormalizedName>();
            for n in &e.normalized_names {
                bytes += n.original.capacity()
                    + n.normalized.capacity()
                    + n.sorted_tokens.capacity()
                    + n.tokens.capacity() * std::mem::size_of::<String>()
                    + n.legal_forms.capacity() * std::mem::size_of::<String>();
                for t in &n.tokens {
                    bytes += t.capacity();
                }
                for lf in &n.legal_forms {
                    bytes += lf.capacity();
                }
            }
            bytes += e.birth_years.capacity() * std::mem::size_of::<u16>();
            bytes += e.countries.capacity() * std::mem::size_of::<String>();
            for c in &e.countries {
                bytes += c.capacity();
            }
            bytes += e.identifiers.capacity() * std::mem::size_of::<crate::model::Identifier>();
            for id in &e.identifiers {
                bytes += id.value.capacity() + id.normalized_value.capacity();
            }
        }

        // Compact CSR arrays and hash maps
        bytes += self.names.capacity() * std::mem::size_of::<IndexedName>();
        bytes += self.token_postings.capacity() * std::mem::size_of::<u32>();
        bytes += self.trigram_postings.capacity() * std::mem::size_of::<u32>();
        bytes += self.identifier_postings.capacity() * std::mem::size_of::<u32>();

        bytes += self.token_index.capacity() * (std::mem::size_of::<(Box<str>, Range<u32>)>() + 8);
        for k in self.token_index.keys() {
            bytes += k.len();
        }
        bytes += self.trigram_index.capacity() * (std::mem::size_of::<(u32, Range<u32>)>() + 8);
        bytes +=
            self.identifier_index.capacity() * (std::mem::size_of::<(Box<str>, Range<u32>)>() + 8);
        for k in self.identifier_index.keys() {
            bytes += k.len();
        }

        IndexStats {
            entity_count: self.entities.len(),
            name_count: self.names.len(),
            unique_tokens: self.token_index.len(),
            unique_trigrams: self.trigram_index.len(),
            unique_identifiers: self.identifier_index.len(),
            estimated_memory_bytes: bytes,
        }
    }

    /// Screen a single entity query using the default `ScreeningConfig`.
    pub fn screen(&self, query: &ScreeningQuery) -> ScreeningResult {
        self.screen_with_config(query, &ScreeningConfig::default())
    }

    /// Screen a single entity query using explicit thresholds and blocking parameters.
    pub fn screen_with_config(
        &self,
        query: &ScreeningQuery,
        config: &ScreeningConfig,
    ) -> ScreeningResult {
        let start = Instant::now();
        let normalized_query = normalize_name(&query.name, query.entity_type);
        let norm_country = query.country.as_deref().and_then(normalize_country);
        let norm_ident = query
            .identifier
            .as_deref()
            .map(normalize_identifier)
            .filter(|s| !s.is_empty());

        if self.entities.is_empty()
            || (normalized_query.normalized.is_empty() && norm_ident.is_none())
        {
            return ScreeningResult {
                decision: config.decide(None),
                normalized_query,
                matches: Vec::new(),
                duration_micros: start.elapsed().as_micros() as u64,
            };
        }

        let matches = SEARCH_SCRATCH.with(|cell| {
            let mut scratch = cell.borrow_mut();
            self.execute_two_stage(
                &normalized_query,
                query.birth_year,
                norm_country.as_deref(),
                norm_ident.as_deref(),
                config,
                &mut scratch,
            )
        });

        let top_score = matches.first().map(|m| m.final_score);
        let decision = config.decide(top_score);

        ScreeningResult {
            decision,
            normalized_query,
            matches,
            duration_micros: start.elapsed().as_micros() as u64,
        }
    }

    fn execute_two_stage(
        &self,
        normalized_query: &crate::model::NormalizedName,
        birth_year: Option<u16>,
        country: Option<&str>,
        norm_ident: Option<&str>,
        config: &ScreeningConfig,
        scratch: &mut SearchScratch,
    ) -> Vec<MatchCandidate> {
        scratch.prepare(self.names.len(), self.entities.len());
        let epoch = scratch.epoch;

        let scorer = QueryScorer::new(normalized_query, birth_year, country, norm_ident);
        let mut results: Vec<MatchCandidate> = Vec::with_capacity(config.max_results.min(16));

        // Fast-path exact identifier matches (always included with 1.0 override).
        if let Some(id_key) = norm_ident
            && let Some(range) = self.identifier_index.get(id_key)
        {
            let slice = &self.identifier_postings[range.start as usize..range.end as usize];
            for &entity_idx in slice {
                let entity = &self.entities[entity_idx as usize];
                let best_name = entity.normalized_names.first();
                let (score, explanation) = match best_name {
                    Some(n) => scorer.score_name(entity, n),
                    None => (
                        1.0,
                        MatchExplanation {
                            name_score: 0.0,
                            original_order_score: 0.0,
                            sorted_order_score: 0.0,
                            token_overlap: 0.0,
                            birth_year_delta: 0.0,
                            country_delta: 0.0,
                            exact_identifier_override: true,
                            matched_identifier: Some(id_key.to_string()),
                            legal_forms_stripped: Vec::new(),
                        },
                    ),
                };

                let candidate = MatchCandidate {
                    entity_id: entity.id.clone(),
                    matched_name: entity.primary_name.clone(),
                    source_list: entity.source_list.clone(),
                    entity_type: entity.entity_type,
                    final_score: score,
                    explanation,
                };
                record_entity_candidate(
                    entity_idx as usize,
                    candidate,
                    &mut results,
                    scratch.entity_epoch,
                    &mut scratch.entity_marks,
                    &mut scratch.entity_best_idx,
                );
            }
        }

        // Stage 1: Candidate Generation / Blocking via token & trigram inverted indices.
        if !normalized_query.normalized.is_empty() {
            // 1a. Token inverted index hits
            for tok in &normalized_query.tokens {
                if let Some(range) = self.token_index.get(tok.as_str()) {
                    let postings = &self.token_postings[range.start as usize..range.end as usize];
                    for &entry_id in postings {
                        let slot = &mut scratch.slots[entry_id as usize];
                        if slot.epoch != epoch {
                            slot.epoch = epoch;
                            slot.token_hits = 1;
                            slot.trigram_hits = 0;
                            scratch.touched.push(entry_id);
                        } else {
                            slot.token_hits = slot.token_hits.saturating_add(1);
                        }
                    }
                }
            }

            // 1b. Per-token character 3-gram inverted index hits
            extract_unique_trigrams(&normalized_query.tokens, &mut scratch.query_trigrams);
            let q_tri_count = scratch.query_trigrams.len();
            let q_len = normalized_query.normalized.len();

            // Skip ultra-common stop-trigrams (> 4% of corpus) when the query has enough
            // selective trigrams, drastically reducing Stage 1 cache pressure while preserving recall.
            let stop_posting_limit = (self.names.len() / 25).max(2048);
            let mut active_trigrams = 0usize;

            for &tri in &scratch.query_trigrams {
                if let Some(range) = self.trigram_index.get(&tri) {
                    let len = (range.end - range.start) as usize;
                    if q_tri_count >= 6 && len > stop_posting_limit {
                        continue;
                    }
                    active_trigrams += 1;
                    let postings = &self.trigram_postings[range.start as usize..range.end as usize];
                    for &entry_id in postings {
                        let slot = &mut scratch.slots[entry_id as usize];
                        if slot.epoch != epoch {
                            slot.epoch = epoch;
                            slot.token_hits = 0;
                            slot.trigram_hits = 1;
                            scratch.touched.push(entry_id);
                        } else {
                            slot.trigram_hits = slot.trigram_hits.saturating_add(1);
                        }
                    }
                }
            }

            let effective_tri_denom = active_trigrams.max(1);
            let min_tri_hits: u16 = if effective_tri_denom <= 2 {
                1
            } else {
                ((effective_tri_denom as f64 * config.min_trigram_ratio).ceil() as u16)
                    .max(2)
                    .min(effective_tri_denom as u16)
            };

            let q_len_f = q_len.max(1) as f64;
            let q_tri_f = effective_tri_denom as f32;

            for &entry_id in &scratch.touched {
                let slot = scratch.slots[entry_id as usize];
                let t_hits = slot.token_hits;
                let tri_hits = slot.trigram_hits;
                let entry = self.names[entry_id as usize];
                let e_len = entry.byte_len.max(1) as f64;
                let len_ratio = q_len_f.min(e_len) / q_len_f.max(e_len);

                let passes = if t_hits > 0 {
                    true
                } else {
                    tri_hits >= min_tri_hits && len_ratio >= config.min_length_ratio
                };

                if passes {
                    let tri_dice =
                        (2.0 * tri_hits as f32) / (q_tri_f + entry.trigram_count.max(1) as f32);
                    let priority = (t_hits as f32) * 2.0 + tri_dice * 2.5 + (len_ratio as f32);
                    scratch.stage1_candidates.push((entry_id, priority));
                }
            }

            // Cap Stage 2 scoring to top-K highest-priority Stage 1 candidates for bounded latency.
            if scratch.stage1_candidates.len() > config.max_stage2_candidates {
                let k = config.max_stage2_candidates;
                scratch.stage1_candidates.select_nth_unstable_by(k, |a, b| {
                    b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0))
                });
                scratch.stage1_candidates.truncate(k);
            }

            // Stage 2: Multi-field fuzzy scoring & metadata modifiers.
            for &(entry_id, _) in &scratch.stage1_candidates {
                let entry = self.names[entry_id as usize];
                let entity_idx = entry.entity_idx as usize;
                let entity = &self.entities[entity_idx];
                let cand_norm = &entity.normalized_names[entry.name_idx as usize];

                let Some((final_score, explanation)) =
                    scorer.score_name_filtered(entity, cand_norm, config.min_candidate_score)
                else {
                    continue;
                };

                let candidate = MatchCandidate {
                    entity_id: entity.id.clone(),
                    matched_name: cand_norm.original.clone(),
                    source_list: entity.source_list.clone(),
                    entity_type: entity.entity_type,
                    final_score,
                    explanation,
                };
                record_entity_candidate(
                    entity_idx,
                    candidate,
                    &mut results,
                    scratch.entity_epoch,
                    &mut scratch.entity_marks,
                    &mut scratch.entity_best_idx,
                );
            }
        }

        // Deterministic descending sort by final_score, then name_score, then entity_id.
        results.sort_by(|a, b| {
            b.final_score
                .total_cmp(&a.final_score)
                .then_with(|| b.explanation.name_score.total_cmp(&a.explanation.name_score))
                .then_with(|| a.entity_id.cmp(&b.entity_id))
        });
        results.truncate(config.max_results);
        results
    }
}

/// Deduplicate multiple name/alias hits for the same entity, keeping the highest-scoring one.
fn record_entity_candidate(
    entity_idx: usize,
    candidate: MatchCandidate,
    results: &mut Vec<MatchCandidate>,
    entity_epoch: u32,
    entity_marks: &mut [u32],
    entity_best_idx: &mut [usize],
) {
    if entity_marks[entity_idx] != entity_epoch {
        entity_marks[entity_idx] = entity_epoch;
        entity_best_idx[entity_idx] = results.len();
        results.push(candidate);
    } else {
        let pos = entity_best_idx[entity_idx];
        if candidate.final_score > results[pos].final_score {
            results[pos] = candidate;
        }
    }
}

/// Pack 3 ASCII bytes into a single `u32` trigram key (zero heap allocation).
#[inline]
fn pack_trigram(b0: u8, b1: u8, b2: u8) -> u32 {
    ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32)
}

/// Extract sorted, deduplicated per-token boundary-padded character 3-grams.
fn extract_unique_trigrams(tokens: &[String], out: &mut Vec<u32>) {
    for tok in tokens {
        let b = tok.as_bytes();
        match b.len() {
            0 => continue,
            1 => {
                out.push(pack_trigram(TOKEN_START, b[0], TOKEN_END));
            }
            2 => {
                out.push(pack_trigram(TOKEN_START, b[0], b[1]));
                out.push(pack_trigram(b[0], b[1], TOKEN_END));
            }
            n => {
                out.push(pack_trigram(TOKEN_START, b[0], b[1]));
                for win in b.windows(3) {
                    out.push(pack_trigram(win[0], win[1], win[2]));
                }
                out.push(pack_trigram(b[n - 2], b[n - 1], TOKEN_END));
            }
        }
    }
    out.sort_unstable();
    out.dedup();
}

/// Flatten `HashMap<K, Vec<u32>>` into CSR `(HashMap<K, Range<u32>>, Vec<u32>)`.
fn flatten_postings<K: Eq + std::hash::Hash>(
    map: FxHashMap<K, Vec<u32>>,
) -> (FxHashMap<K, Range<u32>>, Vec<u32>) {
    let total_postings: usize = map.values().map(Vec::len).sum();
    let mut postings = Vec::with_capacity(total_postings);
    let mut index = FxHashMap::with_capacity_and_hasher(map.len(), Default::default());

    for (key, list) in map {
        let start = postings.len() as u32;
        postings.extend_from_slice(&list);
        let end = postings.len() as u32;
        index.insert(key, start..end);
    }

    (index, postings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Decision, EntityType, Identifier};

    fn sample_index() -> WatchlistIndex {
        let entities = vec![
            WatchlistEntity::new(
                "EU-100",
                "EU_FSF",
                EntityType::Person,
                "Ivan Petrov",
                vec!["Ivan Sergeevich Petrov".to_string(), "Petrov, I.".to_string()],
                vec![1975],
                vec!["RU".to_string()],
                vec![Identifier::passport("RU-551122")],
            ),
            WatchlistEntity::new(
                "EU-200",
                "EU_FSF",
                EntityType::Person,
                "Jürgen Müller",
                vec![],
                vec![1968],
                vec!["DE".to_string()],
                vec![Identifier::tax_id("DE-990011")],
            ),
            WatchlistEntity::new(
                "EU-300",
                "EU_FSF",
                EntityType::Organization,
                "Nordic Energy Trading GmbH",
                vec!["Nordic Energy S.A.".to_string()],
                vec![],
                vec!["CH".to_string()],
                vec![Identifier::bic("NORDCHZZXXX")],
            ),
            WatchlistEntity::new(
                "UN-400",
                "UN",
                EntityType::Vessel,
                "MV Horizon Star",
                vec!["Horizon Star".to_string()],
                vec![],
                vec!["PA".to_string()],
                vec![],
            ),
        ];
        WatchlistIndex::build(entities)
    }

    #[test]
    fn matches_reordered_and_umlaut_names() {
        let idx = sample_index();

        let res = idx.screen(
            &ScreeningQuery::new("Petrov, Ivan")
                .with_birth_year(1975)
                .with_country("RU"),
        );
        assert_eq!(res.decision, Decision::Red);
        assert_eq!(res.matches[0].entity_id, "EU-100");
        assert_eq!(res.matches[0].final_score, 1.0);

        let res_umlaut = idx.screen(&ScreeningQuery::new("Juergen Mueller").with_country("DE"));
        assert_eq!(res_umlaut.decision, Decision::Red);
        assert_eq!(res_umlaut.matches[0].entity_id, "EU-200");
        assert_eq!(res_umlaut.matches[0].final_score, 1.0);
    }

    #[test]
    fn matches_typo_without_exact_token_via_trigram_blocking() {
        let idx = sample_index();

        // Both tokens have typos ("Iavn Petrv") so zero exact tokens match —
        // must be retrieved by Stage 1 trigram blocking!
        let res = idx.screen(
            &ScreeningQuery::new("Iavn Petrv")
                .with_birth_year(1975)
                .with_country("RU"),
        );
        assert!(!res.matches.is_empty(), "trigram blocking should retrieve typo match");
        assert_eq!(res.matches[0].entity_id, "EU-100");
        assert!(res.matches[0].final_score >= 0.85);
    }

    #[test]
    fn legal_form_stripping_matches_different_suffixes() {
        let idx = sample_index();

        let res = idx.screen(
            &ScreeningQuery::new("Nordic Energy Trading Ltd.")
                .with_entity_type(EntityType::Organization)
                .with_country("CH"),
        );
        assert_eq!(res.decision, Decision::Red);
        assert_eq!(res.matches[0].entity_id, "EU-300");
        assert_eq!(res.matches[0].explanation.name_score, 1.0);
        assert_eq!(res.matches[0].explanation.legal_forms_stripped, vec!["gmbh"]);
    }

    #[test]
    fn exact_identifier_override_works_even_with_unrelated_name() {
        let idx = sample_index();

        let res = idx.screen(
            &ScreeningQuery::new("Unknown Shell Company")
                .with_identifier("nord-chzz-xxx"),
        );
        assert_eq!(res.decision, Decision::Red);
        assert_eq!(res.matches[0].entity_id, "EU-300");
        assert_eq!(res.matches[0].final_score, 1.0);
        assert!(res.matches[0].explanation.exact_identifier_override);
    }

    #[test]
    fn mismatching_birth_year_and_country_reduce_score_to_green_or_yellow() {
        let idx = sample_index();

        let res = idx.screen(
            &ScreeningQuery::new("Ivan Petrov")
                .with_birth_year(1995)
                .with_country("US"),
        );
        // name_score = 1.0, birth_year = -0.20, country = -0.10 => 0.70 -> GREEN (< 0.72 default yellow)
        assert_eq!(res.matches[0].entity_id, "EU-100");
        assert!((res.matches[0].final_score - 0.70).abs() < 1e-4);
        assert_eq!(res.decision, Decision::Green);
    }

    #[test]
    fn clean_non_matching_name_returns_green() {
        let idx = sample_index();
        let res = idx.screen(&ScreeningQuery::new("Alice Wonderland"));
        assert_eq!(res.decision, Decision::Green);
        assert!(res.matches.is_empty());
    }
}
