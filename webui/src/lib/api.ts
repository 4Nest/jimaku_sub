export interface SourceStats {
  jimaku: number
  goindex: number
  netflix: number
  amazon: number
  abema: number
  tver: number
}

export interface SourceSettings {
  jimaku_enabled: boolean
  goindex_enabled: boolean
  goindex_base_url: string
  goindex_password_set: boolean
  scheduler_interval_seconds: number
  worker_interval_seconds: number
}

export interface PlatformCookieInfo {
  count: number
  domains: string[]
  key_cookies: string[]
}

export interface CookieSummary {
  file_exists: boolean
  updated_at: string | null
  total_cookies: number
  platforms: Record<string, PlatformCookieInfo>
}

export interface WorkerStatus {
  running?: boolean
  pending_rescan?: boolean
  interval_seconds?: number
  last_cycle_at?: string | null
  next_cycle_at?: string | null
  paused_platforms?: string[]
  cookiecloud?: {
    enabled: boolean
    configured: boolean
    last_sync_at: string | null
    last_error: string | null
  }
}

export interface OverviewResponse {
  checking: boolean
  last_check_at: string | null
  interval_seconds: number
  download_enabled: boolean
  channel_enabled: boolean
  notified_count: number
  downloaded_count: number
  channel_pushed_count: number
  subscriptions_count: number
  watches_count: number
  source_stats: SourceStats
  source_settings: SourceSettings
  worker_status: WorkerStatus | null
  cookies: CookieSummary
}

export interface WatchItem {
  id: number
  platform: string
  series_id: string
  source_url: string
  title_ja: string | null
  title_en: string | null
  anilist_id: number | null
  lang_filter: string
  enabled: boolean
  created_at: string
  last_checked_at: string | null
  last_error: string | null
  check_interval_seconds: number | null
  bundle_zip: boolean
  ingested_count: number
}

export interface SubscriptionItem {
  entry_id: number
  title: string | null
  keywords: string[]
  created_at: string
  muted: boolean
  auto_download: boolean | null
  send_file: boolean
}

export interface JimakuSearchEntry {
  id: number
  name: string
  english_name: string | null
  japanese_name: string | null
  anilist_id: number | null
}

export interface HistoryRecord {
  id: number
  entry_id: number
  source: string
  entry_name: string
  file_name: string
  file_url: string
  file_size: number | null
  pushed: number
  pushed_at: string
}

export interface ProxyNode {
  name: string
  type: string
  is_jp: boolean
  dialer: string
}

export interface ProxyNodesResponse {
  selected: string
  active_nodes: string[]
  jp_count: number
  total_count: number
  updated_at: string | null
  nodes: ProxyNode[]
}

export interface ProxyGeo {
  ok: boolean
  ip: string | null
  country: string | null
  isp: string | null
  error?: string
}

export interface CookieVerifyResult {
  platform: string
  valid: boolean
  jp_unlocked?: boolean
  status: 'ok' | 'region_locked' | 'expired' | 'missing' | 'error'
  cookie_count: number
  membership?: string | null
  geo_country?: string | null
  signup_country?: string | null
  is_kids?: boolean
  proxy_geo?: ProxyGeo
  message: string
}

export interface CookieCloudConfig {
  enabled: boolean
  url: string
  uuid: string
  password_set: boolean
}

export interface CookieCloudSyncResult {
  ok: boolean
  update_time: string | null
  total_domains: number
  synced: Record<string, number>
  updated_platforms: string[]
}

export class ApiError extends Error {
  status: number
  constructor(status: number, message: string) {
    super(message)
    this.status = status
  }
}

export async function api<T>(path: string, init: RequestInit = {}): Promise<T> {
  const res = await fetch(path, {
    credentials: 'same-origin',
    headers: {
      'Content-Type': 'application/json',
      ...(init.headers || {}),
    },
    ...init,
  })
  const text = await res.text()
  let data: unknown = null
  try {
    data = text ? JSON.parse(text) : null
  } catch {
    data = text
  }
  if (!res.ok) {
    const msg =
      (data && typeof data === 'object' && 'error' in data && typeof (data as { error?: unknown }).error === 'string'
        ? (data as { error: string }).error
        : null) ||
      (typeof data === 'string' && data) ||
      `HTTP ${res.status}`
    throw new ApiError(res.status, msg)
  }
  return data as T
}
