import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { convertSubtitleToSrt, ttmlToSrt, vttToSrt } from '../src/converter.mjs';
import { ManualCookieStore, parseNetscapeCookies } from '../src/cookies.mjs';
import {
  buildAbemaManifestUrl,
  buildAbemaVttUrl,
  deriveAbemaSE,
  extractAbemaEpisodeId,
  extractSubtitlePathFromMpd,
} from '../src/abema-utils.mjs';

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

test('ttmlToSrt distinguishes Netflix IMSC1.1 bottom lrtb vs top/vertical tbrl an8 and deduplicates merged an8', () => {
  const xml = `<?xml version="1.0" encoding="utf-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:tts="http://www.w3.org/ns/ttml#styling" ttp:tickRate="10000000">
  <head>
    <styling>
      <initial tts:extent="80.000% 80.000%" tts:origin="10.000% 10.000%" tts:writingMode="lrtb"/>
    </styling>
    <layout>
      <region xml:id="region0" tts:displayAlign="after" tts:extent="80.000% 80.000%" tts:origin="10.000% 10.000%" tts:writingMode="lrtb"/>
      <region xml:id="region1" tts:displayAlign="before" tts:extent="80.000% 80.000%" tts:origin="10.000% 10.000%" tts:writingMode="tbrl"/>
      <region xml:id="region2" tts:displayAlign="before" tts:extent="80.000% 80.000%" tts:origin="10.000% 10.000%" tts:writingMode="lrtb"/>
      <region xml:id="region3" tts:displayAlign="after" tts:extent="80.000% 80.000%" tts:origin="10.000% 10.000%" tts:writingMode="tbrl"/>
    </layout>
  </head>
  <body>
    <div>
      <p begin="10000000t" end="30000000t" region="region1">♪～</p>
      <p begin="40000000t" end="60000000t" region="region0">通常のセリフ</p>
      <p begin="70000000t" end="90000000t" region="region2">画面上部テキスト</p>
      <p begin="100000000t" end="120000000t" region="region3">縦書き1行目</p>
      <p begin="100000000t" end="120000000t" region="region3">縦書き2行目</p>
      <p begin="130000000t" end="150000000t" region="region0">下のセリフ</p>
      <p begin="130000000t" end="150000000t" region="region2">上の注釈</p>
    </div>
  </body>
</tt>`;

  const srt = ttmlToSrt(xml, { keepRuby: true });
  assert.match(srt, /00:00:01,000 --> 00:00:03,000\n\{\\an8\}♪～/);
  assert.match(srt, /00:00:04,000 --> 00:00:06,000\n通常のセリフ/);
  assert.doesNotMatch(srt, /\{\\an8\}通常のセリフ/);
  assert.match(srt, /00:00:07,000 --> 00:00:09,000\n\{\\an8\}画面上部テキスト/);
  // 同时间戳双条竖排合并后仅保留一个 {\an8}
  assert.match(srt, /00:00:10,000 --> 00:00:12,000\n\{\\an8\}縦書き1行目\n縦書き2行目/);
  // 同时间戳但一上一下应拆分为两条独立 cue
  assert.match(srt, /00:00:13,000 --> 00:00:15,000\n\{\\an8\}上の注釈/);
  assert.match(srt, /00:00:13,000 --> 00:00:15,000\n下のセリフ/);
});

test('vttToSrt handles integer top line numbers and REGION viewportanchor', () => {
  const vtt = `WEBVTT

REGION
id:topBox
viewportanchor:50%,12%

00:00:01.000 --> 00:00:03.000 line:0
最上段

00:00:04.000 --> 00:00:06.000 line:-1
最下段

00:00:07.000 --> 00:00:09.000 region:topBox
リージョン上部
`;
  const srt = vttToSrt(vtt, { keepRuby: true });
  assert.match(srt, /00:00:01,000 --> 00:00:03,000\n\{\\an8\}最上段/);
  assert.match(srt, /00:00:04,000 --> 00:00:06,000\n最下段/);
  assert.doesNotMatch(srt, /\{\\an8\}最下段/);
  assert.match(srt, /00:00:07,000 --> 00:00:09,000\n\{\\an8\}リージョン上部/);
});

