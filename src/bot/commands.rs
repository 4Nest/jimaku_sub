//! Bot 命令定义、Rich Message 视图与非命令链接直发识别（对齐 Telegram Bot API 9.4）

use std::path::Path;

use teloxide::prelude::*;
use teloxide::types::ChatAction;
use tracing::{error, warn};

use crate::bot::keyboards::{
    entry_selection_keyboard, help_keyboard, home_menu_keyboard, quick_watch_keyboard,
    status_keyboard, subs_list_keyboard, subscription_panel, watch_detail_keyboard,
    watches_list_keyboard,
};
use crate::bot::text::{
    display_entry_title, format_subscriptions, html_attr_escape, html_escape, subscription_card,
};
use crate::bot::{put_quick_watch, AppState, QuickWatchDraft};
use crate::database::{StreamingWatch, Subscription};

/// /sub 多结果选择或快捷链接追更的短 token（callback_data 有 64 字节上限）
pub fn new_search_token() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_string()
}

#[allow(unreachable_code)]
mod cmd_def {
    use teloxide::utils::command::BotCommands;

    #[derive(BotCommands, Clone)]
    #[command(rename_rule = "lowercase", description = "Jimaku 字幕订阅 Bot 命令")]
    pub enum Command {
        #[command(description = "打开私聊主控台")]
        Start,
        #[command(description = "打开交互式管理菜单")]
        Menu,
        #[command(description = "查看服务与字幕源状态")]
        Status,
        #[command(description = "立即触发全量检查")]
        Checknow,
        #[command(description = "添加流媒体追更（Netflix/Amazon/ABEMA）")]
        Watch(String),
        #[command(description = "管理流媒体追更列表")]
        Watches,
        #[command(description = "取消流媒体追更")]
        Unwatch(String),
        #[command(
            rename = "sub",
            alias = "subscribe",
            hide_aliases,
            description = "搜索并订阅 Jimaku 番剧"
        )]
        Sub(String),
        #[command(
            rename = "unsub",
            alias = "unsubscribe",
            hide_aliases,
            description = "取消 Jimaku 订阅"
        )]
        Unsub(String),
        #[command(description = "管理 Jimaku 动态订阅")]
        Listsubs,
        #[command(description = "下载指定 Entry 的全部字幕")]
        Download(String),
        #[command(description = "获取管理后台 WebUI 入口与密码")]
        Webui,
        #[command(description = "查看使用帮助与命令示例")]
        Help,
    }
}
pub use cmd_def::Command;

pub async fn answer(bot: Bot, msg: Message, cmd: Command, state: AppState) -> ResponseResult<()> {
    let chat_id = msg.chat.id;
    if !state.is_allowed(chat_id) {
        warn!(
            "Rejected Telegram command from unauthorized chat_id: {}",
            chat_id
        );
        bot.send_message(chat_id, "⛔ 无权限使用此 Bot").await?;
        return Ok(());
    }

    match cmd {
        Command::Start | Command::Menu => {
            let text = build_home_text(&state).await;
            let kb = home_menu_keyboard(state.webui_url(), state.webui_password());
            send_rich_or_log(&state, chat_id, &text, Some(&kb), None).await;
        }
        Command::Help => {
            let text = build_help_text(&state);
            let kb = help_keyboard(state.webui_url());
            send_rich_or_log(&state, chat_id, &text, Some(&kb), None).await;
        }
        Command::Webui => {
            let text = build_webui_text(&state);
            let kb =
                crate::bot::keyboards::webui_keyboard(state.webui_url(), state.webui_password());
            send_rich_or_log(&state, chat_id, &text, Some(&kb), Some(msg.id)).await;
        }
        Command::Status => match build_status_text(&state).await {
            Ok(text) => {
                let kb = status_keyboard(state.webui_url());
                send_rich_or_log(&state, chat_id, &text, Some(&kb), None).await;
            }
            Err(e) => {
                error!("Failed to build status: {}", e);
                bot.send_message(chat_id, format!("❌ 状态查询失败: {}", e))
                    .await?;
            }
        },
        Command::Checknow => {
            if state.scheduler.is_checking() {
                bot.send_message(chat_id, "⏳ 当前已有检查任务正在运行，请稍候")
                    .await?;
                return Ok(());
            }

            state.rich_api.react(chat_id, msg.id, "⚡").await;
            let _ = bot.send_chat_action(chat_id, ChatAction::Typing).await;
            let mid = state
                .rich_api
                .send_html(
                    chat_id,
                    "🔍 <b>正在触发全量检查</b>\n<blockquote>同步范围：Jimaku · GoIndex · 流媒体 Worker</blockquote>",
                    None,
                    Some(msg.id),
                )
                .await
                .ok();

            match state.scheduler.try_check_now(&state.cancel).await {
                Ok(true) => {
                    trigger_streaming_worker(&state, None);
                    let done_text = "✅ <b>全量检查已完成</b>\n<blockquote>Jimaku 与 GoIndex 轮询结束，已通知流媒体 Worker 同步新集。</blockquote>";
                    let kb = status_keyboard(state.webui_url());
                    if let Some(m) = mid {
                        let _ = state
                            .rich_api
                            .edit_html(chat_id, m, done_text, Some(&kb))
                            .await;
                    } else {
                        send_rich_or_log(&state, chat_id, done_text, Some(&kb), None).await;
                    }
                }
                Ok(false) => {
                    if let Some(m) = mid {
                        let _ = state
                            .rich_api
                            .edit_html(chat_id, m, "⏳ 当前已有检查任务正在运行，请稍候", None)
                            .await;
                    }
                }
                Err(e) => {
                    let err_text = format!(
                        "❌ <b>检查失败</b>\n<blockquote expandable>{}</blockquote>",
                        html_escape(&e.to_string())
                    );
                    if let Some(m) = mid {
                        let _ = state.rich_api.edit_html(chat_id, m, &err_text, None).await;
                    }
                }
            }
        }
        Command::Download(args) => handle_download(&bot, chat_id, msg.id, &state, &args).await?,
        Command::Sub(args) => handle_subscribe(&bot, chat_id, msg.id, &state, &args).await?,
        Command::Unsub(args) => handle_unsubscribe(&bot, chat_id, &state, &args).await?,
        Command::Watch(args) => handle_watch(&bot, chat_id, msg.id, &state, &args).await?,
        Command::Watches => handle_list_watches(&bot, chat_id, &state).await?,
        Command::Unwatch(args) => handle_unwatch(&bot, chat_id, &state, &args).await?,
        Command::Listsubs => handle_list_subs(&bot, chat_id, &state).await?,
    }

    Ok(())
}

