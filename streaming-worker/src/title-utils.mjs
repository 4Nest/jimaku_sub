// 日文原名清洗、判定与 AniList 候选标题精准匹配工具（零外部依赖）

const INVISIBLE_RE = /[\uFEFF\u200B-\u200F\u202A-\u202E]/g;
const JAPANESE_CHAR_RE = /[\u3040-\u309f\u30a0-\u30ff\u3400-\u4dbf\u4e00-\u9fff]/;

export function stripInvisibleChars(str) {
  return String(str || '').replace(INVISIBLE_RE, '');
}

export function hasJapaneseChars(str) {
  return JAPANESE_CHAR_RE.test(stripInvisibleChars(str));
}

function decodeBasicEntities(str) {
  return String(str || '')
    .replace(/&#(\d+);/g, (_, dec) => String.fromCharCode(parseInt(dec, 10)))
    .replace(/&#x([0-9a-fA-F]+);/g, (_, hex) => String.fromCharCode(parseInt(hex, 16)))
    .replace(/&quot;/g, '"')
    .replace(/&apos;|&#39;/g, "'")
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&amp;/g, '&');
}

/**
 * 清洗 Netflix 日区公开页标题，例如：
 * - "FX戦士くるみちゃん\ufeffを観\ufeffる | Netflix" -> "FX戦士くるみちゃん"
 * - "生徒会にも穴はある!を観る | Netflix (ネットフリックス) 公式サイト" -> "生徒会にも穴はある!"
 */
export function cleanNetflixPublicTitle(raw) {
  let s = stripInvisibleChars(decodeBasicEntities(raw)).trim();
  if (!s) return '';
  s = s.replace(/\s*\|\s*Netflix(?:\s*\([^)]*\))?(?:\s*公式サイト)?\s*$/i, '').trim();
  s = s.replace(/\s*-\s*Netflix\s*$/i, '').trim();
  s = s.replace(/を観る\s*$/, '').trim();
  s = s.replace(/^Watch\s+/i, '').trim();
  if (/^Netflix$/i.test(s)) return '';
  return s;
}

/**
 * 从 Netflix 公开页 HTML 提取剧集标题（优先 JSON-LD name，其次 og:title，最后 <title>）
 */
export function extractNetflixPublicTitleFromHtml(html) {
  const src = String(html || '');
  const ldMatches = src.matchAll(/<script[^>]+type=["']application\/ld\+json["'][^>]*>([\s\S]*?)<\/script>/gi);
  for (const m of ldMatches) {
    try {
      const data = JSON.parse(m[1]);
      const candidate = data && typeof data.name === 'string' ? cleanNetflixPublicTitle(data.name) : '';
      if (candidate) return candidate;
    } catch (_) {}
  }

  const ogMatch =
    src.match(/<meta[^>]+property=["']og:title["'][^>]+content=["']([^"']+)["']/i) ||
    src.match(/<meta[^>]+content=["']([^"']+)["'][^>]+property=["']og:title["']/i);
  if (ogMatch && ogMatch[1]) {
    const candidate = cleanNetflixPublicTitle(ogMatch[1]);
    if (candidate) return candidate;
  }

  const titleMatch = src.match(/<title[^>]*>([^<]+)<\/title>/i);
  if (titleMatch && titleMatch[1]) {
    const candidate = cleanNetflixPublicTitle(titleMatch[1]);
    if (candidate) return candidate;
  }

  return '';
}

export function normalizeTitleKey(str) {
  return stripInvisibleChars(str)
    .normalize('NFKC')
    .toLowerCase()
    .replace(/[\s\p{P}\p{S}]+/gu, '');
}

/**
 * 在 AniList 搜索候选中挑选与 queryTitle 精确匹配的动画，避免真人剧误匹配到无关动画
 */
export function pickBestAniListMatch(candidates, queryTitle) {
  if (!Array.isArray(candidates) || candidates.length === 0) return null;
  const qKey = normalizeTitleKey(queryTitle);
  if (!qKey || qKey.length < 2) return null;

  let best = null;
  let bestScore = 0;

  for (const media of candidates) {
    if (!media || !media.id || !media.title) continue;
    const names = [
      media.title.native,
      media.title.english,
      media.title.romaji,
      ...(Array.isArray(media.synonyms) ? media.synonyms : []),
    ]
      .map((x) => stripInvisibleChars(x).trim())
      .filter(Boolean);

    let score = 0;
    for (const n of names) {
      const k = normalizeTitleKey(n);
      if (!k) continue;
      if (k === qKey) {
        score = Math.max(score, 100);
      } else if (k.length >= 4 && qKey.length >= 4 && (k.includes(qKey) || qKey.includes(k))) {
        const ratio = Math.min(k.length, qKey.length) / Math.max(k.length, qKey.length);
        if (ratio >= 0.72) {
          score = Math.max(score, Math.round(ratio * 90));
        }
      }
    }

    if (score > bestScore) {
      bestScore = score;
      best = media;
    }
  }

  if (!best || bestScore < 72) return null;
  const titleJa = stripInvisibleChars(best.title.native || '').trim() || null;
  const titleEn = stripInvisibleChars(best.title.english || best.title.romaji || '').trim() || null;
  return {
    anilistId: Number(best.id) || null,
    titleJa,
    titleEn,
  };
}
