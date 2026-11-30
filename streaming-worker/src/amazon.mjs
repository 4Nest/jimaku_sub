// Amazon Prime Video（日区 amazon.co.jp / primevideo.com）日文字幕自动提取模块
import { ProxyAgent, fetch as undiciFetch } from 'undici';
import { chromium } from 'playwright';
import path from 'node:path';
import fs from 'node:fs';
import { convertSubtitleToSrt, sanitizeFilename } from './converter.mjs';
import { AuthExpiredError } from './netflix.mjs';

const USER_AGENT =
  'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';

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

function pad2(n, digits = 2) {
  return String(n).padStart(digits, '0');
}

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

function randomDelayMs(minMs = 2000, maxMs = 4500) {
  return Math.floor(minMs + Math.random() * (maxMs - minMs));
}

function extractPropsFromJson(data) {
  if (data && data.init && data.init.preparations && data.init.preparations.body) {
    const body = data.init.preparations.body;
    if (body.atf && body.btf) return body;
  }
  if (data && data.props && data.props.body && data.props.body[0]) {
    return data.props.body[0].props;
  }
  return null;
}

function extractActionsFromEntry(action) {
  if (!action) return null;
  if (action.primaryActions) return action.primaryActions;
  if (action.playbackActions) return action.playbackActions;
  return null;
}

function findEnvelope(actionData) {
  if (Array.isArray(actionData)) {
    for (const action of actionData) {
      if (action && action.payload && action.payload.playback && action.payload.playback.playbackEnvelope) {
        return action.payload.playback.playbackEnvelope;
      }
    }
  } else if (actionData && actionData.main && Array.isArray(actionData.main.children)) {
    for (const child of actionData.main.children) {
      if (child && child.playbackEnvelope) {
        return child.playbackEnvelope;
      }
    }
  }
  return null;
}

/**
 * 解析 Amazon 页面内嵌 JSON 与 getDetailWidgets 返回的剧集列表及 playbackEnvelope
 */