/// 非命令文本消息处理：直接粘贴 Netflix / Amazon / ABEMA 链接时点 👀 reaction 并弹出彩色「一键加入追更」卡片
pub async fn handle_plain_message(_bot: Bot, msg: Message, state: AppState) -> ResponseResult<()> {
    let chat_id = msg.chat.id;
    if !state.is_allowed(chat_id) {
        return Ok(());
    }
    let Some(text) = msg.text().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    if text.starts_with('/') {
        return Ok(());
    }

    let Ok(parsed) = parse_watch_args(text) else {
        return Ok(());
    };

    state.rich_api.react(chat_id, msg.id, "👀").await;
    let token = new_search_token();
    let title_line = parsed
        .title_ja
        .as_deref()
        .map(|t| format!("\n📺 番名: <b>{}</b>", html_escape(t)))
        .unwrap_or_else(|| "\n📺 番名: <i>首次抓取自动识别</i>".to_string());

    let card = format!(
        "🔗 <b>识别到流媒体剧集链接</b>\n\
        <blockquote>🎬 平台: <code>{}</code>\n\
        🆔 ID: <code>{}</code>{}\n\
        🌐 <a href=\"{}\">原站详情页</a></blockquote>\n\
        点击下方绿色按钮立即加入日字追更并开始抓取：",
        parsed.platform,
        html_escape(&parsed.series_id),
        title_line,
        html_attr_escape(&parsed.source_url)
    );

    put_quick_watch(
        token.clone(),
        QuickWatchDraft {
            chat_id: chat_id.0,
            platform: parsed.platform,
            series_id: parsed.series_id,
            source_url: parsed.source_url,
            title_ja: parsed.title_ja,
            anilist_id: parsed.anilist_id,
        },
    )
    .await;

    let kb = quick_watch_keyboard(&token);
    send_rich_or_log(&state, chat_id, &card, Some(&kb), Some(msg.id)).await;
    Ok(())
}

async fn send_rich_or_log(
    state: &AppState,
    chat_id: ChatId,
    html: &str,
    keyboard: Option<&crate::bot::tg_api::RichKeyboard>,
    reply_to: Option<teloxide::types::MessageId>,
) {
    if let Err(e) = state
        .rich_api
        .send_html(chat_id, html, keyboard, reply_to)
        .await
    {
        error!("Failed to send rich Telegram message: {}", e);
    }
}

pub async fn build_home_text(state: &AppState) -> String {
    let subs_count = state
        .db
        .list_subscriptions()
        .await
        .map(|v| v.len())
        .unwrap_or(0);
    let watches = state
        .db
        .list_streaming_watches(false)
        .await
        .unwrap_or_default();
    let enabled_watches = watches.iter().filter(|w| w.enabled).count();
    let pushed = state.db.get_channel_pushed_count().await.unwrap_or(0);
    let src = state
        .db
        .get_effective_source_settings(&state.config)
        .await
        .ok();
    let ck = crate::web::inspect_cookies_file(Path::new(&state.config.webui.cookies_file));
    let nf_ck = ck.platforms.get("netflix").map(|p| p.count).unwrap_or(0);
    let amzn_ck = ck.platforms.get("amazon").map(|p| p.count).unwrap_or(0);
    let abema_ck = ck.platforms.get("abema").map(|p| p.count).unwrap_or(0);

    let src_line = match src {
        Some(s) => format!(
            "Jimaku <code>{}</code> · GoIndex <code>{}</code>",
            if s.jimaku_enabled { "开" } else { "关" },
            if s.goindex_enabled { "开" } else { "关" }
        ),
        None => "加载中".to_string(),
    };

    format!(
        "🎛 <b>Jimaku 字幕中控台</b>\n\
        <blockquote>📡 频道累计推送: <b>{}</b>\n\
        🎞 流媒体追更: <b>{}</b> 启用 / 共 <code>{}</code> 项\n\
        📋 Jimaku 订阅: <b>{}</b> 项\n\
        🗄 订阅源: {}\n\
        🔐 手动 Cookie: NF <code>{}</code> · AMZN <code>{}</code> · ABEMA <code>{}</code></blockquote>\n\
        💡 <i>直接粘贴 Netflix / Amazon / ABEMA 链接发给我，即可弹出「一键加入追更」按钮。</i>",
        pushed,
        enabled_watches,
        watches.len(),
        subs_count,
        src_line,
        nf_ck,
        amzn_ck,
        abema_ck
    )
}

pub fn build_webui_text(state: &AppState) -> String {
    let url_line = match state.webui_url() {
        Some(url) => format!(
            "🌐 地址: <a href=\"{}\">{}</a>",
            html_attr_escape(url),
            html_escape(url)
        ),
        None => {
            "🌐 地址: <code>http://服务器IP:8088</code>（可在 .env 配置 <code>WEBUI_URL</code>）"
                .to_string()
        }
    };
    let pwd = state.webui_password();
    let pwd_line = if pwd.is_empty() {
        "🔑 密码: <i>未配置（请设置 WEBUI_PASSWORD 或 INGEST_TOKEN）</i>".to_string()
    } else {
        format!(
            "🔑 密码: <tg-spoiler><code>{}</code></tg-spoiler>（点击显示或用下方按钮一键复制）",
            html_escape(pwd)
        )
    };

    format!(
        "🌐 <b>管理后台 WebUI</b>\n\
        <blockquote>{}\n\
        {}</blockquote>\n\
        可在 WebUI 管理 Jimaku 订阅、流媒体追更（Netflix / Amazon / ABEMA）、字幕源热开关及上传维护手动 <code>cookies.txt</code>。",
        url_line, pwd_line
    )
}

