//! 内嵌管理后台 WebUI 与 REST API（复用 ingest HTTP 服务，零额外容器）

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::OnceLock,
};

use axum::{
    extract::{Path as AxumPath, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, patch, post, put},
    Json, Router,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;
use tracing::{info, warn};

use crate::{
    bot::commands::parse_watch_args,
    database::{ChannelFileRecord, SourceSettings, SourceStats, StreamingWatch, Subscription},
    goindex::GoIndexClient,
    ingest::IngestState,
};

const INDEX_HTML: &str = include_str!("../web/index.html");
const SESSION_COOKIE_NAME: &str = "jimaku_session";

static SESSIONS: OnceLock<RwLock<BTreeSet<String>>> = OnceLock::new();
static SESSIONS_LOADED: OnceLock<tokio::sync::OnceCell<()>> = OnceLock::new();

fn session_store() -> &'static RwLock<BTreeSet<String>> {
    SESSIONS.get_or_init(|| RwLock::new(BTreeSet::new()))
}

async fn ensure_sessions_loaded(state: &IngestState) {
    let cell = SESSIONS_LOADED.get_or_init(tokio::sync::OnceCell::new);
    let _ = cell
        .get_or_init(|| async {
            if let Ok(saved) = state.db.load_webui_sessions().await {
                let mut guard = session_store().write().await;
                for s in saved {
                    guard.insert(s);
                }
            }
        })
        .await;
}

async fn persist_sessions(state: &IngestState) {
    let list: Vec<String> = {
        let guard = session_store().read().await;
        guard.iter().cloned().collect()
    };
    if let Err(e) = state.db.save_webui_sessions(&list).await {
        warn!("Failed to persist WebUI sessions: {}", e);
    }
}

pub fn webui_routes() -> Router<IngestState> {
    Router::new()
        .route("/", get(serve_index))
        .route("/web/api/me", get(api_me))
        .route("/web/api/login", post(api_login))
        .route("/web/api/logout", post(api_logout))
        .route("/web/api/overview", get(api_overview))
        .route("/web/api/checknow", post(api_checknow))
        .route("/web/api/jimaku/search", get(api_jimaku_search))
        .route(
            "/web/api/subscriptions",
            get(api_list_subscriptions).post(api_add_subscription),
        )
        .route(
            "/web/api/subscriptions/:entry_id",
            patch(api_update_subscription).delete(api_delete_subscription),
        )
        .route(
            "/web/api/watches",
            get(api_list_watches).post(api_add_watch),
        )
        .route(
            "/web/api/watches/:id",
            patch(api_update_watch).delete(api_delete_watch),
        )
        .route("/web/api/watches/:id/trigger", post(api_trigger_watch))
        .route("/web/api/sources", get(api_get_sources))
        .route("/web/api/sources", put(api_put_sources))
        .route("/web/api/sources/test-goindex", post(api_test_goindex))
        .route(
            "/web/api/cookies",
            get(api_get_cookies).post(api_save_cookies),
        )
        .route("/web/api/cookies/verify", post(api_verify_cookies))
        .route("/web/api/cookies/:platform", delete(api_delete_cookies))
        .route(
            "/web/api/cookiecloud",
            get(api_get_cookiecloud).put(api_put_cookiecloud),
        )
        .route("/web/api/cookiecloud/sync", post(api_sync_cookiecloud))
        .route("/web/api/proxy/nodes", get(api_proxy_nodes))
        .route("/web/api/proxy/select", post(api_proxy_select))
        .route("/web/api/proxy/refresh", post(api_proxy_refresh))
        .route("/web/api/proxy/geo", get(api_proxy_geo))
        .route("/web/api/history", get(api_history))
}

async fn serve_index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == name {
                let val = v.trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

async fn is_authenticated(headers: &HeaderMap, state: &IngestState) -> bool {
    let expected = state
        .config
        .webui
        .effective_password(&state.config.ingest.token);
    if expected.is_empty() {
        return false;
    }

    // 1) 支持 Bearer Token（便于脚本或命令行调试）
    if let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(tok) = auth.strip_prefix("Bearer ").map(str::trim) {
            if constant_time_eq(tok.as_bytes(), expected.as_bytes()) {
                return true;
            }
        }
    }

    // 2) Session Cookie（启动首次惰性加载 SQLite 持久化会话，重启不掉登录）
    if let Some(sid) = extract_cookie(headers, SESSION_COOKIE_NAME) {
        ensure_sessions_loaded(state).await;
        let guard = session_store().read().await;
        if guard.contains(&sid) {
            return true;
        }
    }
    false
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn require_auth(
    headers: &HeaderMap,
    state: &IngestState,
) -> Result<(), (StatusCode, Json<ErrorResponse>)> {
    if is_authenticated(headers, state).await {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            Json(ErrorResponse {
                error: "请先登录管理后台".to_string(),
            }),
        ))
    }
}

#[derive(Serialize)]
struct ErrorResponse {
    error: String,
}

fn err_resp(code: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<ErrorResponse>) {
    (code, Json(ErrorResponse { error: msg.into() }))
}

#[derive(Serialize)]
struct MeResponse {
    authenticated: bool,
    password_configured: bool,
}

async fn api_me(State(state): State<IngestState>, headers: HeaderMap) -> Json<MeResponse> {
    let configured = !state
        .config
        .webui
        .effective_password(&state.config.ingest.token)
        .is_empty();
    let authenticated = is_authenticated(&headers, &state).await;
    Json(MeResponse {
        authenticated,
        password_configured: configured,
    })
}

#[derive(Deserialize)]
struct LoginRequest {
    password: String,
}

