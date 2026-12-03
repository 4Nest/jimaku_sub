// Netflix 日文字幕轻检测 + 按需 Playwright MSL Hook 提取模块
import { ProxyAgent, fetch as undiciFetch } from 'undici';
import { chromium } from 'playwright';
import path from 'node:path';
import fs from 'node:fs';
import { convertSubtitleToSrt, sanitizeFilename } from './converter.mjs';
import { resolveWatchJapaneseMeta } from './title-resolver.mjs';

const SUB_TYPES = {
  subtitles: '',
  closedcaptions: '[cc]',
};
const ALL_FORMATS_PREFER_TTML = ['imsc1.1', 'dfxp-ls-sdh', 'webvtt-lssdh-ios8', 'simplesdh'];
const FORMAT_EXT = {
  'imsc1.1': 'xml',
  'dfxp-ls-sdh': 'dfxp',
  'webvtt-lssdh-ios8': 'vtt',
  simplesdh: 'xml',
};

const USER_AGENT =
  'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';

export class AuthExpiredError extends Error {
  constructor(message) {
    super(message);
    this.name = 'AuthExpiredError';
  }
}

function buildLangMatcher(langFilter) {
  const raw = String(langFilter || 'ja').trim();
  if (!raw) return () => true;
  const parts = raw
    .split(',')
    .map((s) => s.trim().toLowerCase())
    .filter(Boolean);
  return (langKey) => {
    const lk = String(langKey || '').toLowerCase();
    return parts.some((p) => lk === p || lk.startsWith(`${p}-`) || lk.startsWith(`${p}[`));
  };
}

function pad2(n) {
  return String(n).padStart(2, '0');
}

function randomDelayMs(minMs = 2500, maxMs = 5500) {
  return Math.floor(minMs + Math.random() * (maxMs - minMs));
}

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

function createDispatcher(proxyUrl) {
  if (!proxyUrl) return undefined;
  return new ProxyAgent(proxyUrl);
}

/**
 * 阶段 1：纯 HTTP 轻检测 Netflix 元数据（不启动浏览器），返回影片/剧集完整分集列表
 */
export async function fetchNetflixMetadata(seriesId, cookieStore, proxyUrl) {
  const metaUrl = `https://www.netflix.com/nq/website/memberapi/release/metadata?movieid=${encodeURIComponent(
    seriesId
  )}&imageFormat=webp&withSize=true&materialize=true`;

  const { header, count } = cookieStore.getCookieHeader(metaUrl);
  if (count === 0) {
    throw new AuthExpiredError('本地 cookies.txt 中未找到有效的 netflix.com 登录 Cookie');
  }

  const dispatcher = createDispatcher(proxyUrl);
  try {
    const resp = await undiciFetch(metaUrl, {
      dispatcher,
      headers: {
        Cookie: header,
        'User-Agent': USER_AGENT,
        Accept: 'application/json, text/plain, */*',
        'Accept-Language': 'ja-JP,ja;q=0.9,en;q=0.8',
      },
      redirect: 'manual',
      signal: AbortSignal.timeout(30_000),
    });

    if (resp.status === 401 || resp.status === 403 || (resp.status >= 300 && resp.status < 400)) {
      throw new AuthExpiredError(`Netflix 元数据接口返回 HTTP ${resp.status}（登录态可能失效或地区受限）`);
    }
    if (!resp.ok) {
      throw new Error(`Netflix metadata HTTP ${resp.status}`);
    }

    const data = await resp.json();
    if (!data || !data.video) {
      // 区分「Cookie 真正失效」与「账号已登录但该剧在当前片库地区不可看（如 HK 账号或代理未解锁日区）」
      let browseGeo = null;
      let signedIn = false;
      try {
        const br = await undiciFetch('https://www.netflix.com/browse', {
          dispatcher,
          headers: { Cookie: header, 'User-Agent': USER_AGENT, 'Accept-Language': 'ja-JP,ja;q=0.9' },
          redirect: 'manual',
          signal: AbortSignal.timeout(15_000),
        });
        if (br.status === 200) {
          const bHtml = await br.text();
          signedIn = /"membershipStatus":"CURRENT_MEMBER"/.test(bHtml);
          browseGeo = (bHtml.match(/"currentCountry":"([A-Z]{2})"/) || [])[1] || null;
        }
      } catch (_) {}

      if (signedIn) {
        throw new Error(
          `剧集 ${seriesId} 在当前账号片库地区(${browseGeo || '未知'})不可看（代理未解锁日区版权或账号锁区，Cookie 本身仍有效）`
        );
      }
      throw new AuthExpiredError('Netflix Cookie 已失效（元数据缺少 video 且未登录，请更新 Cookie）');
    }

    const video = data.video;
    const title = String(video.title || '');
    const episodes = [];

    if (video.type === 'show') {
      const seasons = (video.seasons || []).slice().sort((a, b) => (a.seq || 0) - (b.seq || 0));
      for (const season of seasons) {
        const sNum = Number(season.seq || 1);
        const eps = (season.episodes || []).slice().sort((a, b) => (a.seq || 0) - (b.seq || 0));
        for (const ep of eps) {
          if (!ep || !ep.id) continue;
          episodes.push({
            episodeId: String(ep.id),
            type: 'show',
            showTitle: title,
            season: sNum,
            episode: Number(ep.seq || 1),
            epTitle: ep.title ? String(ep.title) : '',
          });
        }
      }
    } else if (video.type === 'movie') {
      episodes.push({
        episodeId: String(video.id || seriesId),
        type: 'movie',
        showTitle: title,
        season: 0,
        episode: 0,
        epTitle: '',
      });
    }

    return {
      showId: String(video.id || seriesId),
      title,
      type: video.type || 'unknown',
      episodes,
    };
  } finally {
    if (dispatcher) await dispatcher.close();
  }
}