pub async fn build_sources_text(state: &AppState) -> anyhow::Result<(String, bool, bool)> {
    let s = state
        .db
        .get_effective_source_settings(&state.config)
        .await?;
    let ck = crate::web::inspect_cookies_file(Path::new(&state.config.webui.cookies_file));

    let fmt_plat = |name: &str, key: &str, optional: bool| -> String {
        let info = ck.platforms.get(key);
        let count = info.map(|i| i.count).unwrap_or(0);
        let keys = info
            .map(|i| i.key_cookies.join(", "))
            .filter(|k| !k.is_empty())
            .unwrap_or_else(|| {
                if optional {
                    "免费番免登".to_string()
                } else {
                    "未检出关键项".to_string()
                }
            });
        let icon = if count > 0 || optional {
            "🟢"
        } else {
            "🟡"
        };
        format!(
            "{} <b>{}</b>: <code>{}</code> 条（<code>{}</code>）",
            icon,
            name,
            count,
            html_escape(&keys)
        )
    };

    let text = format!(
        "🗄 <b>字幕订阅源与手动 Cookie</b>\n\
        <blockquote>🌐 <b>Jimaku.cc</b>: <b>{}</b>\n\
        📡 <b>GoIndex</b>: <b>{}</b>\n\
        └ <code>{}</code></blockquote>\n\
        <blockquote expandable><b>手动 Cookie 状态</b>（更新于 <code>{}</code>）\n\
        {}\n\
        {}\n\
        {}</blockquote>\n\
        点击下方按钮可直接原地切换 Jimaku / GoIndex 开关；更新 Cookie 请前往 WebUI。",
        if s.jimaku_enabled {
            "🟢 运行中"
        } else {
            "⚪ 已关闭"
        },
        if s.goindex_enabled {
            "🟢 运行中"
        } else {
            "⚪ 已关闭"
        },
        html_escape(&s.goindex_base_url),
        html_escape(ck.updated_at.as_deref().unwrap_or("未创建")),
        fmt_plat("Netflix", "netflix", false),
        fmt_plat("Amazon", "amazon", false),
        fmt_plat("ABEMA", "abema", true),
    );
    Ok((text, s.jimaku_enabled, s.goindex_enabled))
}

pub fn build_help_text(state: &AppState) -> String {
    let webui_hint = state
        .webui_url()
        .map(|u| {
            format!(
                "\n🌐 <b>WebUI</b>: <a href=\"{}\">{}</a>",
                html_attr_escape(u),
                html_escape(u)
            )
        })
        .unwrap_or_default();

    format!(
        "📖 <b>Jimaku 字幕 Bot 使用指南</b>{}\n\
        <blockquote><b>核心入口</b>\n\
        • <code>/menu</code> — 彩色交互主控台（单消息原地管理）\n\
        • <code>/status</code> — 服务运行态与各来源统计\n\
        • <code>/watches</code> — 流媒体追更分页管理\n\
        • <code>/listsubs</code> — Jimaku 订阅分页管理\n\
        • <code>/webui</code> — 后台入口与一键复制密码\n\
        • <code>/checknow</code> — 立即执行全量检查</blockquote>\n\
        <blockquote expandable><b>流媒体追更命令示例</b>（也可直接粘贴链接发送）\n\
        • <code>/watch https://www.netflix.com/title/83137344 [番名]</code>\n\
        • <code>/watch https://www.amazon.co.jp/gp/video/detail/B0XXXXXXXX</code>\n\
        • <code>/watch https://abema.tv/video/title/26-214 [番名]</code>\n\
        • <code>/watch nf 83137344 -a 154587</code>\n\
        • <code>/unwatch &lt;编号|剧集ID&gt;</code>\n\n\
        <b>Jimaku 订阅命令示例</b>\n\
        • <code>/sub &lt;作品名|entry_id&gt; [-r NF|Netflix|ATX]</code>\n\
        • <code>/unsub &lt;作品名|entry_id&gt;</code>\n\
        • <code>/download &lt;entry_id&gt;</code></blockquote>",
        webui_hint
    )
}

pub async fn build_status_text(state: &AppState) -> anyhow::Result<String> {
    let notified = state.db.get_notified_files_count().await?;
    let downloaded = state.db.get_downloaded_count().await?;
    let channel_pushed = state.db.get_channel_pushed_count().await?;
    let last_check = state.db.get_last_check_time().await?;
    let subs = state.db.list_subscriptions().await?;
    let watches = state.db.list_streaming_watches(false).await?;
    let stats = state.db.get_source_stats().await.unwrap_or_default();
    let src = state
        .db
        .get_effective_source_settings(&state.config)
        .await?;

    let last_check_str = match last_check {
        Some(ts) => chrono::DateTime::from_timestamp(ts, 0)
            .map(crate::bot::text::format_time)
            .unwrap_or_else(|| "未知".to_string()),
        None => "尚未检查".to_string(),
    };

    let subs_block = if subs.is_empty() {
        "<i>暂无 Jimaku 动态订阅</i>".to_string()
    } else {
        format!(
            "<blockquote expandable><b>动态订阅明细（{}）</b>\n{}</blockquote>",
            subs.len(),
            format_subscriptions(&subs)
        )
    };

    Ok(format!(
        "📊 <b>服务状态总览</b>\n\
        <blockquote>📡 频道累计推送: <b>{}</b>\n\
        ├ Jimaku <code>{}</code> · GoIndex <code>{}</code>\n\
        └ NF <code>{}</code> · AMZN <code>{}</code> · ABEMA <code>{}</code>\n\
        🔔 私聊通知: <code>{}</code> · ⬇️ 本地落盘: <code>{}</code>\n\
        🎞 流媒体追更: <code>{}</code> · 📋 动态订阅: <code>{}</code>\n\
        🗄 Jimaku <code>{}</code> · GoIndex <code>{}</code>\n\
        ⏰ 上次检查: <code>{}</code></blockquote>\n\
        {}",
        channel_pushed,
        stats.jimaku,
        stats.goindex,
        stats.netflix,
        stats.amazon,
        stats.abema,
        notified,
        downloaded,
        watches.len(),
        subs.len(),
        if src.jimaku_enabled { "开" } else { "关" },
        if src.goindex_enabled { "开" } else { "关" },
        last_check_str,
        subs_block
    ))
}

