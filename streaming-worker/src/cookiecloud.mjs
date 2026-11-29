// CookieCloud 零依赖客户端：拉取 -> 解密 -> 按域名导出 HTTP Cookie 头 / Playwright cookies
import crypto from 'node:crypto';

const CACHE_TTL_MS = 5 * 60 * 1000;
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

export class CookieCloudClient {
  constructor({ server, uuid, password }) {
    this.server = String(server || '').trim().replace(/\/+$/, '');
    this.uuid = String(uuid || '').trim();
    this.password = String(password || '').trim();
    if (!this.server || !this.uuid || !this.password) {
      throw new Error('COOKIECLOUD_SERVER / COOKIECLOUD_UUID / COOKIECLOUD_PASSWORD 均不能为空');
    }
    this.cache = null;
    this.cacheAt = 0;
  }

  async sync(force = false) {
    if (!force && this.cache && Date.now() - this.cacheAt < CACHE_TTL_MS) {
      return this.cache;
    }
    const res = await fetch(`${this.server}/get/${this.uuid}`, {
      signal: AbortSignal.timeout(30_000),
    });
    if (!res.ok) {
      throw new Error(`CookieCloud HTTP ${res.status}`);
    }
    const payload = await res.json();
    if (!payload || !payload.encrypted) {
      throw new Error('CookieCloud 响应缺少 encrypted 字段');
    }
    const decrypted = decryptPayload(payload, this.uuid, this.password);
    this.cache = {
      updateTime: payload.update_time || decrypted.update_time || '',
      cookieData: decrypted.cookie_data || {},
    };
    this.cacheAt = Date.now();
    return this.cache;
  }

  /**
   * 按站点根域收集全部有效 Cookie（去重后按优先级排序）
   */
  async getSiteCookies(domains, force = false) {
    const { cookieData, updateTime } = await this.sync(force);
    const wantedRoots = new Set(domains.map((d) => registrableDomain(d.toLowerCase())));
    const nowSec = Date.now() / 1000;
    const rawList = [];

    for (const [bucket, list] of Object.entries(cookieData)) {
      if (!Array.isArray(list)) continue;
      for (const c of list) {
        if (!c || !c.name) continue;
        if (typeof c.expirationDate === 'number' && c.expirationDate > 0 && c.expirationDate < nowSec) {
          continue;
        }
        const dom = String(c.domain || bucket || '').toLowerCase();
        const cleanDom = dom.replace(/^\./, '');
        if (!cleanDom) continue;
        if (!wantedRoots.has(registrableDomain(cleanDom))) continue;
        rawList.push({
          name: String(c.name),
          value: String(c.value ?? ''),
          domain: dom.startsWith('.') ? dom : cleanDom,
          path: String(c.path || '/'),
          secure: Boolean(c.secure),
          httpOnly: Boolean(c.httpOnly),
          sameSite: normalizeSameSite(c.sameSite),
          expires: typeof c.expirationDate === 'number' && c.expirationDate > 0 ? c.expirationDate : -1,
        });
      }
    }

    const dedup = new Map();
    for (const c of rawList) {
      dedup.set(`${c.domain}|${c.path}|${c.name}`, c);
    }
    return { updateTime, cookies: Array.from(dedup.values()) };
  }

  /**
   * 构造给指定 URL 的 RFC 6265 Cookie 请求头
   */
  async getCookieHeader(targetUrl, force = false) {
    const u = new URL(targetUrl);
    const host = u.hostname.toLowerCase();
    const reqPath = u.pathname || '/';
    const isHttps = u.protocol === 'https:';
    const { updateTime, cookies } = await this.getSiteCookies([host], force);

    const matched = cookies.filter((c) => {
      if (c.secure && !isHttps) return false;
      const dom = c.domain.replace(/^\./, '');
      const domOk = host === dom || host.endsWith(`.${dom}`);
      const pathOk = reqPath === c.path || (reqPath.startsWith(c.path) && (c.path.endsWith('/') || reqPath[c.path.length] === '/'));
      return domOk && pathOk;
    });

    const header = matched.map((c) => `${c.name}=${c.value}`).join('; ');
    return { updateTime, header, count: matched.length };
  }
}