async fn api_login(
    State(state): State<IngestState>,
    Json(req): Json<LoginRequest>,
) -> Result<Response, (StatusCode, Json<ErrorResponse>)> {
    let expected = state
        .config
        .webui
        .effective_password(&state.config.ingest.token);
    if expected.is_empty() {
        return Err(err_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            "服务端未配置 WEBUI_PASSWORD 或 INGEST_TOKEN",
        ));
    }
    if !constant_time_eq(req.password.trim().as_bytes(), expected.as_bytes()) {
        return Err(err_resp(StatusCode::UNAUTHORIZED, "管理密码错误"));
    }

    let sid = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    ensure_sessions_loaded(&state).await;
    {
        let mut guard = session_store().write().await;
        if guard.len() >= 32 {
            if let Some(first) = guard.iter().next().cloned() {
                guard.remove(&first);
            }
        }
        guard.insert(sid.clone());
    }
    persist_sessions(&state).await;

    let cookie = format!(
        "{}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000",
        SESSION_COOKIE_NAME, sid
    );
    let mut resp = Json(serde_json::json!({ "ok": true })).into_response();
    if let Ok(val) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, val);
    }
    Ok(resp)
}

async fn api_logout(State(state): State<IngestState>, headers: HeaderMap) -> Response {
    if let Some(sid) = extract_cookie(&headers, SESSION_COOKIE_NAME) {
        ensure_sessions_loaded(&state).await;
        let mut guard = session_store().write().await;
        guard.remove(&sid);
        drop(guard);
        persist_sessions(&state).await;
    }
    let cookie = format!(
        "{}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0",
        SESSION_COOKIE_NAME
    );
    let mut resp = Json(serde_json::json!({ "ok": true })).into_response();
    if let Ok(val) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, val);
    }
    resp
}

#[derive(Serialize)]
struct OverviewResponse {
    checking: bool,
    last_check_at: Option<String>,
    interval_seconds: u64,
    download_enabled: bool,
    channel_enabled: bool,
    notified_count: i64,
    downloaded_count: i64,
    channel_pushed_count: i64,
    subscriptions_count: usize,
    watches_count: usize,
    source_stats: SourceStats,
    source_settings: SourceSettingsPublic,
    worker_status: Option<serde_json::Value>,
    cookies: CookieSummary,
}

async fn api_overview(
    State(state): State<IngestState>,
    headers: HeaderMap,
) -> Result<Json<OverviewResponse>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;

    let notified_count = state
        .db
        .get_notified_files_count()
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let downloaded_count = state
        .db
        .get_downloaded_count()
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let channel_pushed_count = state
        .db
        .get_channel_pushed_count()
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let last_check_ts = state.db.get_last_check_time().await.ok().flatten();
    let last_check_at = last_check_ts
        .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0).map(crate::bot::text::format_time));
    let subs = state.db.list_subscriptions().await.unwrap_or_default();
    let watches = state
        .db
        .list_streaming_watches(false)
        .await
        .unwrap_or_default();
    let source_stats = state.db.get_source_stats().await.unwrap_or_default();
    let settings = state
        .db
        .get_effective_source_settings(&state.config)
        .await
        .unwrap_or(SourceSettings {
            jimaku_enabled: true,
            goindex_enabled: state.config.goindex.enabled,
            goindex_base_url: state.config.goindex.base_url.clone(),
            goindex_password: state.config.goindex.password.clone(),
            scheduler_interval_seconds: state.config.scheduler.interval_seconds.max(60),
            worker_interval_seconds: 1200,
            cookiecloud_enabled: false,
            cookiecloud_url: String::new(),
            cookiecloud_uuid: String::new(),
            cookiecloud_password: String::new(),
        });
    let worker_status = fetch_worker_status(&state).await;
    let cookies = inspect_cookies_file(Path::new(&state.config.webui.cookies_file));

    Ok(Json(OverviewResponse {
        checking: state.scheduler.is_checking(),
        last_check_at,
        interval_seconds: settings.scheduler_interval_seconds,
        download_enabled: state.config.download.enabled,
        channel_enabled: state.config.channel.enabled,
        notified_count,
        downloaded_count,
        channel_pushed_count,
        subscriptions_count: subs.len(),
        watches_count: watches.len(),
        source_stats,
        source_settings: SourceSettingsPublic::from(settings),
        worker_status,
        cookies,
    }))
}

async fn api_checknow(
    State(state): State<IngestState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;

    let scheduler = state.scheduler.clone();
    let cancel = state.cancel.clone();
    let already_running = scheduler.is_checking();
    if !already_running {
        tokio::spawn(async move {
            if let Err(e) = scheduler.try_check_now(&cancel).await {
                warn!("WebUI triggered check failed: {}", e);
            }
        });
    }
    trigger_worker_endpoint(&state, "/trigger", serde_json::json!({})).await;

    Ok(Json(serde_json::json!({
        "accepted": true,
        "scheduler_busy": already_running
    })))
}

// ---------- Jimaku 订阅管理 ----------

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
}

#[derive(Serialize)]
struct SearchEntryDto {
    id: i64,
    name: String,
    english_name: Option<String>,
    japanese_name: Option<String>,
    anilist_id: Option<i32>,
}

async fn api_jimaku_search(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Query(q): Query<SearchQuery>,
) -> Result<Json<Vec<SearchEntryDto>>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let kw = q.q.trim();
    if kw.is_empty() {
        return Ok(Json(Vec::new()));
    }
    let entries = if let Ok(entry_id) = kw.parse::<i64>() {
        match state.jimaku.get_entry_by_id(entry_id).await {
            Ok(e) => vec![e],
            Err(_) => state
                .jimaku
                .search_entries_by_query(kw)
                .await
                .map_err(|e| err_resp(StatusCode::BAD_GATEWAY, e.to_string()))?,
        }
    } else {
        state
            .jimaku
            .search_entries_by_query(kw)
            .await
            .map_err(|e| err_resp(StatusCode::BAD_GATEWAY, e.to_string()))?
    };

    Ok(Json(
        entries
            .into_iter()
            .take(15)
            .map(|e| SearchEntryDto {
                id: e.id,
                name: e.name,
                english_name: e.english_name,
                japanese_name: e.japanese_name,
                anilist_id: e.anilist_id,
            })
            .collect(),
    ))
}

