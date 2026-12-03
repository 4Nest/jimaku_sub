import { useState, type FormEvent } from 'react'
import { Eye, EyeOff, Lock, Subtitles } from 'lucide-react'
import { api } from '@/lib/api'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'

interface LoginScreenProps {
  onSuccess: () => void
}

export function LoginScreen({ onSuccess }: LoginScreenProps) {
  const [password, setPassword] = useState('')
  const [showPwd, setShowPwd] = useState(false)
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState<string | null>(null)

  async function handleSubmit(e: FormEvent) {
    e.preventDefault()
    if (!password.trim()) return
    setError(null)
    setLoading(true)
    try {
      await api('/web/api/login', {
        method: 'POST',
        body: JSON.stringify({ password }),
      })
      setPassword('')
      onSuccess()
    } catch (err) {
      setError(err instanceof Error ? err.message : '登录失败，请检查管理密码')
    } finally {
      setLoading(false)
    }
  }

  return (
    <div className="min-h-screen flex items-center justify-center bg-background px-4">
      <div className="w-full max-w-sm rounded-xl border border-border bg-card p-7 shadow-sm">
        <div className="flex items-center gap-2.5 mb-5">
          <div className="flex h-9 w-9 items-center justify-center rounded-lg bg-primary text-primary-foreground">
            <Subtitles className="h-4.5 w-4.5" />
          </div>
          <div>
            <h1 className="text-base font-semibold tracking-tight">Jimaku 字幕中控台</h1>
            <p className="text-xs text-muted-foreground">管理订阅、流媒体追更与 Cookie</p>
          </div>
        </div>

        <form onSubmit={handleSubmit} className="space-y-4">
          <div className="space-y-1.5">
            <Label htmlFor="login-password">管理密码</Label>
            <div className="relative">
              <Input
                id="login-password"
                type={showPwd ? 'text' : 'password'}
                placeholder="输入 WEBUI_PASSWORD 或 INGEST_TOKEN"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                autoComplete="current-password"
                autoFocus
                required
                className="pr-9 font-mono"
              />
              <button
                type="button"
                aria-label={showPwd ? '隐藏密码' : '显示密码'}
                onClick={() => setShowPwd((v) => !v)}
                className="absolute right-2.5 top-1/2 -translate-y-1/2 text-muted-foreground hover:text-foreground cursor-pointer"
              >
                {showPwd ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
              </button>
            </div>
          </div>

          {error && (
            <div
              role="alert"
              className="rounded-md border border-red-500/25 bg-red-500/10 px-3 py-2 text-xs text-red-700 dark:text-red-400"
            >
              {error}
            </div>
          )}

          <Button type="submit" className="w-full" disabled={loading}>
            <Lock className="h-3.5 w-3.5" />
            {loading ? '正在验证...' : '进入控制台'}
          </Button>
        </form>
      </div>
    </div>
  )
}
