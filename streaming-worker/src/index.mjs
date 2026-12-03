// 流媒体日字自动抓取 Worker 入口：动态单条周期 + 手动追更（Netflix / Amazon / TVer / ABEMA）+ 完结番 ZIP 合集打包 + Cookie 滚动保活
import http from 'node:http';
import fs from 'node:fs';
import { ManualCookieStore, PLATFORM_DOMAINS } from './cookies.mjs';
import { AuthExpiredError, syncNetflixWatch } from './netflix.mjs';
import { syncAmazonWatch } from './amazon.mjs';
import { syncAbemaWatch } from './abema.mjs';
import { syncTverWatch } from './tver.mjs';
import { buildZipBuffer } from './zip-utils.mjs';
import { sanitizeFilename } from './converter.mjs';
import { syncFromCookieCloud } from './cookiecloud-client.mjs';
import { probeProxyGeo, verifyPlatformCookies } from './cookie-verify.mjs';
import {
  computeNextWakeDelaySec,
  effectiveWatchIntervalSec,
  isWatchDue,
} from './schedule-utils.mjs';

const INGEST_BASE_URL = (process.env.INGEST_BASE_URL || 'http://jimaku-subscriber:8080').replace(/\/+$/, '');
const INGEST_TOKEN = (process.env.INGEST_TOKEN || '').trim();
const TRIGGER_PORT = parseInt(process.env.WORKER_PORT || '8090', 10) || 8090;
const PROFILE_DIR = process.env.WORKER_PROFILE_DIR || '/app/profile';
const KEEP_RUBY = (process.env.KEEP_RUBY || 'true').toLowerCase() !== 'false';

const STREAMING_PROXY = (process.env.STREAMING_PROXY || '').trim();
const NETFLIX_PROXY = (process.env.NETFLIX_PROXY || STREAMING_PROXY).trim();
const AMAZON_PROXY = (process.env.AMAZON_PROXY || STREAMING_PROXY).trim();
const ABEMA_PROXY = (process.env.ABEMA_PROXY || STREAMING_PROXY).trim();
const TVER_PROXY = (process.env.TVER_PROXY || STREAMING_PROXY).trim();

if (!INGEST_TOKEN) {
  console.error('[worker] INGEST_TOKEN is required');
  process.exit(1);
}

const COOKIES_FILE = (process.env.COOKIES_FILE || `${PROFILE_DIR}/cookies.txt`).trim();
const cookieStore = new ManualCookieStore({ cookiesFile: COOKIES_FILE });

const pausedPlatformFingerprint = new Map();
let intervalSec = Math.max(60, Math.min(86400, parseInt(process.env.WORKER_INTERVAL_SECONDS || '1200', 10) || 1200));
let running = false;
let shuttingDown = false;
let pendingRescan = false;
let lastCycleAt = null;
let nextCycleAt = null;
let scheduleTimer = null;
let cookieCloudConfig = { enabled: false, server_url: '', uuid: '', password: '' };
let lastCookieCloudSyncAt = null;
let lastCookieCloudError = null;

function proxyForPlatform(platform) {
  const p = String(platform || '').toLowerCase();
  if (p === 'netflix') return NETFLIX_PROXY;
  if (p === 'amazon') return AMAZON_PROXY;
  if (p === 'abema') return ABEMA_PROXY;
  if (p === 'tver') return TVER_PROXY;
  return STREAMING_PROXY;
}

function platformDisplayName(platform) {
  return { netflix: 'Netflix', amazon: 'Amazon', abema: 'Abema', tver: 'TVer' }[platform] || platform;
}

function rescheduleNextCycle(watches = null) {
  if (scheduleTimer) {
    clearTimeout(scheduleTimer);
    scheduleTimer = null;
  }
  if (shuttingDown) return;
  const nowMs = Date.now();
  const delaySec = computeNextWakeDelaySec(watches, intervalSec, nowMs, pausedPlatformFingerprint);
  nextCycleAt = new Date(nowMs + delaySec * 1000).toISOString();
  console.log(`[worker] next scheduled wake in ${delaySec}s (${nextCycleAt})`);
  scheduleTimer = setTimeout(() => {
    void runCheckCycle('scheduled');
  }, delaySec * 1000);
}