pub fn build_subs_list_text(subs: &[Subscription], page: usize) -> String {
    if subs.is_empty() {
        return "📭 <b>当前没有 Jimaku 动态订阅</b>\n<blockquote>使用 <code>/sub 作品名</code> 添加，或在 WebUI 后台搜索订阅。</blockquote>".to_string();
    }
    let total_pages = subs.len().div_ceil(crate::bot::keyboards::PAGE_SIZE).max(1);
    let page = page.min(total_pages - 1);
    format!(
        "📋 <b>Jimaku 动态订阅</b>\n\
        <blockquote>共 <code>{}</code> 项 · 第 <code>{}/{}</code> 页</blockquote>\n\
        点击下方作品原地调整静音、自动下载、发文件或退订：",
        subs.len(),
        page + 1,
        total_pages
    )
}

pub fn build_watches_list_text(watches: &[StreamingWatch], page: usize) -> String {
    if watches.is_empty() {
        return "📭 <b>当前没有流媒体日字追更任务</b>\n<blockquote>直接发送 Netflix / Amazon / ABEMA 剧集链接，或使用 <code>/watch &lt;链接&gt;</code> 添加。</blockquote>".to_string();
    }
    let total_pages = watches
        .len()
        .div_ceil(crate::bot::keyboards::PAGE_SIZE)
        .max(1);
    let page = page.min(total_pages - 1);
    let err_cnt = watches
        .iter()
        .filter(|w| w.enabled && w.last_error.is_some())
        .count();
    let err_hint = if err_cnt > 0 {
        format!(" · ⚠️ 异常 <code>{}</code>", err_cnt)
    } else {
        String::new()
    };
    format!(
        "🎞 <b>流媒体日字追更列表</b>\n\
        <blockquote>共 <code>{}</code> 项 · 第 <code>{}/{}</code> 页{}</blockquote>\n\
        点击条目可原地查看详情、立即抓取、暂停或删除：",
        watches.len(),
        page + 1,
        total_pages,
        err_hint
    )
}

pub fn build_watch_detail_card(watch: &StreamingWatch, ingested_count: usize) -> String {
    let title = watch
        .title_ja
        .as_deref()
        .or(watch.title_en.as_deref())
        .unwrap_or("待首次识别");
    let state_str = if !watch.enabled {
        "⏸ 已暂停".to_string()
    } else if let Some(ref err) = watch.last_error {
        format!(
            "⚠️ 异常\n<blockquote expandable>{}</blockquote>",
            html_escape(err)
        )
    } else if watch.last_checked_at.is_some() {
        "✅ 运行正常".to_string()
    } else {
        "⏳ 待首次检查".to_string()
    };
    let checked = watch
        .last_checked_at
        .as_deref()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| crate::bot::text::format_time(dt.with_timezone(&chrono::Utc)))
        .unwrap_or_else(|| "尚未检查".to_string());

    format!(
        "🎞 <b>{}</b>\n\
        <blockquote>🆔 编号: <code>#{}</code> · 平台: <code>{}</code>\n\
        🔑 剧集 ID: <code>{}</code>\n\
        📦 已抓取推送: <b>{}</b> 集\n\
        ⏰ 上次检查: <code>{}</code>\n\
        🔗 <a href=\"{}\">原站详情页</a></blockquote>\n\
        📡 状态: {}",
        html_escape(title),
        watch.id,
        html_escape(&watch.platform),
        html_escape(&watch.series_id),
        ingested_count,
        checked,
        html_attr_escape(&watch.source_url),
        state_str
    )
}

async fn handle_list_subs(bot: &Bot, chat_id: ChatId, state: &AppState) -> ResponseResult<()> {
    match state.db.list_subscriptions().await {
        Ok(subs) => {
            let text = build_subs_list_text(&subs, 0);
            let kb = subs_list_keyboard(&subs, 0);
            send_rich_or_log(state, chat_id, &text, Some(&kb), None).await;
        }
        Err(e) => {
            error!("Failed to list subscriptions: {}", e);
            bot.send_message(chat_id, format!("❌ 订阅列表查询失败: {}", e))
                .await?;
        }
    }
    Ok(())
}

async fn handle_download(
    bot: &Bot,
    chat_id: ChatId,
    reply_mid: teloxide::types::MessageId,
    state: &AppState,
    args: &str,
) -> ResponseResult<()> {
    let entry_id = match args.trim().parse::<i64>() {
        Ok(entry_id) => entry_id,
        Err(_) => {
            send_rich_or_log(
                state,
                chat_id,
                "用法: <code>/download &lt;entry_id&gt;</code>",
                None,
                Some(reply_mid),
            )
            .await;
            return Ok(());
        }
    };

    let _ = bot.send_chat_action(chat_id, ChatAction::Typing).await;
    let progress_mid = state
        .rich_api
        .send_html(
            chat_id,
            &format!("⬇️ 正在下载 Entry <code>{}</code> 的全部字幕...", entry_id),
            None,
            Some(reply_mid),
        )
        .await
        .ok();

    let edit_or_send = |html: String| {
        let rich = state.rich_api.clone();
        async move {
            if let Some(m) = progress_mid {
                let _ = rich.edit_html(chat_id, m, &html, None).await;
            } else {
                let _ = rich.send_html(chat_id, &html, None, None).await;
            }
        }
    };

    let entry = match state.jimaku.get_entry_by_id(entry_id).await {
        Ok(entry) => entry,
        Err(e) => {
            edit_or_send(format!(
                "❌ 查询 Jimaku entry 失败: {}",
                html_escape(&e.to_string())
            ))
            .await;
            return Ok(());
        }
    };

    let files = match state.jimaku.get_entry_files(entry_id).await {
        Ok(files) => files,
        Err(e) => {
            edit_or_send(format!(
                "❌ 查询字幕文件失败: {}",
                html_escape(&e.to_string())
            ))
            .await;
            return Ok(());
        }
    };

    if files.is_empty() {
        edit_or_send(format!(
            "ℹ️ <b>{}</b> 没有可下载的字幕文件",
            html_escape(&display_entry_title(&entry))
        ))
        .await;
        return Ok(());
    }

    let downloaded_urls = match state.db.get_downloaded_urls(entry_id).await {
        Ok(urls) => urls,
        Err(e) => {
            edit_or_send(format!(
                "❌ 查询下载记录失败: {}",
                html_escape(&e.to_string())
            ))
            .await;
            return Ok(());
        }
    };

    let mut downloaded = 0;
    let mut skipped = 0;
    let mut failed = 0;
    let mut failures = Vec::new();

    for file in files {
        if downloaded_urls.contains(&file.url) {
            skipped += 1;
            continue;
        }

        match state
            .downloader
            .download_subtitle_with_outcome(&entry.name, &file.name, &file.url)
            .await
        {
            Ok(outcome) => {
                if outcome.skipped_existing {
                    skipped += 1;
                } else {
                    downloaded += 1;
                }

                if let Err(e) = state
                    .db
                    .record_file(
                        entry.id,
                        &entry.name,
                        &file.name,
                        &file.url,
                        Some(file.size),
                        true,
                    )
                    .await
                {
                    failed += 1;
                    failures.push(format!("{}: {}", file.name, e));
                }
            }
            Err(e) => {
                failed += 1;
                failures.push(format!("{}: {}", file.name, e));
            }
        }
    }

    let mut text = format!(
        "✅ <b>{}</b> 下载完成\n\
        <blockquote>🆔 Entry ID: <code>{}</code>\n\
        ⬇️ 新下载: <b>{}</b> · ⏭ 已跳过: <code>{}</code> · ❌ 失败: <code>{}</code>\n\
        📁 路径: <code>{}</code></blockquote>",
        html_escape(&display_entry_title(&entry)),
        entry.id,
        downloaded,
        skipped,
        failed,
        html_escape(&state.config.download.download_path)
    );

    if !failures.is_empty() {
        let preview = failures
            .iter()
            .take(8)
            .map(|failure| format!("• {}", html_escape(failure)))
            .collect::<Vec<_>>()
            .join("\n");
        text.push_str("\n<blockquote expandable><b>失败明细</b>\n");
        text.push_str(&preview);
        if failures.len() > 8 {
            text.push_str("\n• ...");
        }
        text.push_str("</blockquote>");
    }

    state.rich_api.react(chat_id, reply_mid, "👍").await;
    edit_or_send(text).await;
    Ok(())
}

