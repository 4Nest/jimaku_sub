import { useCallback, useEffect, useState, type FormEvent } from 'react'
import { CheckCircle2, PlugZap, Save } from 'lucide-react'
import { toast } from 'sonner'
import { api, type SourceSettings } from '@/lib/api'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Separator } from '@/components/ui/separator'
import { Skeleton } from '@/components/ui/skeleton'
import { Switch } from '@/components/ui/switch'

const SCHED_PRESETS = [
  { label: '3m', value: 180 },
  { label: '5m', value: 300 },
  { label: '10m', value: 600 },
  { label: '30m', value: 1800 },
]

const WORKER_PRESETS = [
  { label: '10m', value: 600 },
  { label: '20m', value: 1200 },
  { label: '30m', value: 1800 },
  { label: '1h', value: 3600 },
]

export function SourcesPage() {
  const [loading, setLoading] = useState(true)
  const [saving, setSaving] = useState(false)
  const [testing, setTesting] = useState(false)
  const [testResult, setTestResult] = useState<{ ok: boolean; text: string } | null>(null)

  const [jimakuEnabled, setJimakuEnabled] = useState(true)
  const [goindexEnabled, setGoindexEnabled] = useState(true)
  const [goindexUrl, setGoindexUrl] = useState('')
  const [goindexPwd, setGoindexPwd] = useState('')
  const [goindexPwdSet, setGoindexPwdSet] = useState(false)
  const [schedInterval, setSchedInterval] = useState(300)
  const [workerInterval, setWorkerInterval] = useState(1200)

  const load = useCallback(async () => {
    try {
      const s = await api<SourceSettings>('/web/api/sources')
      setJimakuEnabled(Boolean(s.jimaku_enabled))
      setGoindexEnabled(Boolean(s.goindex_enabled))
      setGoindexUrl(s.goindex_base_url || '')
      setGoindexPwd('')
      setGoindexPwdSet(Boolean(s.goindex_password_set))
      setSchedInterval(s.scheduler_interval_seconds || 300)
      setWorkerInterval(s.worker_interval_seconds || 1200)
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '加载订阅源配置失败')
    } finally {
      setLoading(false)
    }
  }, [])

  useEffect(() => {
    void load()
  }, [load])

  async function handleSave(e: FormEvent) {
    e.preventDefault()
    setSaving(true)
    try {
      const body: Record<string, unknown> = {
        jimaku_enabled: jimakuEnabled,
        goindex_enabled: goindexEnabled,
        goindex_base_url: goindexUrl.trim(),
        scheduler_interval_seconds: Number(schedInterval) || 300,
        worker_interval_seconds: Number(workerInterval) || 1200,
      }
      if (goindexPwd.trim()) {
        body.goindex_password = goindexPwd.trim()
      }
      await api('/web/api/sources', { method: 'PUT', body: JSON.stringify(body) })
      toast.success('订阅源与全局周期已保存并热生效')
      void load()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '保存失败')
    } finally {
      setSaving(false)
    }
  }

  async function handleTestGoIndex() {
    setTesting(true)
    setTestResult(null)
    try {
      const res = await api<{ ok: boolean; count: number }>('/web/api/sources/test-goindex', {
        method: 'POST',
        body: JSON.stringify({
          goindex_base_url: goindexUrl.trim() || null,
          goindex_password: goindexPwd.trim() || null,
        }),
      })
      setTestResult({ ok: true, text: `连通正常 · 检测到 ${res.count} 个放送字幕文件` })
    } catch (err) {
      setTestResult({
        ok: false,
        text: err instanceof Error ? err.message : 'GoIndex 连接失败',
      })
    } finally {
      setTesting(false)
    }
  }

  if (loading) {
    return (
      <div className="space-y-4">
        <Skeleton className="h-8 w-48" />
        <Skeleton className="h-80 w-full rounded-lg" />
      </div>
    )
  }

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight">字幕订阅源与全局周期</h1>
        <p className="text-xs text-muted-foreground mt-0.5">
          热开关外部字幕源、调整全局默认轮询间隔，所有配置持久化到 SQLite 无需重启容器
        </p>
      </div>

      <form onSubmit={handleSave} className="space-y-6">
        <Card>
          <CardHeader>
            <CardTitle>外部字幕源开关</CardTitle>
            <CardDescription>独立启停 Jimaku.cc 与 GoIndex 放送字幕同步</CardDescription>
          </CardHeader>
          <CardContent className="space-y-5">
            <div className="flex items-center justify-between gap-4">
              <div>
                <div className="font-medium text-sm">Jimaku.cc 轮询源</div>
                <div className="text-xs text-muted-foreground">
                  按调度周期同步 jimaku.cc 全站新字幕至频道，并触发个人订阅规则匹配
                </div>
              </div>
              <Switch checked={jimakuEnabled} onCheckedChange={setJimakuEnabled} />
            </div>

            <Separator />

            <div className="flex items-center justify-between gap-4">
              <div>
                <div className="font-medium text-sm">GoIndex 放送字幕源</div>
                <div className="text-xs text-muted-foreground">
                  同步日本地上波 / AT-X 放送字幕目录，按文件名自动去重
                </div>
              </div>
              <Switch checked={goindexEnabled} onCheckedChange={setGoindexEnabled} />
            </div>

            <div className="grid grid-cols-1 md:grid-cols-12 gap-3 items-end pt-1">
              <div className="md:col-span-6 space-y-1.5">
                <Label htmlFor="src-url">GoIndex 站点地址</Label>
                <Input
                  id="src-url"
                  value={goindexUrl}
                  onChange={(e) => setGoindexUrl(e.target.value)}
                  placeholder="https://subtitle.nanakofansub.workers.dev"
                  className="font-mono text-xs"
                />
              </div>
              <div className="md:col-span-4 space-y-1.5">
                <Label htmlFor="src-pwd">访问密码（留空保持不变）</Label>
                <Input
                  id="src-pwd"
                  type="password"
                  value={goindexPwd}
                  onChange={(e) => setGoindexPwd(e.target.value)}
                  placeholder={goindexPwdSet ? '已设置密码（留空不变）' : '未设置密码（可留空）'}
                />
              </div>
              <div className="md:col-span-2">
                <Button
                  type="button"
                  variant="outline"
                  className="w-full"
                  disabled={testing}
                  onClick={() => void handleTestGoIndex()}
                >
                  <PlugZap className="h-3.5 w-3.5" />
                  {testing ? '探测中...' : '测试连通'}
                </Button>
              </div>
            </div>

            {testResult && (
              <div>
                <Badge variant={testResult.ok ? 'success' : 'destructive'}>
                  {testResult.ok && <CheckCircle2 className="h-3 w-3" />}
                  {testResult.text}
                </Badge>
              </div>
            )}
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <CardTitle>全局默认轮询周期</CardTitle>
            <CardDescription>
              单条流媒体追更未设置独立周期时，将自动跟随此处的流媒体 Worker 默认间隔
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-5">
            <div className="grid grid-cols-1 md:grid-cols-2 gap-6">
              <div className="space-y-2">
                <Label htmlFor="src-sched">Jimaku / GoIndex 检查间隔（秒，60–86400）</Label>
                <Input
                  id="src-sched"
                  type="number"
                  min={60}
                  max={86400}
                  step={30}
                  value={schedInterval}
                  onChange={(e) => setSchedInterval(Number(e.target.value))}
                  className="font-mono"
                />
                <div className="flex flex-wrap gap-1.5">
                  {SCHED_PRESETS.map((p) => (
                    <Button
                      key={p.value}
                      type="button"
                      size="sm"
                      variant={schedInterval === p.value ? 'default' : 'outline'}
                      onClick={() => setSchedInterval(p.value)}
                    >
                      {p.label}
                    </Button>
                  ))}
                </div>
              </div>

              <div className="space-y-2">
                <Label htmlFor="src-worker">流媒体 Worker 默认间隔（秒，60–86400）</Label>
                <Input
                  id="src-worker"
                  type="number"
                  min={60}
                  max={86400}
                  step={60}
                  value={workerInterval}
                  onChange={(e) => setWorkerInterval(Number(e.target.value))}
                  className="font-mono"
                />
                <div className="flex flex-wrap gap-1.5">
                  {WORKER_PRESETS.map((p) => (
                    <Button
                      key={p.value}
                      type="button"
                      size="sm"
                      variant={workerInterval === p.value ? 'default' : 'outline'}
                      onClick={() => setWorkerInterval(p.value)}
                    >
                      {p.label}
                    </Button>
                  ))}
                </div>
              </div>
            </div>

            <div className="pt-2">
              <Button type="submit" disabled={saving}>
                <Save className="h-4 w-4" />
                {saving ? '保存中...' : '保存配置并立即生效'}
              </Button>
            </div>
          </CardContent>
        </Card>
      </form>
    </div>
  )
}
