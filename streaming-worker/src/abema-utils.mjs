// ABEMA 零依赖解析工具（供 abema.mjs 与无 node_modules 单测共用）

export function extractAbemaEpisodeId(link) {
  const s = String(link || '').trim();
  const m = s.match(/\/video\/episode\/([^/?#]+)/);
  if (m) return m[1];
  if (/^[a-zA-Z0-9-]+_s\d+_p\d+$/u.test(s)) return s;
  return null;
}

export function deriveAbemaSE(episodeId) {
  const id = String(episodeId || '');
  const se = id
    .replace(/^.*?_s/u, 's')
    .replace(/s(\d+)_p(\d+)/u, 'S0$1E0$2')
    .replace(/([SE])0(\d{2,})/gu, '$1$2');
  return /^S\d+E\d+$/.test(se) ? se : 'S00E00';
}

export function buildAbemaManifestUrl(episodeId) {
  return `https://vod-abematv.akamaized.net/program/${encodeURIComponent(episodeId)}/manifest.mpd`;
}

export function buildAbemaVttUrl(subPath) {
  if (/^https?:\/\//i.test(subPath)) return subPath;
  return `https://vod-abematv.akamaized.net/${String(subPath).replace(/^\/+/, '')}`;
}

export function extractSubtitlePathFromMpd(mpdText = '') {
  const match = String(mpdText).match(/<BaseURL>\s*([^<\r\n]*?\.vtt(?:\?[^<\r\n]*)?)\s*<\/BaseURL>/i);
  if (match) return match[1].trim();
  const loose = String(mpdText).match(/<BaseURL>\s*([^<\r\n]*?vtt)\s*<\/BaseURL>/i);
  return loose ? loose[1].trim() : null;
}
