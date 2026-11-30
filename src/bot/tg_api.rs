//! Telegram Bot API 10.5 RichMessage 原生客户端：
//! - `sendRichMessage`（`rich_message: { html }`）：原生支持 `<h3>`、`<table>`、`<details><summary>`、
//!   `<hr/>`、`<blockquote>`、`<tg-button-row>`、`<tg-button>`（消息气泡内置彩色胶囊按钮 & copy_text）
//! - `editMessageText`（`rich_message: { html }`）：原地无闪烁刷新整张 RichMessage 与内置按钮
//! - `setMessageReaction`：给用户消息点原生 Emoji 表态

use anyhow::{Context, Result};
use serde::Serialize;
use teloxide::types::{ChatId, MessageId};
use tracing::debug;

use crate::bot::text::{html_attr_escape, html_escape};

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtnStyle {
    Default,
    Primary,
    Success,
    Danger,
    Link,
}

impl BtnStyle {
    fn attr(self) -> &'static str {
        match self {
            Self::Default => "",
            Self::Primary => " style=\"primary\"",
            Self::Success => " style=\"success\"",
            Self::Danger => " style=\"danger\"",
            Self::Link => " style=\"link\"",
        }
    }
}

/// 生成 `<tg-button type="callback_data" ...>`
pub fn tg_btn_cb(label: &str, data: &str, style: BtnStyle) -> String {
    format!(
        "<tg-button type=\"callback_data\"{} data=\"{}\">{}</tg-button>",
        style.attr(),
        html_attr_escape(data),
        html_escape(label)
    )
}

/// 生成 `<tg-button type="url" ...>`
pub fn tg_btn_url(label: &str, url: &str, style: BtnStyle) -> String {
    let st = if style == BtnStyle::Link {
        BtnStyle::Default
    } else {
        style
    };
    format!(
        "<tg-button type=\"url\"{} url=\"{}\">{}</tg-button>",
        st.attr(),
        html_attr_escape(url),
        html_escape(label)
    )
}

/// 生成 `<tg-button type="copy_text" ...>`（一键复制到剪贴板，1-256 字符）
pub fn tg_btn_copy(label: &str, copy_value: &str, style: BtnStyle) -> String {
    let st = if style == BtnStyle::Link {
        BtnStyle::Default
    } else {
        style
    };
    let clipped: String = copy_value.chars().take(256).collect();
    format!(
        "<tg-button type=\"copy_text\"{} text=\"{}\">{}</tg-button>",
        st.attr(),
        html_attr_escape(&clipped),
        html_escape(label)
    )
}

/// 生成 `<tg-button type="disabled" ...>`
pub fn tg_btn_disabled(label: &str) -> String {
    format!(
        "<tg-button type=\"disabled\">{}</tg-button>",
        html_escape(label)
    )
}

/// 生成内置胶囊按钮行 `<tg-button-row align="center">...</tg-button-row>`
pub fn tg_btn_row(buttons: &[String]) -> String {
    if buttons.is_empty() {
        return String::new();
    }
    format!(
        "<tg-button-row align=\"center\">{}</tg-button-row>",
        buttons.join("")
    )
}

#[derive(Debug, Serialize)]
struct InputRichMessage<'a> {
    html: &'a str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    skip_entity_detection: bool,
}

#[derive(Debug, Serialize)]
struct ReplyParams {
    message_id: i32,
    allow_sending_without_reply: bool,
}

#[derive(Debug, Serialize)]
struct SendRichMessageReq<'a> {
    chat_id: i64,
    rich_message: InputRichMessage<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_parameters: Option<ReplyParams>,
}

#[derive(Debug, Serialize)]
struct EditRichMessageReq<'a> {
    chat_id: i64,
    message_id: i32,
    rich_message: InputRichMessage<'a>,
}

#[derive(Debug, Serialize)]
struct ReactionEmoji<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    emoji: &'a str,
}

#[derive(Debug, Serialize)]
struct SetReactionReq<'a> {
    chat_id: i64,
    message_id: i32,
    reaction: [ReactionEmoji<'a>; 1],
    is_big: bool,
}

#[derive(Clone)]
pub struct TgRichApi {
    client: reqwest::Client,
    base_url: String,
}

