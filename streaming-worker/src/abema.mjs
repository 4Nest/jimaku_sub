// ABEMA（abema.tv）日文字幕自动提取模块（支持整季详情页 /video/title/<id> 与单集页 /video/episode/<id>）
import { ProxyAgent, fetch as undiciFetch } from 'undici';
import { chromium } from 'playwright';
import path from 'node:path';
import fs from 'node:fs';
import { convertSubtitleToSrt, sanitizeFilename } from './converter.mjs';
import { resolveWatchJapaneseMeta } from './title-resolver.mjs';
import {
  buildAbemaManifestUrl,
  buildAbemaVttUrl,
  deriveAbemaSE,
  extractAbemaEpisodeId,
  extractSubtitlePathFromMpd,
} from './abema-utils.mjs';

const USER_AGENT =
  'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

function randomDelayMs(minMs = 800, maxMs = 2000) {
  return Math.floor(minMs + Math.random() * (maxMs - minMs));
}

async function fetchTextWithProxy(url, dispatcher, cookieHeader = '') {
  const headers = {
    'User-Agent': USER_AGENT,
    Accept: '*/*',
    Origin: 'https://abema.tv',
    Referer: 'https://abema.tv/',
  };
  if (cookieHeader) headers.Cookie = cookieHeader;
  const resp = await undiciFetch(url, {
    dispatcher,
    headers,
    signal: AbortSignal.timeout(25_000),
  });
  if (!resp.ok) {
    throw new Error(`HTTP ${resp.status} for ${url}`);
  }
  return resp.text();
}

/**
 * 打开 ABEMA 剧集详情页，提取剧名与所有分集 episodeId
 */
