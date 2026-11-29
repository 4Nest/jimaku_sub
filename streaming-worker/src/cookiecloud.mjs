// CookieCloud 零依赖客户端：拉取（含重试与密文缓存回退） -> 解密 -> 按域名导出 HTTP Cookie 头 / Playwright cookies
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

const CACHE_TTL_MS = 15 * 60 * 1000;
const FETCH_TIMEOUT_MS = 60 * 1000;
const SLD = new Set(['co', 'com', 'net', 'org', 'gov', 'edu', 'ac', 'ne', 'or']);

function registrableDomain(host) {
  if (/^[\d.]+$/.test(host) || host.includes(':') || !host.includes('.')) return host;
  const parts = host.split('.');
  const keep = parts.length >= 3 && parts[parts.length - 1].length === 2 && SLD.has(parts[parts.length - 2]) ? 3 : 2;
  return parts.slice(-keep).join('.');
}

function decryptPayload(payload, uuid, password) {
  const pass = crypto.createHash('md5').update(`${uuid}-${password}`).digest('hex').slice(0, 16);
  let plain;
  if (payload.crypto_type === 'aes-128-cbc-fixed') {
    const decipher = crypto.createDecipheriv('aes-128-cbc', Buffer.from(pass), Buffer.alloc(16));
    plain = Buffer.concat([decipher.update(Buffer.from(payload.encrypted, 'base64')), decipher.final()]);
  } else {
    const buf = Buffer.from(payload.encrypted, 'base64');
    if (buf.subarray(0, 8).toString() !== 'Salted__') {
      throw new Error('CookieCloud 密文格式未知（缺少 Salted__ 头）');
    }
    const salt = buf.subarray(8, 16);
    let derived = Buffer.alloc(0);
    let block = Buffer.alloc(0);
    while (derived.length < 48) {
      block = crypto.createHash('md5').update(Buffer.concat([block, Buffer.from(pass), salt])).digest();
      derived = Buffer.concat([derived, block]);
    }
    const decipher = crypto.createDecipheriv('aes-256-cbc', derived.subarray(0, 32), derived.subarray(32, 48));
    plain = Buffer.concat([decipher.update(buf.subarray(16)), decipher.final()]);
  }
  return JSON.parse(plain.toString('utf8'));
}

function normalizeSameSite(raw) {
  const v = String(raw || '').toLowerCase();
  if (v === 'strict') return 'Strict';
  if (v === 'no_restriction' || v === 'none') return 'None';
  return 'Lax';
}

export function parseNetscapeCookies(text) {
  const out = [];
  const nowSec = Date.now() / 1000;
  for (const rawLine of String(text || '').split(/\r?\n/)) {
    let line = rawLine.trim();
    if (!line) continue;
    let httpOnly = false;
    if (line.startsWith('#HttpOnly_')) {
      httpOnly = true;
      line = line.slice('#HttpOnly_'.length);
    } else if (line.startsWith('#')) {
      continue;
    }
    const parts = line.split('\t');
    if (parts.length < 7) continue;
    const [domainRaw, , cookiePath, secureRaw, expRaw, name, value] = parts;
    if (!domainRaw || !name) continue;
    const expires = Number(expRaw);
    if (Number.isFinite(expires) && expires > 0 && expires < nowSec) continue;
    out.push({
      name: String(name),
      value: String(value ?? ''),
      domain: domainRaw.toLowerCase(),
      path: String(cookiePath || '/'),
      secure: String(secureRaw).toUpperCase() === 'TRUE',
      httpOnly,
      sameSite: 'Lax',
      expires: Number.isFinite(expires) && expires > 0 ? expires : -1,
    });
  }
  return out;
}

export class CookieCloudClient {
  constructor({ server = '', uuid = '', password = '', cacheDir = '', cookiesFile = '' } = {}) {
    this.server = String(server || '').trim().replace(/\/+$/, '');
    this.uuid = String(uuid || '').trim();
    this.password = String(password || '').trim();
    this.hasCloud = Boolean(this.server && this.uuid && this.password);
    this.cookiesFile = String(cookiesFile || '').trim();
    if (!this.hasCloud && !this.cookiesFile) {
      throw new Error('必须配置 CookieCloud（COOKIECLOUD_SERVER/UUID/PASSWORD）或本地 COOKIES_FILE');
    }
    this.cacheFile = cacheDir ? path.join(cacheDir, '.cookiecloud-cache.json') : '';
    this.cache = null;
    this.cacheAt = 0;
  }

