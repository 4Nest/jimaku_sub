// 流媒体单条追更独立周期调度工具（零外部依赖，便于 Node 原生单测）

export const MIN_WATCH_INTERVAL_SEC = 60;
export const MAX_WATCH_INTERVAL_SEC = 7 * 86400; // 7 天
export const MIN_WAKE_DELAY_SEC = 30;
const DUE_TOLERANCE_SEC = 3;

export function effectiveWatchIntervalSec(watch, defaultIntervalSec) {
  const fallback = Number.isFinite(Number(defaultIntervalSec))
    ? Math.max(MIN_WATCH_INTERVAL_SEC, Math.round(Number(defaultIntervalSec)))
    : 1200;
  const custom = watch && watch.check_interval_seconds !== null && watch.check_interval_seconds !== undefined
    ? Number(watch.check_interval_seconds)
    : NaN;
  if (Number.isFinite(custom) && custom >= MIN_WATCH_INTERVAL_SEC && custom <= MAX_WATCH_INTERVAL_SEC) {
    return Math.round(custom);
  }
  return fallback;
}

export function isWatchDue(watch, defaultIntervalSec, nowMs = Date.now()) {
  if (!watch || watch.enabled === false) return false;
  if (!watch.last_checked_at) return true;
  const lastMs = Date.parse(watch.last_checked_at);
  if (!Number.isFinite(lastMs)) return true;
  const effSec = effectiveWatchIntervalSec(watch, defaultIntervalSec);
  const elapsedSec = (nowMs - lastMs) / 1000;
  return elapsedSec >= effSec - DUE_TOLERANCE_SEC;
}

export function computeNextWakeDelaySec(watches, defaultIntervalSec, nowMs = Date.now(), pausedPlatforms = null) {
  const fallback = Number.isFinite(Number(defaultIntervalSec))
    ? Math.max(MIN_WATCH_INTERVAL_SEC, Math.round(Number(defaultIntervalSec)))
    : 1200;
  if (!Array.isArray(watches) || watches.length === 0) {
    return fallback;
  }

  let minRemaining = Infinity;
  for (const watch of watches) {
    if (!watch || watch.enabled === false) continue;
    const plat = String(watch.platform || '').toLowerCase();
    if (pausedPlatforms && pausedPlatforms.has(plat)) continue;

    const effSec = effectiveWatchIntervalSec(watch, fallback);
    if (!watch.last_checked_at) {
      minRemaining = Math.min(minRemaining, MIN_WAKE_DELAY_SEC);
      continue;
    }
    const lastMs = Date.parse(watch.last_checked_at);
    if (!Number.isFinite(lastMs)) {
      minRemaining = Math.min(minRemaining, MIN_WAKE_DELAY_SEC);
      continue;
    }
    const elapsedSec = Math.max(0, (nowMs - lastMs) / 1000);
    const remaining = Math.max(0, effSec - elapsedSec);
    minRemaining = Math.min(minRemaining, remaining);
  }

  if (!Number.isFinite(minRemaining)) {
    return fallback;
  }
  // 夹紧到 [MIN_WAKE_DELAY_SEC, fallback]：短周期任务能按时醒来，长周期任务也不耽误定期同步主服务配置
  return Math.max(MIN_WAKE_DELAY_SEC, Math.min(Math.ceil(minRemaining), fallback));
}
