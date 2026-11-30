# Design System — Jimaku 字幕中控台

- **Visual World**: Broadcast Studio Slate Console（广播工程台 · 冰川冷灰与深海墨蓝侧栏）
- **Mode**: Operate (`code-led`, `seed:cb3e940289f2dc73`)
- **Theme Support**: Light 默认（清冽工程白 + 深海墨蓝固定侧栏），一键切换 Dark 暗室模式（`html[data-theme="dark"]`）

## Palette Tokens

| Token | Light（工程台） | Dark（暗室） | 语义职责 |
|---|---|---|---|
| `--rail-bg` | `#0F1B2D` | `#0A101A` | 固定深海墨蓝导航侧栏 |
| `--bg` | `#EEF2F6` | `#11161F` | 主工作区冷灰蓝画布 |
| `--surface` | `#FFFFFF` | `#18202C` | 面板、表格与弹窗表面 |
| `--surface-2` | `#E7EDF4` | `#202A38` | 表头、次级徽章与交互悬停底 |
| `--border` | `#D4DEE9` | `#2A3648` | 1px 清晰边界（卡片无叠加漫反射阴影） |
| `--ink` / `--ink-3` | `#111926` / `#556477` | `#EEF3F8` / `#8C9DB3` | WCAG AA+ 高对比文字层次 |
| `--accent` | `#1B4F82` | `#63A4E3` | 主操作按钮与焦点态 |
| `--stamp` | `#C73B2F` | `#E55C50` | 日系朱印品牌徽章与导航活跃指示条 |

## Typography

- **UI / Display**: `IBM Plex Sans`, `PingFang SC`, `Noto Sans SC`, system sans
- **Data / Code**: `IBM Plex Mono`, `ui-monospace`（数字强制 `tabular-nums`，所有功能性文本 ≥ 11px）

## Signature Move

1. **5 源通道占比节拍带（Broadcast Cadence Strip）**：总览页顶部通过堆叠占比条 + 5 枚顶部带品牌色细线的通道指标卡，直观呈现 Jimaku / GoIndex / Netflix / Amazon / ABEMA 实时吞吐占比与 Worker 下次唤醒时间。
2. **单条追更周期胶囊 + 原生 `<dialog>` 编辑器**：追更列表每行直接暴露周期胶囊（独立周期靛蓝高亮，跟随全局柔和灰底），点击即可打开原生 `<dialog>` 弹窗修改番名、AniList ID 与单条检查周期，全站零 `window.prompt()` / `window.confirm()`。
