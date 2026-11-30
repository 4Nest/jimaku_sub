//! 内部 HTTP 接收服务（供 streaming-worker 拉取追更列表、上报字幕并直推 Telegram 频道）

use std::sync::Arc;

use anyhow::{Context, Result};
use axum::{
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use crate::{
    bot::text::{channel_caption, html_escape, ChannelSubtitle},
    config::Config,
    database::{Database, StreamingWatch},
    downloader::Downloader,
    jimaku::JimakuClient,
    scheduler::{Scheduler, MAX_DOCUMENT_SIZE},
    telegram::{ChannelNotifier, DocumentSource, SubtitleSource, TelegramNotifier},
};

pub const STREAMING_NETFLIX_ENTRY_ID: i64 = -2;
pub const STREAMING_AMAZON_ENTRY_ID: i64 = -3;
pub const STREAMING_ABEMA_ENTRY_ID: i64 = -4;
pub const STREAMING_TVER_ENTRY_ID: i64 = -5;

#[derive(Clone)]
pub struct IngestState {
    pub config: Config,
    pub db: Arc<Database>,
    pub jimaku: Arc<JimakuClient>,
    pub scheduler: Arc<Scheduler>,
    pub downloader: Arc<Downloader>,
    pub notifier: TelegramNotifier,
    pub channel: Option<ChannelNotifier>,
    pub cancel: CancellationToken,
}

#[derive(Debug, Serialize)]
struct WatchWithProgress {
    #[serde(flatten)]
    watch: StreamingWatch,
    ingested_episodes: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct WatchStatusPayload {
    title_ja: Option<String>,
    title_en: Option<String>,
    last_error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IngestPayload {
    platform: String,
    series_id: String,
    episode_id: String,
    track_key: String,
    file_name: String,
    #[serde(default)]
    title_ja: Option<String>,
    #[serde(default)]
    title_en: Option<String>,
    #[serde(default)]
    anilist_id: Option<i32>,
    source_url: String,
    #[serde(default)]
    content_base64: String,
    /// 静默建基线：仅写入 streaming_ingested 去重，不推送至 Telegram 频道（防止长番历史旧集刷屏）
    #[serde(default)]
    silent_baseline: bool,
}

#[derive(Debug, Deserialize)]
struct IngestBundlePayload {
    platform: String,
    series_id: String,
    #[serde(default)]
    watch_id: Option<i64>,
    episode_ids: Vec<String>,
    file_name: String,
    #[serde(default)]
    title_ja: Option<String>,
    #[serde(default)]
    title_en: Option<String>,
    #[serde(default)]
    anilist_id: Option<i32>,
    source_url: String,
    content_base64: String,
    /// 合集发送完成后自动停用该完结番追更任务
    #[serde(default = "default_true_flag")]
    disable_after_push: bool,
}

fn default_true_flag() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct AutoSyncItem {
    platform: String,
    series_id: String,
    source_url: String,
    #[serde(default)]
    title_ja: Option<String>,
    #[serde(default)]
    title_en: Option<String>,
    #[serde(default)]
    anilist_id: Option<i32>,
    #[serde(default)]
    check_interval_seconds: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct AutoSyncPayload {
    #[serde(default)]
    upsert: Vec<AutoSyncItem>,
    /// 已完结或下架的 auto_managed 任务（按 platform + series_id 自动停用）
    #[serde(default)]
    retire_ids: Vec<i64>,
}

#[derive(Debug, Deserialize)]
struct IngestedQuery {
    platform: String,
}

#[derive(Debug, Serialize)]
struct IngestResponse {
    status: &'static str,
    channel_pushed: bool,
}

#[derive(Debug, Deserialize)]
struct AlertPayload {
    platform: String,
    message: String,
}

pub fn build_router(state: IngestState) -> Router {
    let mut router = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/api/watches", get(list_watches))
        .route("/api/watches/auto-sync", post(auto_sync_watches))
        .route("/api/ingested", get(list_ingested_for_platform))
        .route("/api/worker-config", get(get_worker_config))
        .route("/api/watches/:id/status", post(update_watch_status))
        .route("/api/ingest", post(ingest_subtitle))
        .route("/api/ingest-bundle", post(ingest_bundle))
        .route("/api/alert", post(send_alert));

    if state.config.webui.enabled {
        router = router.merge(crate::web::webui_routes());
    }

    router
        .layer(DefaultBodyLimit::max(32 * 1024 * 1024))
        .with_state(state)
}

pub async fn serve(state: IngestState, cancel: CancellationToken) -> Result<()> {
    let bind = state.config.ingest.bind.clone();
    let listener = TcpListener::bind(&bind)
        .await
        .with_context(|| format!("Failed to bind ingest HTTP server on {}", bind))?;
    info!("Ingest HTTP API listening on {}", bind);

    axum::serve(listener, build_router(state))
        .with_graceful_shutdown(async move {
            cancel.cancelled().await;
            info!("Ingest HTTP server shutting down");
        })
        .await
        .context("Ingest HTTP server exited with error")?;

    Ok(())
}

fn check_auth(headers: &HeaderMap, expected_token: &str) -> std::result::Result<(), StatusCode> {
    let Some(raw) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    let token = raw.strip_prefix("Bearer ").unwrap_or("").trim();
    if token.is_empty() || token != expected_token.trim() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(())
}

async fn list_watches(
    State(state): State<IngestState>,
    headers: HeaderMap,
) -> std::result::Result<Json<Vec<WatchWithProgress>>, (StatusCode, String)> {
    check_auth(&headers, &state.config.ingest.token)
        .map_err(|s| (s, "unauthorized".to_string()))?;

    let watches = state
        .db
        .list_streaming_watches(true)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut out = Vec::with_capacity(watches.len());
    for watch in watches {
        let ingested_episodes = state
            .db
            .list_ingested_episodes(&watch.platform, &watch.series_id)
            .await
            .unwrap_or_default();
        out.push(WatchWithProgress {
            watch,
            ingested_episodes,
        });
    }
    Ok(Json(out))
}

async fn list_ingested_for_platform(
    State(state): State<IngestState>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<IngestedQuery>,
) -> std::result::Result<Json<Vec<String>>, (StatusCode, String)> {
    check_auth(&headers, &state.config.ingest.token)
        .map_err(|s| (s, "unauthorized".to_string()))?;
    let plat = q.platform.trim().to_ascii_lowercase();
    let eps = state
        .db
        .list_ingested_episodes_for_platform(&plat)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(eps))
}

async fn auto_sync_watches(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Json(payload): Json<AutoSyncPayload>,
) -> std::result::Result<Json<serde_json::Value>, (StatusCode, String)> {
    check_auth(&headers, &state.config.ingest.token)
        .map_err(|s| (s, "unauthorized".to_string()))?;

    let mut upserted = 0usize;
    for item in payload.upsert {
        let plat = item.platform.trim().to_ascii_lowercase();
        if !matches!(plat.as_str(), "netflix" | "amazon" | "abema" | "tver") {
            continue;
        }
        if item.series_id.trim().is_empty() || item.source_url.trim().is_empty() {
            continue;
        }
        if let Err(e) = state
            .db
            .upsert_streaming_watch_ex(
                &plat,
                item.series_id.trim(),
                item.source_url.trim(),
                item.title_ja.as_deref(),
                item.title_en.as_deref(),
                item.anilist_id,
                "ja",
                item.check_interval_seconds,
                true,
                false,
            )
            .await
        {
            warn!("auto-sync upsert {}:{} failed: {}", plat, item.series_id, e);
        } else {
            upserted += 1;
        }
    }

    let mut retired = 0usize;
    for id in payload.retire_ids {
        if let Ok(Some(w)) = state.db.get_streaming_watch_by_id(id).await {
            if w.auto_managed
                && w.enabled
                && state
                    .db
                    .set_streaming_watch_enabled(id, false)
                    .await
                    .unwrap_or(false)
            {
                retired += 1;
            }
        }
    }

    Ok(Json(serde_json::json!({
        "upserted": upserted,
        "retired": retired
    })))
}

async fn get_worker_config(
    State(state): State<IngestState>,
    headers: HeaderMap,
) -> std::result::Result<Json<serde_json::Value>, (StatusCode, String)> {
    check_auth(&headers, &state.config.ingest.token)
        .map_err(|s| (s, "unauthorized".to_string()))?;
    let settings = state
        .db
        .get_effective_source_settings(&state.config)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "worker_interval_seconds": settings.worker_interval_seconds,
        "tver_enabled": settings.tver_enabled,
        "auto_discovery_enabled": settings.auto_discovery_enabled,
        "auto_discovery_dry_run": settings.auto_discovery_dry_run
    })))
}

