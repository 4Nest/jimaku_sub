import { useCallback, useEffect, useState, type FormEvent } from 'react'
import {
  Archive,
  Clock,
  ExternalLink,
  Pause,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  Trash2,
} from 'lucide-react'
import { toast } from 'sonner'
import { api, type SourceSettings, type WatchItem } from '@/lib/api'
import { fmtInterval, fmtIntervalShort, fmtTime } from '@/lib/format'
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
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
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
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'

interface WatchesPageProps {
  onCountChange?: (count: number) => void
}

const INTERVAL_PRESETS = [
  { label: '跟随全局', value: '' },
  { label: '5m', value: '300' },
  { label: '10m', value: '600' },
  { label: '30m', value: '1800' },
  { label: '1h', value: '3600' },
  { label: '6h', value: '21600' },
  { label: '24h', value: '86400' },
]

export function WatchesPage({ onCountChange }: WatchesPageProps) {
  const [watches, setWatches] = useState<WatchItem[]>([])
  const [defaultInterval, setDefaultInterval] = useState(1200)
  const [loading, setLoading] = useState(true)
  const [filter, setFilter] = useState('all')

  // 添加表单状态
  const [inputUrl, setInputUrl] = useState('')
  const [titleJa, setTitleJa] = useState('')
  const [intervalVal, setIntervalVal] = useState('global')
  const [bundleZip, setBundleZip] = useState(false)
  const [submitting, setSubmitting] = useState(false)

  // 编辑弹窗状态
  const [editTarget, setEditTarget] = useState<WatchItem | null>(null)
  const [editTitleJa, setEditTitleJa] = useState('')
  const [editAnilist, setEditAnilist] = useState('')
  const [editInterval, setEditInterval] = useState('')
  const [editBundleZip, setEditBundleZip] = useState(false)
  const [savingEdit, setSavingEdit] = useState(false)

  // 删除确认弹窗
  const [deleteTarget, setDeleteTarget] = useState<WatchItem | null>(null)

  const load = useCallback(async () => {
    try {
      const [list, sources] = await Promise.all([
        api<WatchItem[]>('/web/api/watches'),
        api<SourceSettings>('/web/api/sources').catch(() => null),
      ])
      setWatches(list)
      onCountChange?.(list.length)
      if (sources?.worker_interval_seconds) {
        setDefaultInterval(sources.worker_interval_seconds)
      }
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '加载追更列表失败')
    } finally {
      setLoading(false)
    }
  }, [onCountChange])

  useEffect(() => {
    void load()
  }, [load])

  async function handleAdd(e: FormEvent) {
    e.preventDefault()
    if (!inputUrl.trim()) return
    setSubmitting(true)
    try {
      const created = await api<WatchItem>('/web/api/watches', {
        method: 'POST',
        body: JSON.stringify({
          input: inputUrl.trim(),
          title_ja: titleJa.trim() || null,
          check_interval_seconds: intervalVal === 'global' ? null : Number(intervalVal),
          bundle_zip: bundleZip,
          trigger_now: true,
        }),
      })
      setInputUrl('')
      setTitleJa('')
      setIntervalVal('global')
      setBundleZip(false)
      toast.success(
        `已添加 ${created.platform.toUpperCase()} ${bundleZip ? 'ZIP 合集任务' : '追更'} #${created.id}，已触发抓取`
      )
      void load()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '添加追更失败')
    } finally {
      setSubmitting(false)
    }
  }

  function openEdit(w: WatchItem) {
    setEditTarget(w)
    setEditTitleJa(w.title_ja || '')
    setEditAnilist(w.anilist_id ? String(w.anilist_id) : '')
    setEditInterval(w.check_interval_seconds ? String(w.check_interval_seconds) : '')
    setEditBundleZip(Boolean(w.bundle_zip))
  }

  async function handleSaveEdit(e: FormEvent) {
    e.preventDefault()
    if (!editTarget) return
    setSavingEdit(true)
    try {
      const iv = editInterval.trim() ? Number(editInterval.trim()) : null
      const al = editAnilist.trim() ? Number(editAnilist.trim()) : null
      await api(`/web/api/watches/${editTarget.id}`, {
        method: 'PATCH',
        body: JSON.stringify({
          title_ja: editTitleJa.trim(),
          anilist_id: al,
          check_interval_seconds: iv,
          bundle_zip: editBundleZip,
        }),
      })
      toast.success(
        iv
          ? `已保存 #${editTarget.id}（独立周期：每 ${fmtInterval(iv)}）`
          : `已保存 #${editTarget.id}（检查周期：跟随全局）`
      )
      setEditTarget(null)
      void load()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '保存失败')
    } finally {
      setSavingEdit(false)
    }
  }

  async function handleTrigger(id: number) {
    try {
      await api(`/web/api/watches/${id}/trigger`, { method: 'POST', body: '{}' })
      toast.success(`已通知 Worker 立即抓取 #${id}`)
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '触发失败')
    }
  }

  async function handleToggle(w: WatchItem) {
    try {
      await api(`/web/api/watches/${w.id}`, {
        method: 'PATCH',
        body: JSON.stringify({ enabled: !w.enabled }),
      })
      toast.success(w.enabled ? '已暂停追更' : '已启用追更')
      void load()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '切换失败')
    }
  }

  async function confirmDelete() {
    if (!deleteTarget) return
    try {
      await api(`/web/api/watches/${deleteTarget.id}`, { method: 'DELETE' })
      toast.success(`已删除追更 #${deleteTarget.id}`)
      setDeleteTarget(null)
      void load()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '删除失败')
    }
  }

  const filtered = watches.filter((w) => filter === 'all' || w.platform === filter)

  return (
    <div className="space-y-6">
      <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">流媒体日字追更</h1>
          <p className="text-xs text-muted-foreground mt-0.5">
            支持 Netflix / Amazon Prime / TVer / ABEMA，自动识别日文原名、保留 Ruby 注音与精准 \an8
          </p>
        </div>
        <Button variant="outline" size="sm" onClick={() => void load()}>
          <RefreshCw className="h-3.5 w-3.5" />
          刷新列表
        </Button>
      </div>

      {/* 新增追更表单 */}
      <Card>
        <CardHeader>
          <CardTitle>新增追更或完结番合集打包</CardTitle>
          <CardDescription>粘贴剧集链接或简写（如 nf:83137344），留空番名将自动获取官方日文原名与 AniList ID</CardDescription>
        </CardHeader>
        <CardContent>
          <form onSubmit={handleAdd} className="space-y-4">
            <div className="grid grid-cols-1 md:grid-cols-12 gap-3 items-end">
              <div className="md:col-span-5 space-y-1.5">
                <Label htmlFor="w-input">剧集链接或简写</Label>
                <Input
                  id="w-input"
                  value={inputUrl}
                  onChange={(e) => setInputUrl(e.target.value)}
                  placeholder="https://www.netflix.com/title/... 或 amazon / tver / abema"
                  className="font-mono text-xs"
                  required
                />
              </div>
              <div className="md:col-span-3 space-y-1.5">
                <Label htmlFor="w-title">日文番名（选填）</Label>
                <Input
                  id="w-title"
                  value={titleJa}
                  onChange={(e) => setTitleJa(e.target.value)}
                  placeholder="留空自动识别日文原名"
                />
              </div>
              <div className="md:col-span-2 space-y-1.5">
                <Label>检查周期</Label>
                <Select value={intervalVal} onValueChange={setIntervalVal}>
                  <SelectTrigger>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="global">跟随全局</SelectItem>
                    <SelectItem value="300">每 5 分钟</SelectItem>
                    <SelectItem value="600">每 10 分钟</SelectItem>
                    <SelectItem value="1800">每 30 分钟</SelectItem>
                    <SelectItem value="3600">每 1 小时</SelectItem>
                    <SelectItem value="21600">每 6 小时</SelectItem>
                    <SelectItem value="86400">每 24 小时</SelectItem>
                  </SelectContent>
                </Select>
              </div>
              <div className="md:col-span-2">
                <Button type="submit" className="w-full" disabled={submitting}>
                  <Plus className="h-4 w-4" />
                  {submitting ? '添加中...' : '添加并抓取'}
                </Button>
              </div>
            </div>

            <label className="inline-flex items-center gap-2 text-xs text-muted-foreground cursor-pointer select-none">
              <Checkbox
                checked={bundleZip}
                onCheckedChange={(v) => setBundleZip(v === true)}
              />
              <span>
                完结番合集打包模式（抓完全部集数后打成单个 <code className="font-mono text-foreground">.zip</code> 一次发到频道，推完自动停用）
              </span>
            </label>
          </form>
        </CardContent>
      </Card>

      {/* 任务列表 */}
      <Card>
        <CardHeader className="flex-col sm:flex-row sm:items-center sm:justify-between gap-3 space-y-0">
          <CardTitle>追更任务列表（{filtered.length}）</CardTitle>
          <Tabs value={filter} onValueChange={setFilter}>
            <TabsList>
              <TabsTrigger value="all">全部</TabsTrigger>
              <TabsTrigger value="netflix">Netflix</TabsTrigger>
              <TabsTrigger value="amazon">Amazon</TabsTrigger>
              <TabsTrigger value="tver">TVer</TabsTrigger>
              <TabsTrigger value="abema">ABEMA</TabsTrigger>
            </TabsList>
          </Tabs>
        </CardHeader>
        <CardContent className="p-0 pt-2">
          {loading ? (
            <div className="p-5 space-y-2.5">
              <Skeleton className="h-10 w-full" />
              <Skeleton className="h-10 w-full" />
            </div>
          ) : filtered.length === 0 ? (
            <div className="py-12 text-center text-xs text-muted-foreground">
              暂无符合条件的流媒体追更任务，可在上方粘贴剧集链接直接添加。
            </div>
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead className="w-12">#</TableHead>
                  <TableHead>平台</TableHead>
                  <TableHead>番名 / 剧集 ID</TableHead>
                  <TableHead>检查周期</TableHead>
                  <TableHead>已抓</TableHead>
                  <TableHead>状态</TableHead>
                  <TableHead>上次检查</TableHead>
                  <TableHead className="text-right">操作</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {filtered.map((w) => (
                  <TableRow key={w.id}>
                    <TableCell className="font-mono text-xs text-muted-foreground tabular-nums">
                      #{w.id}
                    </TableCell>
                    <TableCell>
                      <PlatformBadge platform={w.platform} />
                    </TableCell>
                    <TableCell>
                      <div className="flex items-center gap-2 flex-wrap">
                        <span className="font-medium">
                          {w.title_ja || w.title_en || '待首次识别'}
                        </span>
                        {w.bundle_zip && (
                          <Badge variant="success">
                            <Archive className="h-3 w-3" />
                            ZIP 合集
                          </Badge>
                        )}
                      </div>
                      <div className="mt-0.5 flex items-center gap-2 text-xs text-muted-foreground font-mono">
                        <a
                          href={w.source_url}
                          target="_blank"
                          rel="noopener noreferrer"
                          className="inline-flex items-center gap-1 hover:text-foreground hover:underline"
                        >
                          {w.series_id}
                          <ExternalLink className="h-3 w-3" />
                        </a>
                        {w.anilist_id && (
                          <a
                            href={`https://anilist.co/anime/${w.anilist_id}`}
                            target="_blank"
                            rel="noopener noreferrer"
                            className="hover:text-foreground hover:underline"
                          >
                            AL:{w.anilist_id}
                          </a>
                        )}
                      </div>
                    </TableCell>
                    <TableCell>
                      <button
                        type="button"
                        onClick={() => openEdit(w)}
                        title="点击修改独立检查周期"
                        className="inline-flex items-center gap-1.5 rounded-md border border-border bg-muted/40 px-2 py-1 text-xs font-mono hover:bg-accent cursor-pointer transition-colors"
                      >
                        <Clock className="h-3 w-3 text-muted-foreground" />
                        {w.check_interval_seconds
                          ? `每 ${fmtInterval(w.check_interval_seconds)}`
                          : `全局 · ${fmtIntervalShort(defaultInterval)}`}
                      </button>
                    </TableCell>
                    <TableCell className="font-mono text-xs tabular-nums">
                      <span className="font-semibold text-foreground">{w.ingested_count}</span> 集
                    </TableCell>
                    <TableCell>
                      {!w.enabled ? (
                        <Badge variant="secondary">已暂停</Badge>
                      ) : w.last_error ? (
                        <div className="space-y-1">
                          <Badge variant="destructive">异常</Badge>
                          <div className="text-xs text-red-600 dark:text-red-400 max-w-xs line-clamp-2">
                            {w.last_error}
                          </div>
                        </div>
                      ) : w.last_checked_at ? (
                        <Badge variant="success">正常</Badge>
                      ) : (
                        <Badge variant="warning">待首检</Badge>
                      )}
                    </TableCell>
                    <TableCell className="font-mono text-xs text-muted-foreground tabular-nums">
                      {fmtTime(w.last_checked_at)}
                    </TableCell>
                    <TableCell className="text-right">
                      <div className="inline-flex items-center gap-1">
                        <Button
                          variant="outline"
                          size="sm"
                          onClick={() => void handleTrigger(w.id)}
                        >
                          <Play className="h-3 w-3" />
                          抓取
                        </Button>
                        <Button
                          variant="ghost"
                          size="icon"
                          aria-label="编辑任务"
                          onClick={() => openEdit(w)}
                        >
                          <Pencil className="h-3.5 w-3.5" />
                        </Button>
                        <Button
                          variant="ghost"
                          size="icon"
                          aria-label={w.enabled ? '暂停任务' : '启用任务'}
                          onClick={() => void handleToggle(w)}
                        >
                          {w.enabled ? (
                            <Pause className="h-3.5 w-3.5" />
                          ) : (
                            <Play className="h-3.5 w-3.5" />
                          )}
                        </Button>
                        <Button
                          variant="ghost"
                          size="icon"
                          aria-label="删除任务"
                          className="text-destructive hover:text-destructive hover:bg-destructive/10"
                          onClick={() => setDeleteTarget(w)}
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </Button>
                      </div>
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>

      {/* 编辑追更弹窗 */}
      <Dialog open={Boolean(editTarget)} onOpenChange={(o) => !o && setEditTarget(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              编辑追更 #{editTarget?.id} · {editTarget?.platform.toUpperCase()}
            </DialogTitle>
            <DialogDescription>保存后 Worker 立即重算唤醒计划，无需重启容器。</DialogDescription>
          </DialogHeader>
          <form onSubmit={handleSaveEdit} className="space-y-4">
            <div className="space-y-1.5">
              <Label htmlFor="we-title">日文番名（用于文件名与频道标签）</Label>
              <Input
                id="we-title"
                value={editTitleJa}
                onChange={(e) => setEditTitleJa(e.target.value)}
                placeholder="留空自动识别"
              />
            </div>
            <div className="space-y-1.5">
              <Label htmlFor="we-al">AniList ID（选填）</Label>
              <Input
                id="we-al"
                type="number"
                value={editAnilist}
                onChange={(e) => setEditAnilist(e.target.value)}
                placeholder="留空不关联"
                className="font-mono"
              />
            </div>
            <div className="space-y-2">
              <Label htmlFor="we-iv">独立检查周期（秒，留空 = 跟随全局）</Label>
              <Input
                id="we-iv"
                type="number"
                min={60}
                max={604800}
                step={60}
                value={editInterval}
                onChange={(e) => setEditInterval(e.target.value)}
                placeholder={`跟随全局（${fmtInterval(defaultInterval)}）`}
                className="font-mono"
              />
              <div className="flex flex-wrap gap-1.5">
                {INTERVAL_PRESETS.map((p) => (
                  <Button
                    key={p.label}
                    type="button"
                    size="sm"
                    variant={editInterval === p.value ? 'default' : 'outline'}
                    onClick={() => setEditInterval(p.value)}
                  >
                    {p.label}
                  </Button>
                ))}
              </div>
            </div>
            <label className="inline-flex items-center gap-2 text-xs text-muted-foreground cursor-pointer select-none">
              <Checkbox
                checked={editBundleZip}
                onCheckedChange={(v) => setEditBundleZip(v === true)}
              />
              <span>完结番合集打包模式（抓完全部集数后打成单个 .zip 推送）</span>
            </label>
            <DialogFooter>
              <Button type="button" variant="outline" onClick={() => setEditTarget(null)}>
                取消
              </Button>
              <Button type="submit" disabled={savingEdit}>
                {savingEdit ? '保存中...' : '保存并生效'}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

      {/* 删除确认 */}
      <AlertDialog open={Boolean(deleteTarget)} onOpenChange={(o) => !o && setDeleteTarget(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>删除追更任务</AlertDialogTitle>
            <AlertDialogDescription>
              确认删除「{deleteTarget?.title_ja || deleteTarget?.series_id}」(#{deleteTarget?.id})？历史已推送至频道的字幕记录不会受到影响。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <AlertDialogAction onClick={() => void confirmDelete()}>确认删除</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  )
}
