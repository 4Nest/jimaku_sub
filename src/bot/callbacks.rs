//! Callback query（Bot API 10.5 RichMessage 内置 `<tg-button>` 回调）处理

use teloxide::prelude::*;
use teloxide::types::{CallbackQuery, ChatAction, InputFile, ParseMode};
use tracing::{error, info, warn};

use crate::bot::commands::{
    build_help_rich, build_home_rich, build_sources_rich, build_status_rich, build_subs_list_rich,
    build_watch_detail_rich, build_watches_list_rich, notify_worker_recompute,
    trigger_streaming_worker,
};
use crate::bot::keyboards::{format_interval_cn, parse_callback, CallbackAction};
use crate::bot::text::{display_entry_title, html_attr_escape, html_escape, subscription_card};
use crate::bot::{take_quick_watch, AppState};
use crate::database::Subscription;
use crate::downloader::{DownloadOutcome, FetchedSubtitle};
use crate::goindex::GOINDEX_ENTRY_ID;
use crate::scheduler::MAX_DOCUMENT_SIZE;

pub async fn handle_callback(
    bot: Bot,
    query: CallbackQuery,
    state: AppState,
) -> ResponseResult<()> {
    let Some(message) = query.message.as_ref() else {
        bot.answer_callback_query(&query.id).await?;
        return Ok(());
    };
    if !state.is_allowed(message.chat().id) {
        bot.answer_callback_query(&query.id)
            .text("⛔ 无权限使用此 Bot")
            .show_alert(true)
            .await?;
        return Ok(());
    }

    let Some(data) = query.data.as_deref() else {
        bot.answer_callback_query(&query.id).await?;
        return Ok(());
    };

    match parse_callback(data) {
        Some(CallbackAction::DownloadFile(file_id)) => {
            handle_download_file(&bot, &query, &state, file_id).await?;
        }
        Some(CallbackAction::SelectEntry { token, idx }) => {
            handle_select_entry(&bot, &query, &state, &token, idx).await?;
        }
        Some(CallbackAction::ToggleMute(entry_id)) => {
            mutate_policy(
                &bot,
                &query,
                &state,
                entry_id,
                "已更新静音状态",
                |sub| sub.muted = !sub.muted,
            )
            .await?;
        }
        Some(CallbackAction::CycleAutoDownload(entry_id)) => {
            mutate_policy(
                &bot,
                &query,
                &state,
                entry_id,
                "已切换自动下载策略",
                |sub| {
                    sub.auto_download = match sub.auto_download {
                        None => Some(true),
                        Some(true) => Some(false),
                        Some(false) => None,
                    };
                },
            )
            .await?;
        }
        Some(CallbackAction::ToggleSendFile(entry_id)) => {
            mutate_policy(
                &bot,
                &query,
                &state,
                entry_id,
                "已更新发文件设置",
                |sub| {
                    sub.send_file = !sub.send_file;
                },
            )
            .await?;
        }
        Some(CallbackAction::UnsubAsk(entry_id)) => {
            bot.answer_callback_query(&query.id).await?;
            if let Ok(Some(sub)) = state.db.get_subscription(entry_id).await {
                edit_rich(&state, &query, &subscription_card(&sub, true)).await;
            }
        }
        Some(CallbackAction::UnsubConfirm(entry_id)) => {
            handle_unsub_confirm(&bot, &query, &state, entry_id).await?;
        }
        Some(CallbackAction::UnsubCancel(entry_id)) => {
            bot.answer_callback_query(&query.id).text("已取消").await?;
            if let Ok(Some(sub)) = state.db.get_subscription(entry_id).await {
                edit_rich(&state, &query, &subscription_card(&sub, false)).await;
            }
        }
        Some(CallbackAction::NavHome) => {
            bot.answer_callback_query(&query.id).await?;
            let html = build_home_rich(&state).await;
            edit_rich(&state, &query, &html).await;
        }
        Some(CallbackAction::NavStatus) => {
            bot.answer_callback_query(&query.id)
                .text("已刷新状态")
                .await?;
            match build_status_rich(&state).await {
                Ok(html) => edit_rich(&state, &query, &html).await,
                Err(e) => {
                    error!("Failed to build status: {}", e);
                    edit_plain(&state, &query, &format!("❌ 状态查询失败: {}", e)).await;
                }
            }
        }
        Some(CallbackAction::NavSources) => {
            bot.answer_callback_query(&query.id).await?;
            render_sources_panel(&state, &query).await;
        }
        Some(CallbackAction::NavHelp) => {
            bot.answer_callback_query(&query.id).await?;
            let html = build_help_rich(&state);
            edit_rich(&state, &query, &html).await;
        }
        Some(CallbackAction::ToggleSource(source)) => {
            match state.db.get_effective_source_settings(&state.config).await {
                Ok(mut s) => {
                    let toast = if source == "jimaku" {
                        s.jimaku_enabled = !s.jimaku_enabled;
                        if s.jimaku_enabled {
                            "已开启 Jimaku 轮询"
                        } else {
                            "已关闭 Jimaku 轮询"
                        }
                    } else {
                        s.goindex_enabled = !s.goindex_enabled;
                        if s.goindex_enabled {
                            "已开启 GoIndex 轮询"
                        } else {
                            "已关闭 GoIndex 轮询"
                        }
                    };
                    if let Err(e) = state.db.save_source_settings(&s).await {
                        bot.answer_callback_query(&query.id)
                            .text(format!("保存失败: {}", e))
                            .show_alert(true)
                            .await?;
                    } else {
                        bot.answer_callback_query(&query.id).text(toast).await?;
                        render_sources_panel(&state, &query).await;
                    }
                }
                Err(e) => {
                    bot.answer_callback_query(&query.id)
                        .text(format!("读取配置失败: {}", e))
                        .show_alert(true)
                        .await?;
                }
            }
        }
        Some(CallbackAction::NavCheckNow) => {
            if state.scheduler.is_checking() {
                bot.answer_callback_query(&query.id)
                    .text("⏳ 已有检查任务正在运行")
                    .show_alert(true)
                    .await?;
            } else {
                bot.answer_callback_query(&query.id)
                    .text("⚡ 已触发全量检查")
                    .await?;
                let scheduler = state.scheduler.clone();
                let cancel = state.cancel.clone();
                tokio::spawn(async move {
                    if let Err(e) = scheduler.try_check_now(&cancel).await {
                        warn!("Callback triggered check failed: {}", e);
                    }
                });
                trigger_streaming_worker(&state, None);
            }
        }
        Some(CallbackAction::NavSubsPage(page)) => {
            bot.answer_callback_query(&query.id).await?;
            match state.db.list_subscriptions().await {
                Ok(subs) => {
                    let html = build_subs_list_rich(&subs, page);
                    edit_rich(&state, &query, &html).await;
                }
                Err(e) => {
                    edit_plain(&state, &query, &format!("❌ 查询订阅失败: {}", e)).await;
                }
            }
        }
        Some(CallbackAction::NavSubDetail(entry_id)) => {
            match state.db.get_subscription(entry_id).await {
                Ok(Some(sub)) => {
                    bot.answer_callback_query(&query.id).await?;
                    edit_rich(&state, &query, &subscription_card(&sub, false)).await;
                }
                Ok(None) => {
                    bot.answer_callback_query(&query.id)
                        .text("⚠️ 该订阅已不存在")
                        .show_alert(true)
                        .await?;
                }
                Err(e) => {
                    error!("Failed to load subscription {}: {}", entry_id, e);
                    bot.answer_callback_query(&query.id)
                        .text("❌ 查询失败")
                        .show_alert(true)
                        .await?;
                }
            }
        }
        Some(CallbackAction::NavWatchesPage(page)) => {
            bot.answer_callback_query(&query.id).await?;
            match state.db.list_streaming_watches(false).await {
                Ok(watches) => {
                    let html = build_watches_list_rich(&state, &watches, page).await;
                    edit_rich(&state, &query, &html).await;
                }
                Err(e) => {
                    edit_plain(&state, &query, &format!("❌ 查询追更失败: {}", e)).await;
                }
            }
        }
        Some(CallbackAction::NavWatchDetail(id)) => {
            render_watch_detail(&bot, &query, &state, id, None, false).await?;
        }
        Some(CallbackAction::WatchToggle(id)) => {
            match state.db.get_streaming_watch_by_id(id).await {
                Ok(Some(w)) => {
                    let next = !w.enabled;
                    let _ = state.db.set_streaming_watch_enabled(id, next).await;
                    let toast = if next {
                        "已恢复追更"
                    } else {
                        "已暂停追更"
                    };
                    render_watch_detail(&bot, &query, &state, id, Some(toast), false).await?;
                }
                _ => {
                    bot.answer_callback_query(&query.id)
                        .text("⚠️ 追更任务不存在")
                        .show_alert(true)
                        .await?;
                }
            }
        }
        Some(CallbackAction::WatchTrigger(id)) => {
            trigger_streaming_worker(&state, Some(id));
            bot.answer_callback_query(&query.id)
                .text("⚡ 已通知 Worker 立即抓取")
                .await?;
        }
        Some(CallbackAction::WatchCycleInterval(id)) => {
            match state.db.get_streaming_watch_by_id(id).await {
                Ok(Some(w)) => {
                    // 跟随全局 → 10m → 30m → 1h → 6h → 24h → 跟随全局
                    let next = match w.check_interval_seconds {
                        None => Some(600),
                        Some(s) if s < 1800 => Some(1800),
                        Some(s) if s < 3600 => Some(3600),
                        Some(s) if s < 21600 => Some(21600),
                        Some(s) if s < 86400 => Some(86400),
                        Some(_) => None,
                    };
                    let _ = state
                        .db
                        .update_streaming_watch_meta(
                            id,
                            None,
                            None,
                            None,
                            None,
                            None,
                            Some(next),
                            None,
                        )
                        .await;
                    notify_worker_recompute(&state);
                    let toast = match next {
                        Some(sec) => format!("周期已设为每 {}", format_interval_cn(sec)),
                        None => "周期已恢复跟随全局".to_string(),
                    };
                    render_watch_detail(&bot, &query, &state, id, Some(&toast), false).await?;
                }
                _ => {
                    bot.answer_callback_query(&query.id)
                        .text("⚠️ 追更任务不存在")
                        .show_alert(true)
                        .await?;
                }
            }
        }
        Some(CallbackAction::WatchDeleteAsk(id)) => {
            render_watch_detail(&bot, &query, &state, id, None, true).await?;
        }
        Some(CallbackAction::WatchDeleteConfirm(id)) => {
            match state.db.remove_streaming_watch(&id.to_string()).await {
                Ok(Some(_)) => {
                    bot.answer_callback_query(&query.id)
                        .text("✅ 已删除追更")
                        .await?;
                    if let Ok(watches) = state.db.list_streaming_watches(false).await {
                        let html = build_watches_list_rich(&state, &watches, 0).await;
                        edit_rich(&state, &query, &html).await;
                    }
                }
                Ok(None) => {
                    bot.answer_callback_query(&query.id)
                        .text("ℹ️ 该追更已不存在")
                        .await?;
                }
                Err(e) => {
                    bot.answer_callback_query(&query.id)
                        .text(format!("❌ 删除失败: {}", e))
                        .show_alert(true)
                        .await?;
                }
            }
        }
        Some(CallbackAction::QuickWatchAdd(token)) => {
            handle_quick_watch_add(&bot, &query, &state, &token).await?;
        }
        Some(CallbackAction::QuickWatchCancel(token)) => {
            let _ = take_quick_watch(&token).await;
            bot.answer_callback_query(&query.id).text("已忽略").await?;
            edit_plain(&state, &query, "已忽略该链接").await;
        }
        None => {
            bot.answer_callback_query(&query.id).await?;
        }
    }

    Ok(())
}

