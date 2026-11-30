//! Bot API 10.5 RichMessage 内置按钮行（`<tg-button-row>`）与 callback_data 编解码
//!
//! callback_data 严格遵守 64 字节上限：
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
//! - `nav:sources`             字幕订阅源与 Cookie 速览页
//! - `nav:help`                命令速查页
//! - `nav:subs:<page>`         Jimaku 订阅分页列表
//! - `nav:sub:<entry_id>`      单个 Jimaku 订阅详情面板
//! - `nav:watches:<page>`      流媒体追更分页列表
//! - `nav:watch:<id>`          单个流媒体追更详情面板
//! - `stog:jimaku|goindex`     原地切换字幕订阅源开关
//! - `wtog:<id>`               切换流媒体追更启停
//! - `wtrig:<id>`              立即抓取指定流媒体追更
//! - `wint:<id>`               循环切换单条流媒体追更检查周期
//! - `wdel:<id>`               请求删除追更（二次确认）
//! - `wdely:<id>`              确认删除追更
//! - `wadd:<token>`            快捷链接识别卡片：一键加入追更
//! - `wcan:<token>`            快捷链接识别卡片：忽略

use crate::bot::tg_api::{
    tg_btn_cb, tg_btn_copy, tg_btn_disabled, tg_btn_row, tg_btn_url, BtnStyle,
};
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
    NavSources,
    NavHelp,
    NavSubsPage(usize),
    NavSubDetail(i64),
    NavWatchesPage(usize),
    NavWatchDetail(i64),
    ToggleSource(String),
    WatchToggle(i64),
    WatchTrigger(i64),
    WatchCycleInterval(i64),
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
            "sources" => Some(CallbackAction::NavSources),
            "help" => Some(CallbackAction::NavHelp),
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
        "stog" if matches!(arg, "jimaku" | "goindex") => {
            Some(CallbackAction::ToggleSource(arg.to_string()))
        }
        "wtog" => arg.parse().ok().map(CallbackAction::WatchToggle),
        "wtrig" => arg.parse().ok().map(CallbackAction::WatchTrigger),
        "wint" => arg.parse().ok().map(CallbackAction::WatchCycleInterval),
        "wdel" => arg.parse().ok().map(CallbackAction::WatchDeleteAsk),
        "wdely" => arg.parse().ok().map(CallbackAction::WatchDeleteConfirm),
        "wadd" if !arg.is_empty() => Some(CallbackAction::QuickWatchAdd(arg.to_string())),
        "wcan" if !arg.is_empty() => Some(CallbackAction::QuickWatchCancel(arg.to_string())),
        _ => None,
    }
}

/// 格式化周期为紧凑人类可读文本（如 5m / 20m / 1h / 24h）
pub fn format_interval_short(sec: i64) -> String {
    if sec % 86400 == 0 {
        format!("{}d", sec / 86400)
    } else if sec % 3600 == 0 {
        format!("{}h", sec / 3600)
    } else if sec % 60 == 0 {
        format!("{}m", sec / 60)
    } else {
        format!("{}s", sec)
    }
}

/// 格式化周期为中文可读文本（如 10 分钟 / 1 小时）
pub fn format_interval_cn(sec: i64) -> String {
    if sec % 86400 == 0 {
        format!("{} 天", sec / 86400)
    } else if sec % 3600 == 0 {
        format!("{} 小时", sec / 3600)
    } else if sec % 60 == 0 {
        format!("{} 分钟", sec / 60)
    } else {
        format!("{} 秒", sec)
    }
}

/// 主控台内置彩色胶囊按钮区（严格 2 列对齐，克制配色）
pub fn home_buttons_html(webui_url: Option<&str>, webui_pwd: &str) -> String {
    let mut rows = vec![
        tg_btn_row(&[
            tg_btn_cb("立即检查", "nav:check", BtnStyle::Primary),
            tg_btn_cb("服务状态", "nav:status", BtnStyle::Default),
        ]),
        tg_btn_row(&[
            tg_btn_cb("流媒体追更", "nav:watches:0", BtnStyle::Default),
            tg_btn_cb("Jimaku 订阅", "nav:subs:0", BtnStyle::Default),
        ]),
        tg_btn_row(&[
            tg_btn_cb("订阅源与 Cookie", "nav:sources", BtnStyle::Default),
            tg_btn_cb("命令速查", "nav:help", BtnStyle::Default),
        ]),
    ];

    let mut web_row = Vec::new();
    if let Some(url) = webui_url.map(str::trim).filter(|s| !s.is_empty()) {
        web_row.push(tg_btn_url("管理后台 WebUI", url, BtnStyle::Success));
    }
    if !webui_pwd.trim().is_empty() {
        web_row.push(tg_btn_copy("复制密码", webui_pwd.trim(), BtnStyle::Default));
    }
    if !web_row.is_empty() {
        rows.push(tg_btn_row(&web_row));
    }
    rows.join("\n")
}

