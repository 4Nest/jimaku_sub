//! Callback query（Bot API 9.4 彩色内嵌按钮）处理：单消息原地导航、热开关源与即时反馈

use teloxide::prelude::*;
use teloxide::types::{CallbackQuery, ChatAction, InputFile, ParseMode};
use tracing::{error, info, warn};

use crate::bot::commands::{
    build_help_text, build_home_text, build_sources_text, build_status_text, build_subs_list_text,
    build_watch_detail_card, build_watches_list_text, trigger_streaming_worker,
};
use crate::bot::keyboards::{
    help_keyboard, home_menu_keyboard, parse_callback, sources_keyboard, status_keyboard,
    subs_list_keyboard, subscription_panel, unsub_confirm_keyboard, watch_delete_confirm_keyboard,
    watch_detail_keyboard, watches_list_keyboard, CallbackAction,
};
use crate::bot::text::{display_entry_title, html_attr_escape, html_escape, subscription_card};
use crate::bot::tg_api::RichKeyboard;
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
            let _ = state
                .rich_api
                .edit_markup(
                    message.chat().id,
                    message.id(),
                    &unsub_confirm_keyboard(entry_id),
                )
                .await;
        }
        Some(CallbackAction::UnsubConfirm(entry_id)) => {
            handle_unsub_confirm(&bot, &query, &state, entry_id).await?;
        }
        Some(CallbackAction::UnsubCancel(entry_id)) => {
            bot.answer_callback_query(&query.id).text("已取消").await?;
            if let Ok(Some(sub)) = state.db.get_subscription(entry_id).await {
                refresh_panel(&state, &query, &sub).await;
            }
        }
        Some(CallbackAction::NavHome) => {
            bot.answer_callback_query(&query.id).await?;
            let text = build_home_text(&state).await;
            let kb = home_menu_keyboard(state.webui_url(), state.webui_password());
            edit_html(&state, &query, &text, Some(&kb)).await;
        }
        Some(CallbackAction::NavStatus) => {
            bot.answer_callback_query(&query.id)
                .text("已刷新状态")
                .await?;
            match build_status_text(&state).await {
                Ok(text) => {
                    let kb = status_keyboard(state.webui_url());
                    edit_html(&state, &query, &text, Some(&kb)).await;
                }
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
            let text = build_help_text(&state);
            let kb = help_keyboard(state.webui_url());
            edit_html(&state, &query, &text, Some(&kb)).await;
        }
        Some(CallbackAction::ToggleSource(source)) => {
            match state.db.get_effective_source_settings(&state.config).await {
                Ok(mut s) => {
                    let toast = if source == "jimaku" {
                        s.jimaku_enabled = !s.jimaku_enabled;
                        if s.jimaku_enabled {
                            "🟢 已开启 Jimaku 轮询"
                        } else {
                            "⚪ 已关闭 Jimaku 轮询"
                        }
                    } else {
                        s.goindex_enabled = !s.goindex_enabled;
                        if s.goindex_enabled {
                            "🟢 已开启 GoIndex 轮询"
                        } else {
                            "⚪ 已关闭 GoIndex 轮询"
                        }
                    };
                    if let Err(e) = state.db.save_source_settings(&s).await {
                        bot.answer_callback_query(&query.id)
                            .text(format!("❌ 保存失败: {}", e))
                            .show_alert(true)
                            .await?;
                    } else {
                        bot.answer_callback_query(&query.id).text(toast).await?;
                        render_sources_panel(&state, &query).await;
                    }
                }
                Err(e) => {
                    bot.answer_callback_query(&query.id)
                        .text(format!("❌ 读取配置失败: {}", e))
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
                    let text = build_subs_list_text(&subs, page);
                    let kb = subs_list_keyboard(&subs, page);
                    edit_html(&state, &query, &text, Some(&kb)).await;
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
                    refresh_panel(&state, &query, &sub).await;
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
                    let text = build_watches_list_text(&watches, page);
                    let kb = watches_list_keyboard(&watches, page);
                    edit_html(&state, &query, &text, Some(&kb)).await;
                }
                Err(e) => {
                    edit_plain(&state, &query, &format!("❌ 查询追更失败: {}", e)).await;
                }
            }
        }
        Some(CallbackAction::NavWatchDetail(id)) => {
            render_watch_detail(&bot, &query, &state, id, None).await?;
        }
        Some(CallbackAction::WatchToggle(id)) => {
            match state.db.get_streaming_watch_by_id(id).await {
                Ok(Some(w)) => {
                    let next = !w.enabled;
                    let _ = state.db.set_streaming_watch_enabled(id, next).await;
                    let toast = if next {
                        "▶️ 已恢复追更"
                    } else {
                        "⏸ 已暂停追更"
                    };
                    render_watch_detail(&bot, &query, &state, id, Some(toast)).await?;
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
        Some(CallbackAction::WatchDeleteAsk(id)) => {
            bot.answer_callback_query(&query.id).await?;
            let _ = state
                .rich_api
                .edit_markup(
                    message.chat().id,
                    message.id(),
                    &watch_delete_confirm_keyboard(id),
                )
                .await;
        }
        Some(CallbackAction::WatchDeleteConfirm(id)) => {
            match state.db.remove_streaming_watch(&id.to_string()).await {
                Ok(Some(_)) => {
                    bot.answer_callback_query(&query.id)
                        .text("✅ 已删除追更")
                        .await?;
                    if let Ok(watches) = state.db.list_streaming_watches(false).await {
                        let text = build_watches_list_text(&watches, 0);
                        let kb = watches_list_keyboard(&watches, 0);
                        edit_html(&state, &query, &text, Some(&kb)).await;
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
    match build_sources_text(state).await {
        Ok((text, jm_on, gi_on)) => {
            let kb = sources_keyboard(jm_on, gi_on, state.webui_url());
            edit_html(state, query, &text, Some(&kb)).await;
        }
        Err(e) => {
            edit_plain(state, query, &format!("❌ 加载字幕源配置失败: {}", e)).await;
        }
    }
}

async fn render_watch_detail(
    bot: &Bot,
    query: &CallbackQuery,
    state: &AppState,
    id: i64,
    toast: Option<&str>,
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
            let card = build_watch_detail_card(&watch, ingested);
            let kb = watch_detail_keyboard(&watch);
            edit_html(state, query, &card, Some(&kb)).await;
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
        .upsert_streaming_watch(
            draft.platform,
            &draft.series_id,
            &draft.source_url,
            draft.title_ja.as_deref(),
            None,
            draft.anilist_id,
            "ja",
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
            let text = format!(
                "✅ <b>已加入流媒体日字追更并触发抓取</b>\n\n{}",
                build_watch_detail_card(&watch, ingested)
            );
            let kb = watch_detail_keyboard(&watch);
            edit_html(state, query, &text, Some(&kb)).await;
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

/// 修改订阅策略并原地刷新面板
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
    refresh_panel(state, query, &sub).await;
    Ok(())
}

/// 用最新订阅状态原地更新面板消息
async fn refresh_panel(state: &AppState, query: &CallbackQuery, sub: &Subscription) {
    let kb = subscription_panel(sub);
    edit_html(state, query, &subscription_card(sub), Some(&kb)).await;
}

/// /sub 多结果选择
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
        let kb = subscription_panel(&sub);
        edit_html(
            state,
            query,
            &format!("✅ <b>已订阅</b>\n\n{}", subscription_card(&sub)),
            Some(&kb),
        )
        .await;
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
                let text = format!(
                    "✅ 已退订 <b>{}</b>\n\n{}",
                    html_escape(&title),
                    build_subs_list_text(&subs, 0)
                );
                let kb = subs_list_keyboard(&subs, 0);
                edit_html(state, query, &text, Some(&kb)).await;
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

async fn edit_html(
    state: &AppState,
    query: &CallbackQuery,
    text: &str,
    markup: Option<&RichKeyboard>,
) {
    let Some(message) = query.message.as_ref() else {
        return;
    };
    if let Err(e) = state
        .rich_api
        .edit_html(message.chat().id, message.id(), text, markup)
        .await
    {
        tracing::debug!("Failed to edit rich HTML message: {}", e);
    }
}

/// 把面板消息替换为纯文本终态（移除按钮）
async fn edit_plain(state: &AppState, query: &CallbackQuery, text: &str) {
    let empty = RichKeyboard::empty();
    edit_html(state, query, &html_escape(text), Some(&empty)).await;
}

/// 「⬇️ 下载」按钮：把字幕文件作为 Telegram 文档发送到聊天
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

/// 下载到本地：GoIndex 文件原 URL 失效时自动寻址重试并回写最新 URL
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

/// 内存直取字幕：GoIndex 文件原 URL 失效时自动寻址重试并回写最新 URL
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