async fn render_sources_panel(state: &AppState, query: &CallbackQuery) {
    match build_sources_rich(state).await {
        Ok(html) => edit_rich(state, query, &html).await,
        Err(e) => edit_plain(state, query, &format!("❌ 加载字幕源配置失败: {}", e)).await,
    }
}

async fn render_watch_detail(
    bot: &Bot,
    query: &CallbackQuery,
    state: &AppState,
    id: i64,
    toast: Option<&str>,
    confirm_delete: bool,
) -> ResponseResult<()> {
    match state.db.get_streaming_watch_by_id(id).await {
        Ok(Some(watch)) => {
            let mut ans = bot.answer_callback_query(&query.id);
            if let Some(t) = toast {
                ans = ans.text(t);
            }
            ans.await?;
            let ingested = state
                .db
                .list_ingested_episodes(&watch.platform, &watch.series_id)
                .await
                .map(|v| v.len())
                .unwrap_or(0);
            let default_iv = state
                .db
                .get_effective_source_settings(&state.config)
                .await
                .map(|s| s.worker_interval_seconds)
                .unwrap_or(1200);
            let html = build_watch_detail_rich(&watch, ingested, default_iv, confirm_delete);
            edit_rich(state, query, &html).await;
        }
        Ok(None) => {
            bot.answer_callback_query(&query.id)
                .text("⚠️ 该追更任务已不存在")
                .show_alert(true)
                .await?;
        }
        Err(e) => {
            error!("Failed to load streaming watch {}: {}", id, e);
            bot.answer_callback_query(&query.id)
                .text("❌ 查询失败")
                .show_alert(true)
                .await?;
        }
    }
    Ok(())
}

