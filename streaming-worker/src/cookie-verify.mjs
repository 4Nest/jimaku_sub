// 流媒体 Cookie 有效性一键检测（登录态 / 会员状态 / 实际生效片库地区 / 日区解锁检测 / 当前代理出口）
import { ProxyAgent, fetch as undiciFetch } from 'undici';

const USER_AGENT =
  'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';

// 全球 Netflix 自制剧（怪奇物语）与日区限定版权动画探针（FX戦士くるみちゃん）
const NF_ORIGINAL_PROBE_ID = '80057281';
const NF_JP_ANIME_PROBE_ID = '83137344';

function createDispatcher(proxyUrl) {
  return proxyUrl ? new ProxyAgent(proxyUrl) : undefined;
}

export async function probeProxyGeo(proxyUrl) {
  const dispatcher = createDispatcher(proxyUrl);
  try {
    try {
      const r = await undiciFetch('https://api.ip.sb/geoip', {
        dispatcher,
        headers: { 'User-Agent': 'curl/8.4.0' },
        signal: AbortSignal.timeout(10_000),
      });
      if (r.ok) {
        const j = await r.json();
        return {
          ok: true,
          ip: j.ip || null,
          country: j.country_code || null,
          isp: j.organization || j.isp || null,
        };
      }
    } catch (_) {}
    const r2 = await undiciFetch('https://ipinfo.io/json', {
      dispatcher,
      headers: { 'User-Agent': 'curl/8.4.0' },
      signal: AbortSignal.timeout(10_000),
    });
    if (r2.ok) {
      const j = await r2.json();
      return { ok: true, ip: j.ip || null, country: j.country || null, isp: j.org || null };
    }
    return { ok: false, ip: null, country: null, isp: null };
  } catch (err) {
    return { ok: false, ip: null, country: null, isp: null, error: err.message };
  } finally {
    if (dispatcher) await dispatcher.close();
  }
}

export async function verifyNetflixCookies(cookieStore, proxyUrl) {
  const geo = await probeProxyGeo(proxyUrl);
  const { header, count } = cookieStore.getCookieHeader('https://www.netflix.com/browse');
  if (count === 0) {
    return {
      platform: 'netflix',
      valid: false,
      status: 'missing',
      cookie_count: 0,
      proxy_geo: geo,
      message: '本地 cookies.txt 中未找到 netflix.com Cookie',
    };
  }

  const dispatcher = createDispatcher(proxyUrl);
  try {
    const browseResp = await undiciFetch('https://www.netflix.com/browse', {
      dispatcher,
      headers: {
        Cookie: header,
        'User-Agent': USER_AGENT,
        Accept: 'text/html,application/xhtml+xml',
        'Accept-Language': 'ja-JP,ja;q=0.9',
      },
      redirect: 'manual',
      signal: AbortSignal.timeout(20_000),
    });

    const loc = browseResp.headers.get('location') || '';
    if (browseResp.status >= 300 && browseResp.status < 400 && /\/login|\/signup|\/jp-en\/?$/i.test(loc)) {
      return {
        platform: 'netflix',
        valid: false,
        status: 'expired',
        cookie_count: count,
        proxy_geo: geo,
        message: 'Cookie 已失效（访问 /browse 被重定向到登录页），请重新登录更新',
      };
    }

    const html = browseResp.status === 200 ? await browseResp.text() : '';
    const geoCountry = (html.match(/"currentCountry":"([A-Z]{2})"/) || [])[1] || null;
    const signupCountry = (html.match(/"countryOfSignup":"([A-Z]{2})"/) || [])[1] || null;
    const membership = (html.match(/"membershipStatus":"([^"]+)"/) || [])[1] || null;
    const isKids = (html.match(/"isKids":(true|false)/) || [])[1] === 'true';
    const hasProfileGate = /profiles-gate-container/i.test(html);

    if (membership && membership !== 'CURRENT_MEMBER') {
      return {
        platform: 'netflix',
        valid: false,
        status: 'expired',
        cookie_count: count,
        membership,
        geo_country: geoCountry,
        signup_country: signupCountry,
        proxy_geo: geo,
        message: `账号会员状态异常（${membership}），无法拉取片源元数据`,
      };
    }

    const probeMeta = async (movieId) => {
      const url = `https://www.netflix.com/nq/website/memberapi/release/metadata?movieid=${movieId}&imageFormat=webp&withSize=true&materialize=true`;
      const r = await undiciFetch(url, {
        dispatcher,
        headers: {
          Cookie: header,
          'User-Agent': USER_AGENT,
          Accept: 'application/json, text/plain, */*',
          'Accept-Language': 'ja-JP,ja;q=0.9',
        },
        redirect: 'manual',
        signal: AbortSignal.timeout(20_000),
      });
      if (r.status !== 200) return { ok: false, status: r.status, error: `HTTP ${r.status}` };
      const j = await r.json().catch(() => null);
      if (j && j.video) return { ok: true, title: j.video.title || '' };
      return { ok: false, status: 200, error: (j && (j.message || j.name)) || 'missing video' };
    };

    const [origProbe, jpProbe] = await Promise.all([
      probeMeta(NF_ORIGINAL_PROBE_ID),
      probeMeta(NF_JP_ANIME_PROBE_ID),
    ]);

    if (!origProbe.ok && !jpProbe.ok) {
      return {
        platform: 'netflix',
        valid: false,
        status: 'expired',
        cookie_count: count,
        membership,
        geo_country: geoCountry,
        signup_country: signupCountry,
        is_kids: isKids,
        has_profile_gate: hasProfileGate,
        proxy_geo: geo,
        message: `Cookie 鉴权失败（${origProbe.error || '请重新登录并进入任意 Profile 后导出'}）`,
      };
    }

    if (jpProbe.ok) {
      return {
        platform: 'netflix',
        valid: true,
        jp_unlocked: true,
        status: 'ok',
        cookie_count: count,
        membership,
        geo_country: geoCountry || 'JP',
        signup_country: signupCountry,
        is_kids: isKids,
        proxy_geo: geo,
        message: `登录有效（${membership || '已登录'}），已完整解锁日区片库（片库 ${geoCountry || 'JP'} · 出口 ${geo.country || '?'}）`,
      };
    }

    return {
      platform: 'netflix',
      valid: true,
      jp_unlocked: false,
      status: 'region_locked',
      cookie_count: count,
      membership,
      geo_country: geoCountry,
      signup_country: signupCountry,
      is_kids: isKids,
      proxy_geo: geo,
      message: `Cookie 登录有效（自制剧可看），但账号片库锁定在 ${geoCountry || '非日区'}（注册地 ${signupCountry || '?'}），未解锁日区独播动画；请切换日区解锁节点或更换可漫游日区账号`,
    };
  } catch (err) {
    return {
      platform: 'netflix',
      valid: false,
      status: 'error',
      cookie_count: count,
      proxy_geo: geo,
      message: `检测请求失败：${err.message}`,
    };
  } finally {
    if (dispatcher) await dispatcher.close();
  }
}

