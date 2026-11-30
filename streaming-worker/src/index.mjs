// 流媒体日字自动抓取 Worker 入口：动态单条周期 + TVer 免登全量 + 当季新番自动发现 + 完结番 ZIP 合集打包 + Cookie 滚动保活
import http from 'node:http';
import fs from 'node:fs';
import { ManualCookieStore, PLATFORM_DOMAINS } from './cookies.mjs';
import { AuthExpiredError, syncNetflixWatch } from './netflix.mjs';
import { syncAmazonWatch } from './amazon.mjs';
import { syncAbemaWatch } from './abema.mjs';
import { syncTverAutoAll, syncTverWatch } from './tver.mjs';
import { runSeasonalDiscovery } from './discovery.mjs';
import { buildZipBuffer } from './zip-utils.mjs';
import { sanitizeFilename } from './converter.mjs';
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
let tverEnabled = true;
let autoDiscoveryEnabled = true;
let autoDiscoveryDryRun = true;

let running = false;
let shuttingDown = false;
let pendingRescan = false;
let lastCycleAt = null;
let nextCycleAt = null;
let lastDiscoveryAt = 0;
let lastDiscoveryReport = null;
let lastTverReport = null;
let scheduleTimer = null;

const DISCOVERY_INTERVAL_MS = 6 * 3600_000; // 每 6 小时自动发现一次当季新番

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
    if (!cfg) return;
    const next = Number(cfg.worker_interval_seconds);
    if (Number.isFinite(next) && next >= 60 && next <= 86400 && next !== intervalSec) {
      console.log(`[worker] synced dynamic interval from master: ${intervalSec}s -> ${next}s`);
      intervalSec = Math.round(next);
    }
    if (typeof cfg.tver_enabled === 'boolean') tverEnabled = cfg.tver_enabled;
    if (typeof cfg.auto_discovery_enabled === 'boolean') autoDiscoveryEnabled = cfg.auto_discovery_enabled;
    if (typeof cfg.auto_discovery_dry_run === 'boolean') autoDiscoveryDryRun = cfg.auto_discovery_dry_run;
  } catch (_) {}
}

async function sendAlert(platform, message) {
  try {
    await apiRequest('POST', '/api/alert', { platform, message });
  } catch (err) {
    console.error('[worker] failed to send alert:', err.message);
  }
}

async function runAutoDiscoveryTask(force = false) {
  if (!autoDiscoveryEnabled && !force) return null;
  if (!force && Date.now() - lastDiscoveryAt < DISCOVERY_INTERVAL_MS) return null;
  lastDiscoveryAt = Date.now();
  try {
    const existingWatches = await apiRequest('GET', '/api/watches').catch(() => []);
    const report = await runSeasonalDiscovery({
      cookieStore,
      proxyUrl: STREAMING_PROXY,
      existingWatches: Array.isArray(existingWatches) ? existingWatches : [],
      dryRun: autoDiscoveryDryRun,
      defaultAutoIntervalSec: Math.max(1800, intervalSec),
    });

    let syncResult = null;
    if (!autoDiscoveryDryRun && (report.upsert.length > 0 || report.retire_ids.length > 0)) {
      syncResult = await apiRequest('POST', '/api/watches/auto-sync', {
        upsert: report.upsert,
        retire_ids: report.retire_ids,
      });
    }

    lastDiscoveryReport = {
      at: report.at,
      dry_run: autoDiscoveryDryRun,
      seasonal_anime_count: report.seasonal_anime_count,
      catalog_index: report.catalog_index,
      matched_count: report.upsert.length,
      retire_count: report.retire_ids.length,
      synced: syncResult,
      matched_sample: report.upsert.slice(0, 15).map((x) => ({
        platform: x.platform,
        series_id: x.series_id,
        title_ja: x.title_ja,
        anilist_id: x.anilist_id,
      })),
    };
    console.log(
      `[discovery] ${autoDiscoveryDryRun ? 'DRY-RUN' : 'LIVE'} seasonal=${report.seasonal_anime_count}, matched=${report.upsert.length}, retire=${report.retire_ids.length}, idx=${JSON.stringify(report.catalog_index)}`
    );
    return lastDiscoveryReport;
  } catch (err) {
    console.error('[discovery] failed:', err.message);
    return null;
  }
}

