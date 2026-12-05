use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use rayon::prelude::*;
use velox_cli::{read_batch_queries_csv, run_parallel_batch_scan, write_batch_report_json};
use velox_core::{
    Decision, EntityType, ScreeningConfig, ScreeningQuery, WatchlistIndex, parse_birth_year,
};
use velox_ingest::{
    generate_benchmark_queries, generate_synthetic_entities, load_watchlist_from_path,
};

#[derive(Debug, Parser)]
#[command(
    name = "velox",
    version,
    about = "VeloxMatch — ultra-fast in-memory sanctions & watchlist screening CLI"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Screen a single entity against a sanctions watchlist file (EU CSV/XML or UN XML)
    Check {
        /// Path to watchlist file (EU FSF CSV/XML or UN Consolidated XML)
        #[arg(long)]
        list: PathBuf,
        /// Entity name to screen
        #[arg(long)]
        name: String,
        /// Optional date of birth (YYYY-MM-DD or YYYY)
        #[arg(long)]
        dob: Option<String>,
        /// Optional ISO-3166 alpha-2 country code (e.g. DE, RU, US)
        #[arg(long)]
        country: Option<String>,
        /// Optional official identifier (BIC, Passport, TaxID, IMO)
        #[arg(long)]
        identifier: Option<String>,
        /// Optional entity type (person, organization, vessel)
        #[arg(long)]
        entity_type: Option<String>,
        /// Yellow decision threshold (0.0..=1.0)
        #[arg(long, default_value_t = 0.72)]
        yellow: f64,
        /// Red decision threshold (0.0..=1.0)
        #[arg(long, default_value_t = 0.88)]
        red: f64,
        /// Emit raw JSON output
        #[arg(long)]
        json: bool,
    },

    /// Parallel batch-screen a CSV file of entities against a sanctions watchlist
    Scan {
        /// Path to watchlist file (EU FSF CSV/XML or UN Consolidated XML)
        #[arg(long)]
        list: PathBuf,
        /// Input CSV containing entities to screen
        #[arg(long)]
        input: PathBuf,
        /// Output JSON report path
        #[arg(long)]
        output: PathBuf,
        /// Chunk size for rayon parallel dispatch
        #[arg(long, default_value_t = 256)]
        chunk_size: usize,
        /// Yellow decision threshold (0.0..=1.0)
        #[arg(long, default_value_t = 0.72)]
        yellow: f64,
        /// Red decision threshold (0.0..=1.0)
        #[arg(long, default_value_t = 0.88)]
        red: f64,
    },

    /// Run a synthetic throughput & memory benchmark
    Bench {
        /// Number of synthetic watchlist entities to generate & index
        #[arg(long, default_value_t = 100_000)]
        entities: usize,
        /// Number of screening queries to execute
        #[arg(long, default_value_t = 10_000)]
        queries: usize,
        /// Deterministic PRNG seed
        #[arg(long, default_value_t = 2026)]
        seed: u64,
        /// Optional number of rayon worker threads (defaults to all logical cores)
        #[arg(long)]
        threads: Option<usize>,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Command::Check {
            list,
            name,
            dob,
            country,
            identifier,
            entity_type,
            yellow,
            red,
            json,
        } => {
            let load_start = Instant::now();
            let entities = load_watchlist_from_path(&list)
                .with_context(|| format!("failed to load watchlist '{}'", list.display()))?;
            let index = WatchlistIndex::build(entities);
            let load_ms = load_start.elapsed().as_secs_f64() * 1000.0;

            let birth_year = match dob {
                Some(ref raw) => {
                    let parsed = parse_birth_year(raw)
                        .with_context(|| format!("could not parse birth year from '{raw}'"))?;
                    Some(parsed)
                }
                None => None,
            };

            let parsed_type = match entity_type {
                Some(ref raw) => Some(
                    raw.parse::<EntityType>()
                        .map_err(|e| anyhow::anyhow!(e))?,
                ),
                None => None,
            };

            let config = ScreeningConfig {
                yellow_threshold: yellow,
                red_threshold: red,
                ..ScreeningConfig::default()
            };

            let query = ScreeningQuery {
                name,
                entity_type: parsed_type,
                birth_year,
                country,
                identifier,
            };

            let result = index.screen_with_config(&query, &config);

            if json {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                println!(
                    "VeloxMatch Check | Watchlist: {} entities ({} names) loaded in {:.2} ms",
                    index.entity_count(),
                    index.name_count(),
                    load_ms
                );
                println!("  Query:            {}", query.name);
                println!(
                    "  Normalized:       {} (sorted: {})",
                    result.normalized_query.normalized, result.normalized_query.sorted_tokens
                );
                if !result.normalized_query.legal_forms.is_empty() {
                    println!(
                        "  Legal Forms:      {:?}",
                        result.normalized_query.legal_forms
                    );
                }
                println!("  Decision:         {}", result.decision);
                println!("  Screen Duration:  {} us", result.duration_micros);
                if result.matches.is_empty() {
                    println!("  Matches:          none");
                } else {
                    println!("  Matches ({}):", result.matches.len());
                    for (rank, m) in result.matches.iter().enumerate() {
                        println!(
                            "    {}. [{}] {} ({}, {}) — score: {:.4}",
                            rank + 1,
                            m.entity_id,
                            m.matched_name,
                            m.source_list,
                            m.entity_type,
                            m.final_score
                        );
                        println!(
                            "       breakdown: name={:.4} (orig={:.4}, sorted={:.4}), token_overlap={:.4}, dob_delta={:+.2}, country_delta={:+.2}, id_override={}",
                            m.explanation.name_score,
                            m.explanation.original_order_score,
                            m.explanation.sorted_order_score,
                            m.explanation.token_overlap,
                            m.explanation.birth_year_delta,
                            m.explanation.country_delta,
                            m.explanation.exact_identifier_override
                        );
                    }
                }
            }
        }

        Command::Scan {
            list,
            input,
            output,
            chunk_size,
            yellow,
            red,
        } => {
            let load_start = Instant::now();
            let entities = load_watchlist_from_path(&list)
                .with_context(|| format!("failed to load watchlist '{}'", list.display()))?;
            let index = WatchlistIndex::build(entities);
            let load_ms = load_start.elapsed().as_secs_f64() * 1000.0;

            let rows = read_batch_queries_csv(&input)?;
            let config = ScreeningConfig {
                yellow_threshold: yellow,
                red_threshold: red,
                ..ScreeningConfig::default()
            };

            let report = run_parallel_batch_scan(&index, &rows, &config, chunk_size);
            write_batch_report_json(&output, &report)?;

            println!("VeloxMatch Batch Scan Complete");
            println!(
                "  Watchlist:   {} entities ({} names) loaded in {:.2} ms",
                report.summary.watchlist_entities, report.summary.watchlist_names, load_ms
            );
            println!("  Scanned:     {} queries", report.summary.total_queries);
            println!(
                "  Decisions:   GREEN={} | YELLOW={} | RED={}",
                report.summary.green, report.summary.yellow, report.summary.red
            );
            println!(
                "  Elapsed:     {:.2} ms ({:.0} checks/sec)",
                report.summary.elapsed_ms, report.summary.checks_per_sec
            );
            println!("  Output JSON: {}", output.display());
        }

        Command::Bench {
            entities: entity_count,
            queries: query_count,
            seed,
            threads,
        } => {
            if let Some(t) = threads {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(t)
                    .build_global()
                    .ok();
            }

            println!("==============================================================");
            println!("  VeloxMatch Synthetic Benchmark");
            println!("==============================================================");

            let gen_start = Instant::now();
            let entities = generate_synthetic_entities(entity_count, seed);
            let gen_ms = gen_start.elapsed().as_secs_f64() * 1000.0;

            let queries = generate_benchmark_queries(&entities, query_count, seed);

            let build_start = Instant::now();
            let index = WatchlistIndex::build(entities);
            let build_ms = build_start.elapsed().as_secs_f64() * 1000.0;

            let stats = index.stats();
            let mem_mb = stats.estimated_memory_bytes as f64 / (1024.0 * 1024.0);
            let bytes_per_entity = if stats.entity_count > 0 {
                stats.estimated_memory_bytes as f64 / stats.entity_count as f64
            } else {
                0.0
            };

            println!("Dataset & Index:");
            println!("  Entities:          {}", stats.entity_count);
            println!("  Indexed Names:     {}", stats.name_count);
            println!("  Unique Tokens:     {}", stats.unique_tokens);
            println!("  Unique Trigrams:   {}", stats.unique_trigrams);
            println!("  Unique IDs:        {}", stats.unique_identifiers);
            println!("  Synthetic Gen:     {:.2} ms", gen_ms);
            println!("  Index Build:       {:.2} ms", build_ms);
            println!(
                "  Index Memory:      {:.2} MiB ({:.0} bytes/entity)",
                mem_mb, bytes_per_entity
            );

            let config = ScreeningConfig::default();

            // Warm-up thread-local scratch buffers on a small slice
            let warmup = query_count.min(200);
            queries[..warmup].par_iter().for_each(|q| {
                let _ = index.screen_with_config(q, &config);
            });

            // Parallel throughput benchmark across all rayon worker threads
            let par_start = Instant::now();
            let results: Vec<(Decision, u64)> = queries
                .par_chunks(128)
                .flat_map_iter(|chunk| {
                    chunk.iter().map(|q| {
                        let r = index.screen_with_config(q, &config);
                        (r.decision, r.duration_micros)
                    })
                })
                .collect();
            let par_secs = par_start.elapsed().as_secs_f64();

            let mut green = 0usize;
            let mut yellow = 0usize;
            let mut red = 0usize;
            let mut latencies: Vec<u64> = Vec::with_capacity(results.len());
            for (d, us) in results {
                match d {
                    Decision::Green => green += 1,
                    Decision::Yellow => yellow += 1,
                    Decision::Red => red += 1,
                }
                latencies.push(us);
            }
            latencies.sort_unstable();

            let pct = |p: f64| -> u64 {
                if latencies.is_empty() {
                    return 0;
                }
                let idx = ((latencies.len() as f64 * p).ceil() as usize)
                    .saturating_sub(1)
                    .min(latencies.len() - 1);
                latencies[idx]
            };

            let avg_us = if !latencies.is_empty() {
                latencies.iter().sum::<u64>() as f64 / latencies.len() as f64
            } else {
                0.0
            };
            let throughput = if par_secs > 0.0 {
                query_count as f64 / par_secs
            } else {
                0.0
            };

            println!("--------------------------------------------------------------");
            println!(
                "Parallel Screening ({} threads, {} queries):",
                rayon::current_num_threads(),
                query_count
            );
            println!("  Total Elapsed:     {:.2} ms", par_secs * 1000.0);
            println!("  Throughput:        {:.0} checks/sec", throughput);
            println!(
                "  Latency (us):      avg={:.1} | p50={} | p95={} | p99={}",
                avg_us,
                pct(0.50),
                pct(0.95),
                pct(0.99)
            );
            println!(
                "  Decisions:         GREEN={} | YELLOW={} | RED={}",
                green, yellow, red
            );
            println!("==============================================================");
        }
    }

    Ok(())
}