async fn update_watch_status(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(payload): Json<WatchStatusPayload>,
) -> std::result::Result<StatusCode, (StatusCode, String)> {
    check_auth(&headers, &state.config.ingest.token)
        .map_err(|s| (s, "unauthorized".to_string()))?;

    state
        .db
        .update_streaming_watch_status(
            id,
            payload.title_ja.as_deref(),
            payload.title_en.as_deref(),
            payload.last_error.as_deref(),
        )
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(StatusCode::NO_CONTENT)
}

async fn ingest_subtitle(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Json(payload): Json<IngestPayload>,
) -> std::result::Result<Json<IngestResponse>, (StatusCode, String)> {
    check_auth(&headers, &state.config.ingest.token)
        .map_err(|s| (s, "unauthorized".to_string()))?;

    let platform = payload.platform.trim().to_ascii_lowercase();
    let entry_id = match platform.as_str() {
        "netflix" => STREAMING_NETFLIX_ENTRY_ID,
        "amazon" => STREAMING_AMAZON_ENTRY_ID,
        "abema" => STREAMING_ABEMA_ENTRY_ID,
        "tver" => STREAMING_TVER_ENTRY_ID,
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("unsupported platform: {}", payload.platform),
            ));
        }
    };

    if state
        .db
        .is_streaming_ingested(&platform, &payload.episode_id, &payload.track_key)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    {
        return Ok(Json(IngestResponse {
            status: "duplicate",
            channel_pushed: false,
        }));
    }

    if payload.silent_baseline {
        state
            .db
            .record_streaming_ingested(
                &platform,
                &payload.series_id,
                &payload.episode_id,
                &payload.track_key,
                &payload.file_name,
            )
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        return Ok(Json(IngestResponse {
            status: "baseline",
            channel_pushed: false,
        }));
    }

    let bytes = BASE64
        .decode(payload.content_base64.trim())
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid base64: {}", e)))?;
    if bytes.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "empty subtitle content".to_string(),
        ));
    }
    if bytes.len() as u64 > MAX_DOCUMENT_SIZE {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            "subtitle exceeds Telegram 48MB limit".to_string(),
        ));
    }

    let display_title = payload
        .title_ja
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or(payload.title_en.as_deref().filter(|s| !s.trim().is_empty()))
        .unwrap_or(&payload.series_id);

    let dedup_url = format!(
        "streaming://{}/{}/{}",
        platform, payload.episode_id, payload.track_key
    );
    let file_size = bytes.len() as i64;

    // 若开启全局本地落盘，同时保存一份到 downloads 目录
    if state.config.download.enabled {
        let local_path = state
            .downloader
            .local_path(display_title, &payload.file_name);
        if let Some(parent) = local_path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        if let Err(e) = tokio::fs::write(&local_path, &bytes).await {
            warn!(
                "Failed to persist ingested subtitle {:?}: {}",
                local_path, e
            );
        }
    }

    let mut channel_pushed = false;
    if let Some(ref channel) = state.channel {
        let source = match platform.as_str() {
            "netflix" => SubtitleSource::Netflix {
                title_url: &payload.source_url,
            },
            "abema" => SubtitleSource::Abema {
                title_url: &payload.source_url,
            },
            "tver" => SubtitleSource::Tver {
                title_url: &payload.source_url,
            },
            _ => SubtitleSource::Amazon {
                title_url: &payload.source_url,
            },
        };
        let sub = ChannelSubtitle {
            japanese_name: payload.title_ja.as_deref().filter(|s| !s.trim().is_empty()),
            file_name: &payload.file_name,
            file_size,
            file_url: &payload.source_url,
            source,
            anilist_id: payload.anilist_id,
            file_modified: Utc::now(),
        };

        let caption = channel_caption(&sub);
        match channel
            .send_subtitle_document(
                DocumentSource::Memory {
                    file_name: &payload.file_name,
                    data: bytes.clone(),
                },
                &caption,
            )
            .await
        {
            Ok(()) => {
                if let Err(e) = state
                    .db
                    .mark_channel_silent(
                        entry_id,
                        display_title,
                        &payload.file_name,
                        &dedup_url,
                        Some(file_size),
                    )
                    .await
                {
                    warn!("Failed to record pushed streaming channel row: {}", e);
                }
                channel_pushed = true;
                info!(
                    "Ingested & pushed {} subtitle: {}",
                    platform, payload.file_name
                );
            }
            Err(e) => {
                error!(
                    "Failed to push ingested subtitle {}: {}",
                    payload.file_name, e
                );
                return Err((
                    StatusCode::BAD_GATEWAY,
                    format!("telegram channel push failed: {}", e),
                ));
            }
        }
    }

    state
        .db
        .record_streaming_ingested(
            &platform,
            &payload.series_id,
            &payload.episode_id,
            &payload.track_key,
            &payload.file_name,
        )
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(IngestResponse {
        status: "ingested",
        channel_pushed,
    }))
}