async fn api_list_subscriptions(
    State(state): State<IngestState>,
    headers: HeaderMap,
) -> Result<Json<Vec<Subscription>>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let subs = state
        .db
        .list_subscriptions()
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(subs))
}

#[derive(Deserialize)]
struct AddSubscriptionReq {
    entry_id: i64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    keywords: Vec<String>,
}

async fn api_add_subscription(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Json(req): Json<AddSubscriptionReq>,
) -> Result<Json<Subscription>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let title = match req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(t) => Some(t.to_string()),
        None => state
            .jimaku
            .get_entry_by_id(req.entry_id)
            .await
            .ok()
            .map(|e| crate::bot::text::display_entry_title(&e)),
    };
    let kws: Vec<String> = req
        .keywords
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    state
        .db
        .add_subscription_details(req.entry_id, title.as_deref(), &kws)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let sub = state
        .db
        .get_subscription(req.entry_id)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| err_resp(StatusCode::NOT_FOUND, "subscription not found"))?;
    Ok(Json(sub))
}

/// 区分 JSON 中字段省略（None）与显式传入 null（Some(None)）
fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
struct UpdateSubscriptionReq {
    #[serde(default)]
    muted: Option<bool>,
    /// None=不修改, Some(None)=跟随全局, Some(Some(b))=开/关
    #[serde(default, deserialize_with = "deserialize_double_option")]
    auto_download: Option<Option<bool>>,
    #[serde(default)]
    send_file: Option<bool>,
    #[serde(default)]
    keywords: Option<Vec<String>>,
}

async fn api_update_subscription(
    State(state): State<IngestState>,
    headers: HeaderMap,
    AxumPath(entry_id): AxumPath<i64>,
    Json(req): Json<UpdateSubscriptionReq>,
) -> Result<Json<Subscription>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let mut sub = state
        .db
        .get_subscription(entry_id)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| err_resp(StatusCode::NOT_FOUND, "订阅不存在"))?;

    if let Some(m) = req.muted {
        sub.muted = m;
    }
    if let Some(adl) = req.auto_download {
        sub.auto_download = adl;
    }
    if let Some(sf) = req.send_file {
        sub.send_file = sf;
    }
    state
        .db
        .save_subscription_policy(entry_id, sub.muted, sub.auto_download, sub.send_file)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if let Some(kws) = req.keywords {
        let clean: Vec<String> = kws
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        state
            .db
            .update_subscription_keywords(entry_id, &clean)
            .await
            .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    let updated = state
        .db
        .get_subscription(entry_id)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| err_resp(StatusCode::NOT_FOUND, "订阅不存在"))?;
    Ok(Json(updated))
}

async fn api_delete_subscription(
    State(state): State<IngestState>,
    headers: HeaderMap,
    AxumPath(entry_id): AxumPath<i64>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let removed = state
        .db
        .remove_subscription(entry_id)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "removed": removed })))
}

// ---------- 流媒体追更管理（Netflix / Amazon / ABEMA） ----------

#[derive(Serialize)]
struct WatchItemDto {
    #[serde(flatten)]
    watch: StreamingWatch,
    ingested_count: usize,
}

async fn api_list_watches(
    State(state): State<IngestState>,
    headers: HeaderMap,
) -> Result<Json<Vec<WatchItemDto>>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let watches = state
        .db
        .list_streaming_watches(false)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let mut out = Vec::with_capacity(watches.len());
    for watch in watches {
        let eps = state
            .db
            .list_ingested_episodes(&watch.platform, &watch.series_id)
            .await
            .unwrap_or_default();
        out.push(WatchItemDto {
            ingested_count: eps.len(),
            watch,
        });
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
struct AddWatchReq {
    input: String,
    #[serde(default)]
    title_ja: Option<String>,
    #[serde(default)]
    anilist_id: Option<i32>,
    #[serde(default)]
    lang_filter: Option<String>,
    #[serde(default)]
    check_interval_seconds: Option<i64>,
    #[serde(default)]
    bundle_zip: Option<bool>,
    #[serde(default)]
    trigger_now: Option<bool>,
}

fn validate_watch_interval(
    val: Option<i64>,
) -> Result<Option<i64>, (StatusCode, Json<ErrorResponse>)> {
    if let Some(sec) = val {
        if !(60..=604_800).contains(&sec) {
            return Err(err_resp(
                StatusCode::BAD_REQUEST,
                "单条追更检查周期必须在 60 秒 ~ 7 天 (604800 秒) 之间",
            ));
        }
    }
    Ok(val)
}

async fn api_add_watch(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Json(req): Json<AddWatchReq>,
) -> Result<Json<WatchItemDto>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let parsed = parse_watch_args(&req.input).map_err(|m| err_resp(StatusCode::BAD_REQUEST, m))?;
    let title_ja = req
        .title_ja
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or(parsed.title_ja);
    let anilist_id = req.anilist_id.or(parsed.anilist_id);
    let check_interval_seconds =
        validate_watch_interval(req.check_interval_seconds.or(parsed.check_interval_seconds))?;
    let lang_filter = req
        .lang_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("ja");

    let bundle_zip = req.bundle_zip.unwrap_or(parsed.bundle_zip);

    let watch = state
        .db
        .upsert_streaming_watch_ex(
            parsed.platform,
            &parsed.series_id,
            &parsed.source_url,
            title_ja.as_deref(),
            None,
            anilist_id,
            lang_filter,
            check_interval_seconds,
            bundle_zip,
        )
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if req.trigger_now.unwrap_or(true) {
        trigger_worker_endpoint(
            &state,
            "/trigger",
            serde_json::json!({ "watch_id": watch.id }),
        )
        .await;
    } else {
        trigger_worker_endpoint(&state, "/config", serde_json::json!({ "recompute": true })).await;
    }

    let eps = state
        .db
        .list_ingested_episodes(&watch.platform, &watch.series_id)
        .await
        .unwrap_or_default();
    Ok(Json(WatchItemDto {
        ingested_count: eps.len(),
        watch,
    }))
}

