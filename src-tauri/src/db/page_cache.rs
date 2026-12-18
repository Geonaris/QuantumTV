use rusqlite::{params, Connection, Result};
use serde::Serialize;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const STALE_GRACE_SECONDS: i64 = 7 * 24 * 3600;

#[derive(Clone)]
pub struct PageCacheManager {
    conn: Arc<Mutex<Connection>>,
    refreshing: Arc<Mutex<HashSet<String>>>,
    refresh_epoch: Arc<AtomicU64>,
    mutation_lock: Arc<Mutex<()>>,
    ttl_seconds: i64, // 缓存有效期（秒）
}

pub struct CacheRefreshGuard {
    refreshing: Arc<Mutex<HashSet<String>>>,
    refresh_epoch: Arc<AtomicU64>,
    mutation_lock: Arc<Mutex<()>>,
    epoch: u64,
    key: String,
}

impl Drop for CacheRefreshGuard {
    fn drop(&mut self) {
        self.refreshing.lock().unwrap().remove(&self.key);
    }
}

impl PageCacheManager {
    /// 从共享连接创建（新接口，用于生产环境共享连接）
    pub fn from_shared(conn: Arc<std::sync::Mutex<Connection>>) -> Self {
        Self {
            conn,
            refreshing: Arc::new(Mutex::new(HashSet::new())),
            refresh_epoch: Arc::new(AtomicU64::new(0)),
            mutation_lock: Arc::new(Mutex::new(())),
            ttl_seconds: 24 * 3600 * 7,
        }
    }

    /// 初始化页面缓存表
    pub fn init_table(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS page_cache (
                page_key TEXT PRIMARY KEY,
                data TEXT NOT NULL,
                cached_at INTEGER NOT NULL,
                expires_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_expires_at ON page_cache(expires_at);
            "#,
        )?;
        Ok(())
    }

