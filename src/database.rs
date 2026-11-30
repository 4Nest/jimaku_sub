use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use sqlx::{sqlite::SqliteConnectOptions, SqlitePool};
use std::{collections::HashSet, str::FromStr, time::Duration};
use tracing::{debug, info};

pub struct Database {
    pool: SqlitePool,
}

#[derive(Debug, Clone)]
pub struct NotifiedFile {
    pub entry_id: i64,
    pub entry_name: String,
    pub file_name: String,
    pub file_url: String,
    pub file_size: Option<i64>,
}

/// 待重试的私聊通知记录（notified = 0）
#[derive(Debug, Clone)]
pub struct PendingNotification {
    pub id: i64,
    pub entry_id: i64,
    pub entry_name: String,
    pub file_name: String,
    pub file_url: String,
    pub file_size: Option<i64>,
    pub downloaded: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Subscription {
    pub entry_id: i64,
    pub title: Option<String>,
    pub keywords: Vec<String>,
    pub created_at: DateTime<Utc>,
    /// 是否静音（跳过通知但仍记录）
    pub muted: bool,
    /// 订阅级自动下载：None=跟随全局配置
    pub auto_download: Option<bool>,
    /// 通知后是否直接把字幕文件发到聊天
    pub send_file: bool,
}

/// /sub 多结果选择的暂存记录
#[derive(Debug, Clone)]
pub struct PendingSearch {
    pub chat_id: i64,
    pub keywords: Vec<String>,
    pub entry_ids: Vec<i64>,
}

type SubscriptionRow = (
    i64,
    Option<String>,
    Option<String>,
    String,
    i64,
    Option<i64>,
    i64,
);

impl Database {
    pub async fn new(database_url: &str) -> Result<Self> {
        let options = SqliteConnectOptions::from_str(database_url)?
            .create_if_missing(true)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5));