test('parseNetscapeCookies parses standard and #HttpOnly_ lines', () => {
  const sample = `# Netscape HTTP Cookie File
.netflix.com\tTRUE\t/\tTRUE\t0\tNetflixId\ttok123
#HttpOnly_.amazon.co.jp\tTRUE\t/\tTRUE\t0\tat-acbjp\tamz456
.abema.tv\tTRUE\t/\tTRUE\t0\tabema_uid\tabm789
`;
  const list = parseNetscapeCookies(sample);
  assert.equal(list.length, 3);
  assert.equal(list[0].domain, '.netflix.com');
  assert.equal(list[0].httpOnly, false);
  assert.equal(list[1].domain, '.amazon.co.jp');
  assert.equal(list[1].httpOnly, true);
  assert.equal(list[2].domain, '.abema.tv');
});

test('ManualCookieStore filters per platform and updates site fingerprint only on target change', () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'manual-ck-'));
  const cookiesFile = path.join(tmpDir, 'cookies.txt');
  fs.writeFileSync(
    cookiesFile,
    [
      '.netflix.com\tTRUE\t/\tTRUE\t0\tNetflixId\tnf-1',
      '.amazon.co.jp\tTRUE\t/\tTRUE\t0\tat-acbjp\tamz-1',
      '.abema.tv\tTRUE\t/\tTRUE\t0\tabema_uid\tabm-1',
    ].join('\n') + '\n',
    'utf8'
  );

  try {
    const store = new ManualCookieStore({ cookiesFile });
    const nfHeader = store.getCookieHeader('https://www.netflix.com/title/83137344');
    assert.equal(nfHeader.count, 1);
    assert.equal(nfHeader.header, 'NetflixId=nf-1');

    const fp1 = store.getSiteFingerprint(['netflix.com']);
    // 仅更新 amazon Cookie，netflix 指纹不变
    fs.writeFileSync(
      cookiesFile,
      [
        '.netflix.com\tTRUE\t/\tTRUE\t0\tNetflixId\tnf-1',
        '.amazon.co.jp\tTRUE\t/\tTRUE\t0\tat-acbjp\tamz-2',
      ].join('\n') + '\n',
      'utf8'
    );
    const fp2 = store.getSiteFingerprint(['netflix.com']);
    assert.equal(fp1, fp2);

    // 更新 netflix Cookie，指纹变化
    fs.writeFileSync(cookiesFile, '.netflix.com\tTRUE\t/\tTRUE\t0\tNetflixId\tnf-2\n', 'utf8');
    const fp3 = store.getSiteFingerprint(['netflix.com']);
    assert.notEqual(fp2, fp3);

    const summary = store.inspectPlatforms();
    assert.equal(summary.file_exists, true);
    assert.equal(summary.platforms.netflix.count, 1);
    assert.deepEqual(summary.platforms.netflix.key_cookies, ['NetflixId']);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('ABEMA helpers parse episode id, season/episode number, and MPD subtitle path', () => {
  assert.equal(
    extractAbemaEpisodeId('https://abema.tv/video/episode/26-214_s1_p3?utm=1'),
    '26-214_s1_p3'
  );
  assert.equal(deriveAbemaSE('26-214_s1_p3'), 'S01E03');
  assert.equal(deriveAbemaSE('26-214_s2_p12'), 'S02E12');
  assert.equal(
    buildAbemaManifestUrl('26-214_s1_p3'),
    'https://vod-abematv.akamaized.net/program/26-214_s1_p3/manifest.mpd'
  );

  const sampleMpd = `<?xml version="1.0"?>
<MPD>
  <Period>
    <AdaptationSet mimeType="text/vtt" lang="ja">
      <Representation id="sub">
        <BaseURL>program/26-214_s1_p3/subtitle_ja.vtt</BaseURL>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>`;
  const subPath = extractSubtitlePathFromMpd(sampleMpd);
  assert.equal(subPath, 'program/26-214_s1_p3/subtitle_ja.vtt');
  assert.equal(
    buildAbemaVttUrl(subPath),
    'https://vod-abematv.akamaized.net/program/26-214_s1_p3/subtitle_ja.vtt'
  );
});