async fn handle_quick_watch_add(
    bot: &Bot,
    query: &CallbackQuery,
    state: &AppState,
    token: &str,
) -> ResponseResult<()> {
    let Some(message) = query.message.as_ref() else {
        return Ok(());
    };
    let Some(draft) = take_quick_watch(token).await else {
        bot.answer_callback_query(&query.id)
            .text("⚠️ 该快捷操作已过期，请重新发送链接")
            .show_alert(true)
            .await?;
        edit_plain(
            state,
            query,
            "⚠️ 该快捷链接已过期，请重新发送链接或使用 /watch",
        )
        .await;
        return Ok(());
    };
    if draft.chat_id != message.chat().id.0 {
        bot.answer_callback_query(&query.id).await?;
        return Ok(());
    }

    match state
        .db
        .upsert_streaming_watch_ex(
            draft.platform,
            &draft.series_id,
            &draft.source_url,
            draft.title_ja.as_deref(),
            None,
            draft.anilist_id,
            "ja",
            draft.check_interval_seconds,
            false,
            draft.bundle_zip,
        )
        .await
    {
        Ok(watch) => {
            trigger_streaming_worker(state, Some(watch.id));
            bot.answer_callback_query(&query.id)
                .text("✅ 已加入追更并触发抓取")
                .await?;
            let ingested = state
                .db
                .list_ingested_episodes(&watch.platform, &watch.series_id)
                .await
                .map(|v| v.len())
                .unwrap_or(0);
            let default_iv = state
                .db
                .get_effective_source_settings(&state.config)
                .await
                .map(|s| s.worker_interval_seconds)
                .unwrap_or(1200);
            let html = format!(
                "{}<footer>已加入追更并通知 Worker 开始抓取</footer>",
                build_watch_detail_rich(&watch, ingested, default_iv, false)
            );
            edit_rich(state, query, &html).await;
        }
        Err(e) => {
            bot.answer_callback_query(&query.id)
                .text("❌ 加入追更失败")
                .show_alert(true)
                .await?;
            edit_plain(state, query, &format!("❌ 加入追更失败: {}", e)).await;
        }
    }
    Ok(())
}

