use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use velox_core::{
    Decision, EntityType, ScreeningConfig, ScreeningQuery, ScreeningResult, WatchlistIndex,
    parse_birth_year,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchQueryRow {
    pub query_id: String,
    pub query: ScreeningQuery,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchScanEntry {
    pub query_id: String,
    pub query: ScreeningQuery,
    pub result: ScreeningResult,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchScanSummary {
    pub watchlist_entities: usize,
    pub watchlist_names: usize,
    pub total_queries: usize,
    pub green: usize,
    pub yellow: usize,
    pub red: usize,
    pub elapsed_ms: f64,
    pub checks_per_sec: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchScanReport {
    pub summary: BatchScanSummary,
    pub results: Vec<BatchScanEntry>,
}

/// Read screening queries from a CSV file (supporting columns `id`/`query_id`, `name`,
/// `dob`/`birth_year`, `country`, `identifier`, `entity_type`).
pub fn read_batch_queries_csv(path: &Path) -> Result<Vec<BatchQueryRow>> {
    let file = File::open(path)
        .with_context(|| format!("failed to open input CSV '{}'", path.display()))?;
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(BufReader::new(file));

    let headers: Vec<String> = reader
        .headers()?
        .iter()
        .map(|h| h.trim().to_ascii_lowercase())
        .collect();

    let col = |names: &[&str]| -> Option<usize> {
        names
            .iter()
            .find_map(|name| headers.iter().position(|h| h == name))
    };

    let col_id = col(&["id", "query_id", "ref", "reference"]);
    let col_name = col(&["name", "full_name", "entity_name", "customer_name"])
        .context("input CSV must contain a 'name' column")?;
    let col_dob = col(&["dob", "birth_date", "birthdate", "birth_year", "year"]);
    let col_country = col(&["country", "country_code", "iso2"]);
    let col_ident = col(&["identifier", "id_number", "bic", "passport", "tax_id"]);
    let col_type = col(&["entity_type", "type"]);

    let mut rows = Vec::new();
    for (idx, rec) in reader.records().enumerate() {
        let record = rec?;
        let get = |c: Option<usize>| -> Option<String> {
            c.and_then(|i| record.get(i))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };

        let name = record.get(col_name).map(str::trim).unwrap_or("").to_string();
        let query_id = get(col_id).unwrap_or_else(|| format!("ROW-{}", idx + 1));
        let birth_year = get(col_dob).as_deref().and_then(parse_birth_year);
        let country = get(col_country);
        let identifier = get(col_ident);
        let entity_type = get(col_type)
            .as_deref()
            .and_then(|t| t.parse::<EntityType>().ok());

        rows.push(BatchQueryRow {
            query_id,
            query: ScreeningQuery {
                name,
                entity_type,
                birth_year,
                country,
                identifier,
            },
        });
    }

    Ok(rows)
}

/// Run parallel chunked screening across all CPU cores against the immutable `WatchlistIndex`.
pub fn run_parallel_batch_scan(
    index: &WatchlistIndex,
    rows: &[BatchQueryRow],
    config: &ScreeningConfig,
    chunk_size: usize,
) -> BatchScanReport {
    let chunk_size = chunk_size.max(1);
    let start = Instant::now();

    let results: Vec<BatchScanEntry> = rows
        .par_chunks(chunk_size)
        .flat_map_iter(|chunk| {
            chunk.iter().map(|row| BatchScanEntry {
                query_id: row.query_id.clone(),
                query: row.query.clone(),
                result: index.screen_with_config(&row.query, config),
            })
        })
        .collect();

    let elapsed = start.elapsed();
    let elapsed_secs = elapsed.as_secs_f64();

    let mut green = 0usize;
    let mut yellow = 0usize;
    let mut red = 0usize;
    for entry in &results {
        match entry.result.decision {
            Decision::Green => green += 1,
            Decision::Yellow => yellow += 1,
            Decision::Red => red += 1,
        }
    }

    let checks_per_sec = if elapsed_secs > 0.0 {
        rows.len() as f64 / elapsed_secs
    } else {
        0.0
    };

    BatchScanReport {
        summary: BatchScanSummary {
            watchlist_entities: index.entity_count(),
            watchlist_names: index.name_count(),
            total_queries: rows.len(),
            green,
            yellow,
            red,
            elapsed_ms: elapsed_secs * 1000.0,
            checks_per_sec,
        },
        results,
    }
}

/// Write a `BatchScanReport` to JSON at `output_path`.
pub fn write_batch_report_json(path: &Path, report: &BatchScanReport) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let file = File::create(path)
        .with_context(|| format!("failed to create output file '{}'", path.display()))?;
    serde_json::to_writer_pretty(BufWriter::new(file), report)?;
    Ok(())
}