function parseAmazonCatalog(scriptJsons, extraWidgets) {
  const infoMap = new Map();
  let mainTitle = '';
  let mainSeason = 1;
  let mainDigits = 2;
  let hasIncomplete = false;
  let pageTitleId = '';

  const ingestDetail = (pId, state, id, details) => {
    if (!details || infoMap.has(id)) return;
    const type = details.titleType;
    if (type === 'movie') {
      infoMap.set(id, { id, type: 'movie', title: details.title || '', year: details.releaseYear });
      if (!mainTitle && details.title) mainTitle = details.title;
    } else if (type === 'episode') {
      infoMap.set(id, {
        id,
        type: 'episode',
        title: details.title || '',
        episode: Number(details.episodeNumber || 1),
        show: pId,
      });
    } else if (type === 'season') {
      const seasonNum = Number(details.seasonNumber || 1);
      const showTitle = details.parentTitle || details.title || '';
      let digits = 2;
      if (pId === id && state && state.episodeList) {
        const total = Number(state.episodeList.totalCardSize || 0);
        const loaded = Array.isArray(state.episodeList.cardTitleIds) ? state.episodeList.cardTitleIds.length : 0;
        if (total >= 100) digits = 3;
        if (total > loaded) hasIncomplete = true;
      }
      infoMap.set(id, { id, type: 'season', title: showTitle, season: seasonNum, digits });
      if (pId === id || !mainTitle) {
        if (showTitle) mainTitle = showTitle;
        mainSeason = seasonNum;
        mainDigits = digits;
      }
    }
  };

  for (const raw of scriptJsons) {
    let parsed;
    try {
      parsed = JSON.parse(raw);
    } catch (_) {
      continue;
    }
    const props = extractPropsFromJson(parsed);
    if (!props || !props.btf || !props.btf.state || !props.btf.state.detail) continue;

    pageTitleId = props.btf.state.pageTitleId || pageTitleId;
    for (const [id, details] of Object.entries(props.btf.state.detail.detail || {})) {
      ingestDetail(pageTitleId, props.btf.state, id, details);
    }
    const atfActions = (props.atf && props.atf.state && props.atf.state.action && props.atf.state.action.atf) || {};
    const btfActions = (props.btf && props.btf.state && props.btf.state.action && props.btf.state.action.btf) || {};
    for (const [id, act] of [...Object.entries(atfActions), ...Object.entries(btfActions)]) {
      const info = infoMap.get(id);
      if (!info || info.envelope) continue;
      const env = findEnvelope(extractActionsFromEntry(act));
      if (env) info.envelope = env;
    }
  }

  for (const data of extraWidgets || []) {
    if (data && data.widgets && data.widgets.episodeList && Array.isArray(data.widgets.episodeList.episodes)) {
      const pId = (data.widgets.pageContext && data.widgets.pageContext.pageTitleId) || pageTitleId;
      for (const ep of data.widgets.episodeList.episodes) {
        ingestDetail(pId, {}, ep.titleID, ep.detail);
        const info = infoMap.get(ep.titleID);
        if (info && !info.envelope) {
          const env = findEnvelope(extractActionsFromEntry(ep.action));
          if (env) info.envelope = env;
        }
      }
    }
    if (data && Array.isArray(data.entities)) {
      for (const entity of data.entities) {
        if (entity.titleID && entity.detail) {
          ingestDetail(pageTitleId, {}, entity.titleID, entity.detail);
        }
        if (entity.titleID && entity.action) {
          const info = infoMap.get(entity.titleID);
          if (info && !info.envelope) {
            const env = findEnvelope(extractActionsFromEntry(entity.action));
            if (env) info.envelope = env;
          }
        }
      }
    }
  }

  const items = [];
  for (const info of infoMap.values()) {
    if ((info.type === 'movie' || info.type === 'episode') && info.envelope) {
      const seasonInfo = info.show ? infoMap.get(info.show) : null;
      items.push({
        episodeId: info.id,
        type: info.type,
        showTitle: (seasonInfo && seasonInfo.title) || mainTitle || info.title,
        season: (seasonInfo && seasonInfo.season) || mainSeason || 1,
        digits: (seasonInfo && seasonInfo.digits) || mainDigits || 2,
        episode: info.episode || 1,
        epTitle: info.title || '',
        year: info.year,
        envelope: info.envelope,
      });
    }
  }

  items.sort((a, b) => a.season - b.season || a.episode - b.episode);
  return { title: mainTitle, items, hasIncomplete };
}