async fn mutate_policy(
    bot: &Bot,
    query: &CallbackQuery,
    state: &AppState,
    entry_id: i64,
    toast_text: &str,
    mutate: impl FnOnce(&mut Subscription),
) -> ResponseResult<()> {
    let sub = match state.db.get_subscription(entry_id).await {
        Ok(Some(sub)) => sub,
        Ok(None) => {
            bot.answer_callback_query(&query.id)
                .text("⚠️ 订阅不存在")
                .show_alert(true)
                .await?;
            return Ok(());
        }
        Err(e) => {
            error!("Failed to load subscription {}: {}", entry_id, e);
            bot.answer_callback_query(&query.id)
                .text("❌ 查询失败，请稍后重试")
                .show_alert(true)
                .await?;
            return Ok(());
        }
    };

    let mut sub = sub;
    mutate(&mut sub);

    if let Err(e) = state
        .db
        .save_subscription_policy(entry_id, sub.muted, sub.auto_download, sub.send_file)
        .await
    {
        error!("Failed to save subscription policy {}: {}", entry_id, e);
        bot.answer_callback_query(&query.id)
            .text("❌ 保存失败，请稍后重试")
            .show_alert(true)
            .await?;
        return Ok(());
    }

    bot.answer_callback_query(&query.id)
        .text(toast_text)
        .await?;
    edit_rich(state, query, &subscription_card(&sub, false)).await;
    Ok(())
}

