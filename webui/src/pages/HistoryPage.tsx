import { useCallback, useEffect, useState, type FormEvent } from 'react'
import { Search } from 'lucide-react'
import { toast } from 'sonner'
import { api, type HistoryRecord } from '@/lib/api'
import { fmtSize, fmtTime } from '@/lib/format'
import { PlatformBadge } from '@/components/PlatformBadge'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Skeleton } from '@/components/ui/skeleton'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'

export function HistoryPage() {
  const [source, setSource] = useState('all')
  const [query, setQuery] = useState('')
  const [list, setList] = useState<HistoryRecord[]>([])
  const [loading, setLoading] = useState(true)

  const load = useCallback(async (src: string, q: string) => {
    setLoading(true)
    try {
      const items = await api<HistoryRecord[]>(
        `/web/api/history?source=${encodeURIComponent(src)}&q=${encodeURIComponent(q.trim())}&limit=100`
      )
      setList(items)
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '加载推送记录失败')
    } finally {
      setLoading(false)
    }
  }, [])

  useEffect(() => {
    void load(source, query)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [source])

  function handleSearch(e: FormEvent) {
    e.preventDefault()
    void load(source, query)
  }

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight">频道推送记录</h1>
        <p className="text-xs text-muted-foreground mt-0.5">
          按来源筛选并检索近期已同步推送到 Telegram 频道的字幕文件
        </p>
      </div>

      <Card>
        <CardHeader className="flex-col lg:flex-row lg:items-center lg:justify-between gap-3 space-y-0">
          <div className="overflow-x-auto pb-1 lg:pb-0">
            <Tabs value={source} onValueChange={setSource}>
              <TabsList>
                <TabsTrigger value="all">全部</TabsTrigger>
                <TabsTrigger value="netflix">Netflix</TabsTrigger>
                <TabsTrigger value="amazon">Amazon</TabsTrigger>
                <TabsTrigger value="tver">TVer</TabsTrigger>
                <TabsTrigger value="abema">ABEMA</TabsTrigger>
                <TabsTrigger value="goindex">GoIndex</TabsTrigger>
                <TabsTrigger value="jimaku">Jimaku</TabsTrigger>
              </TabsList>
            </Tabs>
          </div>
          <form onSubmit={handleSearch} className="flex items-center gap-2">
            <Input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="搜索番名或文件名..."
              className="w-56 h-8 text-xs"
            />
            <Button type="submit" variant="outline" size="sm">
              <Search className="h-3.5 w-3.5" />
              检索
            </Button>
          </form>
        </CardHeader>
        <CardContent className="p-0 pt-2">
          {loading ? (
            <div className="p-5 space-y-2.5">
              <Skeleton className="h-9 w-full" />
              <Skeleton className="h-9 w-full" />
              <Skeleton className="h-9 w-full" />
            </div>
          ) : list.length === 0 ? (
            <div className="py-12 text-center text-xs text-muted-foreground">
              暂无匹配的频道推送记录
            </div>
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>来源</TableHead>
                  <TableHead>文件名</TableHead>
                  <TableHead>作品</TableHead>
                  <TableHead>大小</TableHead>
                  <TableHead>状态</TableHead>
                  <TableHead>推送时间</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {list.map((r) => (
                  <TableRow key={r.id}>
                    <TableCell>
                      <PlatformBadge platform={r.source} />
                    </TableCell>
                    <TableCell className="font-mono text-xs max-w-md break-all">
                      {r.file_name}
                    </TableCell>
                    <TableCell className="text-xs text-muted-foreground max-w-xs truncate">
                      {r.entry_name}
                    </TableCell>
                    <TableCell className="font-mono text-xs text-muted-foreground tabular-nums">
                      {fmtSize(r.file_size)}
                    </TableCell>
                    <TableCell>
                      {r.pushed === 1 ? (
                        <Badge variant="success">已推送</Badge>
                      ) : r.pushed === 0 ? (
                        <Badge variant="warning">待重试</Badge>
                      ) : (
                        <Badge variant="destructive">死信</Badge>
                      )}
                    </TableCell>
                    <TableCell className="font-mono text-xs text-muted-foreground tabular-nums">
                      {fmtTime(r.pushed_at)}
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>
    </div>
  )
}
