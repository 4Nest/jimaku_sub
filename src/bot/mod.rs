//! Telegram Bot 交互层：命令、彩色内嵌按钮回调、Rich Message 模板与直发链接快捷追更

pub mod callbacks;
pub mod commands;
pub mod keyboards;
pub mod text;
pub mod tg_api;

use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::Result;
use teloxide::types::ChatId;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use tracing::warn;

use crate::bot::tg_api::TgRichApi;
use crate::config::Config;
use crate::database::Database;
use crate::downloader::Downloader;
use crate::goindex::GoIndexClient;
use crate::jimaku::JimakuClient;
use crate::scheduler::Scheduler;

#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Database>,
    pub scheduler: Arc<Scheduler>,
    pub config: Config,
    pub jimaku: Arc<JimakuClient>,
    pub goindex: Option<Arc<GoIndexClient>>,
    pub downloader: Arc<Downloader>,
    pub rich_api: TgRichApi,
    pub allowed_chat_id: ChatId,
    pub cancel: CancellationToken,
}

impl AppState {
    /// 校验命令/回调来源是否为白名单 chat
    pub fn is_allowed(&self, chat_id: ChatId) -> bool {
        chat_id == self.allowed_chat_id
    }

    pub fn webui_url(&self) -> Option<&str> {
        let u = self.config.webui.public_url.trim();
        if u.is_empty() {
            None
        } else {
            Some(u)
        }
    }

    pub fn webui_password(&self) -> &str {
        self.config
            .webui
            .effective_password(&self.config.ingest.token)
    }
}

/// 私聊直接粘贴流媒体链接时的暂存项（供「一键加入追更」按钮消费）
#[derive(Debug, Clone)]
pub struct QuickWatchDraft {
    pub chat_id: i64,
    pub platform: &'static str,
    pub series_id: String,
    pub source_url: String,
    pub title_ja: Option<String>,
    pub anilist_id: Option<i32>,
    pub check_interval_seconds: Option<i64>,
    pub bundle_zip: bool,
}

static QUICK_WATCHES: OnceLock<RwLock<HashMap<String, QuickWatchDraft>>> = OnceLock::new();

fn quick_watch_map() -> &'static RwLock<HashMap<String, QuickWatchDraft>> {
    QUICK_WATCHES.get_or_init(|| RwLock::new(HashMap::new()))
}

pub async fn put_quick_watch(token: String, draft: QuickWatchDraft) {
    let mut guard = quick_watch_map().write().await;
    if guard.len() > 128 {
        guard.clear();
    }
    guard.insert(token, draft);
}

pub async fn take_quick_watch(token: &str) -> Option<QuickWatchDraft> {
    let mut guard = quick_watch_map().write().await;
    guard.remove(token)
}

/// 后台按需回填缺失标题的订阅（已存在标题的不重复请求外部 API，不阻塞服务启动）
pub fn spawn_backfill_titles(state: AppState) {
    tokio::spawn(async move {
        if let Err(e) = backfill_subscription_titles(&state).await {
            warn!("Failed to backfill subscription titles: {}", e);
        }
    });
}

async fn backfill_subscription_titles(state: &AppState) -> Result<()> {
    let subs = state.db.list_subscriptions().await?;
    let missing: Vec<i64> = subs
        .into_iter()
        .filter(|sub| sub.title.as_deref().unwrap_or("").trim().is_empty())
        .map(|sub| sub.entry_id)
        .collect();

    for entry_id in missing {
        if state.cancel.is_cancelled() {
            break;
        }
        match state.jimaku.get_entry_by_id(entry_id).await {
            Ok(entry) => {
                if let Err(e) = state
                    .db
                    .update_subscription_title(entry_id, &text::display_entry_title(&entry))
                    .await
                {
                    warn!(
                        "Failed to update title for subscription {}: {}",
                        entry_id, e
                    );
                }
            }
            Err(e) => {
                warn!(
                    "Failed to fetch entry {} for title backfill: {}",
                    entry_id, e
                );
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
            _ = state.cancel.cancelled() => break,
        }
    }
    Ok(())
}