async function discoverAbemaEpisodes({ sourceUrl, titleId, cookieStore, proxyUrl, profileDir }) {
  const abemaProfileDir = path.join(profileDir, 'abema');
  fs.mkdirSync(abemaProfileDir, { recursive: true });
  for (const lockName of ['SingletonLock', 'SingletonSocket', 'SingletonCookie']) {
    try {
      fs.rmSync(path.join(abemaProfileDir, lockName), { force: true });
    } catch (_) {}
  }
  const { cookies } = cookieStore.getSiteCookies(['abema.tv']);

  const chromePath = (process.env.CHROME_EXECUTABLE_PATH || '/usr/bin/google-chrome').trim();
  const useSystemChrome = Boolean(chromePath && fs.existsSync(chromePath));
  const useHeadful = useSystemChrome && Boolean(process.env.DISPLAY);

  const context = await chromium.launchPersistentContext(abemaProfileDir, {
    ...(useSystemChrome ? { executablePath: chromePath } : {}),
    headless: !useHeadful,
    locale: 'ja-JP',
    timezoneId: 'Asia/Tokyo',
    ...(useSystemChrome ? {} : { userAgent: USER_AGENT }),
    proxy: proxyUrl ? { server: proxyUrl } : undefined,
    args: [
      '--disable-blink-features=AutomationControlled',
      '--force-webrtc-ip-handling-policy=disable_non_proxied_udp',
      '--disable-gpu',
      '--no-sandbox',
      '--disable-dev-shm-usage',
    ],
  });

  try {
    await context.clearCookies();
    if (cookies.length > 0) {
      await context.addCookies(cookies);
    }

    await context.route('**/*', (route) => {
      const rType = route.request().resourceType();
      if (rType === 'image' || rType === 'media' || rType === 'font') {
        return route.abort();
      }
      return route.continue();
    });

    const page = await context.newPage();
    await page.goto(sourceUrl, { waitUntil: 'domcontentloaded', timeout: 35_000 });

    // 等待剧名与剧集列表渲染
    await page.waitForSelector('h1', { timeout: 20_000 }).catch(() => {});
    await page.waitForSelector('a[href*="/video/episode/"]', { timeout: 20_000 }).catch(() => {});
    await page.waitForTimeout(2000);

    // 若页面有“もっと見る / すべて見る”或分页滚动，尝试点击与下拉展开全部集数
    for (let step = 0; step < 5; step++) {
      const clicked = await page
        .evaluate(() => {
          const btns = Array.from(document.querySelectorAll('button'));
          const more = btns.find((b) => /もっと見る|すべて見る|エピソード一覧/.test(b.textContent || ''));
          if (more) {
            more.click();
            return true;
          }
          window.scrollTo(0, document.body.scrollHeight);
          return false;
        })
        .catch(() => false);
      await page.waitForTimeout(clicked ? 1800 : 1200);
    }

    const extracted = await page.evaluate((expectedPrefix) => {
      const h1 = document.querySelector('h1');
      const title = (h1 && h1.textContent ? h1.textContent : '').trim();
      const seen = new Set();
      const episodes = [];
      for (const a of document.querySelectorAll('a[href*="/video/episode/"]')) {
        const href = a.href || a.getAttribute('href') || '';
        const m = href.match(/\/video\/episode\/([^/?#]+)/);
        if (!m) continue;
        const epId = m[1];
        if (expectedPrefix && !epId.startsWith(`${expectedPrefix}_`)) continue;
        if (seen.has(epId)) continue;
        seen.add(epId);
        const text = (a.textContent || '').replace(/\s+/g, ' ').trim();
        episodes.push({ episodeId: epId, text });
      }
      return { title, episodes };
    }, titleId || '');

    return extracted;
  } finally {
    await context.close();
  }
}

export async function syncAbemaWatch({
  watch,
  cookieStore,
  proxyUrl,
  profileDir,
  keepRuby = true,
  onSubtitle,
}) {
  const dispatcher = proxyUrl ? new ProxyAgent(proxyUrl) : undefined;
  let fetchedCount = 0;

  try {
    const singleEpId = extractAbemaEpisodeId(watch.source_url) || extractAbemaEpisodeId(watch.series_id);
    let rawTitle = '';
    let episodes = [];

    if (singleEpId) {
      episodes = [{ episodeId: singleEpId, text: '' }];
    } else {
      const discovered = await discoverAbemaEpisodes({
        sourceUrl: watch.source_url,
        titleId: watch.series_id,
        cookieStore,
        proxyUrl,
        profileDir,
      });
      rawTitle = discovered.title || '';
      episodes = discovered.episodes || [];
    }

    const resolved = await resolveWatchJapaneseMeta({
      watch,
      platformTitle: rawTitle,
      dispatcher,
    });
    const titleJa = resolved.titleJa;
    const titleEn = resolved.titleEn;
    const anilistId = resolved.anilistId;

    const alreadySet = new Set(watch.ingested_episodes || []);
    const pending = episodes.filter((ep) => !alreadySet.has(ep.episodeId));
    if (pending.length === 0) {
      return { titleJa, titleEn, anilistId, fetched: 0, total: episodes.length };
    }

    const cookieHeader = cookieStore.getCookieHeader('https://abema.tv/').header;

    for (const ep of pending) {
      let mpdText = '';
      try {
        mpdText = await fetchTextWithProxy(buildAbemaManifestUrl(ep.episodeId), dispatcher, cookieHeader);
      } catch (err) {
        console.warn(`[abema] episode ${ep.episodeId} manifest fetch skipped: ${err.message}`);
        continue;
      }

      const subPath = extractSubtitlePathFromMpd(mpdText);
      if (!subPath) {
        console.warn(`[abema] episode ${ep.episodeId} 无外挂 WebVTT 字幕轨`);
        continue;
      }

      let vttText = '';
      try {
        vttText = await fetchTextWithProxy(buildAbemaVttUrl(subPath), dispatcher, '');
      } catch (err) {
        console.warn(`[abema] episode ${ep.episodeId} vtt download failed: ${err.message}`);
        continue;
      }

      const srtText = convertSubtitleToSrt(vttText, 'vtt', { keepRuby });
      if (!srtText.trim()) continue;

      const se = deriveAbemaSE(ep.episodeId);
      const fileName = `${sanitizeFilename(titleJa)}.${se}.WEBRip.Abema.ja[cc].srt`;

      await onSubtitle({
        platform: 'abema',
        series_id: watch.series_id,
        episode_id: ep.episodeId,
        track_key: 'ja[cc]',
        file_name: fileName,
        title_ja: titleJa,
        title_en: titleEn || watch.title_en || null,
        anilist_id: anilistId || watch.anilist_id || null,
        source_url: watch.source_url,
        content_base64: Buffer.from(srtText, 'utf8').toString('base64'),
      });
      fetchedCount += 1;

      await sleep(randomDelayMs());
    }

    return { titleJa, titleEn, anilistId, fetched: fetchedCount, total: episodes.length };
  } finally {
    if (dispatcher) await dispatcher.close();
  }
}
