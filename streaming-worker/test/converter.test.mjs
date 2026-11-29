import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { convertSubtitleToSrt, ttmlToSrt, vttToSrt } from '../src/converter.mjs';
import { CookieCloudClient, parseNetscapeCookies } from '../src/cookiecloud.mjs';

test('vttToSrt preserves Japanese ruby as parentheses and top positioning', () => {
  const vtt = `WEBVTT

00:00:01.000 --> 00:00:03.500 line:10%
<ruby>葬送<rp>(</rp><rt>そうそう</rt><rp>)</rp></ruby>のフリーレン

00:00:04.000 --> 00:00:06.000
<i>心の声</i>
`;
  const srt = vttToSrt(vtt, { keepRuby: true });
  assert.match(srt, /00:00:01,000 --> 00:00:03,500\n\{\\an8\}葬送\(そうそう\)のフリーレン/);
  assert.match(srt, /00:00:04,000 --> 00:00:06,000\n<i>心の声<\/i>/);
});

test('ttmlToSrt preserves Amazon TTMLv2 ruby, italic, bold, and top region an8', () => {
  const xml = `<?xml version="1.0" encoding="UTF-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:tts="http://www.w3.org/ns/ttml#styling">
  <head>
    <styling>
      <style xml:id="sRuby" tts:ruby="text"/>
      <style xml:id="sItalic" tts:fontStyle="italic"/>
    </styling>
    <layout>
      <region xml:id="topReg" tts:origin="10% 10%" tts:extent="80% 15%"/>
      <region xml:id="botReg" tts:origin="10% 80%" tts:extent="80% 15%"/>
    </layout>
  </head>
  <body>
    <div>
      <p begin="00:00:02.100" end="00:00:05.250" region="topReg">
        <span tts:ruby="base">魔法</span><span style="sRuby">まほう</span>使い
      </p>
      <p begin="10000000t" end="25000000t" region="botReg" style="sItalic">
        次回の予告
      </p>
    </div>
  </body>
</tt>`;

  const srt = convertSubtitleToSrt(xml, 'ttml2', { keepRuby: true });
  assert.match(srt, /00:00:01,000 --> 00:00:02,500\n<i>次回の予告<\/i>/);
  assert.match(srt, /00:00:02,100 --> 00:00:05,250\n\{\\an8\}魔法\(まほう\)使い/);
});

test('CookieCloudClient decrypts CryptoJS Salted__ payload and filters site cookies', async () => {
  const uuid = 'test-uuid-123';
  const password = 'test-password';
  const pass = crypto.createHash('md5').update(`${uuid}-${password}`).digest('hex').slice(0, 16);
  const salt = crypto.randomBytes(8);
  let derived = Buffer.alloc(0);
  let block = Buffer.alloc(0);
  while (derived.length < 48) {
    block = crypto.createHash('md5').update(Buffer.concat([block, Buffer.from(pass), salt])).digest();
    derived = Buffer.concat([derived, block]);
  }
  const plain = JSON.stringify({
    cookie_data: {
      'netflix.com': [
        { name: 'NetflixId', value: 'abc', domain: '.netflix.com', path: '/', secure: true },
      ],
      'other.com': [
        { name: 'x', value: 'y', domain: '.other.com', path: '/', secure: true },
      ],
    },
  });
  const cipher = crypto.createCipheriv('aes-256-cbc', derived.subarray(0, 32), derived.subarray(32, 48));
  const encrypted = Buffer.concat([Buffer.from('Salted__'), salt, cipher.update(plain, 'utf8'), cipher.final()]).toString('base64');

  const client = new CookieCloudClient({ server: 'https://example.invalid', uuid, password });
  // 注入模拟密文测试解密与筛选
  const origFetch = globalThis.fetch;
  globalThis.fetch = async () => ({
    ok: true,
    text: async () => JSON.stringify({ encrypted, update_time: '2026-11-29T00:00:00Z' }),
  });
  try {
    const { header, count } = await client.getCookieHeader('https://www.netflix.com/title/81726714', true);
    assert.equal(count, 1);
    assert.equal(header, 'NetflixId=abc');
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('parseNetscapeCookies parses standard and #HttpOnly_ lines', () => {
  const sample = `# Netscape HTTP Cookie File
.netflix.com\tTRUE\t/\tTRUE\t0\tNetflixId\ttok123
#HttpOnly_.amazon.co.jp\tTRUE\t/\tTRUE\t0\tat-acbjp\tamz456
`;
  const list = parseNetscapeCookies(sample);
  assert.equal(list.length, 2);
  assert.equal(list[0].domain, '.netflix.com');
  assert.equal(list[0].httpOnly, false);
  assert.equal(list[1].domain, '.amazon.co.jp');
  assert.equal(list[1].httpOnly, true);
});