/// 服务状态页内置按钮区
pub fn status_buttons_html(webui_url: Option<&str>) -> String {
    let r1 = tg_btn_row(&[
        tg_btn_cb("立即检查", "nav:check", BtnStyle::Primary),
        tg_btn_cb("刷新状态", "nav:status", BtnStyle::Default),
    ]);
    let mut r2 = vec![tg_btn_cb("订阅源", "nav:sources", BtnStyle::Default)];
    if let Some(url) = webui_url.map(str::trim).filter(|s| !s.is_empty()) {
        r2.push(tg_btn_url("管理后台", url, BtnStyle::Default));
    }
    r2.push(tg_btn_cb("主控台", "nav:home", BtnStyle::Default));
    format!("{}\n{}", r1, tg_btn_row(&r2))
}

/// 字幕订阅源与 Cookie 速览页内置按钮区
pub fn sources_buttons_html(
    jimaku_enabled: bool,
    goindex_enabled: bool,
    webui_url: Option<&str>,
) -> String {
    let jm_btn = tg_btn_cb(
        if jimaku_enabled {
            "Jimaku · 开启"
        } else {
            "Jimaku · 关闭"
        },
        "stog:jimaku",
        if jimaku_enabled {
            BtnStyle::Success
        } else {
            BtnStyle::Default
        },
    );
    let gi_btn = tg_btn_cb(
        if goindex_enabled {
            "GoIndex · 开启"
        } else {
            "GoIndex · 关闭"
        },
        "stog:goindex",
        if goindex_enabled {
            BtnStyle::Success
        } else {
            BtnStyle::Default
        },
    );
    let mut row2 = Vec::new();
    if let Some(url) = webui_url.map(str::trim).filter(|s| !s.is_empty()) {
        row2.push(tg_btn_url("维护 Cookie", url, BtnStyle::Primary));
    }
    row2.push(tg_btn_cb("刷新", "nav:sources", BtnStyle::Default));
    row2.push(tg_btn_cb("主控台", "nav:home", BtnStyle::Default));
    format!("{}\n{}", tg_btn_row(&[jm_btn, gi_btn]), tg_btn_row(&row2))
}

/// /webui 内置按钮区
pub fn webui_buttons_html(webui_url: Option<&str>, webui_pwd: &str) -> String {
    let mut row1 = Vec::new();
    if let Some(url) = webui_url.map(str::trim).filter(|s| !s.is_empty()) {
        row1.push(tg_btn_url("打开后台", url, BtnStyle::Primary));
    }
    if !webui_pwd.trim().is_empty() {
        row1.push(tg_btn_copy("复制密码", webui_pwd.trim(), BtnStyle::Success));
    }
    let mut row2 = Vec::new();
    if let Some(url) = webui_url.map(str::trim).filter(|s| !s.is_empty()) {
        row2.push(tg_btn_copy("复制地址", url, BtnStyle::Default));
    }
    row2.push(tg_btn_cb("返回主控台", "nav:home", BtnStyle::Default));
    if row1.is_empty() {
        tg_btn_row(&row2)
    } else {
        format!("{}\n{}", tg_btn_row(&row1), tg_btn_row(&row2))
    }
}

/// /help 内置按钮区
pub fn help_buttons_html(webui_url: Option<&str>) -> String {
    let mut r1 = vec![
        tg_btn_cb("流媒体追更", "nav:watches:0", BtnStyle::Primary),
        tg_btn_cb("Jimaku 订阅", "nav:subs:0", BtnStyle::Default),
    ];
    let mut r2 = Vec::new();
    if let Some(url) = webui_url.map(str::trim).filter(|s| !s.is_empty()) {
        r2.push(tg_btn_url("管理后台", url, BtnStyle::Success));
    }
    r2.push(tg_btn_cb("返回主控台", "nav:home", BtnStyle::Default));
    if r1.len() > 2 {
        r1.truncate(2);
    }
    format!("{}\n{}", tg_btn_row(&r1), tg_btn_row(&r2))
}

