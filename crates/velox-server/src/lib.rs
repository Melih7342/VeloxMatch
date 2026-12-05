use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use velox_core::{
    EntityType, ScreeningConfig, ScreeningQuery, ScreeningResult, parse_birth_year,
};
use velox_ingest::{WatchlistStore, generate_synthetic_entities};

/// Shared server state holding the lock-free `ArcSwap`-backed watchlist store.
pub struct AppState {
    pub store: Arc<WatchlistStore>,
    pub default_config: ScreeningConfig,
}

impl AppState {
    pub fn new(store: Arc<WatchlistStore>) -> Self {
        Self {
            store,
            default_config: ScreeningConfig::default(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub version: u64,
    pub source: String,
    pub loaded_at_unix: u64,
    pub entity_count: usize,
    pub name_count: usize,
    pub estimated_memory_bytes: usize,
}

#[derive(Debug, Deserialize)]
pub struct ScreenRequest {
    pub name: String,
    pub entity_type: Option<EntityType>,
    pub birth_year: Option<u16>,
    pub dob: Option<String>,
    pub country: Option<String>,
    pub identifier: Option<String>,
    pub yellow_threshold: Option<f64>,
    pub red_threshold: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct ReloadRequest {
    pub path: Option<String>,
    pub synthetic_count: Option<usize>,
    pub seed: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ReloadResponse {
    pub status: String,
    pub version: u64,
    pub source: String,
    pub entity_count: usize,
    pub name_count: usize,
    pub estimated_memory_bytes: usize,
    pub reload_ms: f64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub error: String,
}

/// Construct the Axum HTTP router exposing `/health`, `/v1/screen`, and `/v1/watchlist/reload`.
pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(health_handler))
        .route("/v1/screen", post(screen_handler))
        .route("/v1/watchlist/reload", post(reload_handler))
        .with_state(state)
}

async fn health_handler(State(state): State<Arc<AppState>>) -> Json<HealthResponse> {
    let snap = state.store.load();
    Json(HealthResponse {
        status: "ok".to_string(),
        version: snap.metadata.version,
        source: snap.metadata.source.clone(),
        loaded_at_unix: snap.metadata.loaded_at_unix,
        entity_count: snap.metadata.stats.entity_count,
        name_count: snap.metadata.stats.name_count,
        estimated_memory_bytes: snap.metadata.stats.estimated_memory_bytes,
    })
}

async fn screen_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ScreenRequest>,
) -> Json<ScreeningResult> {
    let birth_year = req
        .birth_year
        .or_else(|| req.dob.as_deref().and_then(parse_birth_year));

    let query = ScreeningQuery {
        name: req.name,
        entity_type: req.entity_type,
        birth_year,
        country: req.country,
        identifier: req.identifier,
    };

    let mut config = state.default_config.clone();
    if let Some(y) = req.yellow_threshold {
        config.yellow_threshold = y;
    }
    if let Some(r) = req.red_threshold {
        config.red_threshold = r;
    }

    // Lock-free atomic read from ArcSwap — never blocks during concurrent reloads.
    let snap = state.store.load();
    let result = snap.index.screen_with_config(&query, &config);
    Json(result)
}

async fn reload_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ReloadRequest>,
) -> Result<Json<ReloadResponse>, (StatusCode, Json<ErrorResponse>)> {
    let start = Instant::now();
    let store = Arc::clone(&state.store);

    let new_snap = if let Some(path_str) = req.path {
        let path = PathBuf::from(path_str);
        tokio::task::spawn_blocking(move || store.reload_from_path(&path))
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(ErrorResponse {
                        error: format!("reload task panicked: {e}"),
                    }),
                )
            })?
            .map_err(|e| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error: format!("failed to reload watchlist: {e}"),
                    }),
                )
            })?
    } else if let Some(count) = req.synthetic_count {
        let seed = req.seed.unwrap_or(2026);
        tokio::task::spawn_blocking(move || {
            let entities = generate_synthetic_entities(count, seed);
            store.swap_entities(entities, format!("synthetic:{count}:seed={seed}"))
        })
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: format!("reload task panicked: {e}"),
                }),
            )
        })?
    } else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "provide either 'path' or 'synthetic_count' in reload payload".to_string(),
            }),
        ));
    };

    let reload_ms = start.elapsed().as_secs_f64() * 1000.0;
    Ok(Json(ReloadResponse {
        status: "reloaded".to_string(),
        version: new_snap.metadata.version,
        source: new_snap.metadata.source.clone(),
        entity_count: new_snap.metadata.stats.entity_count,
        name_count: new_snap.metadata.stats.name_count,
        estimated_memory_bytes: new_snap.metadata.stats.estimated_memory_bytes,
        reload_ms,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    use velox_core::{Decision, Identifier, WatchlistEntity};

    #[tokio::test]
    async fn health_screen_and_zero_downtime_reload_flow() {
        let initial = vec![WatchlistEntity::new(
            "EU-1",
            "EU_FSF",
            EntityType::Person,
            "Ivan Petrov",
            vec![],
            vec![1975],
            vec!["RU".to_string()],
            vec![Identifier::passport("RU-778899")],
        )];
        let store = Arc::new(WatchlistStore::from_entities(initial, "unit-test"));
        let app = build_router(Arc::new(AppState::new(store)));

        // 1. Check /health
        let resp = app
            .clone()
            .oneshot(Request::builder().uri("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        let health: HealthResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(health.status, "ok");
        assert_eq!(health.version, 1);
        assert_eq!(health.entity_count, 1);

        // 2. Check /v1/screen hit
        let screen_req = Request::builder()
            .method("POST")
            .uri("/v1/screen")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"name":"Petrov, Ivan","dob":"1975-04-12","country":"RU"}"#,
            ))
            .unwrap();
        let resp = app.clone().oneshot(screen_req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        let result: ScreeningResult = serde_json::from_slice(&body).unwrap();
        assert_eq!(result.decision, Decision::Red);
        assert_eq!(result.matches[0].entity_id, "EU-1");

        // 3. Hot-reload via /v1/watchlist/reload
        let reload_req = Request::builder()
            .method("POST")
            .uri("/v1/watchlist/reload")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"synthetic_count":50,"seed":7}"#))
            .unwrap();
        let resp = app.clone().oneshot(reload_req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        let reloaded: ReloadResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(reloaded.status, "reloaded");
        assert_eq!(reloaded.version, 2);
        assert_eq!(reloaded.entity_count, 50);

        // 4. Verify /health reflects swapped snapshot atomically
        let resp = app
            .oneshot(Request::builder().uri("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        let health2: HealthResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(health2.version, 2);
        assert_eq!(health2.entity_count, 50);
    }
}