impl TgRichApi {
    pub fn new(bot_token: &str) -> Self {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client,
            base_url: format!("https://api.telegram.org/bot{}", bot_token.trim()),
        }
    }

    /// 发送 Bot API 10.5 RichMessage（含内置表格、手风琴与 `<tg-button-row>` 彩色胶囊按钮）
    pub async fn send_rich(
        &self,
        chat_id: ChatId,
        rich_html: &str,
        reply_to: Option<MessageId>,
    ) -> Result<MessageId> {
        let payload = SendRichMessageReq {
            chat_id: chat_id.0,
            rich_message: InputRichMessage {
                html: rich_html,
                skip_entity_detection: false,
            },
            reply_parameters: reply_to.map(|mid| ReplyParams {
                message_id: mid.0,
                allow_sending_without_reply: true,
            }),
        };
        let resp: serde_json::Value = self.post_json("sendRichMessage", &payload).await?;
        let mid = resp
            .pointer("/result/message_id")
            .and_then(|v| v.as_i64())
            .unwrap_or(0) as i32;
        Ok(MessageId(mid))
    }

    /// 原地编辑 RichMessage（`editMessageText` + `rich_message` 字段）
    pub async fn edit_rich(
        &self,
        chat_id: ChatId,
        message_id: MessageId,
        rich_html: &str,
    ) -> Result<()> {
        let payload = EditRichMessageReq {
            chat_id: chat_id.0,
            message_id: message_id.0,
            rich_message: InputRichMessage {
                html: rich_html,
                skip_entity_detection: false,
            },
        };
        match self
            .post_json::<_, serde_json::Value>("editMessageText", &payload)
            .await
        {
            Ok(_) => Ok(()),
            Err(e) if e.to_string().contains("message is not modified") => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// 给用户消息点一个原生 Emoji Reaction（失败静默降级，不阻断主流程）
    pub async fn react(&self, chat_id: ChatId, message_id: MessageId, emoji: &str) {
        let payload = SetReactionReq {
            chat_id: chat_id.0,
            message_id: message_id.0,
            reaction: [ReactionEmoji {
                kind: "emoji",
                emoji,
            }],
            is_big: false,
        };
        if let Err(e) = self
            .post_json::<_, serde_json::Value>("setMessageReaction", &payload)
            .await
        {
            debug!("setMessageReaction({}) skipped: {}", emoji, e);
        }
    }

    async fn post_json<T: Serialize, R: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        body: &T,
    ) -> Result<R> {
        let url = format!("{}/{}", self.base_url, method);
        let resp = self
            .client
            .post(&url)
            .json(body)
            .send()
            .await
            .with_context(|| format!("Telegram API {} network error", method))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let val: serde_json::Value = serde_json::from_str(&text)
            .with_context(|| format!("Telegram API {} invalid JSON (HTTP {})", method, status))?;
        if !status.is_success() || val.get("ok").and_then(|v| v.as_bool()) != Some(true) {
            let desc = val
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or(&text);
            anyhow::bail!("Telegram API {} error (HTTP {}): {}", method, status, desc);
        }
        serde_json::from_value(val).with_context(|| format!("Telegram API {} decode error", method))
    }
}

#[cfg(test)]
mod tests {
    use super::{tg_btn_cb, tg_btn_copy, tg_btn_disabled, tg_btn_row, tg_btn_url, BtnStyle};

    #[test]
    fn renders_bot_api_10_5_rich_buttons_and_rows() {
        let row = tg_btn_row(&[
            tg_btn_cb("立即检查", "nav:check", BtnStyle::Primary),
            tg_btn_url("WebUI", "http://192.9.246.141:8088/", BtnStyle::Success),
            tg_btn_copy("复制密码", "sec&ret", BtnStyle::Default),
            tg_btn_cb("删除", "wdely:1", BtnStyle::Danger),
            tg_btn_disabled("1/3"),
        ]);
        assert!(row.starts_with("<tg-button-row align=\"center\">"));
        assert!(row.contains(
            "<tg-button type=\"callback_data\" style=\"primary\" data=\"nav:check\">立即检查</tg-button>"
        ));
        assert!(row.contains(
            "<tg-button type=\"url\" style=\"success\" url=\"http://192.9.246.141:8088/\">WebUI</tg-button>"
        ));
        assert!(
            row.contains("<tg-button type=\"copy_text\" text=\"sec&amp;ret\">复制密码</tg-button>")
        );
        assert!(row.contains(
            "<tg-button type=\"callback_data\" style=\"danger\" data=\"wdely:1\">删除</tg-button>"
        ));
        assert!(row.contains("<tg-button type=\"disabled\">1/3</tg-button>"));
    }
}