#[derive(Deserialize)]
struct UpdateWatchReq {
    #[serde(default)]
    title_ja: Option<String>,
    #[serde(default)]
    title_en: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    anilist_id: Option<Option<i32>>,
    #[serde(default)]
    lang_filter: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
    /// None=不修改, Some(None)=跟随全局, Some(Some(sec))=单条自定义周期
    #[serde(default, deserialize_with = "deserialize_double_option")]
    check_interval_seconds: Option<Option<i64>>,
    #[serde(default)]
    bundle_zip: Option<bool>,
}

async fn api_update_watch(
    State(state): State<IngestState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<i64>,
    Json(req): Json<UpdateWatchReq>,
) -> Result<Json<WatchItemDto>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    if let Some(opt_sec) = req.check_interval_seconds {
        validate_watch_interval(opt_sec)?;
    }

    let updated = state
        .db
        .update_streaming_watch_meta(
            id,
            req.title_ja.as_deref(),
            req.title_en.as_deref(),
            req.anilist_id,
            req.lang_filter.as_deref(),
            req.enabled,
            req.check_interval_seconds,
            req.bundle_zip,
        )
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| err_resp(StatusCode::NOT_FOUND, "追更任务不存在"))?;

    if req.check_interval_seconds.is_some() || req.enabled.is_some() {
        trigger_worker_endpoint(&state, "/config", serde_json::json!({ "recompute": true })).await;
    }

    let eps = state
        .db
        .list_ingested_episodes(&updated.platform, &updated.series_id)
        .await
        .unwrap_or_default();
    Ok(Json(WatchItemDto {
        ingested_count: eps.len(),
        watch: updated,
    }))
}

async fn api_delete_watch(
    State(state): State<IngestState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<i64>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let removed = state
        .db
        .remove_streaming_watch(&id.to_string())
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "removed": removed.is_some() })))
}

async fn api_trigger_watch(
    State(state): State<IngestState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<i64>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let watch = state
        .db
        .get_streaming_watch_by_id(id)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| err_resp(StatusCode::NOT_FOUND, "追更任务不存在"))?;

    trigger_worker_endpoint(
        &state,
        "/resume",
        serde_json::json!({ "platform": watch.platform, "trigger": false }),
    )
    .await;
    trigger_worker_endpoint(&state, "/trigger", serde_json::json!({ "watch_id": id })).await;
    Ok(Json(
        serde_json::json!({ "accepted": true, "watch_id": id }),
    ))
}

// ---------- 字幕订阅源维护 ----------

#[derive(Serialize)]
struct SourceSettingsPublic {
    jimaku_enabled: bool,
    goindex_enabled: bool,
    goindex_base_url: String,
    goindex_password_set: bool,
    scheduler_interval_seconds: u64,
    worker_interval_seconds: u64,
}

impl From<SourceSettings> for SourceSettingsPublic {
    fn from(s: SourceSettings) -> Self {
        Self {
            jimaku_enabled: s.jimaku_enabled,
            goindex_enabled: s.goindex_enabled,
            goindex_base_url: s.goindex_base_url,
            goindex_password_set: !s.goindex_password.trim().is_empty(),
            scheduler_interval_seconds: s.scheduler_interval_seconds,
            worker_interval_seconds: s.worker_interval_seconds,
        }
    }
}

async fn api_get_sources(
    State(state): State<IngestState>,
    headers: HeaderMap,
) -> Result<Json<SourceSettingsPublic>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let settings = state
        .db
        .get_effective_source_settings(&state.config)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(SourceSettingsPublic::from(settings)))
}

#[derive(Deserialize)]
struct SaveSourcesReq {
    jimaku_enabled: bool,
    goindex_enabled: bool,
    goindex_base_url: String,
    /// None 表示保持原密码；Some("") 表示清空密码；Some(x) 表示更新密码
    #[serde(default)]
    goindex_password: Option<String>,
    #[serde(default)]
    scheduler_interval_seconds: Option<u64>,
    #[serde(default)]
    worker_interval_seconds: Option<u64>,
}