export async function syncAmazonWatch({
  watch,
  cookieStore,
  proxyUrl,
  profileDir,
  keepRuby = true,
  onSubtitle,
}) {
  const amznProfileDir = path.join(profileDir, 'amazon');
  fs.mkdirSync(amznProfileDir, { recursive: true });
  for (const lockName of ['SingletonLock', 'SingletonSocket', 'SingletonCookie']) {
    try {
      fs.rmSync(path.join(amznProfileDir, lockName), { force: true });
    } catch (_) {}
  }
  const { cookies } = cookieStore.getSiteCookies(['amazon.co.jp', 'primevideo.com']);
  if (cookies.length === 0) {
    throw new AuthExpiredError('本地 cookies.txt 缺少 amazon.co.jp / primevideo.com 登录 Cookie');
  }

  const chromePath = (process.env.CHROME_EXECUTABLE_PATH || '/usr/bin/google-chrome').trim();
  const useSystemChrome = Boolean(chromePath && fs.existsSync(chromePath));
  const useHeadful = useSystemChrome && Boolean(process.env.DISPLAY);

  const context = await chromium.launchPersistentContext(amznProfileDir, {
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

  const dispatcher = proxyUrl ? new ProxyAgent(proxyUrl) : undefined;
  let fetchedCount = 0;

  try {
    await context.clearCookies();
    await context.addCookies(cookies);

    await context.route('**/*', (route) => {
      const rType = route.request().resourceType();
      if (rType === 'image' || rType === 'media' || rType === 'font') {
        return route.abort();
      }
      return route.continue();
    });

    const page = await context.newPage();
    let playbackInfoUrl = null;
    const extraWidgets = [];

    page.on('request', (req) => {
      const u = req.url();
      if (!playbackInfoUrl && u.includes('/GetVodPlaybackResources?')) {
        playbackInfoUrl = u;
      }
    });

    page.on('response', async (resp) => {
      const u = resp.url();
      if (u.includes('/getDetailWidgets?') || u.includes('/api/enrichItemMetadata?')) {
        try {
          const json = await resp.json();
          extraWidgets.push(json);
        } catch (_) {}
      }
    });

    await page.goto(watch.source_url, { waitUntil: 'domcontentloaded', timeout: 35_000 });
    await page.waitForTimeout(3500);

    if (/\/ap\/signin/i.test(page.url())) {
      throw new AuthExpiredError('Amazon 打开详情页时跳转到登录页，Cookie 已失效');
    }

    const extractScripts = () =>
      page.evaluate(() =>
        Array.from(document.querySelectorAll('script[type="application/json"], script[type="text/template"]')).map(
          (el) => el.textContent || ''
        )
      );

    let catalog = parseAmazonCatalog(await extractScripts(), extraWidgets);

    // 若剧集超过首屏分页，滚动到底部加载剩余集数（最多 3 次）
    for (let scrollTry = 0; scrollTry < 3 && catalog.hasIncomplete; scrollTry++) {
      await page.evaluate(() => window.scrollTo(0, document.body.scrollHeight));
      await page.waitForTimeout(2500);
      catalog = parseAmazonCatalog(await extractScripts(), extraWidgets);
    }

    const titleJa = watch.title_ja || catalog.title || watch.series_id;
    const alreadySet = new Set(watch.ingested_episodes || []);
    let pendingItems = catalog.items.filter((it) => !alreadySet.has(it.episodeId));

    if (pendingItems.length === 0) {
      return { titleJa, fetched: 0, total: catalog.items.length };
    }

    // 防刷屏基线保护：自动发现的多季/长番首次抓取 (>16 集) 时，历史旧集静默入去重表，仅推送最新 1 集
    if (watch.auto_managed && !watch.bundle_zip && alreadySet.size === 0 && pendingItems.length > 16) {
      const older = pendingItems.slice(0, -1);
      for (const oldItem of older) {
        await onSubtitle({
          platform: 'amazon',
          series_id: watch.series_id,
          episode_id: oldItem.episodeId,
          track_key: 'ja[cc]',
          file_name: `${sanitizeFilename(titleJa)}.S${pad2(oldItem.season)}E${pad2(oldItem.episode, oldItem.digits)}.baseline`,
          title_ja: titleJa,
          title_en: watch.title_en || null,
          anilist_id: watch.anilist_id || null,
          source_url: watch.source_url,
          content_base64: '',
          silent_baseline: true,
        });
      }
      pendingItems = pendingItems.slice(-1);
      console.log(`[amazon] auto_managed baseline: skipped ${older.length} old eps for ${titleJa}, fetching latest ep`);
    }

    // 若详情页尚未自然触发 GetVodPlaybackResources，则从页面脚本或正确的 atv-ps 端点推导
    if (!playbackInfoUrl) {
      await page.waitForTimeout(3000);
    }
    if (!playbackInfoUrl) {
      const host = new URL(page.url()).hostname;
      const isJp = host.includes('amazon.co.jp');
      const apiOrigin = isJp ? 'https://atv-ps-fe.amazon.co.jp' : 'https://atv-ps.primevideo.com';
      const marketplace = isJp ? 'A1VC38T7YXB528' : 'ATVPDKIKX0DER';
      playbackInfoUrl = `${apiOrigin}/cdp/catalog/GetVodPlaybackResources?deviceID=web-${Date.now()}&deviceTypeID=AOAGZA014O5RE&gascEnabled=true&marketplaceID=${marketplace}&uxLocale=ja_JP&firmware=1&playerType=html5&operatingSystemName=Mac+OS+X&resourceUsage=ImmediateConsumption&consumptionType=Streaming&desiredResources=TimedTextUrls&titleId=${encodeURIComponent(
        pendingItems[0].episodeId
      )}`;
    }

    const matchLang = buildLangMatcher(watch.lang_filter || 'ja');

    for (const item of pendingItems) {
      const subResult = await page.evaluate(
        async ({ url, envelope }) => {
          const r = await fetch(url, {
            credentials: 'include',
            method: 'POST',
            mode: 'cors',
            body: JSON.stringify({
              globalParameters: {
                deviceCapabilityFamily: 'WebPlayer',
                playbackEnvelope: envelope,
              },
              timedTextUrlsRequest: {
                supportedTimedTextFormats: ['TTMLv2', 'DFXP'],
              },
            }),
          });
          const text = await r.text();
          try {
            return JSON.parse(text);
          } catch (_) {
            return { _nonJsonStatus: r.status, _snippet: text.slice(0, 120) };
          }
        },
        { url: playbackInfoUrl, envelope: item.envelope }
      );

      if (subResult && subResult._nonJsonStatus) {
        console.warn(`[amazon] episode ${item.episodeId} non-JSON response HTTP ${subResult._nonJsonStatus}`);
        continue;
      }

      if (subResult && subResult.globalError) {
        if (subResult.globalError.code === 'PlaybackEnvelope.Expired') {
          throw new AuthExpiredError('Amazon PlaybackEnvelope 已过期，请检查登录态');
        }
        console.warn(`[amazon] episode ${item.episodeId} globalError:`, JSON.stringify(subResult.globalError));
        continue;
      }

      const timed = subResult && subResult.timedTextUrls && subResult.timedTextUrls.result;
      if (!timed) continue;

      const allSubs = [].concat(timed.subtitleUrls || [], timed.forcedNarrativeUrls || []);
      const usedKeys = new Set();

      for (const s of allSubs) {
        let lang = s.languageCode || 'und';
        if (s.subtype && s.subtype !== 'Dialog') lang += `[${s.subtype}]`;
        if (s.type === 'Sdh') lang += '[cc]';
        else if (s.type === 'ForcedNarrative') {
          if (!String(watch.lang_filter || '').toLowerCase().includes('forced')) continue;
          lang += '-forced';
        } else if (s.type === 'SubtitleMachineGenerated') {
          lang += '[machine-generated]';
        }

        if (!matchLang(lang)) continue;

        let trackKey = lang;
        for (let i = 2; usedKeys.has(trackKey); i++) {
          trackKey = `${lang}_${i}`;
        }
        usedKeys.add(trackKey);

        const dlResp = await undiciFetch(s.url, {
          dispatcher,
          headers: { 'User-Agent': USER_AGENT },
          signal: AbortSignal.timeout(30_000),
        });
        if (!dlResp.ok) continue;
        const rawXml = await dlResp.text();
        if (!rawXml || !rawXml.trim()) continue;

        const srtText = convertSubtitleToSrt(rawXml, s.format || 'ttml2', { keepRuby });
        if (!srtText.trim()) continue;

        const baseName =
          item.type === 'episode'
            ? `${sanitizeFilename(titleJa)}.S${pad2(item.season)}E${pad2(item.episode, item.digits)}`
            : sanitizeFilename(titleJa + (item.year ? `.${item.year}` : ''));
        const fileName = `${baseName}.WEBRip.Amazon.${trackKey}.srt`;

        await onSubtitle({
          platform: 'amazon',
          series_id: watch.series_id,
          episode_id: item.episodeId,
          track_key: trackKey,
          file_name: fileName,
          title_ja: titleJa,
          title_en: watch.title_en || null,
          anilist_id: watch.anilist_id || null,
          source_url: watch.source_url,
          content_base64: Buffer.from(srtText, 'utf8').toString('base64'),
        });
        fetchedCount += 1;
      }

      await sleep(randomDelayMs());
    }

    // 滚动保活：回写刷新后的 Amazon Cookie
    try {
      const freshCookies = await context.cookies();
      cookieStore.mergeBrowserCookies('amazon', freshCookies);
    } catch (_) {}

    return { titleJa, fetched: fetchedCount, total: catalog.items.length };
  } finally {
    await context.close();
    if (dispatcher) await dispatcher.close();
  }
}
