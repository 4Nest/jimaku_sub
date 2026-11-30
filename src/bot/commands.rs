//! Bot 命令定义、Bot API 10.5 RichMessage 视图与非命令链接直发识别

use std::path::Path;

use teloxide::prelude::*;
use teloxide::types::ChatAction;
use tracing::{error, warn};

use crate::bot::keyboards::{
    entry_selection_buttons_html, help_buttons_html, home_buttons_html, pager_buttons_html,
    quick_watch_buttons_html, sources_buttons_html, status_buttons_html, truncate,
    watch_detail_buttons_html, webui_buttons_html, PAGE_SIZE,
};
use crate::bot::text::{display_entry_title, html_escape, subscription_card};
use crate::bot::tg_api::{tg_btn_cb, BtnStyle};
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
        #[command(description = "打开 RichMessage 私聊主控台")]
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
            let html = build_home_rich(&state).await;
            send_rich_or_log(&state, chat_id, &html, None).await;
        }
        Command::Help => {
            let html = build_help_rich(&state);
            send_rich_or_log(&state, chat_id, &html, None).await;
        }
        Command::Webui => {
            let html = build_webui_rich(&state);
            send_rich_or_log(&state, chat_id, &html, Some(msg.id)).await;
        }
        Command::Status => match build_status_rich(&state).await {
            Ok(html) => send_rich_or_log(&state, chat_id, &html, None).await,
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
                .send_rich(
                    chat_id,
                    "<h4>正在触发全量检查</h4><blockquote>同步范围：Jimaku · GoIndex · 流媒体 Worker</blockquote>",
                    Some(msg.id),
                )
                .await
                .ok();

            match state.scheduler.try_check_now(&state.cancel).await {
                Ok(true) => {
                    trigger_streaming_worker(&state, None);
                    let done = format!(
                        "<h4>全量检查已完成</h4>\
                        <blockquote>Jimaku 与 GoIndex 轮询结束，已通知流媒体 Worker 同步新集。</blockquote>\
                        <hr/>{}",
                        status_buttons_html(state.webui_url())
                    );
                    if let Some(m) = mid {
                        let _ = state.rich_api.edit_rich(chat_id, m, &done).await;
                    } else {
                        send_rich_or_log(&state, chat_id, &done, None).await;
                    }
                }
                Ok(false) => {
                    if let Some(m) = mid {
                        let _ = state
                            .rich_api
                            .edit_rich(chat_id, m, "<p>⏳ 当前已有检查任务正在运行，请稍候</p>")
                            .await;
                    }
                }
                Err(e) => {
                    let err_html = format!(
                        "<h4>检查失败</h4><details open><summary>错误详情</summary><pre>{}</pre></details>",
                        html_escape(&e.to_string())
                    );
                    if let Some(m) = mid {
                        let _ = state.rich_api.edit_rich(chat_id, m, &err_html).await;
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

/// 非命令文本消息处理：直接粘贴 Netflix / Amazon / ABEMA 链接时点 👀 并弹出 RichMessage 一键追更卡片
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
    let title_disp = parsed
        .title_ja
        .as_deref()
        .map(html_escape)
        .unwrap_or_else(|| "<i>首次抓取自动识别</i>".to_string());

    let html = format!(
        "<h4>识别到流媒体剧集链接</h4>\
        <table bordered compact>\
        <tr><th>平台</th><td><code>{}</code></td></tr>\
        <tr><th>剧集 ID</th><td><code>{}</code></td></tr>\
        <tr><th>番名</th><td>{}</td></tr>\
        </table>\
        <hr/>\
        {}\
        <footer>点击绿色按钮即可加入追更并立刻抓取日字 SRT</footer>",
        parsed.platform,
        html_escape(&parsed.series_id),
        title_disp,
        quick_watch_buttons_html(&token, &parsed.source_url)
    );

    put_quick_watch(
        token,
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

    send_rich_or_log(&state, chat_id, &html, Some(msg.id)).await;
    Ok(())
}

pub async fn send_rich_or_log(
    state: &AppState,
    chat_id: ChatId,
    rich_html: &str,
    reply_to: Option<teloxide::types::MessageId>,
) {
    if let Err(e) = state.rich_api.send_rich(chat_id, rich_html, reply_to).await {
        error!("Failed to send RichMessage: {}", e);
    }
}

/// 主控台 RichMessage（原生表格 + 折叠手风琴 + 分割线 + 内置彩色胶囊按钮行）
pub async fn build_home_rich(state: &AppState) -> String {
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
    let stats = state.db.get_source_stats().await.unwrap_or_default();
    let last_check = state.db.get_last_check_time().await.ok().flatten();
    let last_check_str = last_check
        .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0).map(crate::bot::text::format_time))
        .unwrap_or_else(|| "尚未检查".to_string());
    let ck = crate::web::inspect_cookies_file(Path::new(&state.config.webui.cookies_file));
    let nf_ck = ck.platforms.get("netflix").map(|p| p.count).unwrap_or(0);
    let amzn_ck = ck.platforms.get("amazon").map(|p| p.count).unwrap_or(0);
    let abema_ck = ck.platforms.get("abema").map(|p| p.count).unwrap_or(0);

    let buttons = home_buttons_html(state.webui_url(), state.webui_password());

    format!(
        "<h3>Jimaku 字幕中控台</h3>\
        <table bordered striped compact>\
        <tr><th>指标</th><th align=\"right\">当前值</th></tr>\
        <tr><td>频道累计推送</td><td align=\"right\"><b>{}</b></td></tr>\
        <tr><td>流媒体追更（启用 / 总计）</td><td align=\"right\"><b>{}</b> / {}</td></tr>\
        <tr><td>Jimaku 动态订阅</td><td align=\"right\"><b>{}</b></td></tr>\
        <tr><td>上次轮询检查</td><td align=\"right\"><code>{}</code></td></tr>\
        </table>\
        <details><summary>各字幕源统计与手动 Cookie 概览</summary>\
        <table bordered compact>\
        <tr><th>来源</th><th align=\"right\">推送</th><th align=\"right\">Cookie</th></tr>\
        <tr><td>Jimaku</td><td align=\"right\"><code>{}</code></td><td align=\"right\">API</td></tr>\
        <tr><td>GoIndex</td><td align=\"right\"><code>{}</code></td><td align=\"right\">公开</td></tr>\
        <tr><td>Netflix</td><td align=\"right\"><code>{}</code></td><td align=\"right\"><code>{}</code> 条</td></tr>\
        <tr><td>Amazon</td><td align=\"right\"><code>{}</code></td><td align=\"right\"><code>{}</code> 条</td></tr>\
        <tr><td>ABEMA</td><td align=\"right\"><code>{}</code></td><td align=\"right\"><code>{}</code> 条</td></tr>\
        </table>\
        </details>\
        <hr/>\
        {}\
        <footer>直接粘贴 Netflix / Amazon / ABEMA 链接发给我即可一键加入追更</footer>",
        pushed,
        enabled_watches,
        watches.len(),
        subs_count,
        last_check_str,
        stats.jimaku,
        stats.goindex,
        stats.netflix,
        nf_ck,
        stats.amazon,
        amzn_ck,
        stats.abema,
        abema_ck,
        buttons
    )
}

/// /webui 卡片（地址 + spoiler 密码 + 内置直跳/一键复制胶囊按钮）
pub fn build_webui_rich(state: &AppState) -> String {
    let url_disp = state
        .webui_url()
        .map(|u| format!("<code>{}</code>", html_escape(u)))
        .unwrap_or_else(|| "<code>http://服务器IP:8088</code>".to_string());
    let pwd = state.webui_password();
    let pwd_disp = if pwd.is_empty() {
        "<i>未配置</i>".to_string()
    } else {
        format!("<tg-spoiler><code>{}</code></tg-spoiler>", html_escape(pwd))
    };

    format!(
        "<h3>管理后台 WebUI</h3>\
        <blockquote>地址：{}<br>\
        登录密码：{}<cite>点击遮罩显示或使用下方按钮一键复制</cite></blockquote>\
        <hr/>\
        {}\
        <footer>支持管理订阅、流媒体追更、字幕源热开关及上传维护手动 cookies.txt</footer>",
        url_disp,
        pwd_disp,
        webui_buttons_html(state.webui_url(), pwd)
    )
}

/// 订阅源与手动 Cookie 速览页（原生复选框 + Cookie 表 + 原地开关按钮）
pub async fn build_sources_rich(state: &AppState) -> anyhow::Result<String> {
    let s = state
        .db
        .get_effective_source_settings(&state.config)
        .await?;
    let ck = crate::web::inspect_cookies_file(Path::new(&state.config.webui.cookies_file));

    let row_ck = |label: &str, key: &str, optional: bool| -> String {
        let info = ck.platforms.get(key);
        let cnt = info.map(|i| i.count).unwrap_or(0);
        let keys = info
            .map(|i| i.key_cookies.join(", "))
            .filter(|k| !k.is_empty())
            .unwrap_or_else(|| {
                if optional {
                    "免费番免登".to_string()
                } else {
                    "缺失".to_string()
                }
            });
        format!(
            "<tr><td><b>{}</b></td><td align=\"right\"><code>{}</code></td><td><code>{}</code></td></tr>",
            label,
            cnt,
            html_escape(&keys)
        )
    };

    let jm_chk = if s.jimaku_enabled { " checked" } else { "" };
    let gi_chk = if s.goindex_enabled { " checked" } else { "" };

    Ok(format!(
        "<h3>字幕订阅源与手动 Cookie</h3>\
        <ul>\
        <li><input type=\"checkbox\"{}>Jimaku.cc 轮询同步</li>\
        <li><input type=\"checkbox\"{}>GoIndex 放送字幕同步（<code>{}</code>）</li>\
        </ul>\
        <details open><summary>手动 Cookie 检出状态（更新于 {}）</summary>\
        <table bordered striped compact>\
        <tr><th>平台</th><th align=\"right\">条目</th><th>关键认证项</th></tr>\
        {}{}{}\
        </table>\
        </details>\
        <hr/>\
        {}\
        <footer>点击按钮原地热切换订阅源开关；修改 Cookie 请点按钮前往 WebUI</footer>",
        jm_chk,
        gi_chk,
        html_escape(&s.goindex_base_url),
        html_escape(ck.updated_at.as_deref().unwrap_or("未创建")),
        row_ck("Netflix", "netflix", false),
        row_ck("Amazon", "amazon", false),
        row_ck("ABEMA", "abema", true),
        sources_buttons_html(s.jimaku_enabled, s.goindex_enabled, state.webui_url())
    ))
}

/// /help 命令速查（折叠手风琴示例 + 内置快捷跳转按钮）
pub fn build_help_rich(state: &AppState) -> String {
    format!(
        "<h3>Jimaku 字幕 Bot 使用指南</h3>\
        <p>所有管理面板均采用原生 RichMessage 展示，按钮内置于消息中并支持原地无闪烁切换。</p>\
        <details open><summary>常用命令</summary>\
        <table bordered compact>\
        <tr><th>命令</th><th>说明</th></tr>\
        <tr><td><code>/menu</code></td><td>打开私聊主控台</td></tr>\
        <tr><td><code>/watches</code></td><td>分页管理 Netflix / Amazon / ABEMA 追更</td></tr>\
        <tr><td><code>/listsubs</code></td><td>分页管理 Jimaku 番剧订阅策略</td></tr>\
        <tr><td><code>/status</code></td><td>查看各字幕源累计推送与运行态</td></tr>\
        <tr><td><code>/webui</code></td><td>打开管理后台与一键复制密码</td></tr>\
        <tr><td><code>/checknow</code></td><td>立即触发全量检查</td></tr>\
        </table>\
        </details>\
        <details><summary>流媒体追更与 Jimaku 订阅示例</summary>\
        <pre><code>/watch https://www.netflix.com/title/83137344 [番名]\n\
/watch https://www.amazon.co.jp/gp/video/detail/B0XXXXXXXX\n\
/watch https://abema.tv/video/title/26-214 [番名]\n\
/sub 作品名 -r NF|Netflix|ATX\n\
/download &lt;entry_id&gt;</code></pre>\
        </details>\
        <hr/>\
        {}\
        <footer>提示：也可直接把流媒体剧集链接粘贴发给我</footer>",
        help_buttons_html(state.webui_url())
    )
}

/// /status 服务状态页
pub async fn build_status_rich(state: &AppState) -> anyhow::Result<String> {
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

    let subs_details = if subs.is_empty() {
        String::new()
    } else {
        let rows: String = subs
            .iter()
            .take(20)
            .map(|s| {
                let title = truncate(s.title.as_deref().unwrap_or("未命名"), 24);
                let kw = if s.keywords.is_empty() {
                    "全部".to_string()
                } else {
                    s.keywords.join("|")
                };
                format!(
                    "<tr><td>{}</td><td><code>{}</code></td><td>{}</td></tr>",
                    html_escape(&title),
                    html_escape(&kw),
                    tg_btn_cb("管理", &format!("nav:sub:{}", s.entry_id), BtnStyle::Link)
                )
            })
            .collect();
        format!(
            "<details><summary>Jimaku 动态订阅（{} 项）</summary>\
            <table bordered compact><tr><th>作品</th><th>规则</th><th>操作</th></tr>{}</table>\
            </details>",
            subs.len(),
            rows
        )
    };

    Ok(format!(
        "<h3>服务运行状态</h3>\
        <table bordered striped compact>\
        <tr><th>来源</th><th>状态</th><th align=\"right\">频道推送</th></tr>\
        <tr><td>Jimaku</td><td>{}</td><td align=\"right\"><code>{}</code></td></tr>\
        <tr><td>GoIndex</td><td>{}</td><td align=\"right\"><code>{}</code></td></tr>\
        <tr><td>Netflix</td><td>追更中</td><td align=\"right\"><code>{}</code></td></tr>\
        <tr><td>Amazon</td><td>追更中</td><td align=\"right\"><code>{}</code></td></tr>\
        <tr><td>ABEMA</td><td>追更中</td><td align=\"right\"><code>{}</code></td></tr>\
        </table>\
        <blockquote>总计频道推送 <b>{}</b> · 私聊通知 <code>{}</code> · 本地下载 <code>{}</code><br>\
        流媒体追更 <code>{}</code> 项 · 更新周期 <code>{}s / {}s</code> · 上次检查 <code>{}</code></blockquote>\
        {}\
        <hr/>\
        {}",
        if src.jimaku_enabled { "开启" } else { "关闭" },
        stats.jimaku,
        if src.goindex_enabled { "开启" } else { "关闭" },
        stats.goindex,
        stats.netflix,
        stats.amazon,
        stats.abema,
        channel_pushed,
        notified,
        downloaded,
        watches.len(),
        src.scheduler_interval_seconds,
        src.worker_interval_seconds,
        last_check_str,
        subs_details,
        status_buttons_html(state.webui_url())
    ))
}

/// Jimaku 动态订阅分页列表 RichMessage（原生表格 + 行内「管理」链接按钮 + 底部翻页胶囊）
pub fn build_subs_list_rich(subs: &[Subscription], page: usize) -> String {
    if subs.is_empty() {
        return format!(
            "<h3>Jimaku 动态订阅</h3>\
            <blockquote>当前没有动态订阅。使用 <code>/sub 作品名</code> 添加，或在 WebUI 后台搜索订阅。</blockquote>\
            <hr/>{}",
            pager_buttons_html("subs", 0, 0)
        );
    }
    let total_pages = subs.len().div_ceil(PAGE_SIZE).max(1);
    let page = page.min(total_pages - 1);
    let start = page * PAGE_SIZE;
    let slice = &subs[start..(start + PAGE_SIZE).min(subs.len())];

    let rows: String = slice
        .iter()
        .map(|s| {
            let title = truncate(s.title.as_deref().unwrap_or("未命名"), 24);
            let status = if s.muted { "静音" } else { "通知" };
            let kw = if s.keywords.is_empty() {
                "-".to_string()
            } else {
                truncate(&s.keywords.join("|"), 14)
            };
            format!(
                "<tr><td><b>{}</b></td><td><code>{}</code></td><td>{}</td><td>{}</td></tr>",
                html_escape(&title),
                html_escape(&kw),
                status,
                tg_btn_cb("管理", &format!("nav:sub:{}", s.entry_id), BtnStyle::Link)
            )
        })
        .collect();

    format!(
        "<h3>Jimaku 动态订阅（共 {} 项）</h3>\
        <table bordered striped compact>\
        <tr><th>作品</th><th>规则</th><th>状态</th><th>操作</th></tr>\
        {}\
        </table>\
        <hr/>\
        {}",
        subs.len(),
        rows,
        pager_buttons_html("subs", page, subs.len())
    )
}

/// 流媒体追更分页列表 RichMessage（原生表格 + 行内「详情」链接按钮 + 底部翻页胶囊）
pub async fn build_watches_list_rich(
    state: &AppState,
    watches: &[StreamingWatch],
    page: usize,
) -> String {
    if watches.is_empty() {
        return format!(
            "<h3>流媒体日字追更</h3>\
            <blockquote>暂无追更任务。直接把 Netflix / Amazon / ABEMA 剧集链接粘贴发给我即可一键添加。</blockquote>\
            <hr/>{}",
            pager_buttons_html("watches", 0, 0)
        );
    }
    let total_pages = watches.len().div_ceil(PAGE_SIZE).max(1);
    let page = page.min(total_pages - 1);
    let start = page * PAGE_SIZE;
    let slice = &watches[start..(start + PAGE_SIZE).min(watches.len())];

    let mut rows = String::new();
    for w in slice {
        let plat = match w.platform.as_str() {
            "netflix" => "NF",
            "amazon" => "AMZN",
            "abema" => "ABEMA",
            other => other,
        };
        let title = truncate(
            w.title_ja
                .as_deref()
                .or(w.title_en.as_deref())
                .unwrap_or(&w.series_id),
            20,
        );
        let cnt = state
            .db
            .list_ingested_episodes(&w.platform, &w.series_id)
            .await
            .map(|v| v.len())
            .unwrap_or(0);
        let st = if !w.enabled {
            "暂停"
        } else if w.last_error.is_some() {
            "异常"
        } else if w.last_checked_at.is_some() {
            "正常"
        } else {
            "待检"
        };
        rows.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{}</td><td align=\"right\"><code>{}</code></td><td>{}</td><td>{}</td></tr>",
            plat,
            html_escape(&title),
            cnt,
            st,
            tg_btn_cb("详情", &format!("nav:watch:{}", w.id), BtnStyle::Link)
        ));
    }

    format!(
        "<h3>流媒体日字追更（共 {} 项）</h3>\
        <table bordered striped compact>\
        <tr><th>平台</th><th>番名</th><th align=\"right\">集数</th><th>状态</th><th>操作</th></tr>\
        {}\
        </table>\
        <hr/>\
        {}",
        watches.len(),
        rows,
        pager_buttons_html("watches", page, watches.len())
    )
}