async fn api_put_sources(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Json(req): Json<SaveSourcesReq>,
) -> Result<Json<SourceSettingsPublic>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let url = req
        .goindex_base_url
        .trim()
        .trim_end_matches('/')
        .to_string();
    if req.goindex_enabled && !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "GoIndex 站点 URL 必须以 http:// 或 https:// 开头",
        ));
    }

    let current = state
        .db
        .get_effective_source_settings(&state.config)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let scheduler_interval_seconds = req
        .scheduler_interval_seconds
        .unwrap_or(current.scheduler_interval_seconds);
    if !(60..=86_400).contains(&scheduler_interval_seconds) {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "Jimaku / GoIndex 更新周期必须在 60 ~ 86400 秒之间",
        ));
    }
    let worker_interval_seconds = req
        .worker_interval_seconds
        .unwrap_or(current.worker_interval_seconds);
    if !(60..=86_400).contains(&worker_interval_seconds) {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "流媒体抓取更新周期必须在 60 ~ 86400 秒之间",
        ));
    }

    let password = match req.goindex_password {
        Some(p) => p.trim().to_string(),
        None => current.goindex_password,
    };

    let next = SourceSettings {
        jimaku_enabled: req.jimaku_enabled,
        goindex_enabled: req.goindex_enabled,
        goindex_base_url: if url.is_empty() {
            current.goindex_base_url
        } else {
            url
        },
        goindex_password: password,
        scheduler_interval_seconds,
        worker_interval_seconds,
        cookiecloud_enabled: current.cookiecloud_enabled,
        cookiecloud_url: current.cookiecloud_url,
        cookiecloud_uuid: current.cookiecloud_uuid,
        cookiecloud_password: current.cookiecloud_password,
    };
    state
        .db
        .save_source_settings(&next)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    state.scheduler.notify_config_changed();
    trigger_worker_endpoint(
        &state,
        "/config",
        serde_json::json!({
            "interval_seconds": next.worker_interval_seconds
        }),
    )
    .await;

    info!(
        "Updated runtime source settings: jimaku={}, goindex={} ({}), sched={}s, worker={}s",
        next.jimaku_enabled,
        next.goindex_enabled,
        next.goindex_base_url,
        next.scheduler_interval_seconds,
        next.worker_interval_seconds
    );
    Ok(Json(SourceSettingsPublic::from(next)))
}

#[derive(Deserialize)]
struct TestGoIndexReq {
    #[serde(default)]
    goindex_base_url: Option<String>,
    #[serde(default)]
    goindex_password: Option<String>,
}

async fn api_test_goindex(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Json(req): Json<TestGoIndexReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let current = state
        .db
        .get_effective_source_settings(&state.config)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let url = req
        .goindex_base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&current.goindex_base_url);
    let pass = req
        .goindex_password
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&current.goindex_password);

    let client = GoIndexClient::new(url, pass)
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e.to_string()))?;
    let files = client
        .list_subtitle_files()
        .await
        .map_err(|e| err_resp(StatusCode::BAD_GATEWAY, format!("GoIndex 连接失败: {}", e)))?;
    let sample: Vec<String> = files.iter().take(5).map(|f| f.name.clone()).collect();
    Ok(Json(serde_json::json!({
        "ok": true,
        "count": files.len(),
        "sample": sample
    })))
}

// ---------- 手动 Cookie 管理（完全替代 CookieCloud） ----------

#[derive(Debug, Clone)]
struct NetscapeLine {
    http_only: bool,
    domain: String,
    include_subdomains: String,
    path: String,
    secure: String,
    expires: i64,
    name: String,
    value: String,
}

impl NetscapeLine {
    fn to_file_line(&self) -> String {
        let prefix = if self.http_only { "#HttpOnly_" } else { "" };
        format!(
            "{}{}\t{}\t{}\t{}\t{}\t{}\t{}",
            prefix,
            self.domain,
            self.include_subdomains,
            self.path,
            self.secure,
            self.expires,
            self.name,
            self.value
        )
    }
}

fn platform_for_domain(domain: &str) -> Option<&'static str> {
    let d = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    if d == "netflix.com" || d.ends_with(".netflix.com") {
        Some("netflix")
    } else if d == "amazon.co.jp"
        || d.ends_with(".amazon.co.jp")
        || d == "primevideo.com"
        || d.ends_with(".primevideo.com")
    {
        Some("amazon")
    } else if d == "abema.tv" || d.ends_with(".abema.tv") {
        Some("abema")
    } else {
        None
    }
}

fn default_domain_for_platform(platform: &str) -> Option<&'static str> {
    match platform {
        "netflix" => Some(".netflix.com"),
        "amazon" => Some(".amazon.co.jp"),
        "abema" => Some(".abema.tv"),
        _ => None,
    }
}

fn parse_manual_cookies_input(raw: &str, hint_platform: Option<&str>) -> Vec<NetscapeLine> {
    let now_sec = Utc::now().timestamp();
    let mut parsed = Vec::new();
    let mut saw_netscape = false;

    for raw_line in raw.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut http_only = false;
        if let Some(rest) = line.strip_prefix("#HttpOnly_") {
            http_only = true;
            line = rest;
        } else if line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 7 {
            saw_netscape = true;
            let domain = parts[0].trim().to_ascii_lowercase();
            let name = parts[5].trim();
            if domain.is_empty() || name.is_empty() {
                continue;
            }
            let expires = parts[4].trim().parse::<i64>().unwrap_or(0);
            if expires > 0 && expires < now_sec {
                continue;
            }
            parsed.push(NetscapeLine {
                http_only,
                domain,
                include_subdomains: if parts[1].trim().eq_ignore_ascii_case("FALSE") {
                    "FALSE".to_string()
                } else {
                    "TRUE".to_string()
                },
                path: if parts[2].trim().is_empty() {
                    "/".to_string()
                } else {
                    parts[2].trim().to_string()
                },
                secure: if parts[3].trim().eq_ignore_ascii_case("FALSE") {
                    "FALSE".to_string()
                } else {
                    "TRUE".to_string()
                },
                expires,
                name: name.to_string(),
                value: parts[6].to_string(),
            });
        }
    }

    // 兼容用户直接粘贴浏览器的 `Cookie: a=1; b=2` 字符串（需指定目标平台）
    if !saw_netscape {
        if let Some(domain) = hint_platform.and_then(default_domain_for_platform) {
            let trimmed = raw
                .trim()
                .strip_prefix("Cookie:")
                .or_else(|| raw.trim().strip_prefix("cookie:"))
                .unwrap_or(raw.trim());
            for pair in trimmed.split(';') {
                if let Some((k, v)) = pair.trim().split_once('=') {
                    let name = k.trim();
                    let val = v.trim();
                    if name.is_empty() {
                        continue;
                    }
                    parsed.push(NetscapeLine {
                        http_only: false,
                        domain: domain.to_string(),
                        include_subdomains: "TRUE".to_string(),
                        path: "/".to_string(),
                        secure: "TRUE".to_string(),
                        expires: 0,
                        name: name.to_string(),
                        value: val.to_string(),
                    });
                }
            }
        }
    }

    parsed
}

