// TVer 零依赖解析工具（供 tver.mjs 与无 node_modules 单测共用）

export function extractTverId(input) {
  const s = String(input || '').trim();
  const m = s.match(/tver\.jp\/(series|episodes)\/([a-z0-9]+)/i);
  if (m) return { kind: m[1].toLowerCase(), id: m[2] };
  if (/^ep[a-z0-9]{6,}$/i.test(s)) return { kind: 'episodes', id: s };
  if (/^sr[a-z0-9]{6,}$/i.test(s)) return { kind: 'series', id: s };
  return null;
}

/**
 * 从 TVer 分集标题中提取标准化集号标签（如 第8話 / 8話 / #08 / R172 -> E08 / R172）
 */
export function deriveTverEpisodeTag(episodeTitle = '', episodeId = '') {
  const t = String(episodeTitle || '').trim();
  const mStd = t.match(/(?:第\s*|#|EP\s*)(\d{1,4})\s*(?:話|回|話目)?/i) || t.match(/^(\d{1,3})\s*話/);
  if (mStd) {
    const num = mStd[1];
    return `E${num.length < 2 ? num.padStart(2, '0') : num}`;
  }
  const mRemaster = t.match(/\b(R\d{1,4})\b/i);
  if (mRemaster) return mRemaster[1].toUpperCase();
  return episodeId || 'EP';
}

export function pickStreaksApiKey(streaksInfo, projectId) {
  if (!streaksInfo || !projectId) return null;
  const cfg = streaksInfo[projectId];
  if (!cfg) return null;
  if (typeof cfg.api_key === 'string') return cfg.api_key;
  if (cfg.api_key && typeof cfg.api_key === 'object') {
    return cfg.api_key.key01 || cfg.api_key.key02 || Object.values(cfg.api_key).find((v) => typeof v === 'string') || null;
  }
  return null;
}

/**
 * 递归提取 TVer API 响应中所有带字幕标记（isSubtitle === true）的动画分集对象
 */
export function collectTverSubtitleEpisodes(apiJson) {
  const map = new Map();
  const walk = (node) => {
    if (!node || typeof node !== 'object') return;
    if (Array.isArray(node)) {
      for (const x of node) walk(x);
      return;
    }
    if (typeof node.id === 'string' && node.id.startsWith('ep') && node.isSubtitle === true) {
      if (!map.has(node.id)) {
        map.set(node.id, {
          episodeId: node.id,
          seriesId: String(node.seriesID || ''),
          seriesTitle: String(node.seriesTitle || '').trim(),
          episodeTitle: String(node.title || '').trim(),
          broadcastDateLabel: String(node.broadcastDateLabel || '').trim(),
        });
      }
    }
    for (const v of Object.values(node)) walk(v);
  };
  walk(apiJson);
  return Array.from(map.values());
}