  readLocalCookies() {
    if (!this.cookiesFile || !fs.existsSync(this.cookiesFile)) {
      return { mtimeIso: '', cookies: [] };
    }
    try {
      const stat = fs.statSync(this.cookiesFile);
      const text = fs.readFileSync(this.cookiesFile, 'utf8');
      return { mtimeIso: stat.mtime.toISOString(), cookies: parseNetscapeCookies(text) };
    } catch (_) {
      return { mtimeIso: '', cookies: [] };
    }
  }

  async sync(force = false) {
    if (!this.hasCloud) {
      const local = this.readLocalCookies();
      return { updateTime: local.mtimeIso, cookieData: {} };
    }
    if (!force && this.cache && Date.now() - this.cacheAt < CACHE_TTL_MS) {
      return this.cache;
    }

    let lastErr = null;
    for (let attempt = 1; attempt <= 2; attempt++) {
      try {
        const res = await fetch(`${this.server}/get/${this.uuid}`, {
          headers: { Connection: 'close' },
          signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
        });
        if (!res.ok) {
          throw new Error(`CookieCloud HTTP ${res.status}`);
        }
        const rawText = await res.text();
        const payload = JSON.parse(rawText);
        if (!payload || !payload.encrypted) {
          throw new Error('CookieCloud 响应缺少 encrypted 字段');
        }
        const decrypted = decryptPayload(payload, this.uuid, this.password);
        if (this.cacheFile) {
          try {
            fs.mkdirSync(path.dirname(this.cacheFile), { recursive: true });
            fs.writeFileSync(this.cacheFile, rawText, { mode: 0o600 });
          } catch (_) {}
        }
        this.cache = {
          updateTime: payload.update_time || decrypted.update_time || '',
          cookieData: decrypted.cookie_data || {},
        };
        this.cacheAt = Date.now();
        return this.cache;
      } catch (err) {
        lastErr = err;
      }
    }

    // 跨境网络抖动时优先回退内存缓存 -> 磁盘密文缓存 -> 本地 cookies.txt
    if (this.cache) {
      console.warn(`[cookiecloud] 拉取失败(${lastErr && lastErr.message})，回退内存缓存`);
      return this.cache;
    }
    if (this.cacheFile && fs.existsSync(this.cacheFile)) {
      try {
        const payload = JSON.parse(fs.readFileSync(this.cacheFile, 'utf8'));
        const decrypted = decryptPayload(payload, this.uuid, this.password);
        console.warn(`[cookiecloud] 拉取失败(${lastErr && lastErr.message})，回退本地密文缓存`);
        this.cache = {
          updateTime: payload.update_time || decrypted.update_time || '',
          cookieData: decrypted.cookie_data || {},
        };
        this.cacheAt = Date.now();
        return this.cache;
      } catch (_) {}
    }

    const local = this.readLocalCookies();
    if (local.cookies.length > 0) {
      console.warn(`[cookiecloud] 拉取失败(${lastErr && lastErr.message})，回退本地 cookies.txt`);
      return { updateTime: local.mtimeIso, cookieData: {} };
    }

    throw lastErr || new Error('CookieCloud 拉取失败');
  }

  /**
   * 仅从本地 cookies.txt 读取指定根域的有效 Cookie
   */
  getLocalSiteCookies(domains) {
    const wantedRoots = new Set(domains.map((d) => registrableDomain(d.toLowerCase())));
    const dedup = new Map();
    const local = this.readLocalCookies();
    for (const c of local.cookies) {
      const cleanDom = c.domain.replace(/^\./, '');
      if (!cleanDom || !wantedRoots.has(registrableDomain(cleanDom))) continue;
      dedup.set(`${c.domain}|${c.path}|${c.name}`, c);
    }
    return { updateTime: local.mtimeIso, cookies: Array.from(dedup.values()) };
  }