async function recomputeScheduleFromMaster() {
  if (running || shuttingDown) return;
  try {
    const watches = await apiRequest('GET', '/api/watches');
    const nowMs = Date.now();
    if (
      Array.isArray(watches) &&
      watches.some((w) => isWatchDue(w, intervalSec, nowMs) && !pausedPlatformFingerprint.has(String(w.platform || '').toLowerCase()))
    ) {
      void runCheckCycle('scheduled');
      return;
    }
    rescheduleNextCycle(watches);
  } catch (_) {
    rescheduleNextCycle(null);
  }
}

async function apiRequest(method, apiPath, body) {
  const res = await fetch(`${INGEST_BASE_URL}${apiPath}`, {
    method,
    headers: {
      Authorization: `Bearer ${INGEST_TOKEN}`,
      ...(body !== undefined ? { 'Content-Type': 'application/json' } : {}),
    },
    body: body !== undefined ? JSON.stringify(body) : undefined,
    signal: AbortSignal.timeout(90_000),
  });
  if (!res.ok) {
    const txt = await res.text().catch(() => '');
    throw new Error(`Ingest API ${method} ${apiPath} -> HTTP ${res.status}: ${txt.slice(0, 200)}`);
  }
  if (res.status === 204) return null;
  return res.json();
}

async function syncConfigFromMaster() {
  try {
    const cfg = await apiRequest('GET', '/api/worker-config');
    const next = Number(cfg && cfg.worker_interval_seconds);
    if (Number.isFinite(next) && next >= 60 && next <= 86400 && next !== intervalSec) {
      console.log(`[worker] synced dynamic interval from master: ${intervalSec}s -> ${next}s`);
      intervalSec = Math.round(next);
    }
    if (cfg && cfg.cookiecloud && typeof cfg.cookiecloud === 'object') {
      cookieCloudConfig = {
        enabled: Boolean(cfg.cookiecloud.enabled),
        server_url: String(cfg.cookiecloud.server_url || '').trim(),
        uuid: String(cfg.cookiecloud.uuid || '').trim(),
        password: String(cfg.cookiecloud.password || '').trim(),
      };
    }
  } catch (_) {}
}

async function performCookieCloudSync(overrideCfg = null) {
  const cfg = overrideCfg || cookieCloudConfig;
  const res = await syncFromCookieCloud({
    serverUrl: cfg.server_url,
    uuid: cfg.uuid,
    password: cfg.password,
    cookieStore,
  });
  lastCookieCloudSyncAt = new Date().toISOString();
  lastCookieCloudError = null;
  for (const plat of res.updated_platforms || []) {
    pausedPlatformFingerprint.delete(plat);
  }
  console.log(
    `[cookiecloud] synced domains=${res.total_domains} nf=${res.synced.netflix} amzn=${res.synced.amazon} abema=${res.synced.abema}`
  );
  return res;
}

async function sendAlert(platform, message) {
  try {
    await apiRequest('POST', '/api/alert', { platform, message });
  } catch (err) {
    console.error('[worker] failed to send alert:', err.message);
  }
}

