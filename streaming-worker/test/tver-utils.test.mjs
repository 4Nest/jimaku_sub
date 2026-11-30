import test from 'node:test';
import assert from 'node:assert/strict';
import {
  collectTverSubtitleEpisodes,
  deriveTverEpisodeTag,
  extractTverId,
  pickStreaksApiKey,
} from '../src/tver-utils.mjs';

test('TVer helpers parse URLs, episode tags, streaks keys, and subtitle episodes', () => {
  assert.deepEqual(extractTverId('https://tver.jp/episodes/epyiknnk0x'), { kind: 'episodes', id: 'epyiknnk0x' });
  assert.deepEqual(extractTverId('https://tver.jp/series/sr5rbukl21'), { kind: 'series', id: 'sr5rbukl21' });
  assert.equal(deriveTverEpisodeTag('第8話「生と死の狭間」', 'ep1'), 'E08');
  assert.equal(deriveTverEpisodeTag('8話「子供狩り巡査長」', 'ep2'), 'E08');
  assert.equal(deriveTverEpisodeTag('R172「不思議な少年」', 'ep3'), 'R172');

  assert.equal(
    pickStreaksApiKey({ 'tver-abc': { api_key: { key01: 'secret1' } } }, 'tver-abc'),
    'secret1'
  );

  const eps = collectTverSubtitleEpisodes({
    result: {
      contents: [
        { content: { id: 'ep1', seriesID: 'sr1', seriesTitle: 'A', title: '第1話', isSubtitle: true } },
        { content: { id: 'ep2', seriesID: 'sr1', seriesTitle: 'A', title: '第2話', isSubtitle: false } },
      ],
    },
  });
  assert.equal(eps.length, 1);
  assert.equal(eps[0].episodeId, 'ep1');
});