function extractTracksFromManifest(result, langFilter) {
  const tracks = result.timedtexttracks || result.textTracks || [];
  const matchLang = buildLangMatcher(langFilter);
  const pickedTracks = [];
  const usedKeys = new Set();

  for (const track of tracks) {
    if (!track || track.isNoneTrack) continue;
    let type = SUB_TYPES[track.rawTrackType];
    if (typeof type === 'undefined') type = `[${track.rawTrackType}]`;
    const variant = typeof track.trackVariant === 'undefined' ? '' : `-${track.trackVariant}`;
    const baseLang = `${track.language || 'und'}${type}${variant}${track.isForcedNarrative ? '-forced' : ''}`;
    if (!matchLang(baseLang)) continue;
    // 默认跳过 forced 轨（除非用户显式要求 forced）
    if (track.isForcedNarrative && !String(langFilter || '').toLowerCase().includes('forced')) {
      continue;
    }

    const dlMap = track.ttDownloadables || track.downloadables || {};
    let chosen = null;
    for (const fmt of ALL_FORMATS_PREFER_TTML) {
      const dl = dlMap[fmt];
      if (!dl) continue;
      let urls = [];
      if (dl.downloadUrls && typeof dl.downloadUrls === 'object') {
        urls = Object.values(dl.downloadUrls);
      } else if (Array.isArray(dl.urls)) {
        urls = dl.urls.map((u) => u && u.url).filter(Boolean);
      }
      if (urls.length > 0) {
        chosen = { urls, ext: FORMAT_EXT[fmt] || 'xml', format: fmt };
        break;
      }
    }
    if (!chosen) continue;

    let key = baseLang;
    for (let i = 1; usedKeys.has(key); i++) {
      key = `${baseLang}-${i}`;
    }
    usedKeys.add(key);
    pickedTracks.push({ trackKey: key, urls: chosen.urls, srcExt: chosen.ext });
  }

  return pickedTracks;
}

/**
 * 阶段 2：按需启动持久化 Chrome，注入 Hook 截取新集 MSL Manifest，下载并转 SRT
 */
