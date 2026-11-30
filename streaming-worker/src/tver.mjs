// TVer（tver.jp）纯 HTTP 免登录日文字幕提取模块（支持全量当季动画自动扫描 + 单剧/单集追更）
import { ProxyAgent, fetch as undiciFetch } from 'undici';
import { convertSubtitleToSrt, sanitizeFilename } from './converter.mjs';
import {
  collectTverSubtitleEpisodes,
  deriveTverEpisodeTag,
  extractTverId,
  pickStreaksApiKey,
} from './tver-utils.mjs';

const USER_AGENT =
  'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';
const TVER_HEADERS = {
  'User-Agent': USER_AGENT,
  Origin: 'https://tver.jp',
  Referer: 'https://tver.jp/',
};

let cachedStreaksInfo = null;
let cachedStreaksInfoAt = 0;

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

async function createTverSession(dispatcher) {
  const resp = await undiciFetch('https://platform-api.tver.jp/v2/api/platform_users/browser/create', {
    method: 'POST',
    dispatcher,
    headers: {
      ...TVER_HEADERS,
      'Content-Type': 'application/x-www-form-urlencoded',
    },
    body: 'device_type=pc',
    signal: AbortSignal.timeout(20_000),
  });
  if (!resp.ok) throw new Error(`TVer session create HTTP ${resp.status}`);
  const data = await resp.json();
  const uid = data?.result?.platform_uid;
  const token = data?.result?.platform_token;
  if (!uid || !token) throw new Error('TVer session missing uid/token');
  return { uid, token };
}

async function getStreaksInfo(dispatcher) {
  if (cachedStreaksInfo && Date.now() - cachedStreaksInfoAt < 6 * 3600_000) {
    return cachedStreaksInfo;
  }
  const resp = await undiciFetch('https://player.tver.jp/player/streaks_info_v2.json', {
    dispatcher,
    headers: TVER_HEADERS,
    signal: AbortSignal.timeout(20_000),
  });
  if (!resp.ok) throw new Error(`TVer streaks_info_v2.json HTTP ${resp.status}`);
  const json = await resp.json();
  cachedStreaksInfo = json;
  cachedStreaksInfoAt = Date.now();
  return json;
}

/**
 * 纯 HTTP 拉取单集 TVer WebVTT 日文字幕并转为 SRT
 */
export async function fetchTverEpisodeSubtitle({ episodeId, dispatcher, streaksInfo, keepRuby = true }) {
  const metaResp = await undiciFetch(`https://statics.tver.jp/content/episode/${encodeURIComponent(episodeId)}.json`, {
    dispatcher,
    headers: TVER_HEADERS,
    signal: AbortSignal.timeout(20_000),
  });
  if (!metaResp.ok) throw new Error(`TVer episode meta HTTP ${metaResp.status}`);
  const meta = await metaResp.json();
  const st = meta?.streaks;
  if (!st || !st.projectID || !st.videoRefID) {
    return null;
  }
  const apiKey = pickStreaksApiKey(streaksInfo, st.projectID);
  if (!apiKey) {
    throw new Error(`TVer streaks api_key not found for project ${st.projectID}`);
  }

  const pbUrl = `https://playback.api.streaks.jp/v1/projects/${encodeURIComponent(st.projectID)}/medias/ref:${encodeURIComponent(st.videoRefID)}`;
  const pbResp = await undiciFetch(pbUrl, {
    dispatcher,
    headers: {
      ...TVER_HEADERS,
      'x-streaks-api-key': apiKey,
    },
    signal: AbortSignal.timeout(20_000),
  });
  if (!pbResp.ok) throw new Error(`TVer playback HTTP ${pbResp.status}`);
  const pb = await pbResp.json();
  const tracks = Array.isArray(pb.tracks) ? pb.tracks : [];
  const cap =
    tracks.find((t) => (t.kind === 'captions' || t.kind === 'subtitles') && /^ja/i.test(t.srclang || 'ja') && t.src) ||
    tracks.find((t) => (t.kind === 'captions' || t.kind === 'subtitles') && t.src);
  if (!cap) return null;

  const vttResp = await undiciFetch(cap.src, {
    dispatcher,
    headers: TVER_HEADERS,
    signal: AbortSignal.timeout(25_000),
  });
  if (!vttResp.ok) throw new Error(`TVer VTT HTTP ${vttResp.status}`);
  const vttText = await vttResp.text();
  const srtText = convertSubtitleToSrt(vttText, 'vtt', { keepRuby });
  if (!srtText.trim()) return null;

  const seriesTitle = String(meta.seriesTitle || (meta.share?.text || '').split('\n')[0] || '').trim();
  const episodeTitle = String(meta.title || '').trim();
  return {
    episodeId,
    seriesId: String(meta.seriesID || ''),
    seriesTitle,
    episodeTitle,
    srtText,
  };
}

/**
 * 列出 TVer 动画分类下全部带字幕（isSubtitle=true）的当前在播集数
 */
export async function listTverAnimeSubtitleEpisodes(dispatcher) {
  const { uid, token } = await createTverSession(dispatcher);
  const headers = { ...TVER_HEADERS, 'x-tver-platform-type': 'web' };
  const endpoints = [
    `https://platform-api.tver.jp/service/api/v1/callTagSearch/anime?platform_uid=${uid}&platform_token=${token}&require_data=later`,
    `https://platform-api.tver.jp/service/api/v1/callNewerDetail/anime?platform_uid=${uid}&platform_token=${token}`,
  ];
  const merged = new Map();
  for (const url of endpoints) {
    try {
      const r = await undiciFetch(url, { dispatcher, headers, signal: AbortSignal.timeout(20_000) });
      if (!r.ok) continue;
      const json = await r.json();
      for (const ep of collectTverSubtitleEpisodes(json)) {
        if (!merged.has(ep.episodeId)) merged.set(ep.episodeId, ep);
      }
    } catch (_) {}
  }
  return Array.from(merged.values());
}

