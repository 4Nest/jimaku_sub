# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

个人动漫字幕收集者与自建运维者（单用户管理员）。在桌面浏览器或移动端浏览器中日常维护日文字幕订阅源、管理 Netflix / Amazon Prime Video / ABEMA 流媒体追更任务（含单条追更独立检查周期）、排查抓取状态与手工更新平台 Cookie。

## Product Purpose

将 Jimaku.cc、GoIndex 放送字幕源以及 Netflix / Amazon Prime Video / ABEMA 流媒体日字自动抓取整合为一套自托管的字幕自动化中控系统，自动提取带 Ruby 括号注音的日文字幕直推 Telegram 频道，并通过 WebUI 与 Telegram RichMessage 双向管理。

## Positioning

零外部云依赖的单机双容器字幕自动化中控：把传统字幕站（Jimaku / GoIndex）与真实浏览器 Widevine 流媒体日字提取（Netflix / Amazon / ABEMA）统一到同一调度体系、支持单部番剧独立追更周期与按平台隔离的手动 Cookie 管理。

## Operating Context

- 部署于自建 Linux 服务器，通过 Axum 内嵌单文件 `web/index.html` 对外提供 WebUI（`INGEST_TOKEN` / `WEBUI_PASSWORD` 会话 Cookie 鉴权）。
- 配套 Telegram 私聊 Bot（Bot API 10.5 RichMessage + 内置彩色按钮）进行日常移动端快捷追更与查看，WebUI 承担精细配置、批量查看、周期调度、Cookie 粘贴上传与历史检索。
- 常见操作节奏：日常巡检推送量与 Worker 状态 → 粘贴链接新增番剧追更并设定检查周期 → 某平台 401 时粘贴新 Cookie 立即恢复 → 检索近期推送的字幕文件。

## Capabilities and Constraints

- 必须保持零构建依赖的单文件 `web/index.html`（由 Rust `include_str!("../web/index.html")` 编译内嵌），无需 Node 打包管线。
- 6 大核心模块：总览、流媒体追更（支持增删改、启停、单条独立检查周期、手动触发）、Jimaku 动态订阅（搜索、添加、关键词规则、静音/自动下载/发文件策略）、字幕订阅源（Jimaku/GoIndex 开关、GoIndex URL/密码与连通测试、全局轮询周期热更新）、Cookie 维护（拖拽上传/粘贴 Netscape 或 Header、按平台合并或全量替换、按平台清空）、推送记录（按来源筛选与关键词检索）。
- 严格遵循安全约束：管理界面不回显 Cookie 明文、不回显已保存的 GoIndex 密码。
- 桌面端与移动端均可完整操作，避免浏览器原生 `prompt()` / `confirm()` 弹窗。

## Product Principles

- 状态一目了然：5 大来源、Worker 启停/暂停态与每条追更的独立检查周期在第一眼清晰可辨。
- 原地高频操作：编辑追更周期、开关订阅策略、触发单条抓取无需跳页或面对生硬的系统弹窗。
- 平台身份可辨：Netflix、Amazon Prime、ABEMA、Jimaku、GoIndex 各自具备克制且一致的语义识别色与排版层级。
- 冷静专业、拒绝廉价模板感：具备放映室/字幕工坊般的克制排版、明确视觉层次与呼吸感。
