//! Inline keyboard 构造与 callback_data 编解码（对齐 Telegram Bot API 64 字节上限）
//!
//! 统一短格式：
//! - `dl:<file_id>`            下载字幕文件到聊天
//! - `sp:<token>:<idx>`        /sub 搜索结果选择（idx=-1 为取消）
//! - `mute:<entry_id>`         切换订阅静音
//! - `adl:<entry_id>`          循环切换自动下载（跟随全局→开→关）
//! - `sfl:<entry_id>`          切换通知后发送文件
//! - `uns:<entry_id>`          请求退订（二次确认）
//! - `unsy:<entry_id>`         确认退订
//! - `unsn:<entry_id>`         取消退订
//! - `nav:home`                主控台首页
//! - `nav:status`              服务状态页
//! - `nav:check`               立即触发全量检查
//! - `nav:subs:<page>`         Jimaku 订阅分页列表
//! - `nav:sub:<entry_id>`      单个 Jimaku 订阅详情面板
//! - `nav:watches:<page>`      流媒体追更分页列表
//! - `nav:watch:<id>`          单个流媒体追更详情面板
//! - `wtog:<id>`               切换流媒体追更启停
//! - `wtrig:<id>`              立即抓取指定流媒体追更
//! - `wdel:<id>`               请求删除追更（二次确认）
//! - `wdely:<id>`              确认删除追更
//! - `wadd:<token>`            快捷链接识别卡片：一键加入追更
//! - `wcan:<token>`            快捷链接识别卡片：忽略

use teloxide::types::{InlineKeyboardButton, InlineKeyboardMarkup};

use crate::database::{StreamingWatch, Subscription};
use crate::jimaku::Entry;

pub const PAGE_SIZE: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallbackAction {
    DownloadFile(i64),
    SelectEntry { token: String, idx: i64 },
    ToggleMute(i64),
    CycleAutoDownload(i64),
    ToggleSendFile(i64),
    UnsubAsk(i64),
    UnsubConfirm(i64),
    UnsubCancel(i64),
    NavHome,
    NavStatus,
    NavCheckNow,
    NavSubsPage(usize),
    NavSubDetail(i64),
    NavWatchesPage(usize),
    NavWatchDetail(i64),
    WatchToggle(i64),
    WatchTrigger(i64),
    WatchDeleteAsk(i64),
    WatchDeleteConfirm(i64),
    QuickWatchAdd(String),
    QuickWatchCancel(String),
}

pub fn parse_callback(data: &str) -> Option<CallbackAction> {
    let (cmd, arg) = data.split_once(':').unwrap_or((data, ""));
    match cmd {
        "dl" => arg.parse().ok().map(CallbackAction::DownloadFile),
        "sp" => {
            let (token, idx) = arg.split_once(':')?;
            Some(CallbackAction::SelectEntry {
                token: token.to_string(),
                idx: idx.parse().ok()?,
            })
        }
        "mute" => arg.parse().ok().map(CallbackAction::ToggleMute),
        "adl" => arg.parse().ok().map(CallbackAction::CycleAutoDownload),
        "sfl" => arg.parse().ok().map(CallbackAction::ToggleSendFile),
        "uns" => arg.parse().ok().map(CallbackAction::UnsubAsk),
        "unsy" => arg.parse().ok().map(CallbackAction::UnsubConfirm),
        "unsn" => arg.parse().ok().map(CallbackAction::UnsubCancel),
        "nav" => match arg {
            "home" => Some(CallbackAction::NavHome),
            "status" => Some(CallbackAction::NavStatus),
            "check" => Some(CallbackAction::NavCheckNow),
            _ => {
                let (subcmd, val) = arg.split_once(':')?;
                match subcmd {
                    "subs" => val.parse().ok().map(CallbackAction::NavSubsPage),
                    "sub" => val.parse().ok().map(CallbackAction::NavSubDetail),
                    "watches" => val.parse().ok().map(CallbackAction::NavWatchesPage),
                    "watch" => val.parse().ok().map(CallbackAction::NavWatchDetail),
                    _ => None,
                }
            }
        },
        "wtog" => arg.parse().ok().map(CallbackAction::WatchToggle),
        "wtrig" => arg.parse().ok().map(CallbackAction::WatchTrigger),
        "wdel" => arg.parse().ok().map(CallbackAction::WatchDeleteAsk),
        "wdely" => arg.parse().ok().map(CallbackAction::WatchDeleteConfirm),
        "wadd" if !arg.is_empty() => Some(CallbackAction::QuickWatchAdd(arg.to_string())),
        "wcan" if !arg.is_empty() => Some(CallbackAction::QuickWatchCancel(arg.to_string())),
        _ => None,
    }
}