async function runTverAutoScan() {
  if (!tverEnabled) return null;
  try {
    const already = await apiRequest('GET', '/api/ingested?platform=tver').catch(() => []);
    const res = await syncTverAutoAll({
      alreadyEpisodeIds: Array.isArray(already) ? already : [],
      proxyUrl: TVER_PROXY,
      keepRuby: KEEP_RUBY,
      dryRun: autoDiscoveryDryRun,
      onSubtitle: async (payload) => {
        const resp = await apiRequest('POST', '/api/ingest', payload);
        console.log(`[tver-auto] ingested ${payload.file_name} -> ${resp && resp.status}`);
      },
    });
    lastTverReport = {
      at: new Date().toISOString(),
      dry_run: autoDiscoveryDryRun,
      total: res.total,
      pending: res.pending,
      fetched: res.fetched,
      items: res.items.slice(0, 15),
    };
    console.log(
      `[tver-auto] ${autoDiscoveryDryRun ? 'DRY-RUN' : 'LIVE'} total=${res.total}, pending=${res.pending}, fetched=${res.fetched}`
    );
    return lastTverReport;
  } catch (err) {
    console.error('[tver-auto] failed:', err.message);
    return null;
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

    // 全量轮询或显式发现时先跑当季新番发现 + TVer 免登全自动扫描
    if (targetWatchId === null) {
      if (reason === 'discover') {
        await runAutoDiscoveryTask(true);
        await runTverAutoScan();
      } else {
        await runAutoDiscoveryTask(false);
        await runTverAutoScan();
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

      // 完结番手动录入合集模式：收集全部 .srt，最后打成一个 .zip 一次性推送频道
      const bundleEntries = [];
      const bundleEpisodeIds = new Set();

      const onSubtitle = async (payload) => {
        if (watch.bundle_zip && !payload.silent_baseline) {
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
          const finalTitle = watch.title_ja || result.titleJa || watch.series_id;
          const zipBuf = buildZipBuffer(bundleEntries);
          const zipName = `${sanitizeFilename(finalTitle)}.WEBRip.${platformDisplayName(platform)}.ja[cc].zip`;
          const bResp = await apiRequest('POST', '/api/ingest-bundle', {
            platform,
            series_id: watch.series_id,
            watch_id: watch.id,
            episode_ids: Array.from(bundleEpisodeIds),
            file_name: zipName,
            title_ja: finalTitle,
            title_en: watch.title_en || null,
            anilist_id: watch.anilist_id || null,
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
          title_en: null,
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
          tver_enabled: tverEnabled,
          auto_discovery_enabled: autoDiscoveryEnabled,
          auto_discovery_dry_run: autoDiscoveryDryRun,
          last_cycle_at: lastCycleAt,
          next_cycle_at: nextCycleAt,
          paused_platforms: Array.from(pausedPlatformFingerprint.keys()),
          cookies: cookieStore.inspectPlatforms(),
          last_discovery_report: lastDiscoveryReport,
          last_tver_report: lastTverReport,
        })
      );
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
      if (typeof body.tver_enabled === 'boolean') tverEnabled = body.tver_enabled;
      if (typeof body.auto_discovery_enabled === 'boolean') autoDiscoveryEnabled = body.auto_discovery_enabled;
      if (typeof body.auto_discovery_dry_run === 'boolean') autoDiscoveryDryRun = body.auto_discovery_dry_run;

      if (!running) {
        void recomputeScheduleFromMaster();
      }
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(
        JSON.stringify({
          ok: true,
          interval_seconds: intervalSec,
          tver_enabled: tverEnabled,
          auto_discovery_enabled: autoDiscoveryEnabled,
          auto_discovery_dry_run: autoDiscoveryDryRun,
        })
      );
      return;
    }

    if (req.method === 'POST' && u.pathname === '/discover') {
      if (!checkBearer(req, res)) return;
      res.writeHead(202, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ accepted: true, busy: running, dry_run: autoDiscoveryDryRun }));
      void runCheckCycle('discover');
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
