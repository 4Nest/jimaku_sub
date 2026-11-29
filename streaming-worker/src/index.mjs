// 流媒体日字自动抓取 Worker 入口：定时轮询 + HTTP 立即触发 + CookieCloud 失效自动暂停与恢复
import http from 'node:http';
import fs from 'node:fs';
import { CookieCloudClient } from './cookiecloud.mjs';
import { AuthExpiredError, syncNetflixWatch } from './netflix.mjs';
import { syncAmazonWatch } from './amazon.mjs';

const INGEST_BASE_URL = (process.env.INGEST_BASE_URL || 'http://jimaku-subscriber:8080').replace(/\/+$/, '');
const INGEST_TOKEN = (process.env.INGEST_TOKEN || '').trim();
const INTERVAL_SEC = Math.max(60, parseInt(process.env.WORKER_INTERVAL_SECONDS || '1200', 10) || 1200);
const TRIGGER_PORT = parseInt(process.env.WORKER_PORT || '8090', 10) || 8090;
const PROFILE_DIR = process.env.WORKER_PROFILE_DIR || '/app/profile';
const KEEP_RUBY = (process.env.KEEP_RUBY || 'true').toLowerCase() !== 'false';

const STREAMING_PROXY = (process.env.STREAMING_PROXY || '').trim();
const NETFLIX_PROXY = (process.env.NETFLIX_PROXY || STREAMING_PROXY).trim();
const AMAZON_PROXY = (process.env.AMAZON_PROXY || STREAMING_PROXY).trim();

if (!INGEST_TOKEN) {
  console.error('[worker] INGEST_TOKEN is required');
  process.exit(1);
}

const COOKIES_FILE = (process.env.COOKIES_FILE || `${PROFILE_DIR}/cookies.txt`).trim();

const cookieCloud = new CookieCloudClient({
  server: process.env.COOKIECLOUD_SERVER,
  uuid: process.env.COOKIECLOUD_UUID,
  password: process.env.COOKIECLOUD_PASSWORD,
  cacheDir: PROFILE_DIR,
  cookiesFile: COOKIES_FILE,
});

// 某平台认证失效后记录该平台 Cookie 的内容指纹，仅当该平台自身 Cookie 更新后才自动恢复（避免无关站点刷屏）
const pausedPlatformFingerprint = new Map();
const PLATFORM_DOMAINS = {
  netflix: ['netflix.com'],
  amazon: ['amazon.co.jp', 'primevideo.com'],
};
let running = false;
let shuttingDown = false;

async function apiRequest(method, apiPath, body) {
  const res = await fetch(`${INGEST_BASE_URL}${apiPath}`, {
    method,
    headers: {
      Authorization: `Bearer ${INGEST_TOKEN}`,
      ...(body !== undefined ? { 'Content-Type': 'application/json' } : {}),
    },
    body: body !== undefined ? JSON.stringify(body) : undefined,
    signal: AbortSignal.timeout(60_000),
  });
  if (!res.ok) {
    const txt = await res.text().catch(() => '');
    throw new Error(`Ingest API ${method} ${apiPath} -> HTTP ${res.status}: ${txt.slice(0, 200)}`);
  }
  if (res.status === 204) return null;
  return res.json();
}

async function sendAlert(platform, message) {
  try {
    await apiRequest('POST', '/api/alert', { platform, message });
  } catch (err) {
    console.error(`[worker] failed to send alert:`, err.message);
  }
}

async function runCheckCycle(reason = 'scheduled') {
  if (running || shuttingDown) {
    console.log(`[worker] check already running, skipping (${reason})`);
    return;
  }
  running = true;
  console.log(`[worker] starting check cycle (${reason})...`);
  try {
    const watches = await apiRequest('GET', '/api/watches');
    if (!Array.isArray(watches) || watches.length === 0) {
      console.log('[worker] no enabled streaming watches');
      return;
    }

    for (const watch of watches) {
      if (shuttingDown) break;
      const platform = String(watch.platform || '').toLowerCase();
      const domains = PLATFORM_DOMAINS[platform] || [];

      const pausedFp = pausedPlatformFingerprint.get(platform);
      if (pausedFp !== undefined) {
        const currentFp = await cookieCloud.getSiteFingerprint(domains);
        if (currentFp && currentFp !== pausedFp) {
          console.log(`[worker] ${platform} cookies changed (${pausedFp} -> ${currentFp}), resuming`);
          pausedPlatformFingerprint.delete(platform);
        } else {
          console.log(`[worker] skipping ${platform} watch #${watch.id} (waiting for ${platform} cookies update)`);
          continue;
        }
      }

      const onSubtitle = async (payload) => {
        const resp = await apiRequest('POST', '/api/ingest', payload);
        console.log(`[worker] ingested ${payload.file_name} -> ${resp && resp.status}`);
      };

      try {
        let result;
        if (platform === 'netflix') {
          result = await syncNetflixWatch({
            watch,
            cookieCloud,
            proxyUrl: NETFLIX_PROXY,
            profileDir: PROFILE_DIR,
            keepRuby: KEEP_RUBY,
            onSubtitle,
          });
        } else if (platform === 'amazon') {
          result = await syncAmazonWatch({
            watch,
            cookieCloud,
            proxyUrl: AMAZON_PROXY,
            profileDir: PROFILE_DIR,
            keepRuby: KEEP_RUBY,
            onSubtitle,
          });
        } else {
          continue;
        }

        pausedPlatformFingerprint.delete(platform);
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
        await apiRequest('POST', `/api/watches/${watch.id}/status`, {
          title_ja: null,
          title_en: null,
          last_error: msg.slice(0, 240),
        }).catch(() => {});

        if (err instanceof AuthExpiredError) {
          const fp = await cookieCloud.getSiteFingerprint(domains);
          pausedPlatformFingerprint.set(platform, fp);
          await sendAlert(
            platform,
            `${msg}\n已暂停 ${platform} 自动轮询；请在浏览器重新登录并等待 CookieCloud 同步（或更新 cookies.txt），检测到 ${platform} Cookie 变更后将自动恢复。`
          );
        }
      }
    }
  } catch (err) {
    console.error('[worker] check cycle error:', err.message);
  } finally {
    running = false;
    try {
      fs.writeFileSync('/tmp/worker_heartbeat', 'ok');
    } catch (_) {}
  }
}

function startHttpServer() {
  const server = http.createServer((req, res) => {
    if (req.url === '/health') {
      res.writeHead(200, { 'Content-Type': 'text/plain' });
      res.end('ok');
      return;
    }
    if (req.method === 'POST' && req.url === '/trigger') {
      const auth = String(req.headers.authorization || '');
      if (auth !== `Bearer ${INGEST_TOKEN}`) {
        res.writeHead(401);
        res.end('unauthorized');
        return;
      }
      res.writeHead(202, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ accepted: true, busy: running }));
      if (!running) {
        void runCheckCycle('trigger');
      }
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

// 启动 10 秒后跑首轮，给主服务和 proxy 容器留出就绪时间
setTimeout(() => {
  void runCheckCycle('startup');
}, 10_000);

const timer = setInterval(() => {
  void runCheckCycle('scheduled');
}, INTERVAL_SEC * 1000);

for (const sig of ['SIGTERM', 'SIGINT']) {
  process.on(sig, () => {
    console.log(`[worker] received ${sig}, shutting down...`);
    shuttingDown = true;
    clearInterval(timer);
    server.close(() => process.exit(0));
  });
}
