// 流媒体日文原名解析器：优先 Netflix 日区公开页，兜底 AniList GraphQL 并自动补齐 anilist_id
import { fetch as undiciFetch } from 'undici';
import {
  extractNetflixPublicTitleFromHtml,
  hasJapaneseChars,
  pickBestAniListMatch,
  stripInvisibleChars,
} from './title-utils.mjs';

const USER_AGENT =
  'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';

/**
 * 不带账号 Cookie 访问 Netflix 日区公开页，避免受账号界面语言影响，直接获取官方日文剧名
 */
export async function fetchNetflixJapaneseTitle(seriesId, dispatcher) {
  const id = String(seriesId || '').trim();
  if (!id) return '';
  try {
    const resp = await undiciFetch(`https://www.netflix.com/jp/title/${encodeURIComponent(id)}`, {
      dispatcher,
      headers: {
        'User-Agent': USER_AGENT,
        Accept: 'text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8',
        'Accept-Language': 'ja-JP,ja;q=0.9',
      },
      signal: AbortSignal.timeout(20_000),
    });
    if (!resp.ok) return '';
    const html = await resp.text();
    const title = extractNetflixPublicTitleFromHtml(html);
    return hasJapaneseChars(title) ? title : '';
  } catch (err) {
    console.warn(`[title] netflix jp public page lookup failed (${id}): ${err.message}`);
    return '';
  }
}

async function queryAniList(query, variables) {
  const resp = await undiciFetch('https://graphql.anilist.co', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Accept: 'application/json',
      'User-Agent': USER_AGENT,
    },
    body: JSON.stringify({ query, variables }),
    signal: AbortSignal.timeout(15_000),
  });
  if (!resp.ok) return null;
  return resp.json();
}

export async function lookupAniListById(anilistId) {
  const id = Number(anilistId);
  if (!Number.isInteger(id) || id <= 0) return null;
  try {
    const data = await queryAniList(
      'query ($id: Int) { Media(id: $id, type: ANIME) { id title { native romaji english } } }',
      { id }
    );
    const m = data && data.data && data.data.Media;
    if (!m || !m.title) return null;
    return {
      anilistId: Number(m.id) || id,
      titleJa: stripInvisibleChars(m.title.native || '').trim() || null,
      titleEn: stripInvisibleChars(m.title.english || m.title.romaji || '').trim() || null,
    };
  } catch (err) {
    console.warn(`[title] anilist id lookup failed (${id}): ${err.message}`);
    return null;
  }
}

export async function lookupAniListByTitle(title) {
  const q = stripInvisibleChars(title).trim();
  if (!q || q.length < 2) return null;
  try {
    const data = await queryAniList(
      'query ($s: String) { Page(perPage: 6) { media(search: $s, type: ANIME) { id title { native romaji english } synonyms } } }',
      { s: q }
    );
    const list = data && data.data && data.data.Page && data.data.Page.media;
    return pickBestAniListMatch(list, q);
  } catch (err) {
    console.warn(`[title] anilist search failed (${q}): ${err.message}`);
    return null;
  }
}

/**
 * 综合解析某条追更任务的日文原名、英文名与 AniList ID：
 * - 若用户已手动填入含日文字符的 title_ja，保留该日文名（仅在缺少 anilist_id 时尝试补全）
 * - 若已有 title_ja 为空或仅含英文（如受账号语言影响），优先拉取平台日文页并兜底 AniList 反查
 */
export async function resolveWatchJapaneseMeta({
  watch,
  platformTitle = '',
  netflixSeriesId = '',
  dispatcher,
}) {
  const savedJa = stripInvisibleChars(watch.title_ja || '').trim();
  const savedEn = stripInvisibleChars(watch.title_en || '').trim();
  const rawPlat = stripInvisibleChars(platformTitle || '').trim();

  let titleJa = hasJapaneseChars(savedJa) ? savedJa : '';
  let titleEn = savedEn || (!hasJapaneseChars(rawPlat) && rawPlat ? rawPlat : '') || (!hasJapaneseChars(savedJa) && savedJa ? savedJa : '');
  let anilistId = Number(watch.anilist_id) > 0 ? Number(watch.anilist_id) : null;

  // 1) 平台直接返回了日文标题
  if (!titleJa && hasJapaneseChars(rawPlat)) {
    titleJa = rawPlat;
  }

  // 2) Netflix 无 Cookie 访问日区公开页获取官方日文剧名
  if (!titleJa && netflixSeriesId) {
    const jpTitle = await fetchNetflixJapaneseTitle(netflixSeriesId, dispatcher);
    if (jpTitle) {
      titleJa = jpTitle;
    }
  }

  // 3) 兜底 / 补全：AniList 按 ID 或标题查官方日文原名与 anilist_id
  if (!titleJa || !anilistId) {
    let hit = null;
    if (anilistId) {
      hit = await lookupAniListById(anilistId);
    }
    if (!hit) {
      const queries = Array.from(
        new Set([titleJa, rawPlat, savedJa, titleEn].filter((s) => s && s.length >= 2))
      );
      for (const q of queries) {
        hit = await lookupAniListByTitle(q);
        if (hit) break;
      }
    }
    if (hit) {
      if (!titleJa && hit.titleJa && hasJapaneseChars(hit.titleJa)) {
        titleJa = hit.titleJa;
      }
      if (!titleEn && hit.titleEn) {
        titleEn = hit.titleEn;
      }
      if (!anilistId && hit.anilistId) {
        anilistId = hit.anilistId;
      }
    }
  }

  const finalTitleJa = titleJa || savedJa || rawPlat || String(watch.series_id || '');
  return {
    titleJa: finalTitleJa,
    titleEn: titleEn || null,
    anilistId,
  };
}
