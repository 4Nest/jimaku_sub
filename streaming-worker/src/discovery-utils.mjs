// 当季新番自动发现纯函数（零外部依赖，便于 Node 原生单测）

/**
 * 判定是否为“当季在播新番”（严格排除已完结番和超长年番如柯南/海贼王）
 */
export function isSeasonalNewAnime(media, nowMs = Date.now()) {
  if (!media || media.status !== 'RELEASING') return false;
  if (media.format && !['TV', 'TV_SHORT', 'ONA'].includes(media.format)) return false;
  if (Number.isFinite(Number(media.episodes)) && Number(media.episodes) > 60) return false;

  const sd = media.startDate;
  if (sd && sd.year) {
    const month = Math.max(1, Number(sd.month || 1));
    const day = Math.max(1, Number(sd.day || 1));
    const startMs = Date.UTC(Number(sd.year), month - 1, day);
    const ageDays = (nowMs - startMs) / 86_400_000;
    // 超过 300 天（约 3 季以上）的长年番直接排除，仅追当季/半年连载新番
    if (ageDays > 300) return false;
  }
  return true;
}

/**
 * 标准化日文/英文番名，用于跨平台（AniList <-> Netflix JP / Amazon JP）标题精确匹配
 */
export function normalizeAnimeTitle(title = '') {
  return String(title || '')
    .normalize('NFKC')
    .toLowerCase()
    .replace(/第\s*\d+\s*(?:期|クール|シーズン|部)/g, '')
    .replace(/(?:season|part|cour)\s*\d+/gi, '')
    .replace(/[\s\-_!！?？:：・･~〜「」『』()（）\[\]【】.,。、'"’”]+/g, '')
    .trim();
}

/**
 * 从 AniList externalLinks 中提取受支持的流媒体官方链接（优先日区可用链接）
 */
export function extractStreamingLinksFromAniList(media) {
  const out = [];
  const links = Array.isArray(media?.externalLinks) ? media.externalLinks : [];
  const seen = new Set();

  for (const l of links) {
    const url = String(l?.url || '').trim();
    if (!url) continue;

    // Netflix: https://www.netflix.com/title/81712068 or /jp/title/... or /us/title/...
    const nf = url.match(/netflix\.com\/(?:[a-z-]+\/)?(?:title|watch)\/(\d{6,10})/i);
    if (nf && !seen.has(`netflix:${nf[1]}`)) {
      seen.add(`netflix:${nf[1]}`);
      out.push({
        platform: 'netflix',
        series_id: nf[1],
        source_url: `https://www.netflix.com/title/${nf[1]}`,
      });
      continue;
    }

    // Amazon Prime JP: 仅接收 amazon.co.jp 或 primevideo.com 的有效 detail/dp ASIN
    const amz = url.match(/(?:amazon\.co\.jp|primevideo\.com)\/(?:gp\/video\/)?(?:detail|dp)\/(B0[A-Z0-9]{8})/i);
    if (amz && !seen.has(`amazon:${amz[1]}`)) {
      seen.add(`amazon:${amz[1]}`);
      out.push({
        platform: 'amazon',
        series_id: amz[1],
        source_url: `https://www.amazon.co.jp/gp/video/detail/${amz[1]}`,
      });
      continue;
    }

    // TVer series
    const tv = url.match(/tver\.jp\/series\/(sr[a-z0-9]+)/i);
    if (tv && !seen.has(`tver:${tv[1]}`)) {
      seen.add(`tver:${tv[1]}`);
      out.push({
        platform: 'tver',
        series_id: tv[1],
        source_url: `https://tver.jp/series/${tv[1]}`,
      });
    }
  }
  return out;
}

/**
 * 从 Amazon Prime JP 动画分类页 HTML 提取「归一化日文番名 -> ASIN」索引
 */
export function parseAmazonGenreIndexHtml(html = '') {
  const index = new Map();
  const s = String(html || '');
  // 真实页面结构：<a ... href="/-/zh/gp/video/detail/B0HFN74P3W?..." aria-label="劇場版『チェンソーマン レゼ篇』">
  for (const m of s.matchAll(/href="(?:\/-\/[^"/]+)?\/gp\/video\/detail\/(B0[A-Z0-9]{8})[^"]*"[^>]{0,200}?aria-label="([^"]{2,140})"/g)) {
    const norm = normalizeAnimeTitle(m[2]);
    if (norm.length >= 2 && !index.has(norm)) index.set(norm, m[1]);
  }
  // 兼容 aria-label 在 href 前的卡片结构
  for (const m of s.matchAll(/aria-label="([^"]{2,140})"[^>]{0,260}?href="(?:\/-\/[^"/]+)?\/gp\/video\/detail\/(B0[A-Z0-9]{8})/g)) {
    const norm = normalizeAnimeTitle(m[1]);
    if (norm.length >= 2 && !index.has(norm)) index.set(norm, m[2]);
  }
  // 兼容内嵌 JSON
  for (const m of s.matchAll(/"title":"([^"\\]{2,140})"[^}]{0,320}?"titleId":"(B0[A-Z0-9]{8})"/g)) {
    const norm = normalizeAnimeTitle(m[1]);
    if (norm.length >= 2 && !index.has(norm)) index.set(norm, m[2]);
  }
  return index;
}