async fn ingest_bundle(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Json(payload): Json<IngestBundlePayload>,
) -> std::result::Result<Json<IngestResponse>, (StatusCode, String)> {
    check_auth(&headers, &state.config.ingest.token)
        .map_err(|s| (s, "unauthorized".to_string()))?;

    let platform = payload.platform.trim().to_ascii_lowercase();
    let entry_id = match platform.as_str() {
        "netflix" => STREAMING_NETFLIX_ENTRY_ID,
        "amazon" => STREAMING_AMAZON_ENTRY_ID,
        "abema" => STREAMING_ABEMA_ENTRY_ID,
        "tver" => STREAMING_TVER_ENTRY_ID,
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("unsupported platform: {}", payload.platform),
            ));
        }
    };

    let bytes = BASE64
        .decode(payload.content_base64.trim())
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid base64: {}", e)))?;
    if bytes.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "empty zip bundle".to_string()));
    }
    if bytes.len() as u64 > MAX_DOCUMENT_SIZE {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            "zip bundle exceeds Telegram 48MB limit".to_string(),
        ));
    }

    let display_title = payload
        .title_ja
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or(payload.title_en.as_deref().filter(|s| !s.trim().is_empty()))
        .unwrap_or(&payload.series_id);
    let file_size = bytes.len() as i64;
    let dedup_url = format!(
        "streaming://{}/{}/bundle-{}",
        platform,
        payload.series_id,
        Utc::now().timestamp()
    );

    if state.config.download.enabled {
        let local_path = state
            .downloader
            .local_path(display_title, &payload.file_name);
        if let Some(parent) = local_path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        let _ = tokio::fs::write(&local_path, &bytes).await;
    }

    let mut channel_pushed = false;
    if let Some(ref channel) = state.channel {
        let source = match platform.as_str() {
            "netflix" => SubtitleSource::Netflix {
                title_url: &payload.source_url,
            },
            "abema" => SubtitleSource::Abema {
                title_url: &payload.source_url,
            },
            "tver" => SubtitleSource::Tver {
                title_url: &payload.source_url,
            },
            _ => SubtitleSource::Amazon {
                title_url: &payload.source_url,
            },
        };
        let sub = ChannelSubtitle {
            japanese_name: payload.title_ja.as_deref().filter(|s| !s.trim().is_empty()),
            file_name: &payload.file_name,
            file_size,
            file_url: &payload.source_url,
            source,
            anilist_id: payload.anilist_id,
            file_modified: Utc::now(),
        };
        let caption = channel_caption(&sub);
        channel
            .send_subtitle_document(
                DocumentSource::Memory {
                    file_name: &payload.file_name,
                    data: bytes.clone(),
                },
                &caption,
            )
            .await
            .map_err(|e| {
                error!("Failed to push zip bundle {}: {}", payload.file_name, e);
                (
                    StatusCode::BAD_GATEWAY,
                    format!("telegram channel push failed: {}", e),
                )
            })?;
        let _ = state
            .db
            .mark_channel_silent(
                entry_id,
                display_title,
                &payload.file_name,
                &dedup_url,
                Some(file_size),
            )
            .await;
        channel_pushed = true;
        info!(
            "Ingested & pushed {} zip bundle ({} eps): {}",
            platform,
            payload.episode_ids.len(),
            payload.file_name
        );
    }

    for ep_id in &payload.episode_ids {
        let _ = state
            .db
            .record_streaming_ingested(
                &platform,
                &payload.series_id,
                ep_id,
                "bundle_zip",
                &payload.file_name,
            )
            .await;
    }

    if payload.disable_after_push {
        if let Some(wid) = payload.watch_id {
            let _ = state.db.set_streaming_watch_enabled(wid, false).await;
        }
    }

    Ok(Json(IngestResponse {
        status: "bundled",
        channel_pushed,
    }))
}