async fn handle_select_entry(
    bot: &Bot,
    query: &CallbackQuery,
    state: &AppState,
    token: &str,
    idx: i64,
) -> ResponseResult<()> {
    let Some(message) = query.message.as_ref() else {
        return Ok(());
    };
    let chat_id = message.chat().id;
    bot.answer_callback_query(&query.id).await?;

    let pending = match state.db.get_pending_search(token).await {
        Ok(Some(pending)) => pending,
        _ => {
            edit_plain(state, query, "⚠️ 该搜索已过期，请重新使用 /sub <作品名>").await;
            return Ok(());
        }
    };

    if pending.chat_id != chat_id.0 {
        return Ok(());
    }

    if idx < 0 {
        let _ = state.db.delete_pending_search(token).await;
        edit_plain(state, query, "已取消订阅").await;
        return Ok(());
    }

    let Some(&entry_id) = pending.entry_ids.get(idx as usize) else {
        edit_plain(state, query, "⚠️ 选择无效，请重新使用 /sub <作品名>").await;
        return Ok(());
    };

    let entry = match state.jimaku.get_entry_by_id(entry_id).await {
        Ok(entry) => entry,
        Err(e) => {
            error!("Failed to fetch entry {} for selection: {}", entry_id, e);
            edit_plain(state, query, "❌ 查询 Jimaku entry 失败，请稍后重试").await;
            return Ok(());
        }
    };

    if let Err(e) = state
        .db
        .add_subscription_details(
            entry.id,
            Some(&display_entry_title(&entry)),
            &pending.keywords,
        )
        .await
    {
        error!("Failed to add subscription {}: {}", entry.id, e);
        edit_plain(state, query, "❌ 添加订阅失败，请稍后重试").await;
        return Ok(());
    }

    let _ = state.db.delete_pending_search(token).await;

    if let Ok(Some(sub)) = state.db.get_subscription(entry.id).await {
        let html = format!(
            "<blockquote>已成功添加订阅</blockquote>{}",
            subscription_card(&sub, false)
        );
        edit_rich(state, query, &html).await;
    }

    Ok(())
}

async fn handle_unsub_confirm(
    bot: &Bot,
    query: &CallbackQuery,
    state: &AppState,
    entry_id: i64,
) -> ResponseResult<()> {
    let title = state
        .db
        .get_subscription(entry_id)
        .await
        .ok()
        .flatten()
        .and_then(|sub| sub.title)
        .unwrap_or_else(|| entry_id.to_string());

    match state.db.remove_subscription(entry_id).await {
        Ok(true) => {
            bot.answer_callback_query(&query.id)
                .text("✅ 已退订")
                .await?;
            if let Ok(subs) = state.db.list_subscriptions().await {
                let html = format!(
                    "<blockquote>已退订 {}</blockquote>{}",
                    html_escape(&title),
                    build_subs_list_rich(&subs, 0)
                );
                edit_rich(state, query, &html).await;
            } else {
                edit_plain(state, query, &format!("✅ 已退订: {}", title)).await;
            }
        }
        Ok(false) => {
            bot.answer_callback_query(&query.id)
                .text("ℹ️ 该订阅已不存在")
                .await?;
            edit_plain(state, query, "ℹ️ 该订阅已不存在").await;
        }
        Err(e) => {
            error!("Failed to remove subscription {}: {}", entry_id, e);
            bot.answer_callback_query(&query.id)
                .text("❌ 退订失败，请稍后重试")
                .show_alert(true)
                .await?;
        }
    }

    Ok(())
}

async fn edit_rich(state: &AppState, query: &CallbackQuery, rich_html: &str) {
    let Some(message) = query.message.as_ref() else {
        return;
    };
    if let Err(e) = state
        .rich_api
        .edit_rich(message.chat().id, message.id(), rich_html)
        .await
    {
        warn!("edit_rich failed ({}), falling back to send_rich", e);
        let _ = state
            .rich_api
            .send_rich(message.chat().id, rich_html, None)
            .await;
    }
}

async fn edit_plain(state: &AppState, query: &CallbackQuery, text: &str) {
    edit_rich(state, query, &format!("<p>{}</p>", html_escape(text))).await;
}

