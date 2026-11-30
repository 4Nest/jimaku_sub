import test from 'node:test';
import assert from 'node:assert/strict';
import {
  computeRetiredWatchIds,
  extractStreamingLinksFromAniList,
  isSeasonalNewAnime,
  normalizeAnimeTitle,
  parseAmazonGenreIndexHtml,
  parseNetflixGenreIndexHtml,
} from '../src/discovery-utils.mjs';

test('isSeasonalNewAnime keeps current seasonal anime and filters finished or long-running shows', () => {
  const now = Date.UTC(2026, 10, 30); // 2026-11-30
  assert.equal(
    isSeasonalNewAnime({ status: 'RELEASING', format: 'TV', episodes: 12, startDate: { year: 2026, month: 10, day: 5 } }, now),
    true
  );
  // 完结番过滤
  assert.equal(
    isSeasonalNewAnime({ status: 'FINISHED', format: 'TV', episodes: 12, startDate: { year: 2026, month: 7, day: 1 } }, now),
    false
  );
  // 长年老番（名侦探柯南 / 海贼王）过滤
  assert.equal(
    isSeasonalNewAnime({ status: 'RELEASING', format: 'TV', episodes: null, startDate: { year: 1999, month: 10, day: 20 } }, now),
    false
  );
  assert.equal(
    isSeasonalNewAnime({ status: 'RELEASING', format: 'TV', episodes: 100, startDate: { year: 2026, month: 4, day: 1 } }, now),
    false
  );
});

test('extractStreamingLinksFromAniList extracts Netflix, Amazon JP, and TVer links', () => {
  const links = extractStreamingLinksFromAniList({
    externalLinks: [
      { site: 'Netflix', url: 'https://www.netflix.com/us/title/81712068' },
      { site: 'Amazon', url: 'https://www.amazon.co.jp/gp/video/detail/B0GL9CRQGZ' },
      { site: 'Amazon US', url: 'https://www.amazon.com/gp/video/detail/B0HLCHQS6T' },
      { site: 'TVer', url: 'https://tver.jp/series/sr5rbukl21' },
    ],
  });
  assert.equal(links.length, 3);
  assert.deepEqual(links.map((l) => `${l.platform}:${l.series_id}`), [
    'netflix:81712068',
    'amazon:B0GL9CRQGZ',
    'tver:sr5rbukl21',
  ]);
  assert.equal(normalizeAnimeTitle('薬屋のひとりごと 第3期！'), '薬屋のひとりごと');
});

test('computeRetiredWatchIds retires only stale auto_managed watches outside active seasonal set', () => {
  const now = Date.UTC(2026, 10, 30);
  const oldIso = new Date(now - 20 * 86_400_000).toISOString();
  const watches = [
    { id: 1, platform: 'netflix', series_id: '111', auto_managed: true, enabled: true, last_checked_at: oldIso },
    { id: 2, platform: 'netflix', series_id: '222', auto_managed: true, enabled: true, last_checked_at: oldIso },
    { id: 3, platform: 'netflix', series_id: '333', auto_managed: false, enabled: true, last_checked_at: oldIso },
  ];
  assert.deepEqual(computeRetiredWatchIds(watches, new Set(['netflix:111']), now, 14), [2]);
});

test('parseAmazonGenreIndexHtml and parseNetflixGenreIndexHtml parse real catalog snippets', () => {
  const amzHtml = `<a class="shared-poster-link" href="/-/zh/gp/video/detail/B0HFN74P3W?jic=8" aria-label="劇場版『チェンソーマン レゼ篇』" data-testid="poster-link">`;
  const amzIdx = parseAmazonGenreIndexHtml(amzHtml);
  assert.equal(amzIdx.get(normalizeAnimeTitle('劇場版『チェンソーマン レゼ篇』')), 'B0HFN74P3W');

  const nfHtml = `"Show:{\\"videoId\\":81712068}":{"__typename":"Show","videoId":81712068,"title":"薬屋のひとりごと"}`;
  const nfIdx = parseNetflixGenreIndexHtml(nfHtml);
  assert.equal(nfIdx.get(normalizeAnimeTitle('薬屋のひとりごと')), '81712068');
});