export async function verifyAmazonCookies(cookieStore, proxyUrl) {
  const geo = await probeProxyGeo(proxyUrl);
  const { header, count } = cookieStore.getCookieHeader('https://www.amazon.co.jp/gp/video/mystuff');
  if (count === 0) {
    return {
      platform: 'amazon',
      valid: false,
      status: 'missing',
      cookie_count: 0,
      proxy_geo: geo,
      message: '本地 cookies.txt 中未找到 amazon.co.jp Cookie',
    };
  }
  const dispatcher = createDispatcher(proxyUrl);
  try {
    const r = await undiciFetch('https://www.amazon.co.jp/gp/css/homepage.html', {
      dispatcher,
      headers: {
        Cookie: header,
        'User-Agent': USER_AGENT,
        'Accept-Language': 'ja-JP,ja;q=0.9',
      },
      redirect: 'manual',
      signal: AbortSignal.timeout(20_000),
    });
    const loc = r.headers.get('location') || '';
    if ((r.status >= 300 && r.status < 400 && /\/ap\/signin/i.test(loc)) || r.status === 401 || r.status === 403) {
      return {
        platform: 'amazon',
        valid: false,
        status: 'expired',
        cookie_count: count,
        proxy_geo: geo,
        message: 'Amazon Cookie 已失效（跳转登录页），请重新同步或导入',
      };
    }
    const html = r.status === 200 ? await r.text() : '';
    const signedIn = /nav-item-signout|signOut|アカウントサービス|Your Account/i.test(html) && !/ap_signin_form/i.test(html);
    return {
      platform: 'amazon',
      valid: signedIn,
      jp_unlocked: signedIn && geo.country === 'JP',
      status: signedIn ? 'ok' : 'expired',
      cookie_count: count,
      proxy_geo: geo,
      message: signedIn
        ? `Amazon JP 登录有效（${count} 条 Cookie · 出口 ${geo.country || '?'}）`
        : 'Amazon 返回页面未检出已登录态，请检查 Cookie 是否过期',
    };
  } catch (err) {
    return {
      platform: 'amazon',
      valid: false,
      status: 'error',
      cookie_count: count,
      proxy_geo: geo,
      message: `检测请求失败：${err.message}`,
    };
  } finally {
    if (dispatcher) await dispatcher.close();
  }
}

export async function verifyAbemaCookies(cookieStore, proxyUrl) {
  const geo = await probeProxyGeo(proxyUrl);
  const { header, count } = cookieStore.getCookieHeader('https://abema.tv/');
  const dispatcher = createDispatcher(proxyUrl);
  try {
    const r = await undiciFetch('https://abema.tv/', {
      dispatcher,
      headers: {
        ...(header ? { Cookie: header } : {}),
        'User-Agent': USER_AGENT,
        'Accept-Language': 'ja-JP,ja;q=0.9',
      },
      signal: AbortSignal.timeout(15_000),
    });
    return {
      platform: 'abema',
      valid: r.ok,
      jp_unlocked: r.ok && geo.country === 'JP',
      status: r.ok ? 'ok' : 'error',
      cookie_count: count,
      proxy_geo: geo,
      message: r.ok
        ? `ABEMA 连通正常（HTTP ${r.status} · Cookie ${count} 条 · 出口 ${geo.country || '?'}）`
        : `ABEMA 返回 HTTP ${r.status}（可能被当前代理节点风控）`,
    };
  } catch (err) {
    return {
      platform: 'abema',
      valid: false,
      status: 'error',
      cookie_count: count,
      proxy_geo: geo,
      message: `ABEMA 连接失败（当前节点可能不支持 ABEMA）：${err.message}`,
    };
  } finally {
    if (dispatcher) await dispatcher.close();
  }
}

export async function verifyPlatformCookies(platform, cookieStore, proxyUrl) {
  const plat = String(platform || '').toLowerCase();
  if (plat === 'netflix') return verifyNetflixCookies(cookieStore, proxyUrl);
  if (plat === 'amazon') return verifyAmazonCookies(cookieStore, proxyUrl);
  if (plat === 'abema') return verifyAbemaCookies(cookieStore, proxyUrl);
  throw new Error(`unsupported platform: ${platform}`);
}