/// 私聊主控台菜单键盘
pub fn home_menu_keyboard(webui_url: Option<&str>) -> InlineKeyboardMarkup {
    let mut rows = vec![
        vec![
            InlineKeyboardButton::callback("📊 服务状态", "nav:status"),
            InlineKeyboardButton::callback("🔄 立即检查", "nav:check"),
        ],
        vec![
            InlineKeyboardButton::callback("🎞 流媒体追更", "nav:watches:0"),
            InlineKeyboardButton::callback("📋 Jimaku 订阅", "nav:subs:0"),
        ],
    ];
    if let Some(raw) = webui_url.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(parsed) = reqwest::Url::parse(raw) {
            rows.push(vec![InlineKeyboardButton::url(
                "🌐 打开管理后台 WebUI",
                parsed,
            )]);
        }
    }
    InlineKeyboardMarkup::new(rows)
}

/// 服务状态页底部按钮
pub fn status_keyboard(webui_url: Option<&str>) -> InlineKeyboardMarkup {
    let mut rows = vec![vec![
        InlineKeyboardButton::callback("🔄 刷新状态", "nav:status"),
        InlineKeyboardButton::callback("⚡ 立即检查", "nav:check"),
    ]];
    if let Some(raw) = webui_url.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(parsed) = reqwest::Url::parse(raw) {
            rows.push(vec![InlineKeyboardButton::url("🌐 管理后台 WebUI", parsed)]);
        }
    }
    rows.push(vec![InlineKeyboardButton::callback(
        "⬅️ 返回主控台",
        "nav:home",
    )]);
    InlineKeyboardMarkup::new(rows)
}

/// Jimaku 订阅分页列表键盘（每页 6 项，零刷屏）
pub fn subs_list_keyboard(subs: &[Subscription], page: usize) -> InlineKeyboardMarkup {
    let total_pages = subs.len().div_ceil(PAGE_SIZE).max(1);
    let page = page.min(total_pages - 1);
    let start = page * PAGE_SIZE;
    let slice = &subs[start..(start + PAGE_SIZE).min(subs.len())];

    let mut rows: Vec<Vec<InlineKeyboardButton>> = slice
        .iter()
        .map(|s| {
            let icon = if s.muted { "🔇" } else { "🔔" };
            let title = s.title.as_deref().unwrap_or("未命名订阅");
            let label = truncate(&format!("{} {} ({})", icon, title, s.entry_id), 44);
            vec![InlineKeyboardButton::callback(
                label,
                format!("nav:sub:{}", s.entry_id),
            )]
        })
        .collect();

    if total_pages > 1 {
        let mut pager = Vec::new();
        if page > 0 {
            pager.push(InlineKeyboardButton::callback(
                "⬅️ 上一页",
                format!("nav:subs:{}", page - 1),
            ));
        }
        pager.push(InlineKeyboardButton::callback(
            format!("{}/{}", page + 1, total_pages),
            format!("nav:subs:{}", page),
        ));
        if page + 1 < total_pages {
            pager.push(InlineKeyboardButton::callback(
                "下一页 ➡️",
                format!("nav:subs:{}", page + 1),
            ));
        }
        rows.push(pager);
    }

    rows.push(vec![
        InlineKeyboardButton::callback("🔄 刷新", format!("nav:subs:{}", page)),
        InlineKeyboardButton::callback("🏠 主控台", "nav:home"),
    ]);
    InlineKeyboardMarkup::new(rows)
}

