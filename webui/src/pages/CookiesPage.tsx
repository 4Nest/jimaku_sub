import { useCallback, useEffect, useRef, useState, type DragEvent, type FormEvent } from 'react'
import {
  AlertTriangle,
  CheckCircle2,
  Cloud,
  Globe,
  RefreshCw,
  Save,
  ShieldAlert,
  ShieldCheck,
  Trash2,
  Upload,
} from 'lucide-react'
import { toast } from 'sonner'
import {
  api,
  type CookieCloudConfig,
  type CookieCloudSyncResult,
  type CookieSummary,
  type CookieVerifyResult,
  type ProxyGeo,
  type ProxyNodesResponse,
} from '@/lib/api'
import { PLATFORM_META } from '@/lib/format'
import { PlatformBadge } from '@/components/PlatformBadge'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import { Skeleton } from '@/components/ui/skeleton'
import { Switch } from '@/components/ui/switch'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Textarea } from '@/components/ui/textarea'

interface CookiesPageProps {
  initialPlatform?: string
}

export function CookiesPage({ initialPlatform }: CookiesPageProps) {
  const [loading, setLoading] = useState(true)
  const [cookies, setCookies] = useState<CookieSummary | null>(null)
  const [proxyData, setProxyData] = useState<ProxyNodesResponse | null>(null)
  const [selectedNode, setSelectedNode] = useState('auto_jp')
  const [switchingNode, setSwitchingNode] = useState(false)
  const [refreshingNodes, setRefreshingNodes] = useState(false)
  const [probingGeo, setProbingGeo] = useState(false)
  const [proxyGeo, setProxyGeo] = useState<ProxyGeo | null>(null)

  // 一键检测状态
  const [verifyingPlat, setVerifyingPlat] = useState<string | null>(null)
  const [verifyResult, setVerifyResult] = useState<CookieVerifyResult | null>(null)

  // CookieCloud 同步配置
  const [ccEnabled, setCcEnabled] = useState(false)
  const [ccUrl, setCcUrl] = useState('')
  const [ccUuid, setCcUuid] = useState('')
  const [ccPwd, setCcPwd] = useState('')
  const [ccPwdSet, setCcPwdSet] = useState(false)
  const [savingCc, setSavingCc] = useState(false)
  const [syncingCc, setSyncingCc] = useState(false)
  const [ccSyncSummary, setCcSyncSummary] = useState<string | null>(null)

  // 手动导入
  const [mode, setMode] = useState<'merge_platform' | 'replace_all'>('merge_platform')
  const [platform, setPlatform] = useState(initialPlatform || 'netflix')
  const [triggerAfter, setTriggerAfter] = useState(true)
  const [content, setContent] = useState('')
  const [savingManual, setSavingManual] = useState(false)
  const [dragging, setDragging] = useState(false)
  const fileInputRef = useRef<HTMLInputElement>(null)

  // 清空确认
  const [clearTarget, setClearTarget] = useState<string | null>(null)

  useEffect(() => {
    if (initialPlatform && ['netflix', 'amazon', 'abema'].includes(initialPlatform)) {
      setMode('merge_platform')
      setPlatform(initialPlatform)
    }
  }, [initialPlatform])

  const load = useCallback(async () => {
    try {
      const [ck, cc, proxy] = await Promise.all([
        api<CookieSummary>('/web/api/cookies'),
        api<CookieCloudConfig>('/web/api/cookiecloud').catch(() => null),
        api<ProxyNodesResponse>('/web/api/proxy/nodes').catch(() => null),
      ])
      setCookies(ck)
      if (cc) {
        setCcEnabled(Boolean(cc.enabled))
        setCcUrl(cc.url || '')
        setCcUuid(cc.uuid || '')
        setCcPwd('')
        setCcPwdSet(Boolean(cc.password_set))
      }
      if (proxy) {
        setProxyData(proxy)
        setSelectedNode(proxy.selected || 'auto_jp')
      }
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '加载 Cookie 与节点信息失败')
    } finally {
      setLoading(false)
    }
  }, [])

  useEffect(() => {
    void load()
  }, [load])

  async function handleVerify(plat: string) {
    setVerifyingPlat(plat)
    try {
      const res = await api<CookieVerifyResult>('/web/api/cookies/verify', {
        method: 'POST',
        body: JSON.stringify({ platform: plat }),
      })
      setVerifyResult(res)
      if (res.proxy_geo) setProxyGeo(res.proxy_geo)
      if (res.status === 'ok') {
        toast.success(`${PLATFORM_META[plat]?.label || plat}：检测通过，日区已解锁`)
      } else if (res.status === 'region_locked') {
        toast.warning(res.message)
      } else {
        toast.error(res.message)
      }
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '检测失败')
    } finally {
      setVerifyingPlat(null)
    }
  }

  async function handleProbeGeo() {
    setProbingGeo(true)
    try {
      const g = await api<ProxyGeo>('/web/api/proxy/geo')
      setProxyGeo(g)
      if (g.ip) {
        toast.success(`当前出口：${g.ip} (${g.country || '?'})`)
      } else {
        toast.error(g.error || '出口探测失败')
      }
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '出口探测失败')
    } finally {
      setProbingGeo(false)
    }
  }

  async function handleSelectNode() {
    setSwitchingNode(true)
    try {
      const res = await api<ProxyNodesResponse>('/web/api/proxy/select', {
        method: 'POST',
        body: JSON.stringify({ node: selectedNode }),
      })
      setProxyData(res)
      setSelectedNode(res.selected)
      toast.success(
        `已切换代理出口：${res.selected === 'auto_jp' ? '自动日本节点' : res.selected}`
      )
      void handleProbeGeo()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '切换节点失败')
    } finally {
      setSwitchingNode(false)
    }
  }

  async function handleRefreshNodes() {
    setRefreshingNodes(true)
    try {
      const res = await api<ProxyNodesResponse>('/web/api/proxy/refresh', {
        method: 'POST',
        body: '{}',
      })
      setProxyData(res)
      setSelectedNode(res.selected)
      toast.success(`已刷新订阅节点（共 ${res.total_count} 个）`)
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '刷新订阅失败')
    } finally {
      setRefreshingNodes(false)
    }
  }

  async function handleSaveCc(e: FormEvent) {
    e.preventDefault()
    setSavingCc(true)
    try {
      const body: Record<string, unknown> = {
        enabled: ccEnabled,
        url: ccUrl.trim(),
        uuid: ccUuid.trim(),
      }
      if (ccPwd.trim()) body.password = ccPwd.trim()
      await api('/web/api/cookiecloud', { method: 'PUT', body: JSON.stringify(body) })
      toast.success('CookieCloud 配置已保存并热生效')
      void load()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '保存失败')
    } finally {
      setSavingCc(false)
    }
  }

  async function handleSyncCc() {
    setSyncingCc(true)
    setCcSyncSummary(null)
    try {
      const res = await api<CookieCloudSyncResult>('/web/api/cookiecloud/sync', {
        method: 'POST',
        body: JSON.stringify({ trigger: false }),
      })
      const s = res.synced || {}
      const msg = `云端 ${res.total_domains} 域 · 匹配 NF ${s.netflix || 0} / Amazon ${s.amazon || 0} / ABEMA ${s.abema || 0} 条`
      setCcSyncSummary(msg)
      toast.success(`CookieCloud 同步完成（${msg}）`)
      void load()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : 'CookieCloud 同步失败')
    } finally {
      setSyncingCc(false)
    }
  }

  async function handleSaveManual(e: FormEvent) {
    e.preventDefault()
    if (!content.trim()) return
    setSavingManual(true)
    try {
      const res = await api<{ ok: boolean; summary: CookieSummary }>('/web/api/cookies', {
        method: 'POST',
        body: JSON.stringify({
          mode,
          platform: mode === 'merge_platform' ? platform : null,
          content,
          trigger: triggerAfter,
        }),
      })
      setContent('')
      toast.success(`Cookie 已保存（共 ${res.summary.total_cookies} 条有效记录）`)
      void load()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '保存失败')
    } finally {
      setSavingManual(false)
    }
  }

  async function handleConfirmClear() {
    if (!clearTarget) return
    try {
      await api(`/web/api/cookies/${clearTarget}`, { method: 'DELETE' })
      toast.success(`已清空 ${clearTarget.toUpperCase()} Cookie`)
      setClearTarget(null)
      void load()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '清空失败')
    }
  }

  async function readCookieFile(file: File | undefined) {
    if (!file) return
    const text = await file.text()
    setContent(text)
    toast.success(`已载入文件 ${file.name}，点击下方「保存并应用」生效`)
  }

  function handleDrop(e: DragEvent<HTMLDivElement>) {
    e.preventDefault()
    setDragging(false)
    void readCookieFile(e.dataTransfer.files?.[0])
  }

  if (loading) {
    return (
      <div className="space-y-4">
        <Skeleton className="h-8 w-56" />
        <Skeleton className="h-52 w-full rounded-lg" />
        <Skeleton className="h-44 w-full rounded-lg" />
      </div>
    )
  }

  return (
    <div className="space-y-6">
      <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">Cookie、代理节点与 CookieCloud</h1>
          <p className="text-xs text-muted-foreground mt-0.5">
            一键验证平台登录与日区片库解锁状态、热切换代理出口节点、接入自建 CookieCloud 自动同步
          </p>
        </div>
        <Button variant="outline" size="sm" onClick={() => void load()}>
          <RefreshCw className="h-3.5 w-3.5" />
          刷新状态
        </Button>
      </div>

      {/* 1. 本地 Cookie 检出与一键检测 */}
      <Card>
        <CardHeader className="flex-row items-center justify-between space-y-0">
          <div>
            <CardTitle>本地 Cookie 检出与有效性检测</CardTitle>
            <CardDescription className="mt-1">仅展示域名与关键认证项统计，绝不回显 Cookie 明文</CardDescription>
          </div>
          <span className="font-mono text-xs text-muted-foreground">
            {cookies?.updated_at
              ? `更新于 ${cookies.updated_at} · 共 ${cookies.total_cookies} 条`
              : '尚未创建 cookies.txt'}
          </span>
        </CardHeader>
        <CardContent className="p-0 pt-2">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>平台</TableHead>
                <TableHead>有效条目</TableHead>
                <TableHead>覆盖域名</TableHead>
                <TableHead>关键认证项</TableHead>
                <TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {(['netflix', 'amazon', 'abema'] as const).map((p) => {
                const info = cookies?.platforms?.[p] || { count: 0, domains: [], key_cookies: [] }
                const busy = verifyingPlat === p
                return (
                  <TableRow key={p}>
                    <TableCell>
                      <PlatformBadge platform={p} />
                    </TableCell>
                    <TableCell className="font-mono text-xs tabular-nums">{info.count} 条</TableCell>
                    <TableCell className="font-mono text-xs text-muted-foreground">
                      {info.domains.length ? info.domains.join(', ') : '—'}
                    </TableCell>
                    <TableCell>
                      {info.key_cookies.length ? (
                        <Badge variant="success" className="font-mono">
                          {info.key_cookies.join(', ')}
                        </Badge>
                      ) : p === 'abema' ? (
                        <Badge variant="secondary">可选（免费番免登）</Badge>
                      ) : (
                        <Badge variant="warning">缺失关键认证项</Badge>
                      )}
                    </TableCell>
                    <TableCell className="text-right">
                      <div className="inline-flex items-center gap-1.5">
                        <Button
                          variant="outline"
                          size="sm"
                          disabled={busy}
                          onClick={() => void handleVerify(p)}
                        >
                          <ShieldCheck className="h-3.5 w-3.5" />
                          {busy ? '检测中...' : '一键检测'}
                        </Button>
                        <Button
                          variant="ghost"
                          size="icon"
                          aria-label={`清空 ${p} Cookie`}
                          disabled={info.count === 0}
                          className="text-destructive hover:text-destructive hover:bg-destructive/10"
                          onClick={() => setClearTarget(p)}
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </Button>
                      </div>
                    </TableCell>
                  </TableRow>
                )
              })}
            </TableBody>
          </Table>

          {verifyResult && (
            <div className="border-t border-border bg-muted/25 px-5 py-3.5 space-y-1.5">
              <div className="flex items-center gap-2 flex-wrap">
                <PlatformBadge platform={verifyResult.platform} />
                {verifyResult.status === 'ok' ? (
                  <Badge variant="success">
                    <CheckCircle2 className="h-3 w-3" />
                    有效 · 日区已解锁
                  </Badge>
                ) : verifyResult.status === 'region_locked' ? (
                  <Badge variant="warning">
                    <AlertTriangle className="h-3 w-3" />
                    有效 · 片库锁区 ({verifyResult.geo_country || '非日区'})
                  </Badge>
                ) : (
                  <Badge variant="destructive">
                    <ShieldAlert className="h-3 w-3" />
                    失效或异常
                  </Badge>
                )}
                {verifyResult.proxy_geo?.ip && (
                  <span className="font-mono text-xs text-muted-foreground">
                    出口 {verifyResult.proxy_geo.ip} ({verifyResult.proxy_geo.country || '?'}
                    {verifyResult.proxy_geo.isp ? ` · ${verifyResult.proxy_geo.isp}` : ''})
                  </span>
                )}
              </div>
              <p className="text-xs text-foreground">{verifyResult.message}</p>
            </div>
          )}
        </CardContent>
      </Card>

      {/* 2. 代理出口节点热切换 */}
      <Card>
        <CardHeader className="flex-col sm:flex-row sm:items-center sm:justify-between gap-2 space-y-0">
          <div>
            <CardTitle>流媒体代理出口节点切换</CardTitle>
            <CardDescription className="mt-1">
              热切换 Clash 订阅出口节点（持久化保存，切换后自动探测新出口 IP）
            </CardDescription>
          </div>
          <span className="font-mono text-xs text-muted-foreground">
            {proxyGeo?.ip
              ? `当前出口：${proxyGeo.ip} (${proxyGeo.country || '?'}${proxyGeo.isp ? ` · ${proxyGeo.isp}` : ''})`
              : '点击「检测出口」查看当前出口 IP'}
          </span>
        </CardHeader>
        <CardContent className="space-y-3">
          <div className="grid grid-cols-1 md:grid-cols-12 gap-3 items-end">
            <div className="md:col-span-6 space-y-1.5">
              <Label>选择出口节点</Label>
              <Select
                value={selectedNode}
                onValueChange={setSelectedNode}
                disabled={!proxyData}
              >
                <SelectTrigger>
                  <SelectValue placeholder="加载节点列表中..." />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="auto_jp">
                    自动日本节点（故障转移 · {proxyData?.jp_count || 0} 个日本节点）
                  </SelectItem>
                  {(proxyData?.nodes || []).map((n) => (
                    <SelectItem key={n.name} value={n.name}>
                      {n.is_jp ? '[JP] ' : ''}
                      {n.name} ({n.type})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            <div className="md:col-span-2">
              <Button
                className="w-full"
                disabled={!proxyData || switchingNode}
                onClick={() => void handleSelectNode()}
              >
                {switchingNode ? '切换中...' : '切换节点'}
              </Button>
            </div>
            <div className="md:col-span-2">
              <Button
                variant="outline"
                className="w-full"
                disabled={probingGeo}
                onClick={() => void handleProbeGeo()}
              >
                <Globe className="h-3.5 w-3.5" />
                {probingGeo ? '探测中...' : '检测出口'}
              </Button>
            </div>
            <div className="md:col-span-2">
              <Button
                variant="outline"
                className="w-full"
                disabled={refreshingNodes}
                onClick={() => void handleRefreshNodes()}
              >
                <RefreshCw className="h-3.5 w-3.5" />
                {refreshingNodes ? '刷新中...' : '刷新订阅'}
              </Button>
            </div>
          </div>

          {proxyData && (
            <div className="text-xs text-muted-foreground">
              当前模式：<span className="font-mono text-foreground">{proxyData.selected}</span> · 生效节点：
              <span className="font-mono text-foreground font-medium">
                {proxyData.active_nodes.join(' / ') || '无'}
              </span>{' '}
              · 共 {proxyData.total_count} 个可用节点
            </div>
          )}
        </CardContent>
      </Card>

      {/* 3. CookieCloud 自动同步 */}
      <Card>
        <CardHeader className="flex-row items-center justify-between space-y-0">
          <div>
            <CardTitle>CookieCloud 自动同步</CardTitle>
            <CardDescription className="mt-1">
              连接 Hermes 自建 CookieCloud，每轮抓取前自动端对端解密同步流媒体 Cookie
            </CardDescription>
          </div>
          <Button
            size="sm"
            variant="outline"
            disabled={syncingCc}
            onClick={() => void handleSyncCc()}
          >
            <Cloud className="h-3.5 w-3.5" />
            {syncingCc ? '同步中...' : '立即同步'}
          </Button>
        </CardHeader>
        <CardContent>
          <form onSubmit={handleSaveCc} className="space-y-4">
            <div className="flex items-center justify-between gap-4">
              <div>
                <div className="font-medium text-sm">开启轮询前自动拉取</div>
                <div className="text-xs text-muted-foreground">
                  仅同步 Netflix / Amazon / ABEMA 有效 Cookie，不影响其他站点
                </div>
              </div>
              <Switch checked={ccEnabled} onCheckedChange={setCcEnabled} />
            </div>

            <div className="grid grid-cols-1 md:grid-cols-12 gap-3 items-end">
              <div className="md:col-span-5 space-y-1.5">
                <Label htmlFor="cc-url">CookieCloud 服务地址</Label>
                <Input
                  id="cc-url"
                  value={ccUrl}
                  onChange={(e) => setCcUrl(e.target.value)}
                  placeholder="例如 http://172.17.0.1:18098"
                  className="font-mono text-xs"
                />
              </div>
              <div className="md:col-span-3 space-y-1.5">
                <Label htmlFor="cc-uuid">用户 KEY (UUID)</Label>
                <Input
                  id="cc-uuid"
                  value={ccUuid}
                  onChange={(e) => setCcUuid(e.target.value)}
                  placeholder="CookieCloud UUID"
                  className="font-mono text-xs"
                />
              </div>
              <div className="md:col-span-2 space-y-1.5">
                <Label htmlFor="cc-pwd">端对端密码</Label>
                <Input
                  id="cc-pwd"
                  type="password"
                  value={ccPwd}
                  onChange={(e) => setCcPwd(e.target.value)}
                  placeholder={ccPwdSet ? '已设置（留空不变）' : '输入密码'}
                />
              </div>
              <div className="md:col-span-2">
                <Button type="submit" variant="secondary" className="w-full" disabled={savingCc}>
                  <Save className="h-3.5 w-3.5" />
                  {savingCc ? '保存中...' : '保存配置'}
                </Button>
              </div>
            </div>

            {ccSyncSummary && (
              <div>
                <Badge variant="success">
                  <CheckCircle2 className="h-3 w-3" />
                  {ccSyncSummary}
                </Badge>
              </div>
            )}
          </form>
        </CardContent>
      </Card>

      {/* 4. 手动导入或覆盖 Cookie */}
      <Card>
        <CardHeader>
          <CardTitle>手动导入或覆盖 Cookie</CardTitle>
          <CardDescription>支持 Netscape cookies.txt 拖拽上传或粘贴浏览器请求头，按平台隔离写入</CardDescription>
        </CardHeader>
        <CardContent>
          <form onSubmit={handleSaveManual} className="space-y-4">
            <div className="grid grid-cols-1 md:grid-cols-12 gap-3 items-end">
              <div className="md:col-span-4 space-y-1.5">
                <Label>写入模式</Label>
                <Select
                  value={mode}
                  onValueChange={(v) => setMode(v as 'merge_platform' | 'replace_all')}
                >
                  <SelectTrigger>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="merge_platform">仅更新单个平台（保留其他平台）</SelectItem>
                    <SelectItem value="replace_all">全量覆盖 cookies.txt</SelectItem>
                  </SelectContent>
                </Select>
              </div>

              {mode === 'merge_platform' && (
                <div className="md:col-span-4 space-y-1.5">
                  <Label>目标平台</Label>
                  <Select value={platform} onValueChange={setPlatform}>
                    <SelectTrigger>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="netflix">Netflix (netflix.com)</SelectItem>
                      <SelectItem value="amazon">Amazon Prime (amazon.co.jp)</SelectItem>
                      <SelectItem value="abema">ABEMA (abema.tv)</SelectItem>
                    </SelectContent>
                  </Select>
                </div>
              )}

              <div className="md:col-span-4 pb-2">
                <label className="inline-flex items-center gap-2 text-xs text-muted-foreground cursor-pointer select-none">
                  <Checkbox
                    checked={triggerAfter}
                    onCheckedChange={(v) => setTriggerAfter(v === true)}
                  />
                  <span>保存后解除暂停并立即抓取</span>
                </label>
              </div>
            </div>

            <div
              onDragOver={(e) => {
                e.preventDefault()
                setDragging(true)
              }}
              onDragLeave={() => setDragging(false)}
              onDrop={handleDrop}
              className={`flex items-center justify-between gap-3 rounded-md border border-dashed px-4 py-3 transition-colors ${
                dragging ? 'border-primary bg-accent/60' : 'border-input bg-muted/25'
              }`}
            >
              <span className="text-xs text-muted-foreground">
                拖拽浏览器导出的 Netscape <code className="font-mono text-foreground">cookies.txt</code> 到此处，或点击右侧选择本地文件
              </span>
              <input
                ref={fileInputRef}
                type="file"
                accept=".txt,text/plain"
                className="hidden"
                onChange={(e) => {
                  void readCookieFile(e.target.files?.[0])
                  e.target.value = ''
                }}
              />
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => fileInputRef.current?.click()}
              >
                <Upload className="h-3.5 w-3.5" />
                选择文件
              </Button>
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="ck-raw">Cookie 内容</Label>
              <Textarea
                id="ck-raw"
                value={content}
                onChange={(e) => setContent(e.target.value)}
                placeholder={'# Netscape HTTP Cookie File\n.netflix.com\tTRUE\t/\tTRUE\t1800000000\tNetflixId\t...\n\n或单平台模式直接粘贴：NetflixId=...; SecureNetflixId=...'}
                className="font-mono text-xs"
                required
              />
            </div>

            <Button type="submit" disabled={savingManual}>
              <Save className="h-4 w-4" />
              {savingManual ? '保存中...' : '保存并应用 Cookie'}
            </Button>
          </form>
        </CardContent>
      </Card>

      <AlertDialog open={Boolean(clearTarget)} onOpenChange={(o) => !o && setClearTarget(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>清空平台 Cookie</AlertDialogTitle>
            <AlertDialogDescription>
              确定清空 {clearTarget?.toUpperCase()} 的本地 Cookie 记录？清空后对应平台需重新同步或导入 Cookie 才能抓取付费剧集。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <AlertDialogAction onClick={() => void handleConfirmClear()}>确认清空</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  )
}
