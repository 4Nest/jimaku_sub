import test from 'node:test';
import assert from 'node:assert/strict';
import {
  effectiveWatchIntervalSec,
  isWatchDue,
  computeNextWakeDelaySec,
} from '../src/schedule-utils.mjs';

test('effectiveWatchIntervalSec falls back to global default when unset or out of range', () => {
  assert.equal(effectiveWatchIntervalSec({ check_interval_seconds: null }, 1200), 1200);
  assert.equal(effectiveWatchIntervalSec({ check_interval_seconds: undefined }, 1200), 1200);
  assert.equal(effectiveWatchIntervalSec({ check_interval_seconds: 15 }, 1200), 1200);
  assert.equal(effectiveWatchIntervalSec({ check_interval_seconds: 300 }, 1200), 300);
  assert.equal(effectiveWatchIntervalSec({ check_interval_seconds: 86400 }, 1200), 86400);
});

test('isWatchDue checks per-watch interval against last_checked_at with 3s tolerance', () => {
  const now = Date.parse('2026-11-30T10:00:00Z');
  assert.equal(isWatchDue({ id: 1, enabled: true, last_checked_at: null }, 1200, now), true);

  // 5 分钟前刚检查过，单条周期 10 分钟 -> 未到期
  const fiveMinAgo = new Date(now - 300_000).toISOString();
  assert.equal(
    isWatchDue({ id: 1, enabled: true, check_interval_seconds: 600, last_checked_at: fiveMinAgo }, 1200, now),
    false
  );

  // 5 分钟前刚检查过，单条周期 5 分钟 -> 到期
  assert.equal(
    isWatchDue({ id: 1, enabled: true, check_interval_seconds: 300, last_checked_at: fiveMinAgo }, 1200, now),
    true
  );

  // 提前 2 秒唤醒仍在宽容度内 -> 到期
  const almostFiveMinAgo = new Date(now - 298_000).toISOString();
  assert.equal(
    isWatchDue({ id: 1, enabled: true, check_interval_seconds: 300, last_checked_at: almostFiveMinAgo }, 1200, now),
    true
  );

  // 已暂停的任务永不到期
  assert.equal(
    isWatchDue({ id: 1, enabled: false, check_interval_seconds: 60, last_checked_at: null }, 1200, now),
    false
  );
});

test('computeNextWakeDelaySec picks earliest due enabled watch capped by global interval', () => {
  const now = Date.parse('2026-11-30T10:00:00Z');
  const watches = [
    // 每 6 小时，刚检查过 -> 剩余 21600s
    { id: 1, platform: 'netflix', enabled: true, check_interval_seconds: 21600, last_checked_at: new Date(now).toISOString() },
    // 每 5 分钟，2 分钟前检查过 -> 剩余 180s
    { id: 2, platform: 'amazon', enabled: true, check_interval_seconds: 300, last_checked_at: new Date(now - 120_000).toISOString() },
  ];
  assert.equal(computeNextWakeDelaySec(watches, 1200, now), 180);

  // 若 amazon 平台因 Cookie 失效被暂停，忽略 amazon，返回上限 defaultIntervalSec(1200)
  const paused = new Set(['amazon']);
  assert.equal(computeNextWakeDelaySec(watches, 1200, now, paused), 1200);
});