  /**
   * 仅从 CookieCloud 读取指定根域的有效 Cookie
   */
  async getCloudSiteCookies(domains, force = false) {
    if (!this.hasCloud) {
      return { updateTime: '', cookies: [] };
    }
    const wantedRoots = new Set(domains.map((d) => registrableDomain(d.toLowerCase())));
    const dedup = new Map();
    const { cookieData, updateTime } = await this.sync(force);
    const nowSec = Date.now() / 1000;
    for (const [bucket, list] of Object.entries(cookieData)) {
      if (!Array.isArray(list)) continue;
      for (const c of list) {
        if (!c || !c.name) continue;
        if (typeof c.expirationDate === 'number' && c.expirationDate > 0 && c.expirationDate < nowSec) {
          continue;
        }
        const dom = String(c.domain || bucket || '').toLowerCase();
        const cleanDom = dom.replace(/^\./, '');
        if (!cleanDom || !wantedRoots.has(registrableDomain(cleanDom))) continue;
        const normalized = {
          name: String(c.name),
          value: String(c.value ?? ''),
          domain: dom.startsWith('.') ? dom : cleanDom,
          path: String(c.path || '/'),
          secure: Boolean(c.secure),
          httpOnly: Boolean(c.httpOnly),
          sameSite: normalizeSameSite(c.sameSite),
          expires: typeof c.expirationDate === 'number' && c.expirationDate > 0 ? c.expirationDate : -1,
        };
        dedup.set(`${normalized.domain}|${normalized.path}|${normalized.name}`, normalized);
      }
    }
    return { updateTime, cookies: Array.from(dedup.values()) };
  }

  /**
   * 按指定来源返回站点 Cookie（source: 'auto' | 'local' | 'cloud'）。
   * 'auto' 默认优先使用本地 cookies.txt（若存在对应站点），否则使用 CookieCloud。
   */
  async getSiteCookies(domains, force = false, source = 'auto') {
    if (source === 'local') {
      return { ...this.getLocalSiteCookies(domains), source: 'local' };
    }
    if (source === 'cloud') {
      return { ...(await this.getCloudSiteCookies(domains, force)), source: 'cloud' };
    }
    const local = this.getLocalSiteCookies(domains);
    if (local.cookies.length > 0) {
      return { ...local, source: 'local' };
    }
    const cloud = await this.getCloudSiteCookies(domains, force);
    return { ...cloud, source: 'cloud' };
  }

  /**
   * 计算某组站点 Cookie 的内容指纹（用于判断该平台 Cookie 本身是否真的更新，避免无关站点刷新引发误恢复告警）
   */
  async getSiteFingerprint(domains) {
    const local = this.getLocalSiteCookies(domains).cookies;
    let cloud = [];
    try {
      cloud = (await this.getCloudSiteCookies(domains, false)).cookies;
    } catch (_) {}
    const canonical = [...local.map((c) => `L:${c.domain}:${c.name}=${c.value}`), ...cloud.map((c) => `C:${c.domain}:${c.name}=${c.value}`)]
      .sort()
      .join('\n');
    return crypto.createHash('sha256').update(canonical).digest('hex').slice(0, 16);
  }

  /**
   * 构造给指定 URL 的 RFC 6265 Cookie 请求头
   */
  async getCookieHeader(targetUrl, force = false, source = 'auto') {
    const u = new URL(targetUrl);
    const host = u.hostname.toLowerCase();
    const reqPath = u.pathname || '/';
    const isHttps = u.protocol === 'https:';
    const { updateTime, cookies, source: usedSource } = await this.getSiteCookies([host], force, source);

    const matched = cookies.filter((c) => {
      if (c.secure && !isHttps) return false;
      const dom = c.domain.replace(/^\./, '');
      const domOk = host === dom || host.endsWith(`.${dom}`);
      const pathOk = reqPath === c.path || (reqPath.startsWith(c.path) && (c.path.endsWith('/') || reqPath[c.path.length] === '/'));
      return domOk && pathOk;
    });

    const header = matched.map((c) => `${c.name}=${c.value}`).join('; ');
    return { updateTime, header, count: matched.length, source: usedSource };
  }
}