export async function syncNetflixWatch({
  watch,
  cookieStore,
  proxyUrl,
  profileDir,
  keepRuby = true,
  onSubtitle,
}) {
  const meta = await fetchNetflixMetadata(watch.series_id, cookieStore, proxyUrl);

  const metaDispatcher = createDispatcher(proxyUrl);
  let resolved;
  try {
    resolved = await resolveWatchJapaneseMeta({
      watch,
      platformTitle: meta.title,
      netflixSeriesId: meta.showId || watch.series_id,
      dispatcher: metaDispatcher,
    });
  } finally {
    if (metaDispatcher) await metaDispatcher.close();
  }

  const alreadySet = new Set(watch.ingested_episodes || []);
  const pendingEpisodes = meta.episodes.filter((ep) => !alreadySet.has(ep.episodeId));
  const titleJa = resolved.titleJa;
  const titleEn = resolved.titleEn;
  const anilistId = resolved.anilistId;

  if (pendingEpisodes.length === 0) {
    return { titleJa, titleEn, anilistId, fetched: 0, total: meta.episodes.length };
  }

  const nfProfileDir = path.join(profileDir, 'netflix');
  fs.mkdirSync(nfProfileDir, { recursive: true });
  for (const lockName of ['SingletonLock', 'SingletonSocket', 'SingletonCookie']) {
    try {
      fs.rmSync(path.join(nfProfileDir, lockName), { force: true });
    } catch (_) {}
  }
  const { cookies } = cookieStore.getSiteCookies(['netflix.com']);
  if (cookies.length === 0) {
    throw new AuthExpiredError('本地 cookies.txt 缺少 netflix.com Cookie');
  }

  const chromePath = (process.env.CHROME_EXECUTABLE_PATH || '/usr/bin/google-chrome').trim();
  const useSystemChrome = Boolean(chromePath && fs.existsSync(chromePath));
  const useHeadful = useSystemChrome && Boolean(process.env.DISPLAY);

  const launchArgs = [
    '--disable-blink-features=AutomationControlled',
    '--force-webrtc-ip-handling-policy=disable_non_proxied_udp',
    '--autoplay-policy=no-user-gesture-required',
    '--disable-gpu',
    '--no-sandbox',
    '--disable-dev-shm-usage',
  ];

  const context = await chromium.launchPersistentContext(nfProfileDir, {
    ...(useSystemChrome ? { executablePath: chromePath } : {}),
    headless: !useHeadful,
    locale: 'ja-JP',
    timezoneId: 'Asia/Tokyo',
    ...(useSystemChrome ? {} : { userAgent: USER_AGENT }),
    proxy: proxyUrl ? { server: proxyUrl } : undefined,
    args: launchArgs,
  });

  let fetchedCount = 0;
  const dispatcher = createDispatcher(proxyUrl);

  try {
    await context.clearCookies();
    await context.addCookies(cookies);

    // 拦截视频/音频/图片分片，只放行文档、JS 与 API/Manifest 请求
    await context.route('**/*', (route) => {
      const req = route.request();
      const rType = req.resourceType();
      const url = req.url();
      if (rType === 'image' || rType === 'media' || rType === 'font' || /\.oca\.nflxvideo\.net\/range\//i.test(url)) {
        return route.abort();
      }
      return route.continue();
    });

    const page = await context.newPage();
    let manifestResolver = null;
    const capturedByMovieId = new Map();

    await page.exposeFunction('__smdReportManifest', (result) => {
      if (!result || !result.movieId) return;
      const isSupp = /^supplemental$/i.test(String(result.viewableType || '')) || Boolean(result.isSupplemental);
      if (isSupp) return;
      capturedByMovieId.set(String(result.movieId), result);
      if (manifestResolver) {
        manifestResolver(result);
        manifestResolver = null;
      }
    });

    // 与油猴脚本同源的 MSL JSON Hook
    await page.addInitScript(() => {
      const ALL_FORMATS = ['imsc1.1', 'dfxp-ls-sdh', 'webvtt-lssdh-ios8', 'simplesdh'];
      const origParse = JSON.parse;
      const origStringify = JSON.stringify;

      function patchProfiles(root) {
        if (!root || typeof root !== 'object') return;
        const visited = new Set();
        const stack = [root];
        let steps = 0;
        while (stack.length > 0 && steps < 150) {
          const cur = stack.pop();
          steps++;
          if (!cur || typeof cur !== 'object' || visited.has(cur)) continue;
          visited.add(cur);
          if (Array.isArray(cur.profiles)) {
            for (const p of ALL_FORMATS) {
              if (!cur.profiles.includes(p)) cur.profiles.unshift(p);
            }
            if (cur.showAllSubDubTracks != null) cur.showAllSubDubTracks = true;
            cur.preferredTextLocale = 'ja';
          }
          if (!Array.isArray(cur)) {
            for (const k of Object.keys(cur)) {
              const v = cur[k];
              if (v && typeof v === 'object') stack.push(v);
            }
          }
        }
      }

      JSON.stringify = function (data) {
        try {
          if (data && typeof data === 'object') patchProfiles(data);
        } catch (_) {}
        return origStringify.apply(this, arguments);
      };

      JSON.parse = function () {
        const data = origParse.apply(this, arguments);
        try {
          if (data && data.result && (data.result.timedtexttracks || data.result.textTracks) && data.result.movieId) {
            if (typeof window.__smdReportManifest === 'function') {
              window.__smdReportManifest(data.result);
            }
          }
        } catch (_) {}
        return data;
      };
    });

    for (const ep of pendingEpisodes) {
      capturedByMovieId.clear();
      const waitManifest = new Promise((resolve) => {
        manifestResolver = resolve;
        setTimeout(() => {
          if (manifestResolver === resolve) {
            manifestResolver = null;
            resolve(null);
          }
        }, 25_000);
      });

      const watchUrl = `https://www.netflix.com/watch/${ep.episodeId}`;
      await page.goto(watchUrl, { waitUntil: 'domcontentloaded', timeout: 30_000 });

      if (/\/login|\/signup/i.test(page.url())) {
        throw new AuthExpiredError('Netflix 打开播放页时跳转到登录页，Cookie 已失效');
      }

      const manifest = capturedByMovieId.get(ep.episodeId) || (await waitManifest);
      if (!manifest) {
        console.warn(`[netflix] episode ${ep.episodeId} 未在 25s 内捕获到 Manifest（可能地区受限或暂未上架）`);
        continue;
      }

      const tracks = extractTracksFromManifest(manifest, watch.lang_filter || 'ja');
      if (tracks.length === 0) {
        console.warn(`[netflix] episode ${ep.episodeId} 未匹配到日文字幕轨`);
        continue;
      }

      for (const tr of tracks) {
        let srtText = '';
        for (const subUrl of tr.urls) {
          try {
            const resp = await undiciFetch(subUrl, {
              dispatcher,
              headers: { 'User-Agent': USER_AGENT },
              signal: AbortSignal.timeout(30_000),
            });
            if (!resp.ok) continue;
            const rawText = await resp.text();
            if (!rawText || !rawText.trim()) continue;
            srtText = convertSubtitleToSrt(rawText, tr.srcExt, { keepRuby });
            if (srtText.trim()) break;
          } catch (_) {}
        }

        if (!srtText.trim()) continue;

        const baseName =
          ep.type === 'show'
            ? `${sanitizeFilename(titleJa)}.S${pad2(ep.season)}E${pad2(ep.episode)}`
            : sanitizeFilename(titleJa);
        const fileName = `${baseName}.WEBRip.Netflix.${tr.trackKey}.srt`;

        await onSubtitle({
          platform: 'netflix',
          series_id: watch.series_id,
          episode_id: ep.episodeId,
          track_key: tr.trackKey,
          file_name: fileName,
          title_ja: titleJa,
          title_en: titleEn || watch.title_en || null,
          anilist_id: anilistId || watch.anilist_id || null,
          source_url: watch.source_url,
          content_base64: Buffer.from(srtText, 'utf8').toString('base64'),
        });
        fetchedCount += 1;
      }

      await sleep(randomDelayMs());
    }

    // 滚动保活：回写刷新后的 Netflix Cookie
    try {
      const freshCookies = await context.cookies();
      cookieStore.mergeBrowserCookies('netflix', freshCookies);
    } catch (_) {}
  } finally {
    await context.close();
    if (dispatcher) await dispatcher.close();
  }

  return { titleJa, titleEn, anilistId, fetched: fetchedCount, total: meta.episodes.length };
}