/// 流媒体追更分页列表键盘（每页 6 项）
pub fn watches_list_keyboard(watches: &[StreamingWatch], page: usize) -> InlineKeyboardMarkup {
    let total_pages = watches.len().div_ceil(PAGE_SIZE).max(1);
    let page = page.min(total_pages - 1);
    let start = page * PAGE_SIZE;
    let slice = &watches[start..(start + PAGE_SIZE).min(watches.len())];

    let mut rows: Vec<Vec<InlineKeyboardButton>> = slice
        .iter()
        .map(|w| {
            let badge = match w.platform.as_str() {
                "netflix" => "NF",
                "amazon" => "AMZN",
                "abema" => "ABEMA",
                other => other,
            };
            let state_icon = if !w.enabled {
                "⏸"
            } else if w.last_error.is_some() {
                "⚠️"
            } else {
                "✅"
            };
            let title = w
                .title_ja
                .as_deref()
                .or(w.title_en.as_deref())
                .unwrap_or(&w.series_id);
            let label = truncate(&format!("{} [{}] {}", state_icon, badge, title), 44);
            vec![InlineKeyboardButton::callback(
                label,
                format!("nav:watch:{}", w.id),
            )]
        })
        .collect();

    if total_pages > 1 {
        let mut pager = Vec::new();
        if page > 0 {
            pager.push(InlineKeyboardButton::callback(
                "⬅️ 上一页",
                format!("nav:watches:{}", page - 1),
            ));
        }
        pager.push(InlineKeyboardButton::callback(
            format!("{}/{}", page + 1, total_pages),
            format!("nav:watches:{}", page),
        ));
        if page + 1 < total_pages {
            pager.push(InlineKeyboardButton::callback(
                "下一页 ➡️",
                format!("nav:watches:{}", page + 1),
            ));
        }
        rows.push(pager);
    }

    rows.push(vec![
        InlineKeyboardButton::callback("🔄 刷新", format!("nav:watches:{}", page)),
        InlineKeyboardButton::callback("🏠 主控台", "nav:home"),
    ]);
    InlineKeyboardMarkup::new(rows)
}

/// 单个流媒体追更详情面板按钮
pub fn watch_detail_keyboard(watch: &StreamingWatch) -> InlineKeyboardMarkup {
    let toggle_label = if watch.enabled {
        "⏸ 暂停追更"
    } else {
        "▶️ 恢复追更"
    };
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("⚡ 立即抓取", format!("wtrig:{}", watch.id)),
            InlineKeyboardButton::callback(toggle_label, format!("wtog:{}", watch.id)),
        ],
        vec![
            InlineKeyboardButton::callback("🗑 删除追更", format!("wdel:{}", watch.id)),
            InlineKeyboardButton::callback("⬅️ 返回列表", "nav:watches:0"),
        ],
    ])
}

/// 流媒体追更删除二次确认
pub fn watch_delete_confirm_keyboard(id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::callback("✅ 确认删除", format!("wdely:{}", id)),
        InlineKeyboardButton::callback("↩️ 取消", format!("nav:watch:{}", id)),
    ]])
}

/// 私聊直发链接的一键追更确认按钮
pub fn quick_watch_keyboard(token: &str) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::callback("✅ 一键加入追更", format!("wadd:{}", token)),
        InlineKeyboardButton::callback("✖️ 忽略", format!("wcan:{}", token)),
    ]])
}

/// 新字幕通知卡片的「⬇️ 下载」按钮
pub fn download_keyboard(file_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![vec![InlineKeyboardButton::callback(
        "⬇️ 下载字幕文件",
        format!("dl:{}", file_id),
    )]])
}

/// /sub 搜索结果的候选列表按钮
pub fn entry_selection_keyboard(token: &str, entries: &[Entry]) -> InlineKeyboardMarkup {
    let mut rows: Vec<Vec<InlineKeyboardButton>> = entries
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            let title = entry.english_name.as_deref().unwrap_or(&entry.name);
            let label = truncate(&format!("{} ({})", title, entry.id), 48);
            vec![InlineKeyboardButton::callback(
                label,
                format!("sp:{}:{}", token, idx),
            )]
        })
        .collect();
    rows.push(vec![InlineKeyboardButton::callback(
        "❌ 取消",
        format!("sp:{}:-1", token),
    )]);
    InlineKeyboardMarkup::new(rows)
}