#[derive(Serialize)]
pub(crate) struct PlatformCookieInfo {
    pub count: usize,
    pub domains: Vec<String>,
    pub key_cookies: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct CookieSummary {
    pub file_exists: bool,
    pub updated_at: Option<String>,
    pub total_cookies: usize,
    pub platforms: BTreeMap<String, PlatformCookieInfo>,
}

pub(crate) fn inspect_cookies_file(path: &Path) -> CookieSummary {
    let file_exists = path.exists();
    let updated_at = std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .map(|t| {
            let dt: chrono::DateTime<Utc> = t.into();
            crate::bot::text::format_time(dt)
        });
    let raw = std::fs::read_to_string(path).unwrap_or_default();
    let items = parse_manual_cookies_input(&raw, None);

    let key_defs: [(&str, &[&str]); 3] = [
        ("netflix", &["NetflixId", "SecureNetflixId"]),
        (
            "amazon",
            &[
                "at-acbjp",
                "session-id",
                "ubid-acbjp",
                "at-main",
                "session-token",
            ],
        ),
        ("abema", &["abema_uid", "abm_sid", "token"]),
    ];

    let mut platforms = BTreeMap::new();
    for (plat, keys) in key_defs {
        let mut count = 0usize;
        let mut domains = BTreeSet::new();
        let mut names = BTreeSet::new();
        for c in &items {
            if platform_for_domain(&c.domain) == Some(plat) {
                count += 1;
                domains.insert(c.domain.clone());
                names.insert(c.name.clone());
            }
        }
        let key_cookies = keys
            .iter()
            .filter(|k| names.contains(**k))
            .map(|k| (*k).to_string())
            .collect();
        platforms.insert(
            plat.to_string(),
            PlatformCookieInfo {
                count,
                domains: domains.into_iter().collect(),
                key_cookies,
            },
        );
    }

    CookieSummary {
        file_exists,
        updated_at,
        total_cookies: items.len(),
        platforms,
    }
}

async fn write_cookies_file(path: &Path, items: &[NetscapeLine]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("无法创建 Cookie 目录: {}", e))?;
    }
    let mut dedup: BTreeMap<(String, String, String), &NetscapeLine> = BTreeMap::new();
    for item in items {
        if platform_for_domain(&item.domain).is_none() {
            continue;
        }
        dedup.insert(
            (item.domain.clone(), item.path.clone(), item.name.clone()),
            item,
        );
    }

    let mut content =
        String::from("# Netscape HTTP Cookie File\n# Managed by Jimaku Subscriber WebUI\n");
    for item in dedup.values() {
        content.push_str(&item.to_file_line());
        content.push('\n');
    }

    let tmp_path = path.with_extension("txt.tmp");
    tokio::fs::write(&tmp_path, content.as_bytes())
        .await
        .map_err(|e| format!("写入 Cookie 临时文件失败: {}", e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }
    tokio::fs::rename(&tmp_path, path)
        .await
        .map_err(|e| format!("保存 cookies.txt 失败: {}", e))?;
    Ok(())
}

async fn api_get_cookies(
    State(state): State<IngestState>,
    headers: HeaderMap,
) -> Result<Json<CookieSummary>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    Ok(Json(inspect_cookies_file(Path::new(
        &state.config.webui.cookies_file,
    ))))
}

#[derive(Deserialize)]
struct SaveCookiesReq {
    /// "replace_all" | "merge_platform"
    #[serde(default = "default_cookie_mode")]
    mode: String,
    #[serde(default)]
    platform: Option<String>,
    content: String,
    #[serde(default)]
    trigger: Option<bool>,
}

fn default_cookie_mode() -> String {
    "replace_all".to_string()
}

async fn api_save_cookies(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Json(req): Json<SaveCookiesReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let path = Path::new(&state.config.webui.cookies_file);

    let target_platform = req
        .platform
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| matches!(s.as_str(), "netflix" | "amazon" | "abema"));

    let incoming = parse_manual_cookies_input(&req.content, target_platform.as_deref());
    let filtered_incoming: Vec<NetscapeLine> = incoming
        .into_iter()
        .filter(|c| match (&req.mode as &str, target_platform.as_deref()) {
            ("merge_platform", Some(p)) => platform_for_domain(&c.domain) == Some(p),
            _ => platform_for_domain(&c.domain).is_some(),
        })
        .collect();

    if filtered_incoming.is_empty() {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "未解析到受支持平台（netflix.com / amazon.co.jp / primevideo.com / abema.tv）的有效未过期 Cookie",
        ));
    }

    let final_items = if req.mode == "merge_platform" {
        let Some(plat) = target_platform.as_deref() else {
            return Err(err_resp(
                StatusCode::BAD_REQUEST,
                "按平台合并模式必须指定 platform (netflix / amazon / abema)",
            ));
        };
        let existing_raw = tokio::fs::read_to_string(path).await.unwrap_or_default();
        let mut kept: Vec<NetscapeLine> = parse_manual_cookies_input(&existing_raw, None)
            .into_iter()
            .filter(|c| platform_for_domain(&c.domain) != Some(plat))
            .collect();
        kept.extend(filtered_incoming);
        kept
    } else {
        filtered_incoming
    };

    write_cookies_file(path, &final_items)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e))?;

    let resume_plat = target_platform.as_deref().unwrap_or("all");
    trigger_worker_endpoint(
        &state,
        "/resume",
        serde_json::json!({
            "platform": resume_plat,
            "trigger": req.trigger.unwrap_or(true)
        }),
    )
    .await;

    let summary = inspect_cookies_file(path);
    Ok(Json(serde_json::json!({
        "ok": true,
        "summary": summary
    })))
}