/**
 * 从 Netflix JP 动漫分类页（genre/7424）HTML/Apollo 缓存提取「归一化标题 -> videoId」索引
 */
export function parseNetflixGenreIndexHtml(html = '') {
  const index = new Map();
  const s = String(html || '');
  // 1) Apollo cache JSON: "Show:{\"videoId\":81712068}":{"__typename":"Show",...,"title":"..."}
  for (const m of s.matchAll(/"Show:\{\\"videoId\\":(\d{7,9})\}"\s*:\s*\{[^{}]{0,600}?"title":"([^"\\]{2,140})"/g)) {
    const norm = normalizeAnimeTitle(m[2]);
    if (norm.length >= 2 && !index.has(norm)) index.set(norm, m[1]);
  }
  // 2) 非转义 JSON: "videoId":81712068 ... "title":"..."
  for (const m of s.matchAll(/"__typename":"Show"[^}]{0,220}?"videoId":(\d{7,9})[^}]{0,500}?"title":"([^"\\]{2,140})"/g)) {
    const norm = normalizeAnimeTitle(m[2]);
    if (norm.length >= 2 && !index.has(norm)) index.set(norm, m[1]);
  }
  // 3) 页面链接 <a aria-label="..." href="/title/81712068"> 或反向
  for (const m of s.matchAll(/aria-label="([^"]{2,140})"[^>]{0,200}?href="\/(?:watch|title)\/(\d{7,9})/g)) {
    const norm = normalizeAnimeTitle(m[1]);
    if (norm.length >= 2 && !index.has(norm)) index.set(norm, m[2]);
  }
  return index;
}

/**
 * 计算哪些 auto_managed 任务已完结并需要自动归档停用
 */
export function computeRetiredWatchIds(existingWatches, activeKeysSet, nowMs = Date.now(), graceDays = 14) {
  const retireIds = [];
  for (const w of existingWatches || []) {
    if (!w || !w.auto_managed || !w.enabled) continue;
    const key = `${String(w.platform || '').toLowerCase()}:${w.series_id}`;
    if (activeKeysSet.has(key)) continue;
    const refTime = Date.parse(w.last_checked_at || w.created_at || '');
    if (Number.isFinite(refTime) && nowMs - refTime < graceDays * 86_400_000) {
      // 给新加入但短暂未出现在分页里的番剧留 14 天观察宽限，若 AniList 明确完结则会自然退出
      continue;
    }
    retireIds.push(w.id);
  }
  return retireIds;
}