/// 单个订阅的管理面板按钮
pub fn subscription_panel(sub: &Subscription) -> InlineKeyboardMarkup {
    let mute_label = if sub.muted {
        "🔔 开启通知"
    } else {
        "🔇 静音"
    };
    let auto_download_label = match sub.auto_download {
        None => "📥 自动下载: 跟随全局",
        Some(true) => "📥 自动下载: 开",
        Some(false) => "📥 自动下载: 关",
    };
    let send_file_label = if sub.send_file {
        "📄 发文件: 开"
    } else {
        "📄 发文件: 关"
    };

    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback(mute_label, format!("mute:{}", sub.entry_id)),
            InlineKeyboardButton::callback(send_file_label, format!("sfl:{}", sub.entry_id)),
        ],
        vec![InlineKeyboardButton::callback(
            auto_download_label,
            format!("adl:{}", sub.entry_id),
        )],
        vec![
            InlineKeyboardButton::callback("❌ 退订", format!("uns:{}", sub.entry_id)),
            InlineKeyboardButton::callback("⬅️ 订阅列表", "nav:subs:0"),
        ],
    ])
}

/// 退订二次确认
pub fn unsub_confirm_keyboard(entry_id: i64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![vec![
        InlineKeyboardButton::callback("✅ 确认退订", format!("unsy:{}", entry_id)),
        InlineKeyboardButton::callback("↩️ 取消", format!("unsn:{}", entry_id)),
    ]])
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::{parse_callback, CallbackAction};

    #[test]
    fn parses_download_callback() {
        assert_eq!(
            parse_callback("dl:42"),
            Some(CallbackAction::DownloadFile(42))
        );
    }

    #[test]
    fn parses_select_entry_callback() {
        assert_eq!(
            parse_callback("sp:ab12cd34:2"),
            Some(CallbackAction::SelectEntry {
                token: "ab12cd34".to_string(),
                idx: 2
            })
        );
        assert_eq!(
            parse_callback("sp:ab12cd34:-1"),
            Some(CallbackAction::SelectEntry {
                token: "ab12cd34".to_string(),
                idx: -1
            })
        );
    }

    #[test]
    fn parses_panel_and_nav_callbacks() {
        assert_eq!(
            parse_callback("mute:7"),
            Some(CallbackAction::ToggleMute(7))
        );
        assert_eq!(
            parse_callback("adl:7"),
            Some(CallbackAction::CycleAutoDownload(7))
        );
        assert_eq!(
            parse_callback("sfl:7"),
            Some(CallbackAction::ToggleSendFile(7))
        );
        assert_eq!(parse_callback("uns:7"), Some(CallbackAction::UnsubAsk(7)));
        assert_eq!(
            parse_callback("unsy:7"),
            Some(CallbackAction::UnsubConfirm(7))
        );
        assert_eq!(
            parse_callback("unsn:7"),
            Some(CallbackAction::UnsubCancel(7))
        );
        assert_eq!(parse_callback("nav:home"), Some(CallbackAction::NavHome));
        assert_eq!(
            parse_callback("nav:subs:2"),
            Some(CallbackAction::NavSubsPage(2))
        );
        assert_eq!(
            parse_callback("nav:watch:9"),
            Some(CallbackAction::NavWatchDetail(9))
        );
        assert_eq!(
            parse_callback("wtrig:3"),
            Some(CallbackAction::WatchTrigger(3))
        );
        assert_eq!(
            parse_callback("wadd:abcd1234"),
            Some(CallbackAction::QuickWatchAdd("abcd1234".to_string()))
        );
    }

    #[test]
    fn rejects_unknown_callback() {
        assert_eq!(parse_callback("xx:1"), None);
        assert_eq!(parse_callback("dl:"), None);
        assert_eq!(parse_callback("dl"), None);
    }
}
