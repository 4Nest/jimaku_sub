import { useCallback, useEffect, useState } from 'react'
import {
  Bookmark,
  History,
  KeyRound,
  LayoutDashboard,
  LogOut,
  Menu,
  Moon,
  Settings2,
  Subtitles,
  Sun,
  Tv,
  X,
} from 'lucide-react'
import { Toaster } from 'sonner'
import { api, type OverviewResponse } from '@/lib/api'
import { fmtClockTime } from '@/lib/format'
import { cn } from '@/lib/utils'
import { LoginScreen } from '@/components/LoginScreen'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { OverviewPage } from '@/pages/OverviewPage'
import { WatchesPage } from '@/pages/WatchesPage'
import { SubscriptionsPage } from '@/pages/SubscriptionsPage'
import { SourcesPage } from '@/pages/SourcesPage'
import { CookiesPage } from '@/pages/CookiesPage'
import { HistoryPage } from '@/pages/HistoryPage'

type TabKey = 'overview' | 'watches' | 'subscriptions' | 'sources' | 'cookies' | 'history'

const NAV_ITEMS: { key: TabKey; label: string; icon: typeof LayoutDashboard }[] = [
  { key: 'overview', label: '服务总览', icon: LayoutDashboard },
  { key: 'watches', label: '流媒体追更', icon: Tv },
  { key: 'subscriptions', label: 'Jimaku 订阅', icon: Bookmark },
  { key: 'sources', label: '订阅源与周期', icon: Settings2 },
  { key: 'cookies', label: 'Cookie 与节点', icon: KeyRound },
  { key: 'history', label: '推送记录', icon: History },
]

