// 手动维护 Cookie 存储模块：读取 Netscape cookies.txt -> 按根域导出 HTTP Cookie 头 / Playwright cookies / 平台内容指纹
import crypto from 'node:crypto';
import fs from 'node:fs';

const SLD = new Set(['co', 'com', 'net', 'org', 'gov', 'edu', 'ac', 'ne', 'or']);

export const PLATFORM_DOMAINS = {
  netflix: ['netflix.com'],
  amazon: ['amazon.co.jp', 'primevideo.com'],
  abema: ['abema.tv'],
};

const PLATFORM_KEY_COOKIES = {
  netflix: ['NetflixId', 'SecureNetflixId'],
  amazon: ['at-acbjp', 'session-id', 'ubid-acbjp', 'at-main', 'session-token'],
  abema: ['abema_uid', 'abm_sid', 'token'],
};

export function registrableDomain(host) {
  const clean = String(host || '').toLowerCase().replace(/^\./, '');
  if (/^[\d.]+$/.test(clean) || clean.includes(':') || !clean.includes('.')) return clean;
  const parts = clean.split('.');
  const keep = parts.length >= 3 && parts[parts.length - 1].length === 2 && SLD.has(parts[parts.length - 2]) ? 3 : 2;
  return parts.slice(-keep).join('.');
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

export class ManualCookieStore {
  constructor({ cookiesFile = '' } = {}) {
    this.cookiesFile = String(cookiesFile || '').trim();
    if (!this.cookiesFile) {
      throw new Error('必须配置本地 COOKIES_FILE 路径');
    }
  }

  readLocalCookies() {
    if (!fs.existsSync(this.cookiesFile)) {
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

  getSiteCookies(domains) {
    const wantedRoots = new Set(domains.map((d) => registrableDomain(d)));
    const dedup = new Map();
    const local = this.readLocalCookies();
    for (const c of local.cookies) {
      const cleanDom = c.domain.replace(/^\./, '');
      if (!cleanDom || !wantedRoots.has(registrableDomain(cleanDom))) continue;
      dedup.set(`${c.domain}|${c.path}|${c.name}`, c);
    }
    return { updateTime: local.mtimeIso, cookies: Array.from(dedup.values()) };
  }

  getSiteFingerprint(domains) {
    const { cookies } = this.getSiteCookies(domains);
    const canonical = cookies
      .map((c) => `${c.domain}:${c.path}:${c.name}=${c.value}`)
      .sort()
      .join('\n');
    return crypto.createHash('sha256').update(canonical).digest('hex').slice(0, 16);
  }

  getCookieHeader(targetUrl) {
    const u = new URL(targetUrl);
    const host = u.hostname.toLowerCase();
    const reqPath = u.pathname || '/';
    const isHttps = u.protocol === 'https:';
    const { updateTime, cookies } = this.getSiteCookies([host]);

    const matched = cookies.filter((c) => {
      if (c.secure && !isHttps) return false;
      const dom = c.domain.replace(/^\./, '');
      const domOk = host === dom || host.endsWith(`.${dom}`);
      const pathOk =
        reqPath === c.path ||
        (reqPath.startsWith(c.path) && (c.path.endsWith('/') || reqPath[c.path.length] === '/'));
      return domOk && pathOk;
    });

    const header = matched.map((c) => `${c.name}=${c.value}`).join('; ');
    return { updateTime, header, count: matched.length };
  }

  inspectPlatforms() {
    const local = this.readLocalCookies();
    const platforms = {};
    for (const [platform, domains] of Object.entries(PLATFORM_DOMAINS)) {
      const { cookies } = this.getSiteCookies(domains);
      const names = new Set(cookies.map((c) => c.name));
      const keyHints = (PLATFORM_KEY_COOKIES[platform] || []).filter((k) => names.has(k));
      platforms[platform] = {
        count: cookies.length,
        domains: Array.from(new Set(cookies.map((c) => c.domain))).sort(),
        key_cookies: keyHints,
      };
    }
    return {
      file_exists: fs.existsSync(this.cookiesFile),
      updated_at: local.mtimeIso || null,
      total_cookies: local.cookies.length,
      platforms,
    };
  }
}
