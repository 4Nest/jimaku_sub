// CookieCloud 端对端加密同步客户端（零外部依赖，兼容 CryptoJS AES-256-CBC 与 aes-128-cbc-fixed）
import crypto from 'node:crypto';
import { PLATFORM_DOMAINS, registrableDomain } from './cookies.mjs';

export function deriveCookieCloudPass(uuid, password) {
  return crypto.createHash('md5').update(`${uuid}-${password}`).digest('hex').slice(0, 16);
}

export function decryptCookieCloudPayload(payload, uuid, password) {
  if (!payload || !payload.encrypted) {
    throw new Error('CookieCloud 响应缺少 encrypted 字段（UUID 错误或尚未同步数据）');
  }
  const pass = deriveCookieCloudPass(uuid, password);
  const cryptoType = String(payload.crypto_type || 'legacy').toLowerCase();
  let plain;
  if (cryptoType === 'aes-128-cbc-fixed') {
    const decipher = crypto.createDecipheriv('aes-128-cbc', Buffer.from(pass, 'utf8'), Buffer.alloc(16));
    plain = Buffer.concat([decipher.update(Buffer.from(payload.encrypted, 'base64')), decipher.final()]);
  } else {
    const buf = Buffer.from(payload.encrypted, 'base64');
    if (buf.length < 16 || buf.subarray(0, 8).toString('ascii') !== 'Salted__') {
      throw new Error('CookieCloud 密文格式未知（缺少 Salted__ 头）');
    }
    const salt = buf.subarray(8, 16);
    let derived = Buffer.alloc(0);
    let block = Buffer.alloc(0);
    const passBuf = Buffer.from(pass, 'utf8');
    while (derived.length < 48) {
      block = crypto.createHash('md5').update(Buffer.concat([block, passBuf, salt])).digest();
      derived = Buffer.concat([derived, block]);
    }
    const decipher = crypto.createDecipheriv('aes-256-cbc', derived.subarray(0, 32), derived.subarray(32, 48));
    try {
      plain = Buffer.concat([decipher.update(buf.subarray(16)), decipher.final()]);
    } catch (_) {
      throw new Error('CookieCloud 解密失败：UUID 或端对端密码不正确');
    }
  }
  return JSON.parse(plain.toString('utf8'));
}

export function encryptCookieCloudPayloadForTest(plainObj, uuid, password) {
  const pass = deriveCookieCloudPass(uuid, password);
  const salt = crypto.randomBytes(8);
  let derived = Buffer.alloc(0);
  let block = Buffer.alloc(0);
  const passBuf = Buffer.from(pass, 'utf8');
  while (derived.length < 48) {
    block = crypto.createHash('md5').update(Buffer.concat([block, passBuf, salt])).digest();
    derived = Buffer.concat([derived, block]);
  }
  const cipher = crypto.createCipheriv('aes-256-cbc', derived.subarray(0, 32), derived.subarray(32, 48));
  const enc = Buffer.concat([cipher.update(Buffer.from(JSON.stringify(plainObj), 'utf8')), cipher.final()]);
  return {
    encrypted: Buffer.concat([Buffer.from('Salted__', 'ascii'), salt, enc]).toString('base64'),
    crypto_type: 'legacy',
  };
}

/**
 * 从解密后的 CookieCloud cookie_data 中提取各目标平台的未过期 Cookie
 */
export function extractPlatformCookiesFromCookieCloud(cookieData, platforms = ['netflix', 'amazon', 'abema']) {
  const nowSec = Date.now() / 1000;
  const result = {};
  const rootToPlatform = new Map();
  for (const plat of platforms) {
    result[plat] = [];
    for (const dom of PLATFORM_DOMAINS[plat] || []) {
      rootToPlatform.set(registrableDomain(dom), plat);
    }
  }

  for (const list of Object.values(cookieData || {})) {
    if (!Array.isArray(list)) continue;
    for (const c of list) {
      if (!c || !c.domain || !c.name) continue;
      if (!c.session && Number.isFinite(Number(c.expirationDate)) && Number(c.expirationDate) > 0 && Number(c.expirationDate) < nowSec) {
        continue;
      }
      const cleanDom = String(c.domain).toLowerCase().replace(/^\./, '');
      const plat = rootToPlatform.get(registrableDomain(cleanDom));
      if (!plat) continue;
      result[plat].push({
        name: String(c.name),
        value: String(c.value ?? ''),
        domain: String(c.domain).toLowerCase(),
        path: String(c.path || '/'),
        secure: Boolean(c.secure),
        httpOnly: Boolean(c.httpOnly),
        expires: c.session || !c.expirationDate ? 0 : Math.floor(Number(c.expirationDate)),
      });
    }
  }
  return result;
}

export async function syncFromCookieCloud({
  serverUrl,
  uuid,
  password,
  cookieStore,
  platforms = ['netflix', 'amazon', 'abema'],
}) {
  const base = String(serverUrl || '').trim().replace(/\/+$/, '');
  const uid = String(uuid || '').trim();
  const pwd = String(password || '').trim();
  if (!base || !uid || !pwd) {
    throw new Error('CookieCloud 配置不完整（需要服务地址、UUID 和端对端密码）');
  }

  const resp = await fetch(`${base}/get/${encodeURIComponent(uid)}`, {
    signal: AbortSignal.timeout(25_000),
  });
  if (!resp.ok) {
    throw new Error(`CookieCloud 拉取失败: HTTP ${resp.status}`);
  }
  const payload = await resp.json();
  const plain = decryptCookieCloudPayload(payload, uid, pwd);
  const cookieData = plain.cookie_data || {};
  const byPlat = extractPlatformCookiesFromCookieCloud(cookieData, platforms);

  const synced = {};
  const updatedPlatforms = [];
  for (const plat of platforms) {
    const list = byPlat[plat] || [];
    synced[plat] = list.length;
    if (list.length > 0 && cookieStore.mergeBrowserCookies(plat, list)) {
      updatedPlatforms.push(plat);
    }
  }

  return {
    ok: true,
    update_time: payload.update_time || plain.update_time || null,
    total_domains: Object.keys(cookieData).length,
    synced,
    updated_platforms: updatedPlatforms,
  };
}