/// 「下载字幕文件」内置按钮：把字幕文件作为 Telegram 文档发送到聊天
async fn handle_download_file(
    bot: &Bot,
    query: &CallbackQuery,
    state: &AppState,
    file_id: i64,
) -> ResponseResult<()> {
    let Some(message) = query.message.as_ref() else {
        return Ok(());
    };
    let chat_id = message.chat().id;

    let record = match state.db.get_notified_file_by_id(file_id).await {
        Ok(Some(record)) => record,
        Ok(None) => {
            bot.answer_callback_query(&query.id)
                .text("⚠️ 字幕记录不存在或已过期")
                .show_alert(true)
                .await?;
            return Ok(());
        }
        Err(e) => {
            error!("Failed to query notified file {}: {}", file_id, e);
            bot.answer_callback_query(&query.id)
                .text("❌ 查询失败，请稍后重试")
                .show_alert(true)
                .await?;
            return Ok(());
        }
    };

    bot.answer_callback_query(&query.id)
        .text("⏳ 正在准备文件...")
        .await?;
    let _ = bot
        .send_chat_action(chat_id, ChatAction::UploadDocument)
        .await;

    if record
        .file_size
        .is_some_and(|s| s > 0 && (s as u64) > MAX_DOCUMENT_SIZE)
    {
        send_oversize_hint(bot, chat_id, &record.file_name, &record.file_url).await?;
        return Ok(());
    }

    let local = state
        .downloader
        .local_path(&record.entry_name, &record.file_name);

    if let Ok(meta) = tokio::fs::metadata(&local).await {
        if meta.len() > 0 {
            if meta.len() > MAX_DOCUMENT_SIZE {
                send_oversize_hint(bot, chat_id, &record.file_name, &record.file_url).await?;
                return Ok(());
            }
            if let Err(e) = bot.send_document(chat_id, InputFile::file(&local)).await {
                error!("Failed to send document {:?}: {}", local, e);
                bot.send_message(chat_id, "❌ 文件发送失败，请稍后重试")
                    .await?;
            }
            return Ok(());
        }
    }

    let persist_to_disk = state
        .db
        .get_subscription(record.entry_id)
        .await
        .ok()
        .flatten()
        .and_then(|sub| sub.auto_download)
        .unwrap_or(state.config.download.enabled);

    if persist_to_disk {
        match download_with_goindex_fallback(state, &record, file_id).await {
            Ok((outcome, effective_url)) => {
                let _ = state
                    .db
                    .record_file(
                        record.entry_id,
                        &record.entry_name,
                        &record.file_name,
                        &effective_url,
                        record.file_size,
                        true,
                    )
                    .await;
                if outcome.size > MAX_DOCUMENT_SIZE {
                    send_oversize_hint(bot, chat_id, &record.file_name, &effective_url).await?;
                    return Ok(());
                }
                if let Err(e) = bot
                    .send_document(chat_id, InputFile::file(&outcome.path))
                    .await
                {
                    error!("Failed to send document {:?}: {}", outcome.path, e);
                    bot.send_message(chat_id, "❌ 文件发送失败，请稍后重试")
                        .await?;
                }
            }
            Err(e) => {
                error!("Failed to download subtitle {}: {}", record.file_name, e);
                bot.send_message(
                    chat_id,
                    format!(
                        "❌ 下载失败: <code>{}</code>",
                        html_escape(&record.file_name)
                    ),
                )
                .parse_mode(ParseMode::Html)
                .await?;
            }
        }
    } else {
        match fetch_bytes_with_goindex_fallback(state, &record, file_id).await {
            Ok((FetchedSubtitle::Bytes(data), _)) => {
                let input = InputFile::memory(data).file_name(record.file_name.clone());
                if let Err(e) = bot.send_document(chat_id, input).await {
                    error!("Failed to send memory document {}: {}", record.file_name, e);
                    bot.send_message(chat_id, "❌ 文件发送失败，请稍后重试")
                        .await?;
                }
            }
            Ok((FetchedSubtitle::TooLarge, effective_url)) => {
                send_oversize_hint(bot, chat_id, &record.file_name, &effective_url).await?;
            }
            Err(e) => {
                error!("Failed to fetch subtitle {}: {}", record.file_name, e);
                bot.send_message(
                    chat_id,
                    format!(
                        "❌ 下载失败: <code>{}</code>",
                        html_escape(&record.file_name)
                    ),
                )
                .parse_mode(ParseMode::Html)
                .await?;
            }
        }
    }

    Ok(())
}