async fn send_alert(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Json(payload): Json<AlertPayload>,
) -> std::result::Result<StatusCode, (StatusCode, String)> {
    check_auth(&headers, &state.config.ingest.token)
        .map_err(|s| (s, "unauthorized".to_string()))?;

    let text = format!(
        "⚠️ <b>流媒体抓取告警 ({})</b>\n{}",
        html_escape(&payload.platform),
        html_escape(&payload.message)
    );
    if let Err(e) = state.notifier.send_message(text).await {
        error!("Failed to forward worker alert to Telegram: {}", e);
        return Err((StatusCode::BAD_GATEWAY, e.to_string()));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::{check_auth, STREAMING_AMAZON_ENTRY_ID, STREAMING_NETFLIX_ENTRY_ID};
    use axum::http::{HeaderMap, HeaderValue, StatusCode};

    #[test]
    fn auth_requires_matching_bearer_token() {
        let mut headers = HeaderMap::new();
        assert_eq!(
            check_auth(&headers, "secret"),
            Err(StatusCode::UNAUTHORIZED)
        );

        headers.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_static("Bearer wrong"),
        );
        assert_eq!(
            check_auth(&headers, "secret"),
            Err(StatusCode::UNAUTHORIZED)
        );

        headers.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_static("Bearer secret"),
        );
        assert_eq!(check_auth(&headers, "secret"), Ok(()));
        assert_ne!(STREAMING_NETFLIX_ENTRY_ID, STREAMING_AMAZON_ENTRY_ID);
    }
}
