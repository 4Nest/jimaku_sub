import test from 'node:test';
import assert from 'node:assert/strict';
import {
  cleanNetflixPublicTitle,
  extractNetflixPublicTitleFromHtml,
  hasJapaneseChars,
  pickBestAniListMatch,
} from '../src/title-utils.mjs';

test('hasJapaneseChars distinguishes Japanese titles from English titles', () => {
  assert.equal(hasJapaneseChars('生徒会にも穴はある！'), true);
  assert.equal(hasJapaneseChars('FX戦士くるみちゃん'), true);
  assert.equal(hasJapaneseChars('Even the Student Council Has Its Holes!'), false);
  assert.equal(hasJapaneseChars('FX Fighter Kurumi-chan'), false);
});

test('cleanNetflixPublicTitle strips BOM, watch suffix, and Netflix branding', () => {
  assert.equal(cleanNetflixPublicTitle('FX戦士くるみちゃん\ufeffを観\ufeffる | Netflix'), 'FX戦士くるみちゃん');
  assert.equal(
    cleanNetflixPublicTitle('生徒会にも穴はある!\ufeffを観\ufeffる | Netflix (ネットフリックス) 公式サイト'),
    '生徒会にも穴はある!'
  );
  assert.equal(cleanNetflixPublicTitle('Watch Solo Leveling | Netflix'), 'Solo Leveling');
});

test('extractNetflixPublicTitleFromHtml prefers JSON-LD then og:title then title', () => {
  const htmlOg =
    '<html><head><meta property="og:title" content="生徒会にも穴はある!&#xfeff;を観&#xfeff;る | Netflix"></head></html>';
  assert.equal(extractNetflixPublicTitleFromHtml(htmlOg), '生徒会にも穴はある!');

  const htmlLd =
    '<html><head><script type="application/ld+json">{"@type":"TVSeries","name":"葬送のフリーレン"}</script><title>Frieren | Netflix</title></head></html>';
  assert.equal(extractNetflixPublicTitleFromHtml(htmlLd), '葬送のフリーレン');
});

test('pickBestAniListMatch matches exact/close anime titles and rejects unrelated media', () => {
  const candidates = [
    {
      id: 191656,
      title: {
        native: '生徒会にも穴はある！',
        romaji: 'Seitokai ni mo Ana wa Aru!',
        english: 'Even the Student Council Has Its Holes!',
      },
      synonyms: [],
    },
  ];
  const hit = pickBestAniListMatch(candidates, 'Even the Student Council Has Its Holes!');
  assert.deepEqual(hit, {
    anilistId: 191656,
    titleJa: '生徒会にも穴はある！',
    titleEn: 'Even the Student Council Has Its Holes!',
  });

  const miss = pickBestAniListMatch(candidates, 'Stranger Things');
  assert.equal(miss, null);
});