async fn download_with_goindex_fallback(
    state: &AppState,
    record: &crate::database::NotifiedFile,
    file_id: i64,
) -> anyhow::Result<(DownloadOutcome, String)> {
    let first_err = match state
        .downloader
        .download_subtitle_with_outcome(&record.entry_name, &record.file_name, &record.file_url)
        .await
    {
        Ok(outcome) => return Ok((outcome, record.file_url.clone())),
        Err(e) => e,
    };

    if record.entry_id != GOINDEX_ENTRY_ID {
        return Err(first_err);
    }
    let Some(ref goindex) = state.goindex else {
        return Err(first_err);
    };

    warn!(
        "GoIndex download failed for {} ({}), trying archived paths",
        record.file_name, first_err
    );

    let candidates = goindex.candidate_archive_urls(&record.file_name, &record.file_url);
    for url in &candidates {
        if let Ok(outcome) = state
            .downloader
            .download_subtitle_with_outcome(&record.entry_name, &record.file_name, url)
            .await
        {
            info!("Recovered moved GoIndex subtitle via {}", url);
            let _ = state.db.update_notified_file_url(file_id, url).await;
            return Ok((outcome, url.clone()));
        }
    }

    if let Ok(Some(found_url)) = goindex.find_file_url_by_name(&record.file_name).await {
        if found_url != record.file_url && !candidates.contains(&found_url) {
            if let Ok(outcome) = state
                .downloader
                .download_subtitle_with_outcome(&record.entry_name, &record.file_name, &found_url)
                .await
            {
                info!("Recovered moved GoIndex subtitle by scan: {}", found_url);
                let _ = state.db.update_notified_file_url(file_id, &found_url).await;
                return Ok((outcome, found_url));
            }
        }
    }

    Err(first_err)
}

async fn fetch_bytes_with_goindex_fallback(
    state: &AppState,
    record: &crate::database::NotifiedFile,
    file_id: i64,
) -> anyhow::Result<(FetchedSubtitle, String)> {
    let first_err = match state
        .downloader
        .fetch_subtitle_bytes(&record.file_url, MAX_DOCUMENT_SIZE as usize)
        .await
    {
        Ok(fetched) => return Ok((fetched, record.file_url.clone())),
        Err(e) => e,
    };

    if record.entry_id != GOINDEX_ENTRY_ID {
        return Err(first_err);
    }
    let Some(ref goindex) = state.goindex else {
        return Err(first_err);
    };

    warn!(
        "GoIndex fetch failed for {} ({}), trying archived paths",
        record.file_name, first_err
    );

    let candidates = goindex.candidate_archive_urls(&record.file_name, &record.file_url);
    for url in &candidates {
        if let Ok(fetched) = state
            .downloader
            .fetch_subtitle_bytes(url, MAX_DOCUMENT_SIZE as usize)
            .await
        {
            info!("Recovered moved GoIndex subtitle via {}", url);
            let _ = state.db.update_notified_file_url(file_id, url).await;
            return Ok((fetched, url.clone()));
        }
    }

    if let Ok(Some(found_url)) = goindex.find_file_url_by_name(&record.file_name).await {
        if found_url != record.file_url && !candidates.contains(&found_url) {
            if let Ok(fetched) = state
                .downloader
                .fetch_subtitle_bytes(&found_url, MAX_DOCUMENT_SIZE as usize)
                .await
            {
                info!("Recovered moved GoIndex subtitle by scan: {}", found_url);
                let _ = state.db.update_notified_file_url(file_id, &found_url).await;
                return Ok((fetched, found_url));
            }
        }
    }

    Err(first_err)
}

async fn send_oversize_hint(
    bot: &Bot,
    chat_id: ChatId,
    file_name: &str,
    file_url: &str,
) -> ResponseResult<()> {
    bot.send_message(
        chat_id,
        format!(
            "⚠️ <code>{}</code> 超过 Telegram 发送上限 (48MB)，请<a href=\"{}\">点击直链下载</a>",
            html_escape(file_name),
            html_attr_escape(file_url)
        ),
    )
    .parse_mode(ParseMode::Html)
    .await?;
    Ok(())
}