/**
 * 全自动免登抓取 TVer 动画分类下所有带日文 CC 字幕的新集
 */
export async function syncTverAutoAll({
  alreadyEpisodeIds = [],
  proxyUrl = '',
  keepRuby = true,
  dryRun = false,
  onSubtitle,
}) {
  const dispatcher = proxyUrl ? new ProxyAgent(proxyUrl) : undefined;
  try {
    const streaksInfo = await getStreaksInfo(dispatcher);
    const episodes = await listTverAnimeSubtitleEpisodes(dispatcher);
    const alreadySet = new Set(alreadyEpisodeIds);
    const pending = episodes.filter((ep) => !alreadySet.has(ep.episodeId));

    const results = [];
    let fetched = 0;

    for (const ep of pending) {
      try {
        const sub = await fetchTverEpisodeSubtitle({
          episodeId: ep.episodeId,
          dispatcher,
          streaksInfo,
          keepRuby,
        });
        if (!sub) continue;
        const titleJa = ep.seriesTitle || sub.seriesTitle || ep.seriesId || ep.episodeId;
        const epTag = deriveTverEpisodeTag(ep.episodeTitle || sub.episodeTitle, ep.episodeId);
        const fileName = `${sanitizeFilename(titleJa)}.${epTag}.WEBRip.TVer.ja[cc].srt`;
        const cues = (sub.srtText.match(/-->/g) || []).length;
        results.push({ episodeId: ep.episodeId, titleJa, fileName, cues, dryRun });

        if (!dryRun && typeof onSubtitle === 'function') {
          await onSubtitle({
            platform: 'tver',
            series_id: ep.seriesId || sub.seriesId || ep.episodeId,
            episode_id: ep.episodeId,
            track_key: 'ja[cc]',
            file_name: fileName,
            title_ja: titleJa,
            title_en: null,
            anilist_id: null,
            source_url: `https://tver.jp/episodes/${ep.episodeId}`,
            content_base64: Buffer.from(sub.srtText, 'utf8').toString('base64'),
          });
        }
        fetched += 1;
        await sleep(300);
      } catch (err) {
        console.warn(`[tver-auto] episode ${ep.episodeId} skipped: ${err.message}`);
      }
    }

    return { total: episodes.length, pending: pending.length, fetched, items: results };
  } finally {
    if (dispatcher) await dispatcher.close();
  }
}

/**
 * 手动追更单部 TVer 剧集（/series/sr...）或单集（/episodes/ep...）
 */
export async function syncTverWatch({ watch, proxyUrl = '', keepRuby = true, onSubtitle }) {
  const dispatcher = proxyUrl ? new ProxyAgent(proxyUrl) : undefined;
  try {
    const streaksInfo = await getStreaksInfo(dispatcher);
    const parsed = extractTverId(watch.source_url) || extractTverId(watch.series_id);
    if (!parsed) throw new Error(`无效的 TVer 链接或 ID: ${watch.source_url}`);

    let candidates = [];
    if (parsed.kind === 'episodes') {
      candidates = [{ episodeId: parsed.id, seriesId: watch.series_id, seriesTitle: watch.title_ja || '', episodeTitle: '' }];
    } else {
      const { uid, token } = await createTverSession(dispatcher);
      const r = await undiciFetch(
        `https://platform-api.tver.jp/service/api/v1/callSeriesEpisodes/${encodeURIComponent(parsed.id)}?platform_uid=${uid}&platform_token=${token}&require_data=later`,
        {
          dispatcher,
          headers: { ...TVER_HEADERS, 'x-tver-platform-type': 'web' },
          signal: AbortSignal.timeout(20_000),
        }
      );
      if (!r.ok) throw new Error(`TVer callSeriesEpisodes HTTP ${r.status}`);
      const json = await r.json();
      candidates = collectTverSubtitleEpisodes(json);
    }

    const alreadySet = new Set(watch.ingested_episodes || []);
    const pending = candidates.filter((c) => !alreadySet.has(c.episodeId));
    let titleJa = watch.title_ja || candidates[0]?.seriesTitle || watch.series_id;
    let fetched = 0;

    for (const ep of pending) {
      const sub = await fetchTverEpisodeSubtitle({
        episodeId: ep.episodeId,
        dispatcher,
        streaksInfo,
        keepRuby,
      });
      if (!sub) continue;
      if (!watch.title_ja && sub.seriesTitle) titleJa = sub.seriesTitle;
      const epTag = deriveTverEpisodeTag(ep.episodeTitle || sub.episodeTitle, ep.episodeId);
      const fileName = `${sanitizeFilename(titleJa)}.${epTag}.WEBRip.TVer.ja[cc].srt`;
      await onSubtitle({
        platform: 'tver',
        series_id: watch.series_id,
        episode_id: ep.episodeId,
        track_key: 'ja[cc]',
        file_name: fileName,
        title_ja: titleJa,
        title_en: watch.title_en || null,
        anilist_id: watch.anilist_id || null,
        source_url: `https://tver.jp/episodes/${ep.episodeId}`,
        content_base64: Buffer.from(sub.srtText, 'utf8').toString('base64'),
      });
      fetched += 1;
      await sleep(300);
    }
    return { titleJa, fetched, total: candidates.length };
  } finally {
    if (dispatcher) await dispatcher.close();
  }
}
