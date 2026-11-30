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