/// 分页底部导航行（上一页 / 当前页 disabled / 下一页 + 刷新 / 主控台）
pub fn pager_buttons_html(prefix: &str, page: usize, total_items: usize) -> String {
    let total_pages = total_items.div_ceil(PAGE_SIZE).max(1);
    let page = page.min(total_pages - 1);
    let mut rows = Vec::new();
    if total_pages > 1 {
        let mut nav = Vec::new();
        if page > 0 {
            nav.push(tg_btn_cb(
                "上一页",
                &format!("nav:{}:{}", prefix, page - 1),
                BtnStyle::Default,
            ));
        }
        nav.push(tg_btn_disabled(&format!("{} / {}", page + 1, total_pages)));
        if page + 1 < total_pages {
            nav.push(tg_btn_cb(
                "下一页",
                &format!("nav:{}:{}", prefix, page + 1),
                BtnStyle::Primary,
            ));
        }
        rows.push(tg_btn_row(&nav));
    }
    rows.push(tg_btn_row(&[
        tg_btn_cb(
            "刷新列表",
            &format!("nav:{}:{}", prefix, page),
            BtnStyle::Default,
        ),
        tg_btn_cb("返回主控台", "nav:home", BtnStyle::Default),
    ]));
    rows.join("\n")
}

/// 单条流媒体追更详情页内置按钮区（含单条独立检查周期快捷切换）
pub fn watch_detail_buttons_html(watch: &StreamingWatch, confirm_delete: bool) -> String {
    if confirm_delete {
        return tg_btn_row(&[
            tg_btn_cb("确认删除", &format!("wdely:{}", watch.id), BtnStyle::Danger),
            tg_btn_cb(
                "取消",
                &format!("nav:watch:{}", watch.id),
                BtnStyle::Default,
            ),
        ]);
    }
    let interval_label = match watch.check_interval_seconds {
        Some(sec) => format!("周期 · {}", format_interval_short(sec)),
        None => "周期 · 跟随全局".to_string(),
    };
    let toggle = if watch.enabled {
        tg_btn_cb("暂停追更", &format!("wtog:{}", watch.id), BtnStyle::Default)
    } else {
        tg_btn_cb("恢复追更", &format!("wtog:{}", watch.id), BtnStyle::Success)
    };
    let row1 = tg_btn_row(&[
        tg_btn_cb(
            "立即抓取",
            &format!("wtrig:{}", watch.id),
            BtnStyle::Primary,
        ),
        tg_btn_cb(
            &interval_label,
            &format!("wint:{}", watch.id),
            BtnStyle::Default,
        ),
    ]);
    let row2 = tg_btn_row(&[
        toggle,
        tg_btn_url("原站页面", &watch.source_url, BtnStyle::Default),
    ]);
    let row3 = tg_btn_row(&[
        tg_btn_cb("删除追更", &format!("wdel:{}", watch.id), BtnStyle::Danger),
        tg_btn_cb("返回列表", "nav:watches:0", BtnStyle::Default),
    ]);
    format!("{}\n{}\n{}", row1, row2, row3)
}