    /// 获取当前时间戳（秒）
    fn current_timestamp() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    }

    /// 获取缓存的页面数据
    pub fn get(&self, page_key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let now = Self::current_timestamp();

        let mut stmt =
            conn.prepare("SELECT data FROM page_cache WHERE page_key = ? AND expires_at > ?")?;

        let result = stmt.query_row(params![page_key, now], |row| Ok(row.get::<_, String>(0)?));

        match result {
            Ok(data) => Ok(Some(data)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// 获取页面缓存，包括已经过期但尚未清理的数据。
    pub fn get_stale(&self, page_key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let stale_cutoff = Self::current_timestamp().saturating_sub(STALE_GRACE_SECONDS);
        match conn.query_row(
            "SELECT data FROM page_cache WHERE page_key = ? AND expires_at > ?",
            params![page_key, stale_cutoff],
            |row| row.get::<_, String>(0),
        ) {
            Ok(data) => Ok(Some(data)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// 尝试获得指定缓存键的后台刷新权。
    pub fn try_start_refresh(&self, page_key: &str) -> Option<CacheRefreshGuard> {
        let epoch = self.refresh_epoch.load(Ordering::SeqCst);
        let mut refreshing = self.refreshing.lock().unwrap();
        if !refreshing.insert(page_key.to_string()) {
            return None;
        }
        Some(CacheRefreshGuard {
            refreshing: Arc::clone(&self.refreshing),
            refresh_epoch: Arc::clone(&self.refresh_epoch),
            mutation_lock: Arc::clone(&self.mutation_lock),
            epoch,
            key: page_key.to_string(),
        })
    }

    /// 返回当前缓存清空代次，用于丢弃清理前启动的请求结果。
    pub fn refresh_epoch(&self) -> u64 {
        self.refresh_epoch.load(Ordering::SeqCst)
    }

    /// 仅当缓存未在请求期间被清空时写入结果。
    pub fn set_if_epoch(&self, epoch: u64, page_key: &str, data: &str) -> Result<bool> {
        let _mutation = self.mutation_lock.lock().unwrap();
        if self.refresh_epoch.load(Ordering::SeqCst) != epoch {
            return Ok(false);
        }
        self.set_unlocked(page_key, data)?;
        Ok(true)
    }

    /// 写入后台刷新结果；若用户已清空缓存，则丢弃旧刷新结果。
    pub fn set_if_refresh_current(
        &self,
        guard: &CacheRefreshGuard,
        page_key: &str,
        data: &str,
    ) -> Result<bool> {
        self.set_if_epoch(guard.epoch, page_key, data)
    }

    /// 保存页面数据到缓存
    pub fn set(&self, page_key: &str, data: &str) -> Result<()> {
        let _mutation = self.mutation_lock.lock().unwrap();
        self.set_unlocked(page_key, data)
    }

    fn set_unlocked(&self, page_key: &str, data: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = Self::current_timestamp();
        let expires_at = now + self.ttl_seconds;

        conn.execute(
            "INSERT OR REPLACE INTO page_cache (page_key, data, cached_at, expires_at) VALUES (?, ?, ?, ?)",
            params![page_key, data, now, expires_at],
        )?;

        Ok(())
    }

    /// 删除指定页面的缓存
    pub fn delete(&self, page_key: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM page_cache WHERE page_key = ?",
            params![page_key],
        )?;
        Ok(())
    }

    /// 清理所有过期的缓存
    pub fn cleanup_expired(&self) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let stale_cutoff = Self::current_timestamp().saturating_sub(STALE_GRACE_SECONDS);
        let deleted = conn.execute(
            "DELETE FROM page_cache WHERE expires_at <= ?",
            params![stale_cutoff],
        )?;
        Ok(deleted)
    }

    /// 清空所有缓存
    pub fn clear_all(&self) -> Result<()> {
        let _mutation = self.mutation_lock.lock().unwrap();
        self.refresh_epoch.fetch_add(1, Ordering::SeqCst);
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM page_cache", [])?;
        Ok(())
    }

    /// 获取缓存统计信息
    pub fn get_stats(&self) -> Result<CacheStats> {
        let conn = self.conn.lock().unwrap();
        let now = Self::current_timestamp();

        let total: i32 = conn.query_row("SELECT COUNT(*) FROM page_cache", [], |row| row.get(0))?;

        let valid: i32 = conn.query_row(
            "SELECT COUNT(*) FROM page_cache WHERE expires_at > ?",
            params![now],
            |row| row.get(0),
        )?;

        let expired = total - valid;

        Ok(CacheStats {
            total,
            valid,
            expired,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct CacheStats {
    pub total: i32,
    pub valid: i32,
    pub expired: i32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn cache() -> PageCacheManager {
        let conn = Connection::open_in_memory().expect("open cache database");
        let cache = PageCacheManager::from_shared(Arc::new(std::sync::Mutex::new(conn)));
        cache.init_table().expect("initialize page cache");
        cache
    }

    #[test]
    fn expired_values_remain_available_as_stale_data() {
        let cache = cache();
        cache.set("stale", "old").expect("write stale value");
        cache
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE page_cache SET expires_at = ? WHERE page_key = 'stale'",
                params![PageCacheManager::current_timestamp() - 1],
            )
            .expect("expire cache value");

        assert_eq!(cache.get("stale").unwrap(), None);
        assert_eq!(cache.get_stale("stale").unwrap().as_deref(), Some("old"));
    }

    #[test]
    fn stale_values_expire_after_the_grace_period_even_before_cleanup() {
        let cache = cache();
        cache.set("old", "expired").expect("write cache value");
        let now = PageCacheManager::current_timestamp();
        cache
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE page_cache SET expires_at = ? WHERE page_key = 'old'",
                params![now - 8 * 24 * 3600],
            )
            .expect("age cache value");

        assert_eq!(cache.get_stale("old").unwrap(), None);
    }

    #[test]
    fn cleanup_retains_recently_expired_values_for_stale_refresh() {
        let cache = cache();
        cache.set("stale", "old").expect("write stale value");
        let now = PageCacheManager::current_timestamp();
        cache
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE page_cache SET expires_at = ? WHERE page_key = 'stale'",
                params![now - 1],
            )
            .expect("expire cache value");

        assert_eq!(cache.cleanup_expired().unwrap(), 0);
        assert_eq!(cache.get_stale("stale").unwrap().as_deref(), Some("old"));

        cache
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE page_cache SET expires_at = ? WHERE page_key = 'stale'",
                params![now - 8 * 24 * 3600],
            )
            .expect("age cache value");
        assert_eq!(cache.cleanup_expired().unwrap(), 1);
    }

    #[test]
    fn clear_all_invalidates_in_flight_cold_fetch_writes() {
        let cache = cache();
        let epoch = cache.refresh_epoch();
        cache.clear_all().expect("clear page cache");

        assert!(!cache
            .set_if_epoch(epoch, "page", "late result")
            .expect("discard invalidated fetch"));
        assert_eq!(cache.get_stale("page").unwrap(), None);
    }

    #[test]
    fn clear_all_invalidates_in_flight_refresh_writes() {
        let cache = cache();
        cache.set("page", "stale").expect("write stale value");
        let refresh = cache.try_start_refresh("page").expect("start refresh");
        cache.clear_all().expect("clear page cache");

        assert!(!cache
            .set_if_refresh_current(&refresh, "page", "refreshed")
            .expect("discard invalidated refresh"));
        assert_eq!(cache.get_stale("page").unwrap(), None);
    }

    #[test]
    fn refresh_guard_allows_only_one_refresh_per_key() {
        let cache = cache();
        let first = cache.try_start_refresh("same");
        assert!(first.is_some());
        assert!(cache.try_start_refresh("same").is_none());
        assert!(cache.try_start_refresh("other").is_some());

        drop(first);
        assert!(cache.try_start_refresh("same").is_some());
    }
}

// Tauri 命令
#[tauri::command]
pub async fn get_page_cache(
    page_key: String,
    cache: tauri::State<'_, PageCacheManager>,
) -> Result<Option<String>, String> {
    cache.get(&page_key).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_page_cache(
    page_key: String,
    data: String,
    cache: tauri::State<'_, PageCacheManager>,
) -> Result<(), String> {
    cache.set(&page_key, &data).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_page_cache(
    page_key: String,
    cache: tauri::State<'_, PageCacheManager>,
) -> Result<(), String> {
    cache.delete(&page_key).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn cleanup_expired_page_cache(
    cache: tauri::State<'_, PageCacheManager>,
) -> Result<usize, String> {
    cache.cleanup_expired().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn clear_all_page_cache(cache: tauri::State<'_, PageCacheManager>) -> Result<(), String> {
    cache.clear_all().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_page_cache_stats(
    cache: tauri::State<'_, PageCacheManager>,
) -> Result<CacheStats, String> {
    cache.get_stats().map_err(|e| e.to_string())
}