export function App() {
  const [authState, setAuthState] = useState<'loading' | 'anon' | 'authed'>('loading')
  const [tab, setTab] = useState<TabKey>('overview')
  const [cookieInitPlat, setCookieInitPlat] = useState<string | undefined>(undefined)
  const [mobileNavOpen, setMobileNavOpen] = useState(false)
  const [theme, setTheme] = useState<'light' | 'dark'>(() => {
    const saved = localStorage.getItem('jimaku_theme')
    if (saved === 'dark' || saved === 'light') return saved
    return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'
  })

  const [watchesCount, setWatchesCount] = useState<number | null>(null)
  const [subsCount, setSubsCount] = useState<number | null>(null)
  const [workerOnline, setWorkerOnline] = useState<boolean | null>(null)
  const [workerPaused, setWorkerPaused] = useState<string[]>([])
  const [workerNext, setWorkerNext] = useState<string | null>(null)

  useEffect(() => {
    document.documentElement.classList.toggle('dark', theme === 'dark')
    localStorage.setItem('jimaku_theme', theme)
  }, [theme])

  useEffect(() => {
    void (async () => {
      try {
        const me = await api<{ authenticated: boolean }>('/web/api/me')
        setAuthState(me.authenticated ? 'authed' : 'anon')
      } catch {
        setAuthState('anon')
      }
    })()
  }, [])

  const handleOverviewLoaded = useCallback((d: OverviewResponse) => {
    setWatchesCount(d.watches_count)
    setSubsCount(d.subscriptions_count)
    setWorkerOnline(Boolean(d.worker_status))
    setWorkerPaused(d.worker_status?.paused_platforms || [])
    setWorkerNext(d.worker_status?.next_cycle_at || null)
  }, [])

  function navigateCookies(plat?: string) {
    setCookieInitPlat(plat)
    setTab('cookies')
    setMobileNavOpen(false)
  }

  async function handleLogout() {
    await api('/web/api/logout', { method: 'POST', body: '{}' }).catch(() => {})
    setAuthState('anon')
  }

  if (authState === 'loading') {
    return (
      <div className="min-h-screen flex items-center justify-center bg-background">
        <div className="w-64 space-y-3">
          <Skeleton className="h-6 w-36 mx-auto" />
          <Skeleton className="h-32 w-full rounded-lg" />
        </div>
      </div>
    )
  }

  if (authState === 'anon') {
    return (
      <>
        <Toaster theme={theme} position="bottom-right" richColors />
        <LoginScreen
          onSuccess={() => {
            setAuthState('authed')
            setTab('overview')
          }}
        />
      </>
    )
  }

  const sidebarContent = (
    <div className="flex h-full flex-col justify-between">
      <div>
        <div className="flex h-14 items-center justify-between px-4 border-b border-sidebar-border">
          <div className="flex items-center gap-2.5">
            <div className="flex h-7 w-7 items-center justify-center rounded-md bg-primary text-primary-foreground">
              <Subtitles className="h-4 w-4" />
            </div>
            <span className="font-semibold text-sm tracking-tight">Jimaku 控制台</span>
          </div>
          <Button
            variant="ghost"
            size="icon"
            className="lg:hidden h-7 w-7"
            onClick={() => setMobileNavOpen(false)}
            aria-label="关闭菜单"
          >
            <X className="h-4 w-4" />
          </Button>
        </div>

        <nav className="p-2.5 space-y-0.5" aria-label="主导航">
          {NAV_ITEMS.map((item) => {
            const Icon = item.icon
            const active = tab === item.key
            const badgeVal =
              item.key === 'watches'
                ? watchesCount
                : item.key === 'subscriptions'
                  ? subsCount
                  : null
            return (
              <button
                key={item.key}
                type="button"
                onClick={() => {
                  setTab(item.key)
                  setMobileNavOpen(false)
                }}
                className={cn(
                  'flex w-full items-center justify-between rounded-md px-2.5 py-2 text-sm font-medium transition-colors cursor-pointer',
                  active
                    ? 'bg-sidebar-accent text-sidebar-accent-foreground'
                    : 'text-muted-foreground hover:bg-sidebar-accent/60 hover:text-foreground'
                )}
              >
                <span className="flex items-center gap-2.5">
                  <Icon className="h-4 w-4 shrink-0" />
                  {item.label}
                </span>
                {badgeVal !== null && (
                  <span className="font-mono text-[11px] rounded px-1.5 py-0.5 bg-background/80 text-muted-foreground tabular-nums">
                    {badgeVal}
                  </span>
                )}
              </button>
            )
          })}
        </nav>
      </div>

      <div className="p-3 border-t border-sidebar-border space-y-2.5">
        <div className="rounded-md border border-sidebar-border bg-card/70 px-3 py-2 text-xs">
          <div className="flex items-center gap-2 font-medium">
            <span
              className={cn(
                'h-2 w-2 rounded-full shrink-0',
                workerOnline === false
                  ? 'bg-red-500'
                  : workerPaused.length > 0
                    ? 'bg-amber-500'
                    : 'bg-emerald-500'
              )}
            />
            <span className="truncate">
              {workerOnline === false
                ? 'Worker 离线'
                : workerPaused.length > 0
                  ? `暂停: ${workerPaused.join(', ')}`
                  : 'Worker 在线就绪'}
            </span>
          </div>
          <div className="mt-0.5 text-[11px] text-muted-foreground font-mono tabular-nums">
            {workerNext ? `下次唤醒 ${fmtClockTime(workerNext)}` : '按周期动态调度'}
          </div>
        </div>

        <div className="grid grid-cols-2 gap-1.5">
          <Button
            variant="outline"
            size="sm"
            className="w-full"
            onClick={() => setTheme((t) => (t === 'dark' ? 'light' : 'dark'))}
          >
            {theme === 'dark' ? <Sun className="h-3.5 w-3.5" /> : <Moon className="h-3.5 w-3.5" />}
            {theme === 'dark' ? '亮色' : '暗色'}
          </Button>
          <Button variant="outline" size="sm" className="w-full" onClick={() => void handleLogout()}>
            <LogOut className="h-3.5 w-3.5" />
            退出
          </Button>
        </div>
      </div>
    </div>
  )

  return (
    <div className="min-h-screen bg-background text-foreground flex">
      <Toaster theme={theme} position="bottom-right" richColors />

      {/* 桌面端固定侧栏 */}
      <aside className="hidden lg:block w-60 shrink-0 border-r border-sidebar-border bg-sidebar sticky top-0 h-screen">
        {sidebarContent}
      </aside>

      {/* 移动端抽屉侧栏 */}
      {mobileNavOpen && (
        <div className="fixed inset-0 z-50 lg:hidden flex">
          <div
            className="fixed inset-0 bg-black/45 backdrop-blur-[2px]"
            onClick={() => setMobileNavOpen(false)}
          />
          <aside className="relative z-10 w-64 max-w-[80vw] bg-sidebar border-r border-sidebar-border h-full shadow-xl">
            {sidebarContent}
          </aside>
        </div>
      )}

      <div className="flex-1 min-w-0 flex flex-col">
        {/* 移动端顶栏 */}
        <header className="lg:hidden sticky top-0 z-30 flex h-13 items-center justify-between border-b border-border bg-card/95 backdrop-blur px-4">
          <div className="flex items-center gap-2.5">
            <Button
              variant="ghost"
              size="icon"
              className="h-8 w-8"
              aria-label="打开菜单"
              onClick={() => setMobileNavOpen(true)}
            >
              <Menu className="h-4 w-4" />
            </Button>
            <span className="font-semibold text-sm">
              {NAV_ITEMS.find((i) => i.key === tab)?.label || 'Jimaku 控制台'}
            </span>
          </div>
          <Button
            variant="ghost"
            size="icon"
            className="h-8 w-8"
            aria-label="切换明暗主题"
            onClick={() => setTheme((t) => (t === 'dark' ? 'light' : 'dark'))}
          >
            {theme === 'dark' ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
          </Button>
        </header>

        <main className="flex-1 w-full max-w-6xl mx-auto px-4 sm:px-6 lg:px-8 py-6 sm:py-8">
          {tab === 'overview' && (
            <OverviewPage
              onNavigateCookies={navigateCookies}
              onOverviewLoaded={handleOverviewLoaded}
            />
          )}
          {tab === 'watches' && <WatchesPage onCountChange={setWatchesCount} />}
          {tab === 'subscriptions' && <SubscriptionsPage onCountChange={setSubsCount} />}
          {tab === 'sources' && <SourcesPage />}
          {tab === 'cookies' && <CookiesPage initialPlatform={cookieInitPlat} />}
          {tab === 'history' && <HistoryPage />}
        </main>
      </div>
    </div>
  )
}