async fn handle_subscribe(
    bot: &Bot,
    chat_id: ChatId,
    reply_mid: teloxide::types::MessageId,
    state: &AppState,
    args: &str,
) -> ResponseResult<()> {
    let parsed = match parse_sub_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            bot.send_message(chat_id, message).await?;
            return Ok(());
        }
    };

    let _ = bot.send_chat_action(chat_id, ChatAction::Typing).await;

    let entry = if let Some(entry_id) = parsed.entry_id {
        match state.jimaku.get_entry_by_id(entry_id).await {
            Ok(entry) => entry,
            Err(e) => {
                bot.send_message(chat_id, format!("❌ 查询 Jimaku entry 失败: {}", e))
                    .await?;
                return Ok(());
            }
        }
    } else {
        match state.jimaku.search_entries_by_query(&parsed.query).await {
            Ok(entries) if entries.is_empty() => {
                send_rich_or_log(
                    state,
                    chat_id,
                    &format!(
                        "❌ Jimaku 没找到作品: <code>{}</code>",
                        html_escape(&parsed.query)
                    ),
                    None,
                    Some(reply_mid),
                )
                .await;
                return Ok(());
            }
            Ok(entries) if entries.len() > 1 => {
                const MAX_CANDIDATES: usize = 8;
                let token = new_search_token();
                let candidates: Vec<_> = entries.into_iter().take(MAX_CANDIDATES).collect();
                let entry_ids: Vec<i64> = candidates.iter().map(|e| e.id).collect();

                match state
                    .db
                    .create_pending_search(&token, chat_id.0, &parsed.release_keywords, &entry_ids)
                    .await
                {
                    Ok(_) => {
                        let kb = entry_selection_keyboard(&token, &candidates);
                        send_rich_or_log(
                            state,
                            chat_id,
                            &format!(
                                "🔍 <b>找到 {} 个匹配作品</b>\n<blockquote>点击下方按钮即可完成订阅并配置策略：</blockquote>",
                                candidates.len()
                            ),
                            Some(&kb),
                            Some(reply_mid),
                        )
                        .await;
                    }
                    Err(e) => {
                        bot.send_message(chat_id, format!("❌ 暂存搜索结果失败: {}", e))
                            .await?;
                    }
                }
                return Ok(());
            }
            Ok(mut entries) => entries.remove(0),
            Err(e) => {
                bot.send_message(chat_id, format!("❌ 查询 Jimaku 失败: {}", e))
                    .await?;
                return Ok(());
            }
        }
    };

    match state
        .db
        .add_subscription_details(
            entry.id,
            Some(&display_entry_title(&entry)),
            &parsed.release_keywords,
        )
        .await
    {
        Ok(_) => {
            state.rich_api.react(chat_id, reply_mid, "👍").await;
            if let Ok(Some(sub)) = state.db.get_subscription(entry.id).await {
                let kb = subscription_panel(&sub);
                send_rich_or_log(
                    state,
                    chat_id,
                    &format!("✅ <b>已订阅</b>\n\n{}", subscription_card(&sub)),
                    Some(&kb),
                    Some(reply_mid),
                )
                .await;
            }
        }
        Err(e) => {
            bot.send_message(chat_id, format!("❌ 添加订阅失败: {}", e))
                .await?;
        }
    }

    Ok(())
}