        let pool = SqlitePool::connect_with(options)
            .await
            .context("Failed to connect to SQLite database")?;
        let db = Self { pool };
        db.migrate().await?;
        Ok(db)
    }

    async fn migrate(&self) -> Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS notified_files (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                entry_id INTEGER NOT NULL,
                entry_name TEXT NOT NULL,
                file_name TEXT NOT NULL,
                file_url TEXT NOT NULL UNIQUE,
                file_size INTEGER,
                notified_at TEXT NOT NULL,
                downloaded INTEGER DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_notified_entry ON notified_files(entry_id);
            DROP INDEX IF EXISTS idx_notified_url;
            "#,
        )
        .execute(&self.pool)
        .await
        .context("Failed to create notified_files table")?;

        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS state (
                key TEXT PRIMARY KEY,
                value TEXT
            );
            "#,
        )
        .execute(&self.pool)
        .await
        .context("Failed to create state table")?;

        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS subscriptions (
                entry_id INTEGER PRIMARY KEY,
                title TEXT,
                keywords TEXT NOT NULL DEFAULT '[]',
                created_at TEXT NOT NULL
            );
            "#,
        )
        .execute(&self.pool)
        .await
        .context("Failed to create subscriptions table")?;

        self.ensure_column("subscriptions", "title", "TEXT").await?;
        self.ensure_column("subscriptions", "keywords", "TEXT NOT NULL DEFAULT '[]'")
            .await?;
        self.ensure_column("subscriptions", "muted", "INTEGER NOT NULL DEFAULT 0")
            .await?;
        // NULL=跟随全局下载配置, 0=关, 1=开
        self.ensure_column("subscriptions", "auto_download", "INTEGER")
            .await?;
        self.ensure_column("subscriptions", "send_file", "INTEGER NOT NULL DEFAULT 0")
            .await?;
        // notified: 1=已通知, 0=待通知(占位), -1=死信(重试耗尽)
        // 历史行默认 1，避免升级后重复推送
        self.ensure_column("notified_files", "notified", "INTEGER NOT NULL DEFAULT 1")
            .await?;
        self.ensure_column("notified_files", "attempts", "INTEGER NOT NULL DEFAULT 0")
            .await?;

        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS pending_searches (
                token TEXT PRIMARY KEY,
                chat_id INTEGER NOT NULL,
                keywords TEXT NOT NULL DEFAULT '[]',
                entry_ids TEXT NOT NULL DEFAULT '[]',
                created_at TEXT NOT NULL
            );
            "#,
        )
        .execute(&self.pool)
        .await
        .context("Failed to create pending_searches table")?;

        // 频道全量推送：pushed 1=已推送(含静默基线), 0=待推送(占位), -1=死信
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS channel_files (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                entry_id INTEGER NOT NULL,
                entry_name TEXT NOT NULL,
                file_name TEXT NOT NULL,
                file_url TEXT NOT NULL UNIQUE,
                file_size INTEGER,
                pushed INTEGER NOT NULL DEFAULT 0,
                attempts INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                pushed_at TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_channel_files_entry ON channel_files(entry_id);
            "#,
        )
        .execute(&self.pool)
        .await
        .context("Failed to create channel_files table")?;

        // 清理早期版本遗留的废弃表
        sqlx::query("DROP TABLE IF EXISTS anilist_titles;")
            .execute(&self.pool)
            .await
            .context("Failed to drop legacy anilist_titles table")?;

        // 流媒体自动追更清单（Netflix / Amazon Prime Video）
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS streaming_watches (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                platform TEXT NOT NULL,
                series_id TEXT NOT NULL,
                source_url TEXT NOT NULL,
                title_ja TEXT,
                title_en TEXT,
                anilist_id INTEGER,
                lang_filter TEXT NOT NULL DEFAULT 'ja',
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL,
                last_checked_at TEXT,
                last_error TEXT,
                UNIQUE(platform, series_id)
            );
            CREATE TABLE IF NOT EXISTS streaming_ingested (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                platform TEXT NOT NULL,
                series_id TEXT NOT NULL,
                episode_id TEXT NOT NULL,
                track_key TEXT NOT NULL,
                file_name TEXT NOT NULL,
                created_at TEXT NOT NULL,
                UNIQUE(platform, episode_id, track_key)
            );
            CREATE INDEX IF NOT EXISTS idx_streaming_ingested_series
                ON streaming_ingested(platform, series_id);
            "#,
        )
        .execute(&self.pool)
        .await
        .context("Failed to create streaming tables")?;

        self.ensure_column("streaming_watches", "check_interval_seconds", "INTEGER")
            .await?;
        self.ensure_column(
            "streaming_watches",
            "auto_managed",
            "INTEGER NOT NULL DEFAULT 0",
        )
        .await?;
        self.ensure_column(
            "streaming_watches",
            "bundle_zip",
            "INTEGER NOT NULL DEFAULT 0",
        )
        .await?;

        info!("Database migration completed");
        Ok(())
    }

    async fn ensure_column(&self, table: &str, column: &str, definition: &str) -> Result<()> {
        let pragma = format!("PRAGMA table_info({})", table);
        let rows: Vec<(i64, String, String, i64, Option<String>, i64)> =
            sqlx::query_as(&pragma).fetch_all(&self.pool).await?;
        let exists = rows.iter().any(|(_, name, _, _, _, _)| name == column);

        if !exists {
            let sql = format!("ALTER TABLE {} ADD COLUMN {} {}", table, column, definition);
            sqlx::query(&sql).execute(&self.pool).await?;
        }

        Ok(())
    }

    pub async fn get_last_check_time(&self) -> Result<Option<i64>> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT value FROM state WHERE key = 'last_check_time'")
                .fetch_optional(&self.pool)
                .await?;

        match row {
            Some((value,)) => {
                let ts = value.parse::<i64>().ok();
                debug!("Last check time: {:?}", ts);
                Ok(ts)
            }
            None => Ok(None),
        }
    }

    pub async fn set_last_check_time(&self, timestamp: i64) -> Result<()> {
        sqlx::query(
            "INSERT INTO state (key, value) VALUES ('last_check_time', ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(timestamp.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 按 entry 一次性读取已处理（已通知或已死信）的文件 URL 集合，避免单条目 N+1 查询
    pub async fn get_handled_notified_urls(&self, entry_id: i64) -> Result<HashSet<String>> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT file_url FROM notified_files WHERE entry_id = ? AND notified != 0",
        )
        .bind(entry_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(url,)| url).collect())
    }

    /// 按 entry 一次性读取已处理（已通知或已死信）的文件名集合，避免目录迁移后 URL 变化导致重复通知
    pub async fn get_handled_notified_file_names(&self, entry_id: i64) -> Result<HashSet<String>> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT file_name FROM notified_files WHERE entry_id = ? AND notified != 0",
        )
        .bind(entry_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(name,)| name).collect())
    }

    /// 按 entry 一次性读取已下载到本地的文件 URL 集合
    pub async fn get_downloaded_urls(&self, entry_id: i64) -> Result<HashSet<String>> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT file_url FROM notified_files WHERE entry_id = ? AND downloaded = 1",
        )
        .bind(entry_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(url,)| url).collect())
    }

    /// 插入/更新占位行（notified=0），返回行 id。
    /// 已通知(1)与已死信(-1)的行保持原状态，防止重入回退。
    pub async fn upsert_pending_file(
        &self,
        entry_id: i64,
        entry_name: &str,
        file_name: &str,
        file_url: &str,
        file_size: Option<i64>,
        downloaded: bool,
    ) -> Result<i64> {
        let row: (i64,) = sqlx::query_as(
            "INSERT INTO notified_files
             (entry_id, entry_name, file_name, file_url, file_size, notified_at, downloaded, notified, attempts)
             VALUES (?, ?, ?, ?, ?, ?, ?, 0, 0)
             ON CONFLICT(file_url) DO UPDATE SET
                entry_id = excluded.entry_id,
                entry_name = excluded.entry_name,
                file_name = excluded.file_name,
                file_size = COALESCE(excluded.file_size, notified_files.file_size),
                downloaded = MAX(notified_files.downloaded, excluded.downloaded),
                notified = CASE
                    WHEN notified_files.notified IN (1, -1) THEN notified_files.notified
                    ELSE 0
                END
             RETURNING id",
        )
        .bind(entry_id)
        .bind(entry_name)
        .bind(file_name)
        .bind(file_url)
        .bind(file_size)
        .bind(Utc::now().to_rfc3339())
        .bind(if downloaded { 1 } else { 0 })
        .fetch_one(&self.pool)
        .await?;
        Ok(row.0)
    }

    /// 列出待重试的私聊通知行（notified=0）
    pub async fn list_pending_notifications(&self) -> Result<Vec<PendingNotification>> {
        type Row = (i64, i64, String, String, String, Option<i64>, i64);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, entry_id, entry_name, file_name, file_url, file_size, downloaded
             FROM notified_files WHERE notified = 0 ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(
                |(id, entry_id, entry_name, file_name, file_url, file_size, downloaded)| {
                    PendingNotification {
                        id,
                        entry_id,
                        entry_name,
                        file_name,
                        file_url,
                        file_size,
                        downloaded: downloaded != 0,
                    }
                },
            )
            .collect())
    }

    pub async fn mark_file_downloaded(&self, id: i64) -> Result<()> {
        sqlx::query("UPDATE notified_files SET downloaded = 1 WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// 文件在远端被归档迁移后回写最新 URL（忽略与已有行冲突的极端情况）
    pub async fn update_notified_file_url(&self, id: i64, new_url: &str) -> Result<()> {
        sqlx::query("UPDATE OR IGNORE notified_files SET file_url = ? WHERE id = ?")
            .bind(new_url)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn mark_notified(&self, id: i64) -> Result<()> {
        sqlx::query("UPDATE notified_files SET notified = 1, notified_at = ? WHERE id = ?")
            .bind(Utc::now().to_rfc3339())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// 记录一次通知失败，返回当前失败次数；达到上限后转为死信(notified=-1)。
    pub async fn mark_notify_failed(&self, id: i64, max_attempts: i64) -> Result<i64> {
        let row: (i64,) = sqlx::query_as(
            "UPDATE notified_files
             SET attempts = attempts + 1,
                 notified = CASE WHEN attempts + 1 >= ? THEN -1 ELSE notified END
             WHERE id = ?
             RETURNING attempts",
        )
        .bind(max_attempts)
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.0)
    }
    pub async fn record_file(
        &self,
        entry_id: i64,
        entry_name: &str,
        file_name: &str,
        file_url: &str,
        file_size: Option<i64>,
        downloaded: bool,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO notified_files
             (entry_id, entry_name, file_name, file_url, file_size, notified_at, downloaded, notified)
             VALUES (?, ?, ?, ?, ?, ?, ?, 1)
             ON CONFLICT(file_url) DO UPDATE SET
                entry_id = excluded.entry_id,
                entry_name = excluded.entry_name,
                file_name = excluded.file_name,
                file_size = COALESCE(excluded.file_size, notified_files.file_size),
                downloaded = MAX(notified_files.downloaded, excluded.downloaded)",
        )
        .bind(entry_id)
        .bind(entry_name)
        .bind(file_name)
        .bind(file_url)
        .bind(file_size)
        .bind(Utc::now().to_rfc3339())
        .bind(if downloaded { 1 } else { 0 })
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn add_subscription_details(
        &self,
        entry_id: i64,
        title: Option<&str>,
        keywords: &[String],
    ) -> Result<bool> {
        let keyword_json = serde_json::to_string(keywords)?;
        let result = sqlx::query(
            "INSERT INTO subscriptions (entry_id, title, keywords, created_at)
             VALUES (?, ?, ?, ?)
             ON CONFLICT(entry_id) DO UPDATE SET
                title = COALESCE(excluded.title, subscriptions.title),
                keywords = excluded.keywords",
        )
        .bind(entry_id)
        .bind(title)
        .bind(keyword_json)
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn update_subscription_title(&self, entry_id: i64, title: &str) -> Result<bool> {
        let result = sqlx::query("UPDATE subscriptions SET title = ? WHERE entry_id = ?")
            .bind(title)
            .bind(entry_id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn remove_subscription(&self, entry_id: i64) -> Result<bool> {
        let result = sqlx::query("DELETE FROM subscriptions WHERE entry_id = ?")
            .bind(entry_id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn list_subscriptions(&self) -> Result<Vec<Subscription>> {
        let rows: Vec<SubscriptionRow> = sqlx::query_as(
            "SELECT entry_id, title, keywords, created_at, muted, auto_download, send_file
             FROM subscriptions ORDER BY created_at",
        )
        .fetch_all(&self.pool)
        .await?;

        Ok(rows.into_iter().filter_map(row_to_subscription).collect())
    }

    pub async fn get_subscription(&self, entry_id: i64) -> Result<Option<Subscription>> {
        let row: Option<SubscriptionRow> = sqlx::query_as(
            "SELECT entry_id, title, keywords, created_at, muted, auto_download, send_file
             FROM subscriptions WHERE entry_id = ?",
        )
        .bind(entry_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.and_then(row_to_subscription))
    }

    /// 更新订阅级策略（读-改-写整体落库）
    pub async fn save_subscription_policy(
        &self,
        entry_id: i64,
        muted: bool,
        auto_download: Option<bool>,
        send_file: bool,
    ) -> Result<bool> {
        let result = sqlx::query(
            "UPDATE subscriptions SET muted = ?, auto_download = ?, send_file = ?
             WHERE entry_id = ?",
        )
        .bind(if muted { 1 } else { 0 })
        .bind(auto_download.map(|v| if v { 1 } else { 0 }))
        .bind(if send_file { 1 } else { 0 })
        .bind(entry_id)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn create_pending_search(
        &self,
        token: &str,
        chat_id: i64,
        keywords: &[String],
        entry_ids: &[i64],
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO pending_searches (token, chat_id, keywords, entry_ids, created_at)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(token)
        .bind(chat_id)
        .bind(serde_json::to_string(keywords)?)
        .bind(serde_json::to_string(entry_ids)?)
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 读取暂存的搜索记录；惰性清理 24 小时前的过期记录
    pub async fn get_pending_search(&self, token: &str) -> Result<Option<PendingSearch>> {
        let cutoff = (Utc::now() - chrono::Duration::hours(24)).to_rfc3339();
        sqlx::query("DELETE FROM pending_searches WHERE created_at < ?")
            .bind(&cutoff)
            .execute(&self.pool)
            .await?;

        let row: Option<(i64, String, String)> = sqlx::query_as(
            "SELECT chat_id, keywords, entry_ids FROM pending_searches WHERE token = ?",
        )
        .bind(token)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.and_then(|(chat_id, keywords, entry_ids)| {
            let keywords = serde_json::from_str(&keywords).ok()?;
            let entry_ids = serde_json::from_str(&entry_ids).ok()?;
            Some(PendingSearch {
                chat_id,
                keywords,
                entry_ids,
            })
        }))
    }

    pub async fn delete_pending_search(&self, token: &str) -> Result<()> {
        sqlx::query("DELETE FROM pending_searches WHERE token = ?")
            .bind(token)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_notified_file_by_id(&self, id: i64) -> Result<Option<NotifiedFile>> {
        type Row = (i64, String, String, String, Option<i64>);
        let row: Option<Row> = sqlx::query_as(
            "SELECT entry_id, entry_name, file_name, file_url, file_size
             FROM notified_files WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(
            |(entry_id, entry_name, file_name, file_url, file_size)| NotifiedFile {
                entry_id,
                entry_name,
                file_name,
                file_url,
                file_size,
            },
        ))
    }

    pub async fn get_notified_files_count(&self) -> Result<i64> {
        let row: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM notified_files WHERE notified = 1")
            .fetch_one(&self.pool)
            .await?;
        Ok(row.0)
    }

    pub async fn get_downloaded_count(&self) -> Result<i64> {
        let row: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM notified_files WHERE downloaded = 1")
                .fetch_one(&self.pool)
                .await?;
        Ok(row.0)
    }

    pub async fn get_channel_pushed_count(&self) -> Result<i64> {
        let row: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM channel_files WHERE pushed = 1")
            .fetch_one(&self.pool)
            .await?;
        Ok(row.0)
    }

    // ---------- 频道全量推送 ----------

    /// 读取频道推送基线时间（首次启用时由 scheduler 写入）
    pub async fn get_channel_enabled_at(&self) -> Result<Option<DateTime<Utc>>> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT value FROM state WHERE key = 'channel_enabled_at'")
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.and_then(|(v,)| {
            DateTime::parse_from_rfc3339(&v)
                .ok()
                .map(|dt| dt.with_timezone(&Utc))
        }))
    }

    /// 写入频道推送基线时间；已存在则保持不变（只写一次）
    pub async fn ensure_channel_enabled_at(&self, now: DateTime<Utc>) -> Result<DateTime<Utc>> {
        sqlx::query(
            "INSERT INTO state (key, value) VALUES ('channel_enabled_at', ?)
             ON CONFLICT(key) DO NOTHING",
        )
        .bind(now.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(self.get_channel_enabled_at().await?.unwrap_or(now))
    }
    /// 按 entry 一次性读取频道已处理（已推送或死信）的文件 URL 集合
    pub async fn get_handled_channel_urls(&self, entry_id: i64) -> Result<HashSet<String>> {
        let rows: Vec<(String,)> =
            sqlx::query_as("SELECT file_url FROM channel_files WHERE entry_id = ? AND pushed != 0")
                .bind(entry_id)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(url,)| url).collect())
    }

    /// 按 entry 一次性读取频道已处理（已推送或死信）的文件名集合，避免目录迁移后 URL 变化导致重复推送
    pub async fn get_handled_channel_file_names(&self, entry_id: i64) -> Result<HashSet<String>> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT file_name FROM channel_files WHERE entry_id = ? AND pushed != 0",
        )
        .bind(entry_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(name,)| name).collect())
    }
    /// 静默标记文件已推送（基线前的 backlog，不发频道）
    pub async fn mark_channel_silent(
        &self,
        entry_id: i64,
        entry_name: &str,
        file_name: &str,
        file_url: &str,
        file_size: Option<i64>,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO channel_files
             (entry_id, entry_name, file_name, file_url, file_size, pushed, attempts, created_at, pushed_at)
             VALUES (?, ?, ?, ?, ?, 1, 0, ?, ?)
             ON CONFLICT(file_url) DO NOTHING",
        )
        .bind(entry_id)
        .bind(entry_name)
        .bind(file_name)
        .bind(file_url)
        .bind(file_size)
        .bind(Utc::now().to_rfc3339())
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 插入/更新频道推送占位行（pushed=0），返回行 id。死信(-1)行保持死信。
    pub async fn upsert_channel_pending(
        &self,
        entry_id: i64,
        entry_name: &str,
        file_name: &str,
        file_url: &str,
        file_size: Option<i64>,
    ) -> Result<i64> {
        let row: (i64,) = sqlx::query_as(
            "INSERT INTO channel_files
             (entry_id, entry_name, file_name, file_url, file_size, pushed, attempts, created_at)
             VALUES (?, ?, ?, ?, ?, 0, 0, ?)
             ON CONFLICT(file_url) DO UPDATE SET
                entry_id = excluded.entry_id,
                entry_name = excluded.entry_name,
                file_name = excluded.file_name,
                file_size = COALESCE(excluded.file_size, channel_files.file_size),
                pushed = CASE
                    WHEN channel_files.pushed IN (1, -1) THEN channel_files.pushed
                    ELSE 0
                END
             RETURNING id",
        )
        .bind(entry_id)
        .bind(entry_name)
        .bind(file_name)
        .bind(file_url)
        .bind(file_size)
        .bind(Utc::now().to_rfc3339())
        .fetch_one(&self.pool)
        .await?;
        Ok(row.0)
    }

    pub async fn mark_channel_pushed(&self, id: i64) -> Result<()> {
        sqlx::query("UPDATE channel_files SET pushed = 1, pushed_at = ? WHERE id = ?")
            .bind(Utc::now().to_rfc3339())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_channel_file_url(&self, id: i64, new_url: &str) -> Result<()> {
        sqlx::query("UPDATE OR IGNORE channel_files SET file_url = ? WHERE id = ?")
            .bind(new_url)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// 记录一次频道推送失败，返回当前失败次数；达到上限转死信(pushed=-1)。
    pub async fn mark_channel_failed(&self, id: i64, max_attempts: i64) -> Result<i64> {
        let row: (i64,) = sqlx::query_as(
            "UPDATE channel_files
             SET attempts = attempts + 1,
                 pushed = CASE WHEN attempts + 1 >= ? THEN -1 ELSE pushed END
             WHERE id = ?
             RETURNING attempts",
        )
        .bind(max_attempts)
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.0)
    }

    /// 列出待推送（pushed=0）的频道文件，用于每轮独立重试
    pub async fn list_channel_pending(&self) -> Result<Vec<ChannelFile>> {
        let rows: Vec<(i64, i64, String, String, String, Option<i64>)> = sqlx::query_as(
            "SELECT id, entry_id, entry_name, file_name, file_url, file_size
             FROM channel_files WHERE pushed = 0 ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(
                |(id, entry_id, entry_name, file_name, file_url, file_size)| ChannelFile {
                    id,
                    entry_id,
                    entry_name,
                    file_name,
                    file_url,
                    file_size,
                },
            )
            .collect())
    }

    // ---------- 流媒体自动追更（Netflix / Amazon） ----------

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_streaming_watch_ex(
        &self,
        platform: &str,
        series_id: &str,
        source_url: &str,
        title_ja: Option<&str>,
        title_en: Option<&str>,
        anilist_id: Option<i32>,
        lang_filter: &str,
        check_interval_seconds: Option<i64>,
        auto_managed: bool,
        bundle_zip: bool,
    ) -> Result<StreamingWatch> {
        let now = Utc::now().to_rfc3339();
        let row: StreamingWatchRow = sqlx::query_as(
            "INSERT INTO streaming_watches
             (platform, series_id, source_url, title_ja, title_en, anilist_id, lang_filter, enabled, created_at, check_interval_seconds, auto_managed, bundle_zip)
             VALUES (?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?)
             ON CONFLICT(platform, series_id) DO UPDATE SET
                source_url = excluded.source_url,
                title_ja = COALESCE(excluded.title_ja, streaming_watches.title_ja),
                title_en = COALESCE(excluded.title_en, streaming_watches.title_en),
                anilist_id = COALESCE(excluded.anilist_id, streaming_watches.anilist_id),
                lang_filter = excluded.lang_filter,
                check_interval_seconds = COALESCE(excluded.check_interval_seconds, streaming_watches.check_interval_seconds),
                bundle_zip = CASE WHEN excluded.bundle_zip = 1 THEN 1 ELSE streaming_watches.bundle_zip END,
                enabled = CASE WHEN excluded.auto_managed = 1 THEN streaming_watches.enabled ELSE 1 END,
                last_error = CASE WHEN excluded.auto_managed = 1 THEN streaming_watches.last_error ELSE NULL END
             RETURNING id, platform, series_id, source_url, title_ja, title_en, anilist_id,
                       lang_filter, enabled, created_at, last_checked_at, last_error, check_interval_seconds, auto_managed, bundle_zip",
        )
        .bind(platform)
        .bind(series_id)
        .bind(source_url)
        .bind(title_ja)
        .bind(title_en)
        .bind(anilist_id)
        .bind(lang_filter)
        .bind(now)
        .bind(check_interval_seconds)
        .bind(i64::from(auto_managed))
        .bind(i64::from(bundle_zip))
        .fetch_one(&self.pool)
        .await?;
        Ok(row_to_streaming_watch(row))
    }

    pub async fn list_streaming_watches(&self, only_enabled: bool) -> Result<Vec<StreamingWatch>> {
        let sql = if only_enabled {
            "SELECT id, platform, series_id, source_url, title_ja, title_en, anilist_id,
                    lang_filter, enabled, created_at, last_checked_at, last_error, check_interval_seconds, auto_managed, bundle_zip
             FROM streaming_watches WHERE enabled = 1 ORDER BY id"
        } else {
            "SELECT id, platform, series_id, source_url, title_ja, title_en, anilist_id,
                    lang_filter, enabled, created_at, last_checked_at, last_error, check_interval_seconds, auto_managed, bundle_zip
             FROM streaming_watches ORDER BY id"
        };
        let rows: Vec<StreamingWatchRow> = sqlx::query_as(sql).fetch_all(&self.pool).await?;
        Ok(rows.into_iter().map(row_to_streaming_watch).collect())
    }

    pub async fn remove_streaming_watch(
        &self,
        id_or_series: &str,
    ) -> Result<Option<StreamingWatch>> {
        let trimmed = id_or_series.trim();
        let found: Option<StreamingWatchRow> = if let Ok(id) = trimmed.parse::<i64>() {
            sqlx::query_as(
                "SELECT id, platform, series_id, source_url, title_ja, title_en, anilist_id,
                        lang_filter, enabled, created_at, last_checked_at, last_error, check_interval_seconds, auto_managed, bundle_zip
                 FROM streaming_watches WHERE id = ? OR series_id = ? LIMIT 1",
            )
            .bind(id)
            .bind(trimmed)
            .fetch_optional(&self.pool)
            .await?
        } else {
            sqlx::query_as(
                "SELECT id, platform, series_id, source_url, title_ja, title_en, anilist_id,
                        lang_filter, enabled, created_at, last_checked_at, last_error, check_interval_seconds, auto_managed, bundle_zip
                 FROM streaming_watches WHERE series_id = ? LIMIT 1",
            )
            .bind(trimmed)
            .fetch_optional(&self.pool)
            .await?
        };

        let Some(row) = found else {
            return Ok(None);
        };
        let watch = row_to_streaming_watch(row);
        sqlx::query("DELETE FROM streaming_watches WHERE id = ?")
            .bind(watch.id)
            .execute(&self.pool)
            .await?;
        Ok(Some(watch))
    }

    pub async fn update_streaming_watch_status(
        &self,
        id: i64,
        title_ja: Option<&str>,
        title_en: Option<&str>,
        last_error: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE streaming_watches
             SET title_ja = COALESCE(?, title_ja),
                 title_en = COALESCE(?, title_en),
                 last_checked_at = ?,
                 last_error = ?
             WHERE id = ?",
        )
        .bind(title_ja.filter(|s| !s.trim().is_empty()))
        .bind(title_en.filter(|s| !s.trim().is_empty()))
        .bind(Utc::now().to_rfc3339())
        .bind(last_error.filter(|s| !s.trim().is_empty()))
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 某部剧已入库的 episode_id 集合（供 worker 在唤起浏览器前直接跳过已抓过的集数）
    pub async fn list_ingested_episodes(
        &self,
        platform: &str,
        series_id: &str,
    ) -> Result<Vec<String>> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT DISTINCT episode_id FROM streaming_ingested
             WHERE platform = ? AND series_id = ?",
        )
        .bind(platform)
        .bind(series_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(ep,)| ep).collect())
    }

    pub async fn is_streaming_ingested(
        &self,
        platform: &str,
        episode_id: &str,
        track_key: &str,
    ) -> Result<bool> {
        let row: Option<(i64,)> = sqlx::query_as(
            "SELECT id FROM streaming_ingested
             WHERE platform = ? AND episode_id = ? AND track_key = ?",
        )
        .bind(platform)
        .bind(episode_id)
        .bind(track_key)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.is_some())
    }

    pub async fn record_streaming_ingested(
        &self,
        platform: &str,
        series_id: &str,
        episode_id: &str,
        track_key: &str,
        file_name: &str,
    ) -> Result<bool> {
        let res = sqlx::query(
            "INSERT INTO streaming_ingested
             (platform, series_id, episode_id, track_key, file_name, created_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(platform, episode_id, track_key) DO NOTHING",
        )
        .bind(platform)
        .bind(series_id)
        .bind(episode_id)
        .bind(track_key)
        .bind(file_name)
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn list_ingested_episodes_for_platform(&self, platform: &str) -> Result<Vec<String>> {
        let rows: Vec<(String,)> =
            sqlx::query_as("SELECT DISTINCT episode_id FROM streaming_ingested WHERE platform = ?")
                .bind(platform)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(ep,)| ep).collect())
    }

    pub async fn get_streaming_watch_by_id(&self, id: i64) -> Result<Option<StreamingWatch>> {
        let row: Option<StreamingWatchRow> = sqlx::query_as(
            "SELECT id, platform, series_id, source_url, title_ja, title_en, anilist_id,
                    lang_filter, enabled, created_at, last_checked_at, last_error, check_interval_seconds, auto_managed, bundle_zip
             FROM streaming_watches WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(row_to_streaming_watch))
    }

    pub async fn set_streaming_watch_enabled(&self, id: i64, enabled: bool) -> Result<bool> {
        let res = sqlx::query("UPDATE streaming_watches SET enabled = ? WHERE id = ?")
            .bind(i64::from(enabled))
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_streaming_watch_meta(
        &self,
        id: i64,
        title_ja: Option<&str>,
        title_en: Option<&str>,
        anilist_id: Option<Option<i32>>,
        lang_filter: Option<&str>,
        enabled: Option<bool>,
        check_interval_seconds: Option<Option<i64>>,
        bundle_zip: Option<bool>,
    ) -> Result<Option<StreamingWatch>> {
        let existing = self.get_streaming_watch_by_id(id).await?;
        let Some(cur) = existing else {
            return Ok(None);
        };
        let next_title_ja = match title_ja {
            Some(s) => {
                let t = s.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                }
            }
            None => cur.title_ja,
        };
        let next_title_en = match title_en {
            Some(s) => {
                let t = s.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                }
            }
            None => cur.title_en,
        };
        let next_anilist = match anilist_id {
            Some(v) => v,
            None => cur.anilist_id,
        };
        let next_lang = lang_filter
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or(cur.lang_filter);
        let next_enabled = enabled.unwrap_or(cur.enabled);
        let next_interval = match check_interval_seconds {
            Some(v) => v,
            None => cur.check_interval_seconds,
        };
        let next_bundle = bundle_zip.unwrap_or(cur.bundle_zip);

        sqlx::query(
            "UPDATE streaming_watches
             SET title_ja = ?, title_en = ?, anilist_id = ?, lang_filter = ?, enabled = ?, check_interval_seconds = ?, bundle_zip = ?
             WHERE id = ?",
        )
        .bind(next_title_ja)
        .bind(next_title_en)
        .bind(next_anilist)
        .bind(next_lang)
        .bind(i64::from(next_enabled))
        .bind(next_interval)
        .bind(i64::from(next_bundle))
        .bind(id)
        .execute(&self.pool)
        .await?;

        self.get_streaming_watch_by_id(id).await
    }

    pub async fn update_subscription_keywords(
        &self,
        entry_id: i64,
        keywords: &[String],
    ) -> Result<bool> {
        let serialized = serde_json::to_string(keywords)?;
        let res = sqlx::query("UPDATE subscriptions SET keywords = ? WHERE entry_id = ?")
            .bind(serialized)
            .bind(entry_id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    /// 读取运行时字幕订阅源与更新周期配置（SQLite `state.source_settings` 优先，缺省回退启动 Config）
    pub async fn get_effective_source_settings(
        &self,
        cfg: &crate::config::Config,
    ) -> Result<SourceSettings> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT value FROM state WHERE key = 'source_settings'")
                .fetch_optional(&self.pool)
                .await?;
        let mut settings = SourceSettings {
            jimaku_enabled: true,
            goindex_enabled: cfg.goindex.enabled,
            goindex_base_url: cfg.goindex.base_url.clone(),
            goindex_password: cfg.goindex.password.clone(),
            scheduler_interval_seconds: cfg.scheduler.interval_seconds.max(60),
            worker_interval_seconds: default_worker_interval(),
            tver_enabled: true,
            auto_discovery_enabled: true,
            auto_discovery_dry_run: true,
        };
        if let Some((raw,)) = row {
            if let Ok(mut saved) = serde_json::from_str::<SourceSettings>(&raw) {
                if saved.scheduler_interval_seconds < 60 {
                    saved.scheduler_interval_seconds = cfg.scheduler.interval_seconds.max(60);
                }
                if saved.worker_interval_seconds < 60 {
                    saved.worker_interval_seconds = default_worker_interval();
                }
                settings = saved;
            }
        }
        Ok(settings)
    }

    pub async fn save_source_settings(&self, settings: &SourceSettings) -> Result<()> {
        let raw = serde_json::to_string(settings)?;
        sqlx::query(
            "INSERT INTO state (key, value) VALUES ('source_settings', ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(raw)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn load_webui_sessions(&self) -> Result<Vec<String>> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT value FROM state WHERE key = 'webui_sessions'")
                .fetch_optional(&self.pool)
                .await?;
        Ok(row
            .and_then(|(raw,)| serde_json::from_str::<Vec<String>>(&raw).ok())
            .unwrap_or_default())
    }

    pub async fn save_webui_sessions(&self, sessions: &[String]) -> Result<()> {
        let raw = serde_json::to_string(sessions)?;
        sqlx::query(
            "INSERT INTO state (key, value) VALUES ('webui_sessions', ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(raw)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 查询最近频道推送记录（支持按来源与文件名关键词筛选，供 WebUI 展示）
    pub async fn list_recent_channel_files(
        &self,
        source_filter: Option<&str>,
        query: Option<&str>,
        limit: i64,
    ) -> Result<Vec<ChannelFileRecord>> {
        let limit = limit.clamp(1, 200);
        let q = query
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());

        type ChannelFileRecordRow = (
            i64,
            i64,
            String,
            String,
            String,
            Option<i64>,
            i64,
            Option<String>,
        );
        let rows: Vec<ChannelFileRecordRow> = sqlx::query_as(
            "SELECT id, entry_id, entry_name, file_name, file_url, file_size, pushed,
                        COALESCE(pushed_at, created_at)
                 FROM channel_files
                 ORDER BY id DESC
                 LIMIT 500",
        )
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::new();
        for (id, entry_id, entry_name, file_name, file_url, file_size, pushed, ts) in rows {
            let source = match entry_id {
                -1 => "goindex",
                -2 => "netflix",
                -3 => "amazon",
                -4 => "abema",
                -5 => "tver",
                _ => "jimaku",
            };
            if let Some(sf) = source_filter.filter(|s| !s.is_empty() && *s != "all") {
                if source != sf {
                    continue;
                }
            }
            if let Some(ref kw) = q {
                if !file_name.to_lowercase().contains(kw) && !entry_name.to_lowercase().contains(kw)
                {
                    continue;
                }
            }
            out.push(ChannelFileRecord {
                id,
                entry_id,
                source: source.to_string(),
                entry_name,
                file_name,
                file_url,
                file_size,
                pushed,
                pushed_at: ts.unwrap_or_default(),
            });
            if out.len() as i64 >= limit {
                break;
            }
        }
        Ok(out)
    }

    pub async fn get_source_stats(&self) -> Result<SourceStats> {
        let rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT entry_id, COUNT(*) FROM channel_files WHERE pushed = 1 GROUP BY entry_id",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut stats = SourceStats::default();
        for (entry_id, cnt) in rows {
            match entry_id {
                -1 => stats.goindex += cnt,
                -2 => stats.netflix += cnt,
                -3 => stats.amazon += cnt,
                -4 => stats.abema += cnt,
                -5 => stats.tver += cnt,
                _ => stats.jimaku += cnt,
            }
        }
        Ok(stats)
    }
}

fn default_scheduler_interval() -> u64 {
    300
}

fn default_worker_interval() -> u64 {
    std::env::var("WORKER_INTERVAL_SECONDS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v >= 60)
        .unwrap_or(1200)
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SourceSettings {
    pub jimaku_enabled: bool,
    pub goindex_enabled: bool,
    pub goindex_base_url: String,
    pub goindex_password: String,
    #[serde(default = "default_scheduler_interval")]
    pub scheduler_interval_seconds: u64,
    #[serde(default = "default_worker_interval")]
    pub worker_interval_seconds: u64,
    #[serde(default = "default_true")]
    pub tver_enabled: bool,
    #[serde(default = "default_true")]
    pub auto_discovery_enabled: bool,
    /// 干跑模式：开启时仅扫描发现当季新番并做抓取体检，不写入频道推送
    #[serde(default = "default_true")]
    pub auto_discovery_dry_run: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ChannelFileRecord {
    pub id: i64,
    pub entry_id: i64,
    pub source: String,
    pub entry_name: String,
    pub file_name: String,
    pub file_url: String,
    pub file_size: Option<i64>,
    pub pushed: i64,
    pub pushed_at: String,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct SourceStats {
    pub jimaku: i64,
    pub goindex: i64,
    pub netflix: i64,
    pub amazon: i64,
    pub abema: i64,
    pub tver: i64,
}

type StreamingWatchRow = (
    i64,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<i32>,
    String,
    i64,
    String,
    Option<String>,
    Option<String>,
    Option<i64>,
    i64,
    i64,
);

#[derive(Debug, Clone, serde::Serialize)]
pub struct StreamingWatch {
    pub id: i64,
    pub platform: String,
    pub series_id: String,
    pub source_url: String,
    pub title_ja: Option<String>,
    pub title_en: Option<String>,
    pub anilist_id: Option<i32>,
    pub lang_filter: String,
    pub enabled: bool,
    pub created_at: String,
    pub last_checked_at: Option<String>,
    pub last_error: Option<String>,
    /// 单条追更自定义检查周期（秒）；None 表示跟随全局 worker_interval_seconds
    pub check_interval_seconds: Option<i64>,
    /// 是否由当季新番自动发现器托管（完结后可自动归档停用）
    pub auto_managed: bool,
    /// 完结番手动录入：抓取整部集数后打包为单个 .zip 合集推送到频道
    pub bundle_zip: bool,
}

fn row_to_streaming_watch(row: StreamingWatchRow) -> StreamingWatch {
    let (
        id,
        platform,
        series_id,
        source_url,
        title_ja,
        title_en,
        anilist_id,
        lang_filter,
        enabled,
        created_at,
        last_checked_at,
        last_error,
        check_interval_seconds,
        auto_managed,
        bundle_zip,
    ) = row;
    StreamingWatch {
        id,
        platform,
        series_id,
        source_url,
        title_ja,
        title_en,
        anilist_id,
        lang_filter,
        enabled: enabled != 0,
        created_at,
        last_checked_at,
        last_error,
        check_interval_seconds,
        auto_managed: auto_managed != 0,
        bundle_zip: bundle_zip != 0,
    }
}

/// 待推送的频道文件记录
#[derive(Debug, Clone)]
pub struct ChannelFile {
    pub id: i64,
    pub entry_id: i64,
    pub entry_name: String,
    pub file_name: String,
    pub file_url: String,
    pub file_size: Option<i64>,
}

fn row_to_subscription(row: SubscriptionRow) -> Option<Subscription> {
    let (entry_id, title, keywords, ts, muted, auto_download, send_file) = row;
    DateTime::parse_from_rfc3339(&ts)
        .ok()
        .map(|dt| Subscription {
            entry_id,
            title,
            keywords: parse_keywords(keywords.as_deref()),
            created_at: dt.with_timezone(&Utc),
            muted: muted != 0,
            auto_download: auto_download.map(|v| v != 0),
            send_file: send_file != 0,
        })
}

fn parse_keywords(value: Option<&str>) -> Vec<String> {
    value
        .and_then(|raw| serde_json::from_str::<Vec<String>>(raw).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::Database;

    fn temp_db_url(tag: &str) -> (String, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("jimaku-test-{}-{}", tag, uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("sqlite://{}/test.db", dir.display());
        (url, dir)
    }

    #[tokio::test]
    async fn migrates_and_roundtrips() {
        let (url, dir) = temp_db_url("fresh");
        let db = Database::new(&url).await.unwrap();

        // 占位-确认通知流程
        let id = db
            .upsert_pending_file(1, "entry", "file.ass", "http://x/f", Some(10), false)
            .await
            .unwrap();
        assert!(!db
            .get_handled_notified_urls(1)
            .await
            .unwrap()
            .contains("http://x/f"));
        db.mark_notified(id).await.unwrap();
        assert!(db
            .get_handled_notified_urls(1)
            .await
            .unwrap()
            .contains("http://x/f"));
        // 已通知行再次 upsert 不会被重置为待通知
        db.upsert_pending_file(1, "entry", "file.ass", "http://x/f", Some(10), true)
            .await
            .unwrap();
        assert!(db
            .get_handled_notified_urls(1)
            .await
            .unwrap()
            .contains("http://x/f"));
        assert!(db
            .get_downloaded_urls(1)
            .await
            .unwrap()
            .contains("http://x/f"));
        assert!(db.list_pending_notifications().await.unwrap().is_empty());
        assert_eq!(
            db.get_notified_file_by_id(id)
                .await
                .unwrap()
                .unwrap()
                .entry_id,
            1
        );

        // 失败重试达到上限转死信：死信视为已处理终态，不再出现在待重试或未通知判断中
        let id2 = db
            .upsert_pending_file(1, "entry", "dead.ass", "http://x/d", None, false)
            .await
            .unwrap();
        assert_eq!(db.list_pending_notifications().await.unwrap().len(), 1);
        for _ in 0..5 {
            db.mark_notify_failed(id2, 5).await.unwrap();
        }
        // 死信行不再被 upsert 复活为待通知，且 get_handled_notified_urls 包含该 URL 跳过后续轮询
        db.upsert_pending_file(1, "entry", "dead.ass", "http://x/d", None, false)
            .await
            .unwrap();
        assert!(db
            .get_handled_notified_urls(1)
            .await
            .unwrap()
            .contains("http://x/d"));
        assert!(db.list_pending_notifications().await.unwrap().is_empty());
        // 订阅策略
        db.add_subscription_details(1, Some("title"), &[])
            .await
            .unwrap();
        let sub = db.get_subscription(1).await.unwrap().unwrap();
        assert!(!sub.muted && !sub.send_file && sub.auto_download.is_none());
        db.save_subscription_policy(1, true, Some(true), true)
            .await
            .unwrap();
        let sub = db.get_subscription(1).await.unwrap().unwrap();
        assert!(sub.muted && sub.send_file && sub.auto_download == Some(true));

        // 暂存搜索
        db.create_pending_search("tok12345", 99, &["NF".to_string()], &[1, 2])
            .await
            .unwrap();
        let pending = db.get_pending_search("tok12345").await.unwrap().unwrap();
        assert_eq!(pending.chat_id, 99);
        assert_eq!(pending.entry_ids, vec![1, 2]);
        db.delete_pending_search("tok12345").await.unwrap();
        assert!(db.get_pending_search("tok12345").await.unwrap().is_none());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn channel_push_state_machine() {
        let (url, dir) = temp_db_url("channel");
        let db = Database::new(&url).await.unwrap();

        // 基线时间只写一次
        let t1 = db
            .ensure_channel_enabled_at(chrono::Utc::now())
            .await
            .unwrap();
        let t2 = db
            .ensure_channel_enabled_at(chrono::Utc::now() + chrono::Duration::hours(1))
            .await
            .unwrap();
        assert_eq!(t1, t2);

        // 静默标记 backlog
        db.mark_channel_silent(1, "e", "old.srt", "http://x/old", Some(1))
            .await
            .unwrap();
        assert!(db
            .get_handled_channel_urls(1)
            .await
            .unwrap()
            .contains("http://x/old"));

        // 占位 → 确认 roundtrip
        let id = db
            .upsert_channel_pending(1, "e", "new.srt", "http://x/new", None)
            .await
            .unwrap();
        assert!(!db
            .get_handled_channel_urls(1)
            .await
            .unwrap()
            .contains("http://x/new"));
        let pending = db.list_channel_pending().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].file_url, "http://x/new");
        db.mark_channel_pushed(id).await.unwrap();
        assert!(db
            .get_handled_channel_urls(1)
            .await
            .unwrap()
            .contains("http://x/new"));
        assert!(db
            .get_handled_channel_file_names(1)
            .await
            .unwrap()
            .contains("new.srt"));
        assert!(db.list_channel_pending().await.unwrap().is_empty());

        // 5 次失败转死信，死信行 upsert 不复活
        let id2 = db
            .upsert_channel_pending(1, "e", "dead.srt", "http://x/dead", None)
            .await
            .unwrap();
        for _ in 0..5 {
            db.mark_channel_failed(id2, 5).await.unwrap();
        }
        db.upsert_channel_pending(1, "e", "dead.srt", "http://x/dead", None)
            .await
            .unwrap();
        assert!(db
            .get_handled_channel_urls(1)
            .await
            .unwrap()
            .contains("http://x/dead"));
        assert!(db.list_channel_pending().await.unwrap().is_empty());

        std::fs::remove_dir_all(&dir).ok();
    }

    /// 模拟生产库的旧表结构（无 notified/attempts 列），迁移后历史行必须保持「已通知」
    #[tokio::test]
    async fn migrates_legacy_schema_without_renotify() {
        use std::str::FromStr;
        let (url, dir) = temp_db_url("legacy");

        // 用旧结构先建库并插入一条历史通知记录
        let options = sqlx::sqlite::SqliteConnectOptions::from_str(&url)
            .unwrap()
            .create_if_missing(true);
        let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
        sqlx::query(
            "CREATE TABLE notified_files (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                entry_id INTEGER NOT NULL,
                entry_name TEXT NOT NULL,
                file_name TEXT NOT NULL,
                file_url TEXT NOT NULL UNIQUE,
                file_size INTEGER,
                notified_at TEXT NOT NULL,
                downloaded INTEGER DEFAULT 0
            )",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO notified_files (entry_id, entry_name, file_name, file_url, notified_at)
             VALUES (1, 'e', 'old.ass', 'http://x/old', '2026-05-01T00:00:00+00:00')",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;

        let db = Database::new(&url).await.unwrap();
        assert!(db
            .get_handled_notified_urls(1)
            .await
            .unwrap()
            .contains("http://x/old"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn streaming_watch_check_interval_roundtrips() {
        let (url, dir) = temp_db_url("watch-interval");
        let db = Database::new(&url).await.unwrap();

        let created = db
            .upsert_streaming_watch_ex(
                "netflix",
                "83137344",
                "https://www.netflix.com/title/83137344",
                Some("テスト"),
                None,
                None,
                "ja",
                Some(600),
                false,
                false,
            )
            .await
            .unwrap();
        assert_eq!(created.check_interval_seconds, Some(600));

        // 修改为 3600 秒 + 开启合集打包
        let updated = db
            .update_streaming_watch_meta(
                created.id,
                None,
                None,
                None,
                None,
                None,
                Some(Some(3600)),
                Some(true),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updated.check_interval_seconds, Some(3600));
        assert!(updated.bundle_zip);

        // 重置为跟随全局（None）
        let reset = db
            .update_streaming_watch_meta(
                created.id,
                None,
                None,
                None,
                None,
                None,
                Some(None),
                Some(false),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reset.check_interval_seconds, None);
        assert!(!reset.bundle_zip);

        std::fs::remove_dir_all(&dir).ok();
    }
}
