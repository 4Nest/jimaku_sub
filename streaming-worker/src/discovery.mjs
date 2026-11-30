// 当季新番全自动发现器：AniList 当季 RELEASING 新番 + Netflix JP / Amazon JP 目录标题交叉匹配 + 完结自动退休
import { ProxyAgent, fetch as undiciFetch } from 'undici';
import {
  computeRetiredWatchIds,
  extractStreamingLinksFromAniList,
  isSeasonalNewAnime,
  normalizeAnimeTitle,
} from './discovery-utils.mjs';

const USER_AGENT =
  'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';

async function fetchAniListReleasingSeasonal() {
  const query = `
    query ($page: Int) {
      Page(page: $page, perPage: 50) {
        pageInfo { hasNextPage }
        media(type: ANIME, status: RELEASING, sort: POPULARITY_DESC) {
          id
          status
          format
          episodes
          startDate { year month day }
          title { native romaji english }
          synonyms
          externalLinks { site url }
        }
      }
    }
  `;
  const all = [];
  for (let page = 1; page <= 2; page++) {
    const r = await undiciFetch('https://graphql.anilist.co', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Accept: 'application/json' },
      body: JSON.stringify({ query, variables: { page } }),
      signal: AbortSignal.timeout(25_000),
    });
    if (!r.ok) break;
    const j = await r.json();
    const list = j?.data?.Page?.media || [];
    all.push(...list);
    if (!j?.data?.Page?.pageInfo?.hasNextPage) break;
  }
  return all.filter((m) => isSeasonalNewAnime(m));
}

/**
 * 扫描 Amazon Prime JP 动画分类页，提取「归一化标题 -> ASIN」映射（仅匹配当季新番）
 */
async function fetchAmazonJpAnimeIndex(cookieStore, dispatcher) {
  const index = new Map();
  const { header, count } = cookieStore.getCookieHeader('https://www.amazon.co.jp/gp/video/genre/anime');
  if (count === 0) return index;
  try {
    const r = await undiciFetch('https://www.amazon.co.jp/gp/video/genre/anime', {
      dispatcher,
      headers: { Cookie: header, 'User-Agent': USER_AGENT, 'Accept-Language': 'ja-JP,ja;q=0.9' },
      signal: AbortSignal.timeout(25_000),
    });
    if (!r.ok) return index;
    const html = await r.text();
    // 匹配卡片中 title 与 /gp/video/detail/B0... 的邻近关系
    for (const m of html.matchAll(/aria-label="([^"]{2,120})"[^>]{0,260}?href="\/gp\/video\/detail\/(B0[A-Z0-9]{8})/g)) {
      const norm = normalizeAnimeTitle(m[1]);
      if (norm.length >= 3 && !index.has(norm)) index.set(norm, m[2]);
    }
    for (const m of html.matchAll(/"title":"([^"\\]{2,120})"[^}]{0,300}?"titleId":"(B0[A-Z0-9]{8})"/g)) {
      const norm = normalizeAnimeTitle(m[1]);
      if (norm.length >= 3 && !index.has(norm)) index.set(norm, m[2]);
    }
  } catch (e) {
    console.warn('[discovery] Amazon JP genre scan skipped:', e.message);
  }
  return index;
}

/**
 * 扫描 Netflix JP 动漫分类页（genre/7424），提取「归一化标题 -> videoId」映射
 */
async function fetchNetflixJpAnimeIndex(cookieStore, dispatcher) {
  const index = new Map();
  const { header, count } = cookieStore.getCookieHeader('https://www.netflix.com/browse/genre/7424');
  if (count === 0) return index;
  try {
    const r = await undiciFetch('https://www.netflix.com/browse/genre/7424', {
      dispatcher,
      headers: { Cookie: header, 'User-Agent': USER_AGENT, 'Accept-Language': 'ja-JP,ja;q=0.9' },
      redirect: 'manual',
      signal: AbortSignal.timeout(25_000),
    });
    if (!r.ok) return index;
    const html = await r.text();
    // Netflix falcorCache 中存在 "videoId":81712068 ... "title":"..." 结构
    for (const m of html.matchAll(/"(\d{7,9})":\{"summary":\{[^}]{0,260}\},"title":\{"\$type":"atom","value":"([^"\\]{2,120})"/g)) {
      const norm = normalizeAnimeTitle(m[2]);
      if (norm.length >= 3 && !index.has(norm)) index.set(norm, m[1]);
    }
  } catch (e) {
    console.warn('[discovery] Netflix JP genre scan skipped:', e.message);
  }
  return index;
}