async fn handle_unsubscribe(
    bot: &Bot,
    chat_id: ChatId,
    state: &AppState,
    args: &str,
) -> ResponseResult<()> {
    let query = args.trim();
    if query.is_empty() {
        bot.send_message(chat_id, "用法: /unsub <作品名|entry_id>")
            .await?;
        return Ok(());
    }

    if let Ok(entry_id) = query.parse::<i64>() {
        let existing = state.db.get_subscription(entry_id).await.ok().flatten();
        match state.db.remove_subscription(entry_id).await {
            Ok(true) => {
                let label = existing
                    .and_then(|s| s.title)
                    .map(|t| format!("<b>{}</b> (<code>{}</code>)", html_escape(&t), entry_id))
                    .unwrap_or_else(|| format!("<code>{}</code>", entry_id));
                send_rich_or_log(
                    state,
                    chat_id,
                    &format!("✅ 已取消订阅: {}", label),
                    None,
                    None,
                )
                .await;
            }
            Ok(false) => {
                send_rich_or_log(
                    state,
                    chat_id,
                    &format!("ℹ️ 没找到订阅: <code>{}</code>", entry_id),
                    None,
                    None,
                )
                .await;
            }
            Err(e) => {
                bot.send_message(chat_id, format!("❌ 取消订阅失败: {}", e))
                    .await?;
            }
        }
        return Ok(());
    }

    let subs = match state.db.list_subscriptions().await {
        Ok(subs) => subs,
        Err(e) => {
            bot.send_message(chat_id, format!("❌ 查询订阅失败: {}", e))
                .await?;
            return Ok(());
        }
    };

    let mut matched = match_local_subscriptions(&subs, query);

    if matched.is_empty() && !subs.is_empty() {
        match state.jimaku.search_entries_by_query(query).await {
            Ok(entries) => {
                let found_ids: std::collections::HashSet<i64> =
                    entries.into_iter().map(|e| e.id).collect();
                matched = subs
                    .iter()
                    .filter(|s| found_ids.contains(&s.entry_id))
                    .cloned()
                    .collect();
            }
            Err(e) => {
                error!("Failed to resolve unsubscribe query {}: {}", query, e);
            }
        }
    }

    match matched.len() {
        0 => {
            send_rich_or_log(
                state,
                chat_id,
                &format!("ℹ️ 没找到订阅: <code>{}</code>", html_escape(query)),
                None,
                None,
            )
            .await;
        }
        1 => {
            let target = &matched[0];
            match state.db.remove_subscription(target.entry_id).await {
                Ok(true) => {
                    let title = target.title.as_deref().unwrap_or(query);
                    send_rich_or_log(
                        state,
                        chat_id,
                        &format!(
                            "✅ 已取消订阅: <b>{}</b> (<code>{}</code>)",
                            html_escape(title),
                            target.entry_id
                        ),
                        None,
                        None,
                    )
                    .await;
                }
                Ok(false) => {
                    send_rich_or_log(
                        state,
                        chat_id,
                        &format!("ℹ️ 没找到订阅: <code>{}</code>", html_escape(query)),
                        None,
                        None,
                    )
                    .await;
                }
                Err(e) => {
                    bot.send_message(chat_id, format!("❌ 取消订阅失败: {}", e))
                        .await?;
                }
            }
        }
        _ => {
            let list = matched
                .iter()
                .map(|s| {
                    format!(
                        "• {} → <code>/unsub {}</code>",
                        html_escape(s.title.as_deref().unwrap_or("未命名订阅")),
                        s.entry_id
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            send_rich_or_log(
                state,
                chat_id,
                &format!(
                    "⚠️ <b>匹配到多个已订阅作品</b>\n<blockquote>{}</blockquote>",
                    list
                ),
                None,
                None,
            )
            .await;
        }
    }

    Ok(())
}

fn match_local_subscriptions(subs: &[Subscription], query: &str) -> Vec<Subscription> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }

    let exact: Vec<Subscription> = subs
        .iter()
        .filter(|s| {
            s.title
                .as_deref()
                .is_some_and(|t| t.trim().to_lowercase() == q)
        })
        .cloned()
        .collect();
    if !exact.is_empty() {
        return exact;
    }

    subs.iter()
        .filter(|s| {
            s.title
                .as_deref()
                .is_some_and(|t| t.to_lowercase().contains(&q))
        })
        .cloned()
        .collect()
}

struct ParsedSubArgs {
    query: String,
    entry_id: Option<i64>,
    release_keywords: Vec<String>,
}

fn parse_sub_args(args: &str) -> std::result::Result<ParsedSubArgs, &'static str> {
    let args = args.trim();
    if args.is_empty() {
        return Err("用法: /sub <entry_id|作品名> [-r NF|Netflix|ATX]");
    }

    let (query_part, rule_part) = split_release_rule(args);
    let release_keywords = rule_part.map(parse_release_keywords).unwrap_or_default();
    let query = query_part.trim().to_string();

    if query.is_empty() {
        return Err("❌ 作品名不能为空");
    }

    if let Ok(entry_id) = query.parse::<i64>() {
        return Ok(ParsedSubArgs {
            query: format!("Entry {}", entry_id),
            entry_id: Some(entry_id),
            release_keywords,
        });
    }

    Ok(ParsedSubArgs {
        query,
        entry_id: None,
        release_keywords,
    })
}

fn split_release_rule(args: &str) -> (&str, Option<&str>) {
    if let Some((query, rule)) = args.split_once(" -r ") {
        return (query, Some(rule));
    }

    if let Some((query, rule)) = args.split_once(" --release ") {
        return (query, Some(rule));
    }

    (args, None)
}

