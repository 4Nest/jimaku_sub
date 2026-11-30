mod bot;
mod config;
mod database;
mod downloader;
mod goindex;
mod ingest;
mod jimaku;
mod scheduler;
mod telegram;
mod web;

use std::{fs, sync::Arc};

use anyhow::{Context, Result};
use teloxide::prelude::*;
use teloxide::types::{BotCommandScope, MenuButton, Recipient};
use teloxide::utils::command::BotCommands;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

use crate::bot::callbacks::handle_callback;
use crate::bot::commands::{answer, handle_plain_message, Command};
use crate::bot::text::html_escape;
use crate::bot::AppState;
use crate::config::{Config, LoggingConfig};
use crate::database::Database;
use crate::downloader::Downloader;
use crate::goindex::GoIndexClient;
use crate::jimaku::JimakuClient;
use crate::scheduler::Scheduler;
use crate::telegram::{ChannelNotifier, TelegramNotifier};

#[tokio::main]
async fn main() -> Result<()> {
    let config = Config::load().context("Failed to load configuration")?;
    let _log_guard = init_logging(&config.logging).context("Failed to initialize logging")?;

    info!("Starting Jimaku Subscriber...");
    info!("Configuration loaded successfully");

    let db = Arc::new(
        Database::new(&config.database.url)
            .await
            .context("Failed to initialize database")?,
    );

    let jimaku = Arc::new(
        JimakuClient::new(&config.jimaku.base_url, &config.jimaku.api_key)
            .context("Failed to create Jimaku client")?,
    );
    let goindex = if config.goindex.enabled {
        let client = GoIndexClient::new(&config.goindex.base_url, &config.goindex.password)
            .context("Failed to create GoIndex client")?;
        info!("GoIndex sync enabled: {}", client.base_url());
        Some(Arc::new(client))
    } else {
        None
    };
    let downloader = Arc::new(Downloader::new(&config.download.download_path));

    let notifier = TelegramNotifier::new(&config.telegram.bot_token, &config.telegram.chat_id)
        .context("Failed to create Telegram notifier")?;

    // 频道全量推送：enabled 时装配并静默验证频道权限（bot 未加管理员则启动失败，不发消息）
    let channel = if config.channel.enabled {
        let channel = ChannelNotifier::new(notifier.bot(), &config.channel.chat_id)
            .context("Failed to create channel notifier")?;
        channel
            .verify_access()
            .await
            .context("Failed to access channel (bot 是否已加为频道管理员?)")?;
        info!("Channel full-feed push enabled: {}", config.channel.chat_id);
        Some(channel)
    } else {
        None
    };

    let scheduler = Arc::new(Scheduler::new(
        config.clone(),
        jimaku.clone(),
        goindex.clone(),
        db.clone(),
        downloader.clone(),
        notifier.clone(),
        channel.clone(),
    ));

    let cancel = CancellationToken::new();

    let ingest_state = if config.ingest.enabled || config.webui.enabled {
        Some(ingest::IngestState {
            config: config.clone(),
            db: db.clone(),
            jimaku: jimaku.clone(),
            scheduler: scheduler.clone(),
            downloader: downloader.clone(),
            notifier: notifier.clone(),
            channel,
            cancel: cancel.clone(),
        })
    } else {
        None
    };

    let rich_api = bot::tg_api::TgRichApi::new(&config.telegram.bot_token);

    let state = AppState {
        db,
        scheduler: scheduler.clone(),
        config,
        jimaku,
        goindex,
        downloader,
        rich_api,
        allowed_chat_id: notifier.chat_id(),
        cancel: cancel.clone(),
    };

    // 后台按需回填无标题订阅，不阻塞启动
    bot::spawn_backfill_titles(state.clone());

    // 启动时向 Telegram 官方接口注册私聊命令菜单（setMyCommands + MenuButton::Commands）
    let dispatcher_bot = Bot::new(&state.config.telegram.bot_token);
    if let Err(e) = dispatcher_bot
        .set_my_commands(Command::bot_commands())
        .scope(BotCommandScope::Chat {
            chat_id: Recipient::Id(state.allowed_chat_id),
        })
        .await
    {
        warn!("Failed to register chat-scoped Telegram commands: {}", e);
    }
    if let Err(e) = dispatcher_bot
        .set_my_commands(Command::bot_commands())
        .await
    {
        warn!("Failed to register default Telegram commands: {}", e);
    }
    let _ = dispatcher_bot
        .set_chat_menu_button()
        .chat_id(state.allowed_chat_id)
        .menu_button(MenuButton::Commands)
        .await;

    // 发送 Rich Message 启动主控台卡片（附 Bot API 9.4 彩色内嵌按钮）
    let start_kb = bot::keyboards::home_menu_keyboard(state.webui_url(), state.webui_password());
    let start_text = format!(
        "🚀 <b>Jimaku 字幕订阅服务已启动</b>\n\
        <blockquote>⏰ 检查间隔: <code>{}</code> 秒\n\
        ⬇️ 自动下载: <b>{}</b> · 📁 <code>{}</code></blockquote>\n\
        {}",
        state.config.scheduler.interval_seconds,
        if state.config.download.enabled {
            "开启"
        } else {
            "关闭"
        },
        html_escape(&state.config.download.download_path),
        bot::commands::build_home_text(&state).await
    );
    if let Err(e) = state
        .rich_api
        .send_html(state.allowed_chat_id, &start_text, Some(&start_kb), None)
        .await
    {
        warn!("Failed to send rich startup card: {}", e);
    }

    let handler = dptree::entry()
        .branch(
            Update::filter_message()
                .filter_command::<Command>()
                .endpoint(answer),
        )
        .branch(Update::filter_message().endpoint(handle_plain_message))
        .branch(Update::filter_callback_query().endpoint(handle_callback));

    info!("Starting Telegram bot dispatcher...");

    // 启动调度器任务
    let scheduler_clone = scheduler.clone();
    let scheduler_cancel = cancel.clone();
    let mut scheduler_handle = tokio::spawn(async move {
        if let Err(e) = scheduler_clone.run(scheduler_cancel).await {
            error!("Scheduler error: {}", e);
        }
    });

    // 启动流媒体内部接收 API（若已启用）
    let mut ingest_handle = ingest_state.map(|st| {
        let ingest_cancel = cancel.clone();
        tokio::spawn(async move {
            if let Err(e) = ingest::serve(st, ingest_cancel).await {
                error!("Ingest server error: {}", e);
            }
        })
    });

    // 启动 Bot dispatcher
    let mut dispatcher = Dispatcher::builder(dispatcher_bot, handler)
        .dependencies(dptree::deps![state])
        .build();
    let dispatcher_shutdown = dispatcher.shutdown_token();
    let mut bot_handle = tokio::spawn(async move {
        dispatcher.dispatch().await;
    });

    tokio::select! {
        _ = &mut scheduler_handle => {
            error!("Scheduler task ended unexpectedly, exiting for restart");
            anyhow::bail!("Scheduler task ended unexpectedly");
        }
        _ = &mut bot_handle => {
            error!("Bot task ended unexpectedly, exiting for restart");
            anyhow::bail!("Bot task ended unexpectedly");
        }
        _ = async {
            if let Some(ref mut h) = ingest_handle {
                let _ = h.await;
            } else {
                std::future::pending::<()>().await;
            }
        } => {
            error!("Ingest server ended unexpectedly, exiting for restart");
            anyhow::bail!("Ingest server ended unexpectedly");
        }
        _ = shutdown_signal() => {
            info!("Shutdown signal received, stopping gracefully...");
            cancel.cancel();
            if let Ok(shutdown) = dispatcher_shutdown.shutdown() {
                shutdown.await;
            }
            let _ = scheduler_handle.await;
            let _ = bot_handle.await;
            if let Some(h) = ingest_handle {
                let _ = h.await;
            }
            info!("Shutdown complete");
        }
    }

    Ok(())
}