function candidateTitleKeys(media) {
  const raw = [
    media?.title?.native,
    media?.title?.romaji,
    media?.title?.english,
    ...(Array.isArray(media?.synonyms) ? media.synonyms : []),
  ].filter(Boolean);
  return [...new Set(raw.map(normalizeAnimeTitle).filter((k) => k.length >= 3))];
}

/**
 * 执行一轮当季新番全自动发现
 */
export async function runSeasonalDiscovery({
  cookieStore,
  proxyUrl = '',
  existingWatches = [],
  dryRun = true,
  defaultAutoIntervalSec = 1800,
}) {
  const dispatcher = proxyUrl ? new ProxyAgent(proxyUrl) : undefined;
  try {
    const [seasonalAnime, amznIndex, nfIndex] = await Promise.all([
      fetchAniListReleasingSeasonal(),
      fetchAmazonJpAnimeIndex(cookieStore, dispatcher),
      fetchNetflixJpAnimeIndex(cookieStore, dispatcher),
    ]);

    const hasNfCookie = cookieStore.getCookieHeader('https://www.netflix.com/').count > 0;
    const hasAmznCookie = cookieStore.getCookieHeader('https://www.amazon.co.jp/').count > 0;

    const discoveredMap = new Map();

    for (const media of seasonalAnime) {
      const titleJa = media?.title?.native || media?.title?.romaji || '';
      const titleEn = media?.title?.english || media?.title?.romaji || null;
      const anilistId = Number(media.id) || null;

      // 1) AniList 官方外链
      const links = extractStreamingLinksFromAniList(media);

      // 2) 若外链缺失，通过日本区平台动漫目录标题精确补匹配
      const keys = candidateTitleKeys(media);
      if (hasNfCookie && !links.some((l) => l.platform === 'netflix')) {
        for (const k of keys) {
          if (nfIndex.has(k)) {
            const id = nfIndex.get(k);
            links.push({ platform: 'netflix', series_id: id, source_url: `https://www.netflix.com/title/${id}` });
            break;
          }
        }
      }
      if (hasAmznCookie && !links.some((l) => l.platform === 'amazon')) {
        for (const k of keys) {
          if (amznIndex.has(k)) {
            const asin = amznIndex.get(k);
            links.push({ platform: 'amazon', series_id: asin, source_url: `https://www.amazon.co.jp/gp/video/detail/${asin}` });
            break;
          }
        }
      }

      for (const link of links) {
        if (link.platform === 'netflix' && !hasNfCookie) continue;
        if (link.platform === 'amazon' && !hasAmznCookie) continue;
        const uniqKey = `${link.platform}:${link.series_id}`;
        if (discoveredMap.has(uniqKey)) continue;
        discoveredMap.set(uniqKey, {
          platform: link.platform,
          series_id: link.series_id,
          source_url: link.source_url,
          title_ja: titleJa || null,
          title_en: titleEn,
          anilist_id: anilistId,
          check_interval_seconds: defaultAutoIntervalSec,
        });
      }
    }

    const upsert = Array.from(discoveredMap.values());
    const activeKeys = new Set(discoveredMap.keys());
    const retire_ids = computeRetiredWatchIds(existingWatches, activeKeys);

    return {
      at: new Date().toISOString(),
      dry_run: dryRun,
      seasonal_anime_count: seasonalAnime.length,
      catalog_index: { netflix: nfIndex.size, amazon: amznIndex.size },
      upsert,
      retire_ids,
    };
  } finally {
    if (dispatcher) await dispatcher.close();
  }
}
