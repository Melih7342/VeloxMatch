use std::path::PathBuf;

use velox_cli::{read_batch_queries_csv, run_parallel_batch_scan, write_batch_report_json};
use velox_core::{Decision, ScreeningConfig, WatchlistIndex};
use velox_ingest::load_watchlist_from_path;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn integration_realistic_batch_scan_eu_xml_and_queries_csv() {
    let root = workspace_root();
    let list_path = root.join("fixtures").join("eu_fsf_sample.xml");
    let queries_path = root.join("fixtures").join("batch_queries.csv");

    let entities = load_watchlist_from_path(&list_path).expect("load EU XML fixture");
    assert_eq!(entities.len(), 5);

    let index = WatchlistIndex::build(entities);
    let rows = read_batch_queries_csv(&queries_path).expect("read batch queries CSV");
    assert_eq!(rows.len(), 7);

    let report = run_parallel_batch_scan(&index, &rows, &ScreeningConfig::default(), 2);
    assert_eq!(report.summary.total_queries, 7);

    let by_id = |id: &str| {
        report
            .results
            .iter()
            .find(|r| r.query_id == id)
            .expect("query_id present")
    };

    // Q-001: "Petrov, Ivan" + 1975 + RU -> RED exact reordered match
    assert_eq!(by_id("Q-001").result.decision, Decision::Red);
    assert_eq!(by_id("Q-001").result.matches[0].entity_id, "EU.1001.10");

    // Q-002: "Juergen Mueller" + 1968 + DE -> RED umlaut transliteration match
    assert_eq!(by_id("Q-002").result.decision, Decision::Red);
    assert_eq!(by_id("Q-002").result.matches[0].entity_id, "EU.1002.20");

    // Q-003: "Nordic Energy Trading Ltd." + CH -> RED legal form stripped match
    assert_eq!(by_id("Q-003").result.decision, Decision::Red);
    assert_eq!(by_id("Q-003").result.matches[0].entity_id, "EU.1003.30");

    // Q-004: "Counterparty Shell Co" + BIC NORDCHZZXXX -> RED exact identifier override
    assert_eq!(by_id("Q-004").result.decision, Decision::Red);
    assert_eq!(by_id("Q-004").result.matches[0].final_score, 1.0);
    assert!(
        by_id("Q-004").result.matches[0]
            .explanation
            .exact_identifier_override
    );

    // Q-005: "Ivan Petrov" + wrong DOB (1998) + wrong country (US) -> penalized to 0.70 (GREEN)
    assert_eq!(by_id("Q-005").result.decision, Decision::Green);

    // Q-006: "Clara Greenwood" -> GREEN clean customer
    assert_eq!(by_id("Q-006").result.decision, Decision::Green);
    assert!(by_id("Q-006").result.matches.is_empty());

    // Q-007: "Jose Garcia Nunez" + 1981 + VE -> RED diacritic folding match
    assert_eq!(by_id("Q-007").result.decision, Decision::Red);
    assert_eq!(by_id("Q-007").result.matches[0].entity_id, "EU.1005.50");

    // Verify JSON output serialization works end-to-end
    let out_path = std::env::temp_dir().join("velox_batch_integration_test.json");
    write_batch_report_json(&out_path, &report).expect("write report JSON");
    let raw_json = std::fs::read_to_string(&out_path).expect("read written JSON");
    assert!(raw_json.contains("\"EU.1001.10\""));
    let _ = std::fs::remove_file(&out_path);
}