async function runCheckCycle(reason = 'scheduled', targetWatchId = null) {
  if (shuttingDown) return;
  if (running) {
    pendingRescan = true;
    console.log(`[worker] check already running, queued rescan (${reason})`);
    return;
  }
  running = true;
  if (scheduleTimer) {
    clearTimeout(scheduleTimer);
    scheduleTimer = null;
  }
  console.log(`[worker] starting check cycle (${reason})...`);
  let latestWatches = null;
  try {
    await syncConfigFromMaster();
    if (
      cookieCloudConfig.enabled &&
      cookieCloudConfig.server_url &&
      cookieCloudConfig.uuid &&
      cookieCloudConfig.password
    ) {
      try {
        await performCookieCloudSync();
      } catch (ccErr) {
        lastCookieCloudError = ccErr.message;
        console.warn(`[cookiecloud] auto-sync failed: ${ccErr.message}`);
      }
    }
    const watches = await apiRequest('GET', '/api/watches');
    latestWatches = Array.isArray(watches) ? watches : [];
    if (latestWatches.length === 0) {
      console.log('[worker] no enabled streaming watches');
      return;
    }

    const respectPerWatchSchedule = reason === 'scheduled' && targetWatchId === null;
    for (const watch of latestWatches) {
      if (shuttingDown) break;
      if (targetWatchId !== null && Number(watch.id) !== Number(targetWatchId)) continue;

      if (respectPerWatchSchedule && !isWatchDue(watch, intervalSec, Date.now())) {
        const eff = effectiveWatchIntervalSec(watch, intervalSec);
        console.log(`[worker] skipping #${watch.id} (${watch.platform}) — not due yet (interval=${eff}s)`);
        continue;
      }

      const platform = String(watch.platform || '').toLowerCase();
      const domains = PLATFORM_DOMAINS[platform] || [];

      if (domains.length > 0) {
        const pausedFp = pausedPlatformFingerprint.get(platform);
        if (pausedFp !== undefined) {
          const currentFp = cookieStore.getSiteFingerprint(domains);
          if (currentFp && currentFp !== pausedFp) {
            console.log(`[worker] ${platform} cookies updated (${pausedFp} -> ${currentFp}), resuming`);
            pausedPlatformFingerprint.delete(platform);
          } else {
            console.log(`[worker] skipping ${platform} watch #${watch.id} (waiting for manual cookie update)`);
            continue;
          }
        }
      }

      const bundleEntries = [];
      const bundleEpisodeIds = new Set();

      const onSubtitle = async (payload) => {
        if (watch.bundle_zip) {
          bundleEntries.push({
            name: payload.file_name,
            data: Buffer.from(payload.content_base64, 'base64'),
          });
          bundleEpisodeIds.add(payload.episode_id);
          return;
        }
        const resp = await apiRequest('POST', '/api/ingest', payload);
        console.log(`[worker] ingested ${payload.file_name} -> ${resp && resp.status}`);
      };

      try {
        let result;
        if (platform === 'netflix') {
          result = await syncNetflixWatch({
            watch,
            cookieStore,
            proxyUrl: NETFLIX_PROXY,
            profileDir: PROFILE_DIR,
            keepRuby: KEEP_RUBY,
            onSubtitle,
          });
        } else if (platform === 'amazon') {
          result = await syncAmazonWatch({
            watch,
            cookieStore,
            proxyUrl: AMAZON_PROXY,
            profileDir: PROFILE_DIR,
            keepRuby: KEEP_RUBY,
            onSubtitle,
          });
        } else if (platform === 'abema') {
          result = await syncAbemaWatch({
            watch,
            cookieStore,
            proxyUrl: ABEMA_PROXY,
            profileDir: PROFILE_DIR,
            keepRuby: KEEP_RUBY,
            onSubtitle,
          });
        } else if (platform === 'tver') {
          result = await syncTverWatch({
            watch,
            proxyUrl: TVER_PROXY,
            keepRuby: KEEP_RUBY,
            onSubtitle,
          });
        } else {
          continue;
        }

        if (watch.bundle_zip && bundleEntries.length > 0) {
          const finalTitle = result.titleJa || watch.title_ja || watch.series_id;
          const zipBuf = buildZipBuffer(bundleEntries);
          const zipName = `${sanitizeFilename(finalTitle)}.WEBRip.${platformDisplayName(platform)}.ja[cc].zip`;
          const bResp = await apiRequest('POST', '/api/ingest-bundle', {
            platform,
            series_id: watch.series_id,
            watch_id: watch.id,
            episode_ids: Array.from(bundleEpisodeIds),
            file_name: zipName,
            title_ja: finalTitle,
            title_en: result.titleEn || watch.title_en || null,
            anilist_id: result.anilistId || watch.anilist_id || null,
            source_url: watch.source_url,
            content_base64: zipBuf.toString('base64'),
            disable_after_push: true,
          });
          console.log(`[worker] bundled ${bundleEntries.length} files into ${zipName} -> ${bResp && bResp.status}`);
        }

        pausedPlatformFingerprint.delete(platform);
        watch.last_checked_at = new Date().toISOString();
        await apiRequest('POST', `/api/watches/${watch.id}/status`, {
          title_ja: result.titleJa || null,
          title_en: result.titleEn || null,
          anilist_id: result.anilistId || null,
          last_error: null,
        });
        console.log(
          `[worker] ${platform} #${watch.id} (${result.titleJa}): fetched=${result.fetched}, total=${result.total}`
        );
      } catch (err) {
        const msg = err && err.message ? err.message : String(err);
        console.error(`[worker] ${platform} #${watch.id} failed: ${msg}`);
        watch.last_checked_at = new Date().toISOString();
        await apiRequest('POST', `/api/watches/${watch.id}/status`, {
          title_ja: null,
          title_en: null,
          last_error: msg.slice(0, 240),
        }).catch(() => {});

        if (err instanceof AuthExpiredError && domains.length > 0) {
          const fp = cookieStore.getSiteFingerprint(domains);
          pausedPlatformFingerprint.set(platform, fp);
          await sendAlert(
            platform,
            `${msg}\n已暂停 ${platform} 自动轮询；请在管理后台 WebUI 更新 ${platform} Cookie 后将自动恢复。`
          );
        }
      }
    }
  } catch (err) {
    console.error('[worker] check cycle error:', err.message);
  } finally {
    running = false;
    lastCycleAt = new Date().toISOString();
    try {
      fs.writeFileSync('/tmp/worker_heartbeat', 'ok');
    } catch (_) {}
    if (pendingRescan && !shuttingDown) {
      pendingRescan = false;
      setImmediate(() => {
        void runCheckCycle('queued-rescan');
      });
    } else {
      rescheduleNextCycle(latestWatches);
    }
  }
}