async fn api_delete_cookies(
    State(state): State<IngestState>,
    headers: HeaderMap,
    AxumPath(platform): AxumPath<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let plat = platform.trim().to_ascii_lowercase();
    let path = Path::new(&state.config.webui.cookies_file);

    if plat == "all" {
        write_cookies_file(path, &[])
            .await
            .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    } else if matches!(plat.as_str(), "netflix" | "amazon" | "abema") {
        let existing_raw = tokio::fs::read_to_string(path).await.unwrap_or_default();
        let kept: Vec<NetscapeLine> = parse_manual_cookies_input(&existing_raw, None)
            .into_iter()
            .filter(|c| platform_for_domain(&c.domain) != Some(plat.as_str()))
            .collect();
        write_cookies_file(path, &kept)
            .await
            .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    } else {
        return Err(err_resp(StatusCode::BAD_REQUEST, "未知平台"));
    }

    Ok(Json(serde_json::json!({
        "ok": true,
        "summary": inspect_cookies_file(path)
    })))
}

#[derive(Deserialize)]
struct VerifyCookieReq {
    platform: String,
}

async fn api_verify_cookies(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Json(req): Json<VerifyCookieReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let plat = req.platform.trim().to_ascii_lowercase();
    if !matches!(plat.as_str(), "netflix" | "amazon" | "abema") {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "仅支持检测 netflix / amazon / abema",
        ));
    }
    let val = call_worker_json(
        &state,
        reqwest::Method::POST,
        "/cookies/verify",
        Some(serde_json::json!({ "platform": plat })),
        35,
    )
    .await?;
    Ok(Json(val))
}

#[derive(Serialize)]
struct CookieCloudPublic {
    enabled: bool,
    url: String,
    uuid: String,
    password_set: bool,
}

async fn api_get_cookiecloud(
    State(state): State<IngestState>,
    headers: HeaderMap,
) -> Result<Json<CookieCloudPublic>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let s = state
        .db
        .get_effective_source_settings(&state.config)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(CookieCloudPublic {
        enabled: s.cookiecloud_enabled,
        url: s.cookiecloud_url,
        uuid: s.cookiecloud_uuid,
        password_set: !s.cookiecloud_password.trim().is_empty(),
    }))
}

#[derive(Deserialize)]
struct SaveCookieCloudReq {
    enabled: bool,
    url: String,
    uuid: String,
    #[serde(default)]
    password: Option<String>,
}

async fn api_put_cookiecloud(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Json(req): Json<SaveCookieCloudReq>,
) -> Result<Json<CookieCloudPublic>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let url = req.url.trim().trim_end_matches('/').to_string();
    let uuid = req.uuid.trim().to_string();
    if req.enabled && (url.is_empty() || uuid.is_empty()) {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "开启 CookieCloud 同步需填写服务地址与 UUID",
        ));
    }
    if !(url.is_empty() || url.starts_with("http://") || url.starts_with("https://")) {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "CookieCloud 服务地址必须以 http:// 或 https:// 开头",
        ));
    }
    let mut settings = state
        .db
        .get_effective_source_settings(&state.config)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    settings.cookiecloud_enabled = req.enabled;
    settings.cookiecloud_url = url;
    settings.cookiecloud_uuid = uuid;
    if let Some(pwd) = req.password {
        let trimmed = pwd.trim();
        if !trimmed.is_empty() {
            settings.cookiecloud_password = trimmed.to_string();
        }
    }
    if settings.cookiecloud_enabled && settings.cookiecloud_password.trim().is_empty() {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "开启 CookieCloud 同步需填写端对端加密密码",
        ));
    }
    state
        .db
        .save_source_settings(&settings)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    trigger_worker_endpoint(&state, "/config", serde_json::json!({})).await;

    Ok(Json(CookieCloudPublic {
        enabled: settings.cookiecloud_enabled,
        url: settings.cookiecloud_url,
        uuid: settings.cookiecloud_uuid,
        password_set: !settings.cookiecloud_password.trim().is_empty(),
    }))
}

#[derive(Deserialize)]
struct SyncCookieCloudReq {
    #[serde(default)]
    trigger: Option<bool>,
}

async fn api_sync_cookiecloud(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Json(req): Json<SyncCookieCloudReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let val = call_worker_json(
        &state,
        reqwest::Method::POST,
        "/cookiecloud/sync",
        Some(serde_json::json!({ "trigger": req.trigger.unwrap_or(false) })),
        35,
    )
    .await?;
    Ok(Json(val))
}

// ---------- 代理节点热切换与出口检测 ----------