/// 单条流媒体追更详情 RichMessage（元数据表 + 可选报错折叠块 + 内置彩色胶囊按钮）
pub fn build_watch_detail_rich(
    watch: &StreamingWatch,
    ingested_count: usize,
    confirm_delete: bool,
) -> String {
    let title = watch
        .title_ja
        .as_deref()
        .or(watch.title_en.as_deref())
        .unwrap_or("待首次识别");
    let state_label = if !watch.enabled {
        "已暂停"
    } else if watch.last_error.is_some() {
        "抓取异常"
    } else if watch.last_checked_at.is_some() {
        "运行正常"
    } else {
        "待首次检查"
    };
    let checked = watch
        .last_checked_at
        .as_deref()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| crate::bot::text::format_time(dt.with_timezone(&chrono::Utc)))
        .unwrap_or_else(|| "尚未检查".to_string());

    let err_block = watch
        .last_error
        .as_deref()
        .map(|err| {
            format!(
                "<details open><summary>最近错误</summary><pre>{}</pre></details>",
                html_escape(err)
            )
        })
        .unwrap_or_default();

    let confirm_note = if confirm_delete {
        "<blockquote>确认要删除此追更任务吗？已推送的历史字幕不受影响。</blockquote>"
    } else {
        ""
    };

    format!(
        "<h3>{}</h3>\
        <table bordered compact>\
        <tr><th>编号 / 平台</th><td><code>#{}</code> · <code>{}</code></td></tr>\
        <tr><th>剧集 ID</th><td><code>{}</code></td></tr>\
        <tr><th>已抓推送</th><td><b>{}</b> 集</td></tr>\
        <tr><th>运行状态</th><td><b>{}</b></td></tr>\
        <tr><th>上次检查</th><td><code>{}</code></td></tr>\
        </table>\
        {}{}\
        <hr/>\
        {}",
        html_escape(title),
        watch.id,
        html_escape(&watch.platform),
        html_escape(&watch.series_id),
        ingested_count,
        state_label,
        checked,
        err_block,
        confirm_note,
        watch_detail_buttons_html(watch, confirm_delete)
    )
}