#[cfg(unix)]
async fn shutdown_signal() {
    use tokio::signal::unix::{signal, SignalKind};
    let mut sigterm = match signal(SignalKind::terminate()) {
        Ok(s) => s,
        Err(_) => {
            // 无法注册 SIGTERM 时退化为只监听 Ctrl-C
            let _ = tokio::signal::ctrl_c().await;
            return;
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = sigterm.recv() => {}
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

fn init_logging(config: &LoggingConfig) -> Result<tracing_appender::non_blocking::WorkerGuard> {
    fs::create_dir_all(&config.dir).context("Failed to create log directory")?;
    cleanup_old_logs(&config.dir, config.retention_days);

    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,teloxide=warn"));
    let file_appender = tracing_appender::rolling::daily(&config.dir, "jimaku-subscriber.log");
    let (file_writer, guard) = tracing_appender::non_blocking(file_appender);

    tracing_subscriber::registry()
        .with(env_filter)
        .with(fmt::layer())
        .with(fmt::layer().with_ansi(false).with_writer(file_writer))
        .init();

    Ok(guard)
}

/// 删除超过保留天数的日志文件（文件名格式 jimaku-subscriber.log.YYYY-MM-DD）
pub(crate) fn cleanup_old_logs(log_dir: &str, retention_days: u32) {
    let cutoff = chrono::Utc::now() - chrono::Duration::days(retention_days as i64);
    let entries = match fs::read_dir(log_dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(date_str) = name.strip_prefix("jimaku-subscriber.log.") else {
            continue;
        };
        let Ok(date) = chrono::NaiveDate::parse_from_str(date_str, "%Y-%m-%d") else {
            continue;
        };
        let Some(datetime) = date.and_hms_opt(0, 0, 0) else {
            continue;
        };
        if datetime < cutoff.naive_utc() {
            let _ = fs::remove_file(entry.path());
        }
    }
}