function readJsonBody(req) {
  return new Promise((resolve) => {
    let raw = '';
    req.on('data', (chunk) => {
      if (raw.length < 64 * 1024) raw += chunk;
    });
    req.on('end', () => {
      if (!raw.trim()) return resolve({});
      try {
        resolve(JSON.parse(raw));
      } catch (_) {
        resolve({});
      }
    });
    req.on('error', () => resolve({}));
  });
}

function checkBearer(req, res) {
  const auth = String(req.headers.authorization || '');
  if (auth !== `Bearer ${INGEST_TOKEN}`) {
    res.writeHead(401, { 'Content-Type': 'text/plain' });
    res.end('unauthorized');
    return false;
  }
  return true;
}

function startHttpServer() {
  const server = http.createServer(async (req, res) => {
    const u = new URL(req.url || '/', 'http://localhost');
    if (u.pathname === '/health') {
      res.writeHead(200, { 'Content-Type': 'text/plain' });
      res.end('ok');
      return;
    }

    if (req.method === 'GET' && u.pathname === '/status') {
      if (!checkBearer(req, res)) return;
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(
        JSON.stringify({
          running,
          pending_rescan: pendingRescan,
          interval_seconds: intervalSec,
          last_cycle_at: lastCycleAt,
          next_cycle_at: nextCycleAt,
          paused_platforms: Array.from(pausedPlatformFingerprint.keys()),
          cookies: cookieStore.inspectPlatforms(),
          cookiecloud: {
            enabled: cookieCloudConfig.enabled,
            configured: Boolean(
              cookieCloudConfig.server_url && cookieCloudConfig.uuid && cookieCloudConfig.password
            ),
            last_sync_at: lastCookieCloudSyncAt,
            last_error: lastCookieCloudError,
          },
        })
      );
      return;
    }

    if (req.method === 'GET' && u.pathname === '/proxy/geo') {
      if (!checkBearer(req, res)) return;
      const geo = await probeProxyGeo(STREAMING_PROXY);
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify(geo));
      return;
    }

    if (req.method === 'POST' && u.pathname === '/cookies/verify') {
      if (!checkBearer(req, res)) return;
      const body = await readJsonBody(req);
      const platform = String((body && body.platform) || '').toLowerCase();
      try {
        const result = await verifyPlatformCookies(platform, cookieStore, proxyForPlatform(platform));
        if (result.valid && result.jp_unlocked !== false) {
          pausedPlatformFingerprint.delete(platform);
        }
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify(result));
      } catch (err) {
        res.writeHead(400, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ error: err.message }));
      }
      return;
    }

    if (req.method === 'POST' && u.pathname === '/cookiecloud/sync') {
      if (!checkBearer(req, res)) return;
      const body = await readJsonBody(req);
      await syncConfigFromMaster();
      const override =
        body && body.server_url && body.uuid && body.password
          ? {
              server_url: String(body.server_url),
              uuid: String(body.uuid),
              password: String(body.password),
            }
          : null;
      try {
        const result = await performCookieCloudSync(override);
        if (body && body.trigger === true) {
          void runCheckCycle('cookiecloud-sync');
        }
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(
          JSON.stringify({
            ...result,
            cookies: cookieStore.inspectPlatforms(),
          })
        );
      } catch (err) {
        lastCookieCloudError = err.message;
        res.writeHead(502, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ error: err.message }));
      }
      return;
    }

    if (req.method === 'POST' && u.pathname === '/config') {
      if (!checkBearer(req, res)) return;
      const body = await readJsonBody(req);
      if (body && body.interval_seconds !== undefined && body.interval_seconds !== null) {
        const next = Number(body.interval_seconds);
        if (!Number.isFinite(next) || next < 60 || next > 86400) {
          res.writeHead(400, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({ error: 'interval_seconds must be 60..86400' }));
          return;
        }
        intervalSec = Math.round(next);
        console.log(`[worker] interval updated dynamically to ${intervalSec}s`);
      }
      await syncConfigFromMaster();
      if (!running) {
        void recomputeScheduleFromMaster();
      }
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ ok: true, interval_seconds: intervalSec }));
      return;
    }

    if (req.method === 'POST' && u.pathname === '/resume') {
      if (!checkBearer(req, res)) return;
      const body = await readJsonBody(req);
      const platform = body && body.platform ? String(body.platform).toLowerCase() : '';
      if (platform && platform !== 'all') {
        pausedPlatformFingerprint.delete(platform);
      } else {
        pausedPlatformFingerprint.clear();
      }
      const trigger = body && body.trigger === true;
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(
        JSON.stringify({
          resumed: platform || 'all',
          paused_platforms: Array.from(pausedPlatformFingerprint.keys()),
          triggered: trigger,
          queued: trigger && running,
        })
      );
      if (trigger) {
        void runCheckCycle('resume');
      }
      return;
    }

    if (req.method === 'POST' && u.pathname === '/trigger') {
      if (!checkBearer(req, res)) return;
      const body = await readJsonBody(req);
      const watchId = body && body.watch_id ? Number(body.watch_id) : null;
      res.writeHead(202, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ accepted: true, busy: running, queued: running }));
      void runCheckCycle('trigger', Number.isFinite(watchId) ? watchId : null);
      return;
    }

    res.writeHead(404);
    res.end('not found');
  });

  server.listen(TRIGGER_PORT, '0.0.0.0', () => {
    console.log(`[worker] control HTTP listening on 0.0.0.0:${TRIGGER_PORT}`);
  });
  return server;
}

fs.mkdirSync(PROFILE_DIR, { recursive: true });
fs.writeFileSync('/tmp/worker_heartbeat', 'ok');
const server = startHttpServer();

setTimeout(() => {
  void runCheckCycle('startup');
}, 10_000);

for (const sig of ['SIGTERM', 'SIGINT']) {
  process.on(sig, () => {
    console.log(`[worker] received ${sig}, shutting down...`);
    shuttingDown = true;
    if (scheduleTimer) clearTimeout(scheduleTimer);
    server.close(() => process.exit(0));
  });
}
