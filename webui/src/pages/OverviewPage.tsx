import { useCallback, useEffect, useState } from 'react'
import {
  Activity,
  CheckCircle2,
  Clock,
  Play,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  AlertTriangle,
} from 'lucide-react'
import { toast } from 'sonner'
import {
  api,
  type CookieVerifyResult,
  type OverviewResponse,
} from '@/lib/api'
import { fmtClockTime, fmtIntervalShort, PLATFORM_META } from '@/lib/format'
import { PlatformBadge } from '@/components/PlatformBadge'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'

interface OverviewPageProps {
  onNavigateCookies: (platform?: string) => void
  onOverviewLoaded?: (data: OverviewResponse) => void
}

const CHANNEL_ORDER = [
  { key: 'jimaku', label: 'Jimaku', color: 'bg-zinc-700 dark:bg-zinc-300' },
  { key: 'goindex', label: 'GoIndex', color: 'bg-amber-500' },
  { key: 'netflix', label: 'Netflix', color: 'bg-red-600' },
  { key: 'amazon', label: 'Amazon', color: 'bg-sky-500' },
  { key: 'tver', label: 'TVer', color: 'bg-blue-600' },
  { key: 'abema', label: 'ABEMA', color: 'bg-emerald-500' },
] as const

export function OverviewPage({ onNavigateCookies, onOverviewLoaded }: OverviewPageProps) {
  const [data, setData] = useState<OverviewResponse | null>(null)
  const [loading, setLoading] = useState(true)
  const [checkingAll, setCheckingAll] = useState(false)
  const [verifyingPlat, setVerifyingPlat] = useState<string | null>(null)
  const [verifyMap, setVerifyMap] = useState<Record<string, CookieVerifyResult>>({})

  const load = useCallback(async () => {
    try {
      const res = await api<OverviewResponse>('/web/api/overview')
      setData(res)
      onOverviewLoaded?.(res)
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '加载服务总览失败')
    } finally {
      setLoading(false)
    }
  }, [onOverviewLoaded])

  useEffect(() => {
    void load()
  }, [load])

  async function handleCheckNow() {
    setCheckingAll(true)
    try {
      await api('/web/api/checknow', { method: 'POST', body: '{}' })
      toast.success('已触发全通道同步检查')
      setTimeout(() => void load(), 1500)
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '触发检查失败')
    } finally {
      setCheckingAll(false)
    }
  }

  async function handleVerify(platform: string) {
    setVerifyingPlat(platform)
    try {
      const res = await api<CookieVerifyResult>('/web/api/cookies/verify', {
        method: 'POST',
        body: JSON.stringify({ platform }),
      })
      setVerifyMap((prev) => ({ ...prev, [platform]: res }))
      if (res.status === 'ok') {
        toast.success(`${PLATFORM_META[platform]?.label || platform}：${res.message}`)
      } else if (res.status === 'region_locked') {
        toast.warning(res.message)
      } else {
        toast.error(res.message)
      }
      void load()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '检测失败')
    } finally {
      setVerifyingPlat(null)
    }
  }

  if (loading || !data) {
    return (
      <div className="space-y-6">
        <div className="flex items-center justify-between">
          <Skeleton className="h-7 w-40" />
          <Skeleton className="h-9 w-48" />
        </div>
        <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-4">
          {[0, 1, 2, 3].map((i) => (
            <Skeleton key={i} className="h-24 rounded-lg" />
          ))}
        </div>
        <Skeleton className="h-44 rounded-lg" />
        <Skeleton className="h-56 rounded-lg" />
      </div>
    )
  }

  const stats = data.source_stats
  const channelItems = CHANNEL_ORDER.map((c) => ({
    ...c,
    value: stats[c.key] || 0,
  }))
  const totalPushed = channelItems.reduce((sum, x) => sum + x.value, 0)
  const paused = data.worker_status?.paused_platforms || []
  const defaultWorkerIv = data.source_settings?.worker_interval_seconds || 1200

  return (
    <div className="space-y-6">
      <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">服务总览</h1>
          <p className="text-xs text-muted-foreground mt-0.5">
            6 大字幕通道推送量、调度器心跳与流媒体 Worker 运行态
          </p>
        </div>
        <div className="flex items-center gap-2">
          <Button variant="outline" size="sm" onClick={() => void load()}>
            <RefreshCw className="h-3.5 w-3.5" />
            刷新
          </Button>
          <Button size="sm" onClick={handleCheckNow} disabled={checkingAll}>
            <Play className="h-3.5 w-3.5" />
            {checkingAll ? '已触发...' : '立即全量检查'}
          </Button>
        </div>
      </div>

      {/* 核心指标条（克制简洁的 Operate 信息行） */}
      <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3.5">
        <div className="rounded-lg border border-border bg-card p-4">
          <div className="flex items-center justify-between text-xs text-muted-foreground">
            <span>频道累计推送</span>
            <Badge variant={data.channel_enabled ? 'success' : 'secondary'}>
              {data.channel_enabled ? '频道开启' : '未开启'}
            </Badge>
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight tabular-nums">
            {data.channel_pushed_count.toLocaleString()}
          </div>
          <div className="mt-1 text-xs text-muted-foreground">跨 6 通道自动去重归档</div>
        </div>

        <div className="rounded-lg border border-border bg-card p-4">
          <div className="flex items-center justify-between text-xs text-muted-foreground">
            <span>流媒体追更任务</span>
            <span className="font-mono text-[11px]">默认 {fmtIntervalShort(defaultWorkerIv)}</span>
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight tabular-nums">
            {data.watches_count}
          </div>
          <div className="mt-1 text-xs text-muted-foreground">支持单条独立周期与 ZIP 合集</div>
        </div>

        <div className="rounded-lg border border-border bg-card p-4">
          <div className="flex items-center justify-between text-xs text-muted-foreground">
            <span>Jimaku 动态订阅</span>
            <span className="font-mono text-[11px]">周期 {fmtIntervalShort(data.interval_seconds)}</span>
          </div>
          <div className="mt-2 text-2xl font-semibold tracking-tight tabular-nums">
            {data.subscriptions_count}
          </div>
          <div className="mt-1 text-xs text-muted-foreground tabular-nums">
            私聊通知 {data.notified_count} · 落盘 {data.downloaded_count}
          </div>
        </div>

        <div className="rounded-lg border border-border bg-card p-4">
          <div className="flex items-center justify-between text-xs text-muted-foreground">
            <span>上次轮询检查</span>
            <Badge variant={data.checking ? 'warning' : 'success'}>
              <Activity className="h-3 w-3" />
              {data.checking ? '运行中' : '空闲'}
            </Badge>
          </div>
          <div className="mt-2 text-base font-semibold font-mono tabular-nums truncate pt-1">
            {data.last_check_at || '尚未检查'}
          </div>
          <div className="mt-1 text-xs text-muted-foreground flex items-center gap-1 tabular-nums">
            <Clock className="h-3 w-3 shrink-0" />
            {data.worker_status?.next_cycle_at
              ? `Worker 下次唤醒 ${fmtClockTime(data.worker_status.next_cycle_at)}`
              : 'Worker 待命中'}
          </div>
        </div>
      </div>

      {/* 通道推送占比 */}
      <Card>
        <CardHeader className="flex-row flex-wrap items-center justify-between gap-3 space-y-0">
          <div>
            <CardTitle>通道推送分布</CardTitle>
            <CardDescription className="mt-1">各来源累计已推送至 Telegram 频道的字幕占比</CardDescription>
          </div>
          <span className="font-mono text-xs text-muted-foreground tabular-nums whitespace-nowrap shrink-0">
            TOTAL {totalPushed.toLocaleString()}
          </span>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="flex h-2.5 w-full overflow-hidden rounded-full bg-muted">
            {totalPushed > 0 &&
              channelItems
                .filter((x) => x.value > 0)
                .map((x) => (
                  <div
                    key={x.key}
                    className={x.color}
                    style={{ width: `${Math.max(1, (x.value / totalPushed) * 100)}%` }}
                    title={`${x.label}: ${x.value}`}
                  />
                ))}
          </div>
          <div className="grid grid-cols-2 sm:grid-cols-3 lg:grid-cols-6 gap-3">
            {channelItems.map((x) => {
              const pct = totalPushed > 0 ? ((x.value / totalPushed) * 100).toFixed(1) : '0.0'
              return (
                <div
                  key={x.key}
                  className="rounded-md border border-border/80 bg-muted/25 px-3 py-2.5"
                >
                  <div className="flex items-center justify-between text-xs">
                    <span className="inline-flex items-center gap-1.5 font-medium">
                      <span className={`h-2 w-2 rounded-full ${x.color}`} />
                      {x.label}
                    </span>
                    <span className="font-mono text-[11px] text-muted-foreground tabular-nums">
                      {pct}%
                    </span>
                  </div>
                  <div className="mt-1.5 text-lg font-semibold font-mono tabular-nums">
                    {x.value.toLocaleString()}
                  </div>
                </div>
              )
            })}
          </div>
        </CardContent>
      </Card>

      {/* 流媒体平台 Cookie 与就绪态 */}
      <Card>
        <CardHeader className="flex-row flex-wrap items-center justify-between gap-3 space-y-0">
          <div>
            <CardTitle>流媒体平台认证与日区解锁状态</CardTitle>
            <CardDescription className="mt-1">
              可随时一键检测登录有效性、生效片库地区与日区非自制番解锁情况
            </CardDescription>
          </div>
          <Button variant="outline" size="sm" className="shrink-0" onClick={() => onNavigateCookies()}>
            管理 Cookie 与节点
          </Button>
        </CardHeader>
        <CardContent className="p-0 pt-2">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>平台</TableHead>
                <TableHead>有效 Cookie</TableHead>
                <TableHead>关键认证项</TableHead>
                <TableHead>运行状态 / 检测结果</TableHead>
                <TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {(['netflix', 'amazon', 'abema'] as const).map((plat) => {
                const info = data.cookies.platforms?.[plat] || {
                  count: 0,
                  domains: [],
                  key_cookies: [],
                }
                const isPaused = paused.includes(plat)
                const v = verifyMap[plat]
                const busy = verifyingPlat === plat
                return (
                  <TableRow key={plat}>
                    <TableCell>
                      <PlatformBadge platform={plat} />
                    </TableCell>
                    <TableCell className="font-mono text-xs tabular-nums">
                      {info.count} 条
                    </TableCell>
                    <TableCell className="font-mono text-xs text-muted-foreground">
                      {info.key_cookies.length > 0
                        ? info.key_cookies.join(', ')
                        : plat === 'abema'
                          ? '免费番免登录'
                          : '未检出'}
                    </TableCell>
                    <TableCell>
                      <div className="flex flex-col gap-1">
                        <div>
                          {v ? (
                            v.status === 'ok' ? (
                              <Badge variant="success">
                                <CheckCircle2 className="h-3 w-3" />
                                有效 · 日区已解锁
                              </Badge>
                            ) : v.status === 'region_locked' ? (
                              <Badge variant="warning">
                                <AlertTriangle className="h-3 w-3" />
                                有效 · 锁定 {v.geo_country || '非日区'}
                              </Badge>
                            ) : (
                              <Badge variant="destructive">
                                <ShieldAlert className="h-3 w-3" />
                                失效或异常
                              </Badge>
                            )
                          ) : isPaused ? (
                            <Badge variant="destructive">认证失效已暂停</Badge>
                          ) : info.count > 0 || plat === 'abema' ? (
                            <Badge variant="success">就绪</Badge>
                          ) : (
                            <Badge variant="warning">未配置 Cookie</Badge>
                          )}
                        </div>
                        {v && (
                          <span className="text-xs text-muted-foreground max-w-md">
                            {v.message}
                          </span>
                        )}
                      </div>
                    </TableCell>
                    <TableCell className="text-right">
                      <div className="inline-flex items-center gap-1.5">
                        <Button
                          variant="outline"
                          size="sm"
                          disabled={busy}
                          onClick={() => void handleVerify(plat)}
                        >
                          <ShieldCheck className="h-3.5 w-3.5" />
                          {busy ? '检测中...' : '一键检测'}
                        </Button>
                        <Button
                          variant="ghost"
                          size="sm"
                          onClick={() => onNavigateCookies(plat)}
                        >
                          维护
                        </Button>
                      </div>
                    </TableCell>
                  </TableRow>
                )
              })}
            </TableBody>
          </Table>
        </CardContent>
      </Card>
    </div>
  )
}
