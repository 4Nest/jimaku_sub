//! Telegram Bot API 9.4+ 轻量客户端：
//! 补齐 teloxide 0.13 尚未收录的官方原生特性：
//! - InlineKeyboardButton.style ("primary" 蓝 / "success" 绿 / "danger" 红)
//! - InlineKeyboardButton.copy_text (Bot API 7.11 一键复制到剪贴板)
//! - setMessageReaction (Bot API 7.0 原生 Emoji 表态)
//! - reply_parameters (Bot API 7.0 上下文引用回复)
//! - HTML 富文本（<blockquote> / <blockquote expandable> / <tg-spoiler>）

use anyhow::{Context, Result};
use serde::Serialize;
use teloxide::types::{ChatId, MessageId};
use tracing::debug;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ButtonStyle {
    Primary,
    Success,
    Danger,
}

#[derive(Debug, Clone, Serialize)]
pub struct CopyTextButton {
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RichButton {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<ButtonStyle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub callback_data: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy_text: Option<CopyTextButton>,
}

impl RichButton {
    pub fn callback(text: impl Into<String>, data: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: None,
            callback_data: Some(data.into()),
            url: None,
            copy_text: None,
        }
    }

    pub fn url(text: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: None,
            callback_data: None,
            url: Some(url.into()),
            copy_text: None,
        }
    }

    /// Bot API 7.11 原生一键复制按钮（限制 1~256 字符）
    pub fn copy_text(text: impl Into<String>, copy_value: impl Into<String>) -> Self {
        let mut v = copy_value.into();
        if v.chars().count() > 256 {
            v = v.chars().take(256).collect();
        }
        Self {
            text: text.into(),
            style: None,
            callback_data: None,
            url: None,
            copy_text: Some(CopyTextButton { text: v }),
        }
    }

    pub fn primary(mut self) -> Self {
        self.style = Some(ButtonStyle::Primary);
        self
    }

    pub fn success(mut self) -> Self {
        self.style = Some(ButtonStyle::Success);
        self
    }

    pub fn danger(mut self) -> Self {
        self.style = Some(ButtonStyle::Danger);
        self
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RichKeyboard {
    pub inline_keyboard: Vec<Vec<RichButton>>,
}

impl RichKeyboard {
    pub fn new(rows: Vec<Vec<RichButton>>) -> Self {
        Self {
            inline_keyboard: rows,
        }
    }

    pub fn empty() -> Self {
        Self {
            inline_keyboard: Vec::new(),
        }
    }
}

#[derive(Debug, Serialize)]
struct LinkPreviewDisabled {
    is_disabled: bool,
}

#[derive(Debug, Serialize)]
struct ReplyParams {
    message_id: i32,
    allow_sending_without_reply: bool,
}

#[derive(Debug, Serialize)]
struct SendMessageReq<'a> {
    chat_id: i64,
    text: &'a str,
    parse_mode: &'static str,
    link_preview_options: LinkPreviewDisabled,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_parameters: Option<ReplyParams>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_markup: Option<&'a RichKeyboard>,
}

#[derive(Debug, Serialize)]
struct EditMessageTextReq<'a> {
    chat_id: i64,
    message_id: i32,
    text: &'a str,
    parse_mode: &'static str,
    link_preview_options: LinkPreviewDisabled,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_markup: Option<&'a RichKeyboard>,
}

#[derive(Debug, Serialize)]
struct EditMessageMarkupReq<'a> {
    chat_id: i64,
    message_id: i32,
    reply_markup: &'a RichKeyboard,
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

    pub async fn send_html(
        &self,
        chat_id: ChatId,
        html: &str,
        keyboard: Option<&RichKeyboard>,
        reply_to: Option<MessageId>,
    ) -> Result<MessageId> {
        let payload = SendMessageReq {
            chat_id: chat_id.0,
            text: html,
            parse_mode: "HTML",
            link_preview_options: LinkPreviewDisabled { is_disabled: true },
            reply_parameters: reply_to.map(|mid| ReplyParams {
                message_id: mid.0,
                allow_sending_without_reply: true,
            }),
            reply_markup: keyboard,
        };
        let resp: serde_json::Value = self.post_json("sendMessage", &payload).await?;
        let mid = resp
            .pointer("/result/message_id")
            .and_then(|v| v.as_i64())
            .unwrap_or(0) as i32;
        Ok(MessageId(mid))
    }

    pub async fn edit_html(
        &self,
        chat_id: ChatId,
        message_id: MessageId,
        html: &str,
        keyboard: Option<&RichKeyboard>,
    ) -> Result<()> {
        let payload = EditMessageTextReq {
            chat_id: chat_id.0,
            message_id: message_id.0,
            text: html,
            parse_mode: "HTML",
            link_preview_options: LinkPreviewDisabled { is_disabled: true },
            reply_markup: keyboard,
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

    pub async fn edit_markup(
        &self,
        chat_id: ChatId,
        message_id: MessageId,
        keyboard: &RichKeyboard,
    ) -> Result<()> {
        let payload = EditMessageMarkupReq {
            chat_id: chat_id.0,
            message_id: message_id.0,
            reply_markup: keyboard,
        };
        match self
            .post_json::<_, serde_json::Value>("editMessageReplyMarkup", &payload)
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
    use super::{ButtonStyle, RichButton, RichKeyboard};

    #[test]
    fn serializes_bot_api_9_4_button_style_and_copy_text() {
        let kb = RichKeyboard::new(vec![
            vec![
                RichButton::callback("立即抓取", "wtrig:1").primary(),
                RichButton::callback("确认删除", "wdely:1").danger(),
            ],
            vec![
                RichButton::callback("加入追更", "wadd:abc").success(),
                RichButton::copy_text("复制 ID", "83137344"),
            ],
        ]);
        let json = serde_json::to_value(&kb).unwrap();
        let row0 = json["inline_keyboard"][0].as_array().unwrap();
        assert_eq!(row0[0]["style"], "primary");
        assert_eq!(row0[0]["callback_data"], "wtrig:1");
        assert_eq!(row0[1]["style"], "danger");
        assert!(row0[1].get("copy_text").is_none());

        let row1 = json["inline_keyboard"][1].as_array().unwrap();
        assert_eq!(row1[0]["style"], "success");
        assert_eq!(row1[1]["copy_text"]["text"], "83137344");
        assert!(row1[1].get("style").is_none());
        assert!(row1[1].get("callback_data").is_none());
        assert_eq!(ButtonStyle::Primary, ButtonStyle::Primary);
    }
}
