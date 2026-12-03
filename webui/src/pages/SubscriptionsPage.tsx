import { useCallback, useEffect, useState, type FormEvent } from 'react'
import { ExternalLink, Pencil, Plus, RefreshCw, Search, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { api, type JimakuSearchEntry, type SubscriptionItem } from '@/lib/api'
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
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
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
import { Skeleton } from '@/components/ui/skeleton'
import { Switch } from '@/components/ui/switch'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'

interface SubscriptionsPageProps {
  onCountChange?: (count: number) => void
}

export function SubscriptionsPage({ onCountChange }: SubscriptionsPageProps) {
  const [subs, setSubs] = useState<SubscriptionItem[]>([])
  const [loading, setLoading] = useState(true)

  const [query, setQuery] = useState('')
  const [keywords, setKeywords] = useState('')
  const [searching, setSearching] = useState(false)
  const [results, setResults] = useState<JimakuSearchEntry[] | null>(null)

  const [editTarget, setEditTarget] = useState<SubscriptionItem | null>(null)
  const [editKeywords, setEditKeywords] = useState('')
  const [deleteTarget, setDeleteTarget] = useState<SubscriptionItem | null>(null)

  const load = useCallback(async () => {
    try {
      const list = await api<SubscriptionItem[]>('/web/api/subscriptions')
      setSubs(list)
      onCountChange?.(list.length)
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '加载订阅列表失败')
    } finally {
      setLoading(false)
    }
  }, [onCountChange])

  useEffect(() => {
    void load()
  }, [load])

  async function handleSearch(e: FormEvent) {
    e.preventDefault()
    if (!query.trim()) return
    setSearching(true)
    try {
      const items = await api<JimakuSearchEntry[]>(
        `/web/api/jimaku/search?q=${encodeURIComponent(query.trim())}`
      )
      setResults(items)
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '搜索失败')
    } finally {
      setSearching(false)
    }
  }

  async function addFromSearch(it: JimakuSearchEntry) {
    const title = it.english_name || it.name
    const kws = keywords
      .split('|')
      .map((s) => s.trim())
      .filter(Boolean)
    try {
      await api('/web/api/subscriptions', {
        method: 'POST',
        body: JSON.stringify({ entry_id: it.id, title, keywords: kws }),
      })
      toast.success(`已订阅 ${title}`)
      void load()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '订阅失败')
    }
  }

  async function patchSub(entryId: number, body: Record<string, unknown>) {
    try {
      await api(`/web/api/subscriptions/${entryId}`, {
        method: 'PATCH',
        body: JSON.stringify(body),
      })
      toast.success('已更新订阅策略')
      void load()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '更新失败')
    }
  }

  async function handleSaveKeywords(e: FormEvent) {
    e.preventDefault()
    if (!editTarget) return
    const kws = editKeywords
      .split('|')
      .map((s) => s.trim())
      .filter(Boolean)
    await patchSub(editTarget.entry_id, { keywords: kws })
    setEditTarget(null)
  }

  async function confirmDelete() {
    if (!deleteTarget) return
    try {
      await api(`/web/api/subscriptions/${deleteTarget.entry_id}`, { method: 'DELETE' })
      toast.success('已退订')
      setDeleteTarget(null)
      void load()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '退订失败')
    }
  }

  return (
    <div className="space-y-6">
      <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">Jimaku 动态订阅</h1>
          <p className="text-xs text-muted-foreground mt-0.5">
            搜索 jimaku.cc 番剧并精细维护私聊通知、关键词过滤与自动下载策略
          </p>
        </div>
        <Button variant="outline" size="sm" onClick={() => void load()}>
          <RefreshCw className="h-3.5 w-3.5" />
          刷新列表
        </Button>
      </div>

      <Card>
        <CardHeader>
          <CardTitle>搜索并添加订阅</CardTitle>
          <CardDescription>输入作品日文/英文名或数字 Entry ID，可附带文件名过滤关键词</CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          <form onSubmit={handleSearch} className="grid grid-cols-1 md:grid-cols-12 gap-3 items-end">
            <div className="md:col-span-6 space-y-1.5">
              <Label htmlFor="j-query">番名或 Entry ID</Label>
              <Input
                id="j-query"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="输入日文/英文作品名或数字 Entry ID"
                required
              />
            </div>
            <div className="md:col-span-4 space-y-1.5">
              <Label htmlFor="j-kw">文件名过滤规则（选填，| 分隔）</Label>
              <Input
                id="j-kw"
                value={keywords}
                onChange={(e) => setKeywords(e.target.value)}
                placeholder="例如 NF|Netflix|ATX"
                className="font-mono text-xs"
              />
            </div>
            <div className="md:col-span-2">
              <Button type="submit" className="w-full" disabled={searching}>
                <Search className="h-4 w-4" />
                {searching ? '检索中...' : '搜索'}
              </Button>
            </div>
          </form>

          {results !== null && (
            <div className="rounded-md border border-border divide-y divide-border max-h-72 overflow-y-auto">
              {results.length === 0 ? (
                <div className="py-6 text-center text-xs text-muted-foreground">未找到匹配作品</div>
              ) : (
                results.map((it) => {
                  const title = it.english_name || it.name
                  const sub = it.japanese_name && it.japanese_name !== title ? ` · ${it.japanese_name}` : ''
                  return (
                    <div
                      key={it.id}
                      className="flex items-center justify-between gap-3 px-3.5 py-2.5 hover:bg-muted/35"
                    >
                      <div className="min-w-0">
                        <div className="font-medium text-sm truncate">{title}</div>
                        <div className="font-mono text-xs text-muted-foreground truncate">
                          Entry {it.id}
                          {sub}
                        </div>
                      </div>
                      <Button size="sm" onClick={() => void addFromSearch(it)}>
                        <Plus className="h-3.5 w-3.5" />
                        订阅
                      </Button>
                    </div>
                  )
                })
              )}
            </div>
          )}
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>已订阅作品（{subs.length}）</CardTitle>
        </CardHeader>
        <CardContent className="p-0 pt-2">
          {loading ? (
            <div className="p-5 space-y-2.5">
              <Skeleton className="h-10 w-full" />
              <Skeleton className="h-10 w-full" />
            </div>
          ) : subs.length === 0 ? (
            <div className="py-12 text-center text-xs text-muted-foreground">
              当前没有 Jimaku 动态订阅，可在上方搜索添加。
            </div>
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>作品名 / Entry ID</TableHead>
                  <TableHead>过滤规则</TableHead>
                  <TableHead>私聊通知</TableHead>
                  <TableHead>自动下载</TableHead>
                  <TableHead>直发文件</TableHead>
                  <TableHead className="text-right">操作</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {subs.map((s) => {
                  const adlLabel =
                    s.auto_download === null ? '跟随全局' : s.auto_download ? '强制开' : '强制关'
                  const nextAdl =
                    s.auto_download === null ? true : s.auto_download ? false : null
                  return (
                    <TableRow key={s.entry_id}>
                      <TableCell>
                        <div className="font-medium">{s.title || '未命名订阅'}</div>
                        <a
                          href={`https://jimaku.cc/entry/${s.entry_id}`}
                          target="_blank"
                          rel="noopener noreferrer"
                          className="inline-flex items-center gap-1 font-mono text-xs text-muted-foreground hover:text-foreground hover:underline"
                        >
                          Entry {s.entry_id}
                          <ExternalLink className="h-3 w-3" />
                        </a>
                      </TableCell>
                      <TableCell className="font-mono text-xs text-muted-foreground">
                        {s.keywords.length > 0 ? s.keywords.join(' | ') : '全部文件'}
                      </TableCell>
                      <TableCell>
                        <Switch
                          checked={!s.muted}
                          aria-label="切换通知开关"
                          onCheckedChange={(checked) =>
                            void patchSub(s.entry_id, { muted: !checked })
                          }
                        />
                      </TableCell>
                      <TableCell>
                        <Button
                          variant="outline"
                          size="sm"
                          onClick={() => void patchSub(s.entry_id, { auto_download: nextAdl })}
                        >
                          {adlLabel}
                        </Button>
                      </TableCell>
                      <TableCell>
                        <Switch
                          checked={s.send_file}
                          aria-label="切换直发文件"
                          onCheckedChange={(checked) =>
                            void patchSub(s.entry_id, { send_file: checked })
                          }
                        />
                      </TableCell>
                      <TableCell className="text-right">
                        <div className="inline-flex items-center gap-1">
                          <Button
                            variant="ghost"
                            size="icon"
                            aria-label="修改过滤规则"
                            onClick={() => {
                              setEditTarget(s)
                              setEditKeywords(s.keywords.join('|'))
                            }}
                          >
                            <Pencil className="h-3.5 w-3.5" />
                          </Button>
                          <Button
                            variant="ghost"
                            size="icon"
                            aria-label="退订"
                            className="text-destructive hover:text-destructive hover:bg-destructive/10"
                            onClick={() => setDeleteTarget(s)}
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
          )}
        </CardContent>
      </Card>

      <Dialog open={Boolean(editTarget)} onOpenChange={(o) => !o && setEditTarget(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>修改过滤规则 · {editTarget?.title || `Entry ${editTarget?.entry_id}`}</DialogTitle>
            <DialogDescription>多个关键词用竖线 | 分隔，留空表示不过滤并接收全部文件。</DialogDescription>
          </DialogHeader>
          <form onSubmit={handleSaveKeywords} className="space-y-4">
            <div className="space-y-1.5">
              <Label htmlFor="se-kw">文件名关键词</Label>
              <Input
                id="se-kw"
                value={editKeywords}
                onChange={(e) => setEditKeywords(e.target.value)}
                placeholder="如 NF|Netflix|ATX"
                className="font-mono"
              />
            </div>
            <DialogFooter>
              <Button type="button" variant="outline" onClick={() => setEditTarget(null)}>
                取消
              </Button>
              <Button type="submit">保存规则</Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

      <AlertDialog open={Boolean(deleteTarget)} onOpenChange={(o) => !o && setDeleteTarget(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>取消 Jimaku 订阅</AlertDialogTitle>
            <AlertDialogDescription>
              确定退订「{deleteTarget?.title || `Entry ${deleteTarget?.entry_id}`}」(Entry {deleteTarget?.entry_id})？
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <AlertDialogAction onClick={() => void confirmDelete()}>确认退订</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  )
}