async fn handle_list_subs(bot: &Bot, chat_id: ChatId, state: &AppState) -> ResponseResult<()> {
    match state.db.list_subscriptions().await {
        Ok(subs) => {
            let html = build_subs_list_rich(&subs, 0);
            send_rich_or_log(state, chat_id, &html, None).await;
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
                "<p>用法：<code>/download &lt;entry_id&gt;</code></p>",
                Some(reply_mid),
            )
            .await;
            return Ok(());
        }
    };

    let _ = bot.send_chat_action(chat_id, ChatAction::Typing).await;
    let progress_mid = state
        .rich_api
        .send_rich(
            chat_id,
            &format!(
                "<h4>正在下载字幕</h4><blockquote>目标 Entry ID：<code>{}</code></blockquote>",
                entry_id
            ),
            Some(reply_mid),
        )
        .await
        .ok();

    let edit_or_send = |html: String| {
        let rich = state.rich_api.clone();
        async move {
            if let Some(m) = progress_mid {
                let _ = rich.edit_rich(chat_id, m, &html).await;
            } else {
                let _ = rich.send_rich(chat_id, &html, None).await;
            }
        }
    };

    let entry = match state.jimaku.get_entry_by_id(entry_id).await {
        Ok(entry) => entry,
        Err(e) => {
            edit_or_send(format!(
                "<p>❌ 查询 Jimaku entry 失败：{}</p>",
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
                "<p>❌ 查询字幕文件失败：{}</p>",
                html_escape(&e.to_string())
            ))
            .await;
            return Ok(());
        }
    };

    if files.is_empty() {
        edit_or_send(format!(
            "<p>ℹ️ <b>{}</b> 没有可下载的字幕文件</p>",
            html_escape(&display_entry_title(&entry))
        ))
        .await;
        return Ok(());
    }

    let downloaded_urls = match state.db.get_downloaded_urls(entry_id).await {
        Ok(urls) => urls,
        Err(e) => {
            edit_or_send(format!(
                "<p>❌ 查询下载记录失败：{}</p>",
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

    let fail_details = if failures.is_empty() {
        String::new()
    } else {
        let items: String = failures
            .iter()
            .take(10)
            .map(|f| format!("<li><code>{}</code></li>", html_escape(f)))
            .collect();
        format!(
            "<details><summary>失败明细（{} 条）</summary><ul>{}</ul></details>",
            failures.len(),
            items
        )
    };

    let html = format!(
        "<h4>{} · 下载完成</h4>\
        <table bordered compact>\
        <tr><th>Entry ID</th><td><code>{}</code></td></tr>\
        <tr><th>新下载 / 跳过 / 失败</th><td><b>{}</b> / {} / {}</td></tr>\
        <tr><th>目录</th><td><code>{}</code></td></tr>\
        </table>{}",
        html_escape(&display_entry_title(&entry)),
        entry.id,
        downloaded,
        skipped,
        failed,
        html_escape(&state.config.download.download_path),
        fail_details
    );

    state.rich_api.react(chat_id, reply_mid, "👍").await;
    edit_or_send(html).await;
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
                        "<p>❌ Jimaku 未找到作品：<code>{}</code></p>",
                        html_escape(&parsed.query)
                    ),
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
                        let html = format!(
                            "<h4>找到 {} 个匹配作品</h4>\
                            <p>请选择要订阅的作品：</p>\
                            <hr/>{}",
                            candidates.len(),
                            entry_selection_buttons_html(&token, &candidates)
                        );
                        send_rich_or_log(state, chat_id, &html, Some(reply_mid)).await;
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
                let html = format!(
                    "<blockquote>已成功添加订阅</blockquote>{}",
                    subscription_card(&sub, false)
                );
                send_rich_or_log(state, chat_id, &html, Some(reply_mid)).await;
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
                    &format!("<p>✅ 已取消订阅：{}</p>", label),
                    None,
                )
                .await;
            }
            Ok(false) => {
                send_rich_or_log(
                    state,
                    chat_id,
                    &format!("<p>ℹ️ 未找到订阅：<code>{}</code></p>", entry_id),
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
                &format!("<p>ℹ️ 未找到订阅：<code>{}</code></p>", html_escape(query)),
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
                            "<p>✅ 已取消订阅：<b>{}</b> (<code>{}</code>)</p>",
                            html_escape(title),
                            target.entry_id
                        ),
                        None,
                    )
                    .await;
                }
                Ok(false) => {
                    send_rich_or_log(
                        state,
                        chat_id,
                        &format!("<p>ℹ️ 未找到订阅：<code>{}</code></p>", html_escape(query)),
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
            let items: String = matched
                .iter()
                .map(|s| {
                    format!(
                        "<li>{} — <code>/unsub {}</code></li>",
                        html_escape(s.title.as_deref().unwrap_or("未命名订阅")),
                        s.entry_id
                    )
                })
                .collect();
            send_rich_or_log(
                state,
                chat_id,
                &format!("<h4>匹配到多个已订阅作品</h4><ul>{}</ul>", items),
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
            let html = format!(
                "<blockquote>已添加流媒体日字追更并通知 Worker 立即抓取</blockquote>{}",
                build_watch_detail_rich(&watch, ingested, false)
            );
            send_rich_or_log(state, chat_id, &html, Some(reply_mid)).await;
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
            let html = build_watches_list_rich(state, &watches, 0).await;
            send_rich_or_log(state, chat_id, &html, None).await;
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
                    "<p>✅ 已取消流媒体追更：[<code>{}</code>] <b>{}</b> (#<code>{}</code>)</p>",
                    w.platform,
                    html_escape(label),
                    w.id
                ),
                None,
            )
            .await;
        }
        Ok(None) => {
            send_rich_or_log(
                state,
                chat_id,
                &format!(
                    "<p>ℹ️ 未找到追更任务：<code>{}</code></p>",
                    html_escape(target)
                ),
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