fn proxy_control_base_url() -> String {
    std::env::var("PROXY_CONTROL_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "http://proxy:7891".to_string())
}

async fn call_proxy_json(
    method: reqwest::Method,
    path: &str,
    body: Option<serde_json::Value>,
    timeout_secs: u64,
) -> Result<serde_json::Value, (StatusCode, Json<ErrorResponse>)> {
    let url = format!("{}{}", proxy_control_base_url(), path);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let mut req = client.request(method, &url);
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req.send().await.map_err(|e| {
        err_resp(
            StatusCode::BAD_GATEWAY,
            format!("代理控制服务不可达: {}", e),
        )
    })?;
    let status = resp.status();
    let val = resp
        .json::<serde_json::Value>()
        .await
        .unwrap_or_else(|_| serde_json::json!({ "error": format!("HTTP {}", status) }));
    if !status.is_success() {
        let msg = val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("代理控制接口返回错误");
        return Err(err_resp(StatusCode::BAD_GATEWAY, msg.to_string()));
    }
    Ok(val)
}

async fn api_proxy_nodes(
    State(state): State<IngestState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let val = call_proxy_json(reqwest::Method::GET, "/nodes", None, 10).await?;
    Ok(Json(val))
}

#[derive(Deserialize)]
struct SelectProxyReq {
    node: String,
}

async fn api_proxy_select(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Json(req): Json<SelectProxyReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let val = call_proxy_json(
        reqwest::Method::POST,
        "/select",
        Some(serde_json::json!({ "node": req.node })),
        15,
    )
    .await?;
    Ok(Json(val))
}

async fn api_proxy_refresh(
    State(state): State<IngestState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let val = call_proxy_json(
        reqwest::Method::POST,
        "/refresh",
        Some(serde_json::json!({})),
        25,
    )
    .await?;
    Ok(Json(val))
}

async fn api_proxy_geo(
    State(state): State<IngestState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let val = call_worker_json(&state, reqwest::Method::GET, "/proxy/geo", None, 20).await?;
    Ok(Json(val))
}

// ---------- 推送记录 ----------

#[derive(Deserialize)]
struct HistoryQuery {
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

async fn api_history(
    State(state): State<IngestState>,
    headers: HeaderMap,
    Query(q): Query<HistoryQuery>,
) -> Result<Json<Vec<ChannelFileRecord>>, (StatusCode, Json<ErrorResponse>)> {
    require_auth(&headers, &state).await?;
    let list = state
        .db
        .list_recent_channel_files(q.source.as_deref(), q.q.as_deref(), q.limit.unwrap_or(80))
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(list))
}

// ---------- Worker 内网辅助调用 ----------

fn worker_base_url(state: &IngestState) -> Option<String> {
    let raw = state.config.ingest.worker_trigger_url.trim();
    if raw.is_empty() {
        return None;
    }
    Some(
        raw.trim_end_matches("/trigger")
            .trim_end_matches('/')
            .to_string(),
    )
}

async fn call_worker_json(
    state: &IngestState,
    method: reqwest::Method,
    path: &str,
    body: Option<serde_json::Value>,
    timeout_secs: u64,
) -> Result<serde_json::Value, (StatusCode, Json<ErrorResponse>)> {
    let Some(base) = worker_base_url(state) else {
        return Err(err_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            "未配置 WORKER_TRIGGER_URL",
        ));
    };
    let url = format!("{}{}", base, path);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let mut req = client.request(method, &url);
    let token = state.config.ingest.token.trim();
    if !token.is_empty() {
        req = req.header("Authorization", format!("Bearer {}", token));
    }
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| err_resp(StatusCode::BAD_GATEWAY, format!("Worker 服务不可达: {}", e)))?;
    let status = resp.status();
    let val = resp
        .json::<serde_json::Value>()
        .await
        .unwrap_or_else(|_| serde_json::json!({ "error": format!("HTTP {}", status) }));
    if !status.is_success() {
        let msg = val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Worker 返回错误");
        return Err(err_resp(StatusCode::BAD_GATEWAY, msg.to_string()));
    }
    Ok(val)
}

async fn fetch_worker_status(state: &IngestState) -> Option<serde_json::Value> {
    let base = worker_base_url(state)?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(3))
        .build()
        .ok()?;
    let resp = client
        .get(format!("{}/status", base))
        .header(
            "Authorization",
            format!("Bearer {}", state.config.ingest.token.trim()),
        )
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<serde_json::Value>().await.ok()
}

async fn trigger_worker_endpoint(state: &IngestState, path: &str, body: serde_json::Value) {
    let Some(base) = worker_base_url(state) else {
        return;
    };
    let url = format!("{}{}", base, path);
    let token = state.config.ingest.token.trim().to_string();
    tokio::spawn(async move {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let mut req = client.post(&url).json(&body);
        if !token.is_empty() {
            req = req.header("Authorization", format!("Bearer {}", token));
        }
        if let Err(e) = req.send().await {
            warn!("Failed to call worker endpoint {}: {}", url, e);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{parse_manual_cookies_input, platform_for_domain};

    #[test]
    fn parses_netscape_and_header_cookie_formats() {
        let netscape = "# Netscape HTTP Cookie File\n.netflix.com\tTRUE\t/\tTRUE\t0\tNetflixId\taaa\n.example.com\tTRUE\t/\tTRUE\t0\tx\ty\n#HttpOnly_.abema.tv\tTRUE\t/\tTRUE\t0\tabema_uid\tbbb\n";
        let list = parse_manual_cookies_input(netscape, None);
        assert_eq!(list.len(), 3);
        assert_eq!(platform_for_domain(&list[0].domain), Some("netflix"));
        assert_eq!(platform_for_domain(&list[1].domain), None);
        assert_eq!(platform_for_domain(&list[2].domain), Some("abema"));
        assert!(list[2].http_only);

        let header = "Cookie: NetflixId=abc; SecureNetflixId=xyz";
        let from_header = parse_manual_cookies_input(header, Some("netflix"));
        assert_eq!(from_header.len(), 2);
        assert_eq!(from_header[0].domain, ".netflix.com");
        assert_eq!(from_header[0].name, "NetflixId");
        assert_eq!(from_header[1].name, "SecureNetflixId");
    }
}