fn parse_release_keywords(rule: &str) -> Vec<String> {
    rule.split('|')
        .map(str::trim)
        .filter(|keyword| !keyword.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

pub fn trigger_streaming_worker(state: &AppState, watch_id: Option<i64>) {
    let url = state.config.ingest.worker_trigger_url.trim().to_string();
    let token = state.config.ingest.token.trim().to_string();
    if url.is_empty() {
        return;
    }
    tokio::spawn(async move {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let mut req = client.post(&url);
        if !token.is_empty() {
            req = req.header("Authorization", format!("Bearer {}", token));
        }
        if let Some(id) = watch_id {
            req = req.json(&serde_json::json!({ "watch_id": id }));
        }
        if let Err(e) = req.send().await {
            warn!("Failed to trigger streaming-worker at {}: {}", url, e);
        }
    });
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParsedWatchArgs {
    pub platform: &'static str,
    pub series_id: String,
    pub source_url: String,
    pub title_ja: Option<String>,
    pub anilist_id: Option<i32>,
}

pub fn parse_watch_args(raw: &str) -> std::result::Result<ParsedWatchArgs, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(
            "用法:\n/watch https://www.netflix.com/title/81234567 [番名]\n/watch https://www.amazon.co.jp/gp/video/detail/B0XXXXXXXX [番名]\n/watch https://abema.tv/video/title/26-214 [番名]\n/watch nf 81234567 [番名] [-a 154587]\n/watch amzn B0XXXXXXXX [番名]\n/watch abema 26-214 [番名]",
        );
    }

    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.is_empty() {
        return Err("参数不能为空");
    }

    let (idx, platform, series_id, source_url) = if tokens[0].starts_with("http://")
        || tokens[0].starts_with("https://")
    {
        let (p, sid, url) = parse_streaming_url(tokens[0])?;
        (1usize, p, sid, url)
    } else {
        let plat_raw = tokens[0].to_ascii_lowercase();
        let platform = match plat_raw.as_str() {
            "nf" | "netflix" => "netflix",
            "amzn" | "amazon" | "prime" | "pv" => "amazon",
            "abema" | "abm" => "abema",
            _ => return Err("请提供 Netflix / Amazon / ABEMA 链接，或以 nf / amzn / abema 开头"),
        };
        if tokens.len() < 2 {
            return Err("缺少剧集 ID 或链接");
        }
        let (p, sid, url) = if tokens[1].starts_with("http://") || tokens[1].starts_with("https://")
        {
            let (p, sid, url) = parse_streaming_url(tokens[1])?;
            if p != platform {
                return Err("链接域名与指定平台不一致");
            }
            (p, sid, url)
        } else if platform == "netflix" {
            let id = tokens[1].trim();
            if !id.chars().all(|c| c.is_ascii_digit()) {
                return Err("Netflix 剧集 ID 必须为纯数字");
            }
            (
                "netflix",
                id.to_string(),
                format!("https://www.netflix.com/title/{}", id),
            )
        } else if platform == "amazon" {
            let asin = tokens[1].trim();
            (
                "amazon",
                asin.to_string(),
                format!("https://www.amazon.co.jp/gp/video/detail/{}", asin),
            )
        } else {
            let id = tokens[1].trim();
            let url = if id.contains("_s") && id.contains("_p") {
                format!("https://abema.tv/video/episode/{}", id)
            } else {
                format!("https://abema.tv/video/title/{}", id)
            };
            ("abema", id.to_string(), url)
        };
        (2usize, p, sid, url)
    };

    let mut title_parts: Vec<&str> = Vec::new();
    let mut anilist_id: Option<i32> = None;
    let mut i = idx;
    while i < tokens.len() {
        if (tokens[i] == "-a" || tokens[i] == "--anilist") && i + 1 < tokens.len() {
            anilist_id = tokens[i + 1].parse::<i32>().ok();
            i += 2;
            continue;
        }
        title_parts.push(tokens[i]);
        i += 1;
    }

    let title_ja = if title_parts.is_empty() {
        None
    } else {
        Some(title_parts.join(" "))
    };

    Ok(ParsedWatchArgs {
        platform,
        series_id,
        source_url,
        title_ja,
        anilist_id,
    })
}

pub fn parse_streaming_url(
    raw_url: &str,
) -> std::result::Result<(&'static str, String, String), &'static str> {
    let url = reqwest::Url::parse(raw_url).map_err(|_| "链接格式无效")?;
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();

    if host == "netflix.com" || host.ends_with(".netflix.com") {
        let from_query = url
            .query_pairs()
            .find(|(k, _)| k == "jbv")
            .map(|(_, v)| v.to_string())
            .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()));
        let from_path = url.path_segments().and_then(|segs| {
            let v: Vec<&str> = segs.collect();
            v.windows(2).find_map(|w| {
                if (w[0] == "title" || w[0] == "watch")
                    && !w[1].is_empty()
                    && w[1].chars().all(|c| c.is_ascii_digit())
                {
                    Some(w[1].to_string())
                } else {
                    None
                }
            })
        });
        let id = from_query
            .or(from_path)
            .ok_or("无法从 Netflix 链接中提取数字剧集 ID")?;
        return Ok((
            "netflix",
            id.clone(),
            format!("https://www.netflix.com/title/{}", id),
        ));
    }

    if host == "amazon.co.jp"
        || host.ends_with(".amazon.co.jp")
        || host == "primevideo.com"
        || host.ends_with(".primevideo.com")
    {
        let segs: Vec<&str> = url
            .path_segments()
            .map(|s| s.filter(|p| !p.is_empty()).collect())
            .unwrap_or_default();
        let asin = segs
            .windows(2)
            .find_map(|w| {
                if matches!(w[0], "detail" | "dp") && !w[1].is_empty() {
                    Some(w[1].to_string())
                } else {
                    None
                }
            })
            .ok_or("无法从 Amazon/Prime Video 链接中提取 ASIN/detail ID")?;

        let canonical_url = if host.contains("primevideo.com") {
            format!("https://www.primevideo.com/detail/{}", asin)
        } else {
            format!("https://www.amazon.co.jp/gp/video/detail/{}", asin)
        };
        return Ok(("amazon", asin, canonical_url));
    }

    if host == "abema.tv" || host.ends_with(".abema.tv") {
        let segs: Vec<&str> = url
            .path_segments()
            .map(|s| s.filter(|p| !p.is_empty()).collect())
            .unwrap_or_default();
        if let Some((kind, id)) = segs.windows(2).find_map(|w| {
            if matches!(w[0], "title" | "episode") && !w[1].is_empty() {
                Some((w[0], w[1].to_string()))
            } else {
                None
            }
        }) {
            let canonical_url = format!("https://abema.tv/video/{}/{}", kind, id);
            return Ok(("abema", id, canonical_url));
        }
        return Err("无法从 ABEMA 链接中提取 /video/title/<id> 或 /video/episode/<id>");
    }

    Err("仅支持 netflix.com、amazon.co.jp、primevideo.com 或 abema.tv 链接")
}

async fn handle_watch(
    bot: &Bot,
    chat_id: ChatId,
    reply_mid: teloxide::types::MessageId,
    state: &AppState,
    args: &str,
) -> ResponseResult<()> {
    let parsed = match parse_watch_args(args) {
        Ok(p) => p,
        Err(msg) => {
            bot.send_message(chat_id, msg).await?;
            return Ok(());
        }
    };

    match state
        .db
        .upsert_streaming_watch(
            parsed.platform,
            &parsed.series_id,
            &parsed.source_url,
            parsed.title_ja.as_deref(),
            None,
            parsed.anilist_id,
            "ja",
        )
        .await
    {
        Ok(watch) => {
            state.rich_api.react(chat_id, reply_mid, "👍").await;
            trigger_streaming_worker(state, Some(watch.id));
            let ingested = state
                .db
                .list_ingested_episodes(&watch.platform, &watch.series_id)
                .await
                .map(|v| v.len())
                .unwrap_or(0);
            let kb = watch_detail_keyboard(&watch);
            send_rich_or_log(
                state,
                chat_id,
                &format!(
                    "✅ <b>已添加流媒体日字追更并触发抓取</b>\n\n{}",
                    build_watch_detail_card(&watch, ingested)
                ),
                Some(&kb),
                Some(reply_mid),
            )
            .await;
        }
        Err(e) => {
            bot.send_message(chat_id, format!("❌ 添加追更失败: {}", e))
                .await?;
        }
    }
    Ok(())
}