/// 单个 Jimaku 订阅详情页内置按钮区
pub fn subscription_buttons_html(sub: &Subscription, confirm_unsub: bool) -> String {
    if confirm_unsub {
        return tg_btn_row(&[
            tg_btn_cb(
                "确认退订",
                &format!("unsy:{}", sub.entry_id),
                BtnStyle::Danger,
            ),
            tg_btn_cb("取消", &format!("unsn:{}", sub.entry_id), BtnStyle::Default),
        ]);
    }
    let mute_btn = if sub.muted {
        tg_btn_cb(
            "开启通知",
            &format!("mute:{}", sub.entry_id),
            BtnStyle::Success,
        )
    } else {
        tg_btn_cb("静音", &format!("mute:{}", sub.entry_id), BtnStyle::Default)
    };
    let adl_label = match sub.auto_download {
        None => "下载 · 全局",
        Some(true) => "下载 · 开启",
        Some(false) => "下载 · 关闭",
    };
    let sfl_btn = tg_btn_cb(
        if sub.send_file {
            "发文件 · 开"
        } else {
            "发文件 · 关"
        },
        &format!("sfl:{}", sub.entry_id),
        if sub.send_file {
            BtnStyle::Success
        } else {
            BtnStyle::Default
        },
    );
    let row1 = tg_btn_row(&[
        mute_btn,
        sfl_btn,
        tg_btn_cb(
            adl_label,
            &format!("adl:{}", sub.entry_id),
            BtnStyle::Default,
        ),
    ]);
    let row2 = tg_btn_row(&[
        tg_btn_cb("退订", &format!("uns:{}", sub.entry_id), BtnStyle::Danger),
        tg_btn_cb("返回列表", "nav:subs:0", BtnStyle::Default),
    ]);
    format!("{}\n{}", row1, row2)
}

/// 私聊直发链接的一键追更内置按钮行
pub fn quick_watch_buttons_html(token: &str, source_url: &str) -> String {
    tg_btn_row(&[
        tg_btn_cb("加入追更", &format!("wadd:{}", token), BtnStyle::Success),
        tg_btn_url("原站页面", source_url, BtnStyle::Default),
        tg_btn_cb("忽略", &format!("wcan:{}", token), BtnStyle::Danger),
    ])
}

/// /sub 多结果候选列表内置按钮
pub fn entry_selection_buttons_html(token: &str, entries: &[Entry]) -> String {
    let mut rows: Vec<String> = entries
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            let title = entry.english_name.as_deref().unwrap_or(&entry.name);
            let label = truncate(&format!("{} ({})", title, entry.id), 44);
            tg_btn_row(&[tg_btn_cb(
                &label,
                &format!("sp:{}:{}", token, idx),
                BtnStyle::Default,
            )])
        })
        .collect();
    rows.push(tg_btn_row(&[tg_btn_cb(
        "取消",
        &format!("sp:{}:-1", token),
        BtnStyle::Danger,
    )]));
    rows.join("\n")
}

/// 私聊新字幕通知内置按钮行
pub fn download_buttons_html(
    file_id: i64,
    file_name: &str,
    direct_url: Option<&str>,
    site_url: Option<&str>,
) -> String {
    let row1 = tg_btn_row(&[
        tg_btn_cb(
            "发送字幕文件",
            &format!("dl:{}", file_id),
            BtnStyle::Primary,
        ),
        tg_btn_copy("复制文件名", file_name, BtnStyle::Default),
    ]);
    let mut row2 = Vec::new();
    if let Some(u) = direct_url.filter(|s| !s.is_empty()) {
        row2.push(tg_btn_url("直链下载", u, BtnStyle::Success));
    }
    if let Some(u) = site_url.filter(|s| !s.is_empty()) {
        row2.push(tg_btn_url("来源页面", u, BtnStyle::Default));
    }
    if row2.is_empty() {
        row1
    } else {
        format!("{}\n{}", row1, tg_btn_row(&row2))
    }
}

pub fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::{format_interval_short, parse_callback, CallbackAction};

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
            parse_callback("nav:sources"),
            Some(CallbackAction::NavSources)
        );
        assert_eq!(parse_callback("nav:help"), Some(CallbackAction::NavHelp));
        assert_eq!(
            parse_callback("stog:goindex"),
            Some(CallbackAction::ToggleSource("goindex".to_string()))
        );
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
            parse_callback("wint:3"),
            Some(CallbackAction::WatchCycleInterval(3))
        );
        assert_eq!(
            parse_callback("wadd:abcd1234"),
            Some(CallbackAction::QuickWatchAdd("abcd1234".to_string()))
        );
        assert_eq!(format_interval_short(600), "10m");
        assert_eq!(format_interval_short(3600), "1h");
        assert_eq!(format_interval_short(86400), "1d");
    }

    #[test]
    fn rejects_unknown_callback() {
        assert_eq!(parse_callback("xx:1"), None);
        assert_eq!(parse_callback("dl:"), None);
        assert_eq!(parse_callback("dl"), None);
        assert_eq!(parse_callback("stog:unknown"), None);
    }
}