async fn handle_list_watches(bot: &Bot, chat_id: ChatId, state: &AppState) -> ResponseResult<()> {
    match state.db.list_streaming_watches(false).await {
        Ok(watches) => {
            let text = build_watches_list_text(&watches, 0);
            let kb = watches_list_keyboard(&watches, 0);
            send_rich_or_log(state, chat_id, &text, Some(&kb), None).await;
        }
        Err(e) => {
            bot.send_message(chat_id, format!("❌ 查询追更列表失败: {}", e))
                .await?;
        }
    }
    Ok(())
}

async fn handle_unwatch(
    bot: &Bot,
    chat_id: ChatId,
    state: &AppState,
    args: &str,
) -> ResponseResult<()> {
    let target = args.trim();
    if target.is_empty() {
        bot.send_message(chat_id, "用法: /unwatch <追更编号|剧集ID>")
            .await?;
        return Ok(());
    }

    match state.db.remove_streaming_watch(target).await {
        Ok(Some(w)) => {
            let label = w.title_ja.as_deref().unwrap_or(&w.series_id);
            send_rich_or_log(
                state,
                chat_id,
                &format!(
                    "✅ 已取消流媒体追更: [<code>{}</code>] <b>{}</b> (#<code>{}</code>)",
                    w.platform,
                    html_escape(label),
                    w.id
                ),
                None,
                None,
            )
            .await;
        }
        Ok(None) => {
            send_rich_or_log(
                state,
                chat_id,
                &format!("ℹ️ 未找到追更任务: <code>{}</code>", html_escape(target)),
                None,
                None,
            )
            .await;
        }
        Err(e) => {
            bot.send_message(chat_id, format!("❌ 取消追更失败: {}", e))
                .await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{match_local_subscriptions, parse_sub_args, parse_watch_args};
    use crate::database::Subscription;
    use chrono::Utc;

    #[test]
    fn parses_streaming_watch_urls_and_shorthands() {
        let nf =
            parse_watch_args("https://www.netflix.com/watch/81726714 葬送のフリーレン -a 154587")
                .unwrap();
        assert_eq!(nf.platform, "netflix");
        assert_eq!(nf.series_id, "81726714");
        assert_eq!(nf.source_url, "https://www.netflix.com/title/81726714");
        assert_eq!(nf.title_ja.as_deref(), Some("葬送のフリーレン"));
        assert_eq!(nf.anilist_id, Some(154587));

        let amzn =
            parse_watch_args("https://www.amazon.co.jp/gp/video/detail/B0DJ123456/ref=atv_dp")
                .unwrap();
        assert_eq!(amzn.platform, "amazon");
        assert_eq!(amzn.series_id, "B0DJ123456");
        assert_eq!(
            amzn.source_url,
            "https://www.amazon.co.jp/gp/video/detail/B0DJ123456"
        );

        let abema_title =
            parse_watch_args("https://abema.tv/video/title/26-214 薬屋のひとりごと").unwrap();
        assert_eq!(abema_title.platform, "abema");
        assert_eq!(abema_title.series_id, "26-214");
        assert_eq!(
            abema_title.source_url,
            "https://abema.tv/video/title/26-214"
        );
        assert_eq!(abema_title.title_ja.as_deref(), Some("薬屋のひとりごと"));

        let abema_ep = parse_watch_args("https://abema.tv/video/episode/26-214_s1_p1").unwrap();
        assert_eq!(abema_ep.platform, "abema");
        assert_eq!(abema_ep.series_id, "26-214_s1_p1");
        assert_eq!(
            abema_ep.source_url,
            "https://abema.tv/video/episode/26-214_s1_p1"
        );

        let short_abm = parse_watch_args("abema 26-214").unwrap();
        assert_eq!(short_abm.platform, "abema");
        assert_eq!(short_abm.source_url, "https://abema.tv/video/title/26-214");

        let short = parse_watch_args("nf 80100172").unwrap();
        assert_eq!(short.platform, "netflix");
        assert_eq!(short.series_id, "80100172");
    }

    #[test]
    fn parses_entry_subscription() {
        let parsed = parse_sub_args("11824").unwrap();
        assert_eq!(parsed.entry_id, Some(11824));
        assert!(parsed.release_keywords.is_empty());
    }

    #[test]
    fn parses_title_subscription_with_release_keywords() {
        let parsed = parse_sub_args("Tongari Boushi no Atelier -r NF|Netflix|ATX").unwrap();
        assert_eq!(parsed.query, "Tongari Boushi no Atelier");
        assert_eq!(parsed.entry_id, None);
        assert_eq!(parsed.release_keywords, vec!["NF", "Netflix", "ATX"]);
    }

    #[test]
    fn treats_entry_prefix_as_title_text() {
        let parsed = parse_sub_args("entry 11824").unwrap();
        assert_eq!(parsed.query, "entry 11824");
        assert_eq!(parsed.entry_id, None);
    }

    #[test]
    fn local_unsub_matching_prefers_exact_and_flags_ambiguous_partials() {
        let mk = |id: i64, title: &str| Subscription {
            entry_id: id,
            title: Some(title.to_string()),
            keywords: vec![],
            created_at: Utc::now(),
            muted: false,
            auto_download: None,
            send_file: false,
        };
        let subs = vec![mk(1, "Slime"), mk(2, "Slime Season 2")];
        let exact = match_local_subscriptions(&subs, "slime");
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].entry_id, 1);

        let subs2 = vec![mk(1, "Slime Season 1"), mk(2, "Slime Season 2")];
        let partial = match_local_subscriptions(&subs2, "slime");
        assert_eq!(partial.len(), 2);
    }
}
