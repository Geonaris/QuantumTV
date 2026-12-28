use crate::db::page_cache::PageCacheManager;
use serde::{Deserialize, Serialize};
use std::collections::{hash_map::DefaultHasher, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const CALENDAR_TIMEOUT: Duration = Duration::from_secs(12);
type RequestLocks = Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>;
static REQUEST_LOCKS: OnceLock<RequestLocks> = OnceLock::new();
static CALENDAR_CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct Weekday {
    pub en: String,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct Rating {
    pub score: Option<f64>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct Images {
    pub large: Option<String>,
    pub common: Option<String>,
    pub medium: Option<String>,
    pub small: Option<String>,
    pub grid: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct Items {
    pub id: i32,
    pub name: String,
    pub name_cn: String,
    pub rating: Option<Rating>,
    pub air_date: Option<String>,
    pub images: Option<Images>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct BangumiCalendarData {
    pub weekday: Option<Weekday>,
    pub items: Option<Vec<Items>>,
}

/// 全局番剧代理配置
static BANGUMI_PROXY_URL: Mutex<String> = Mutex::new(String::new());

/// 设置番剧代理配置
pub fn set_bangumi_proxy_url(url: &str) {
    if let Ok(mut guard) = BANGUMI_PROXY_URL.lock() {
        *guard = url.to_string();
    }
}

pub(crate) fn initialize_bangumi_proxy(config: &serde_json::Value) {
    let proxy = config
        .get("UserPreferences")
        .and_then(|preferences| preferences.get("bangumi_proxy_url"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    set_bangumi_proxy_url(proxy);
}

/// 获取番剧代理配置
fn get_bangumi_proxy_url() -> String {
    if let Ok(guard) = BANGUMI_PROXY_URL.lock() {
        guard.clone()
    } else {
        String::new()
    }
}

fn normalize_image_url(url: Option<String>) -> Option<String> {
    url.map(|u| {
        u.strip_prefix("http://")
            .map(|rest| format!("https://{}", rest))
            .unwrap_or(u)
    })
}

impl Images {
    fn normalize_urls(&mut self) {
        self.large = normalize_image_url(self.large.take());
        self.common = normalize_image_url(self.common.take());
        self.medium = normalize_image_url(self.medium.take());
        self.small = normalize_image_url(self.small.take());
        self.grid = normalize_image_url(self.grid.take());
    }
}

impl Items {
    fn normalize_image(&mut self) {
        if let Some(images) = &mut self.images {
            images.normalize_urls();
        }
    }
}

impl BangumiCalendarData {
    fn normalize(&mut self) {
        if let Some(items) = &mut self.items {
            for item in items {
                item.normalize_image();
            }
        }
    }
}

fn normalize_bangumi_data(data: &mut Vec<BangumiCalendarData>) {
    for day in data {
        day.normalize();
    }
}

/// 根据代理配置获取要使用的 URL 列表
fn get_bangumi_urls() -> Vec<String> {
    bangumi_urls_for_proxy(&get_bangumi_proxy_url())
}

fn bangumi_urls_for_proxy(proxy_url: &str) -> Vec<String> {
    let primary = if proxy_url.trim().is_empty() {
        // 未设置代理，使用默认端点列表（按可靠性排序）
        "https://api.bgm.tv/calendar"
    } else {
        // 用户设置了自定义代理，优先使用，失败时回退到备选端点
        proxy_url.trim()
    };
    let mut urls = Vec::new();
    for url in [
        primary,
        "https://api.bangumi.one/calendar",
        "https://bgmapi.anibt.net/calendar",
    ] {
        if !urls.iter().any(|existing| existing == url) {
            urls.push(url.to_string());
        }
    }
    urls
}

fn calendar_cache_key(urls: &[String]) -> String {
    let mut hasher = DefaultHasher::new();
    urls.hash(&mut hasher);
    format!("bangumi:calendar:v1:{:016x}", hasher.finish())
}

fn parse_calendar_response(body: &[u8]) -> Result<Vec<BangumiCalendarData>, String> {
    let mut data: Vec<BangumiCalendarData> =
        serde_json::from_slice(body).map_err(|_| "番剧响应不是有效的周历 JSON".to_string())?;
    if data.is_empty() {
        return Err("番剧响应缺少周历数据".to_string());
    }
    for day in &mut data {
        let weekday = day.weekday.as_mut().ok_or("番剧响应缺少星期")?;
        weekday.en = match weekday.en.trim().to_ascii_lowercase().as_str() {
            "mon" | "monday" => "Mon",
            "tue" | "tuesday" => "Tue",
            "wed" | "wednesday" => "Wed",
            "thu" | "thursday" => "Thu",
            "fri" | "friday" => "Fri",
            "sat" | "saturday" => "Sat",
            "sun" | "sunday" => "Sun",
            _ => return Err("番剧响应包含无效星期".to_string()),
        }
        .to_string();
        if day.items.is_none() {
            return Err("番剧响应缺少列表".to_string());
        }
    }
    normalize_bangumi_data(&mut data);
    Ok(data)
}

fn calendar_client() -> Result<&'static reqwest::Client, String> {
    CALENDAR_CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                .timeout(REQUEST_TIMEOUT)
                .build()
                .map_err(|_| "无法初始化番剧请求客户端".to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}

async fn fetch_calendar(
    urls: &[String],
    budget: Duration,
) -> Result<Vec<BangumiCalendarData>, String> {
    tokio::time::timeout(budget, fetch_calendar_endpoints(urls))
        .await
        .map_err(|_| "番剧请求整体超时".to_string())?
}

async fn fetch_calendar_endpoints(urls: &[String]) -> Result<Vec<BangumiCalendarData>, String> {
    let client = calendar_client()?;
    let mut errors = Vec::new();
    for (index, url) in urls.iter().enumerate() {
        let result = async {
            let response = client.get(url).send().await.map_err(|error| {
                if error.is_timeout() {
                    "请求超时"
                } else {
                    "网络请求失败"
                }
                .to_string()
            })?;
            if !response.status().is_success() {
                return Err(format!("HTTP {}", response.status().as_u16()));
            }
            let body = response
                .bytes()
                .await
                .map_err(|_| "读取番剧响应失败".to_string())?;
            parse_calendar_response(&body)
        }
        .await;
        match result {
            Ok(data) => return Ok(data),
            Err(error) => errors.push(format!("端点 {}: {error}", index + 1)),
        }
    }
    Err(format!("所有番剧端点均不可用: {}", errors.join("; ")))
}

fn calendar_request_lock(key: &str) -> Result<Arc<tokio::sync::Mutex<()>>, String> {
    let mut locks = REQUEST_LOCKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map_err(|_| "番剧请求协调锁不可用".to_string())?;
    locks.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = locks.get(key).and_then(Weak::upgrade) {
        return Ok(lock);
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    locks.insert(key.to_string(), Arc::downgrade(&lock));
    Ok(lock)
}

fn read_calendar_cache(
    result: rusqlite::Result<Option<String>>,
) -> Option<Vec<BangumiCalendarData>> {
    match result {
        Ok(Some(data)) => match parse_calendar_response(data.as_bytes()) {
            Ok(calendar) => Some(calendar),
            Err(error) => {
                log::warn!("忽略损坏的番剧缓存: {error}");
                None
            }
        },
        Ok(None) => None,
        Err(error) => {
            log::warn!("读取番剧缓存失败: {error}");
            None
        }
    }
}

async fn get_calendar_cached_for_urls(
    cache: &PageCacheManager,
    urls: Vec<String>,
) -> Result<Vec<BangumiCalendarData>, String> {
    let key = calendar_cache_key(&urls);
    if let Some(data) = read_calendar_cache(cache.get(&key)) {
        return Ok(data);
    }
    if let Some(data) = read_calendar_cache(cache.get_stale(&key)) {
        if let Some(guard) = cache.try_start_refresh(&key) {
            let cache = cache.clone();
            let key = key.clone();
            tauri::async_runtime::spawn(async move {
                let result = async {
                    let lock = calendar_request_lock(&key)?;
                    let _request = lock.lock().await;
                    let data = fetch_calendar(&urls, CALENDAR_TIMEOUT).await?;
                    let serialized = serde_json::to_string(&data).map_err(|e| e.to_string())?;
                    cache
                        .set_if_refresh_current(&guard, &key, &serialized)
                        .map_err(|e| e.to_string())?;
                    Ok::<_, String>(())
                }
                .await;
                if let Err(error) = result {
                    log::warn!("后台刷新番剧周历失败: {error}");
                }
            });
        }
        return Ok(data);
    }
    let epoch = cache.refresh_epoch();
    let lock = calendar_request_lock(&key)?;
    let _request = lock.lock().await;
    if let Some(data) = read_calendar_cache(cache.get(&key)) {
        return Ok(data);
    }
    let data = fetch_calendar(&urls, CALENDAR_TIMEOUT).await?;
    let serialized = serde_json::to_string(&data).map_err(|e| e.to_string())?;
    if let Err(error) = cache.set_if_epoch(epoch, &key, &serialized) {
        log::warn!("保存番剧周历缓存失败: {error}");
    }
    Ok(data)
}

pub(crate) async fn get_bangumi_calendar_cached(
    cache: &PageCacheManager,
) -> Result<Vec<BangumiCalendarData>, String> {
    get_calendar_cached_for_urls(cache, get_bangumi_urls()).await
}

#[tauri::command]
pub async fn get_bangumi_calendar_data(
    cache: tauri::State<'_, PageCacheManager>,
) -> Result<Vec<BangumiCalendarData>, String> {
    get_bangumi_calendar_cached(&cache).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_bangumi_data() {
        let mut data = vec![BangumiCalendarData {
            weekday: Some(Weekday {
                en: "Monday".to_string(),
            }),
            items: Some(vec![Items {
                id: 123,
                name: "Test".to_string(),
                name_cn: "测试".to_string(),
                air_date: Some("2024-01-01".to_string()),
                images: Some(Images {
                    large: Some("http://example.com/large.jpg".to_string()),
                    common: None,
                    medium: None,
                    small: None,
                    grid: None,
                }),
                rating: Some(Rating { score: Some(8.5) }),
            }]),
        }];

        normalize_bangumi_data(&mut data);

        let items = data[0].items.as_ref().unwrap();
        let image_url = &items[0].images.as_ref().unwrap().large;
        assert!(image_url.as_ref().unwrap().starts_with("https://"));
    }

    #[test]
    fn test_normalize_image_url() {
        assert_eq!(
            normalize_image_url(Some("http://example.com/image.jpg".to_string())),
            Some("https://example.com/image.jpg".to_string())
        );

        assert_eq!(
            normalize_image_url(Some("https://example.com/image.jpg".to_string())),
            Some("https://example.com/image.jpg".to_string())
        );

        assert_eq!(normalize_image_url(None), None);
    }

    const CALENDAR: &str = r#"[{"weekday":{"en":"Monday"},"items":[{"id":123,"name":"Anime","name_cn":"番剧","images":{"large":"http://example.com/poster.jpg"}}]}]"#;

    fn page_cache() -> (
        crate::db::page_cache::PageCacheManager,
        std::sync::Arc<std::sync::Mutex<rusqlite::Connection>>,
    ) {
        let conn = std::sync::Arc::new(std::sync::Mutex::new(
            rusqlite::Connection::open_in_memory().unwrap(),
        ));
        let cache = crate::db::page_cache::PageCacheManager::from_shared(conn.clone());
        cache.init_table().unwrap();
        (cache, conn)
    }

    async fn server(
        body: &'static str,
        status: u16,
        delay: std::time::Duration,
    ) -> (
        String,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/calendar", listener.local_addr().unwrap());
        let requests = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = requests.clone();
        let task = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let count = count.clone();
                tokio::spawn(async move {
                    let mut request = [0; 4096];
                    let _ = socket.read(&mut request).await;
                    count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    tokio::time::sleep(delay).await;
                    let response = format!("HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        (url, requests, task)
    }

    async fn wait_for_requests(count: &std::sync::atomic::AtomicUsize, minimum: usize) {
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while count.load(std::sync::atomic::Ordering::SeqCst) < minimum {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("request started");
    }

    fn expire(cache_key: &str, conn: &std::sync::Mutex<rusqlite::Connection>) {
        conn.lock()
            .unwrap()
            .execute(
                "UPDATE page_cache SET expires_at = unixepoch() - 1 WHERE page_key = ?",
                [cache_key],
            )
            .unwrap();
    }

    #[test]
    fn calendar_parser_rejects_error_payloads_and_normalizes_weekdays() {
        for invalid in [
            "not-json",
            "{}",
            "[]",
            r#"[{"weekday":{"en":"Monday"}}]"#,
            r#"[{"weekday":{"en":"Unknown"},"items":[]}]"#,
        ] {
            assert!(
                parse_calendar_response(invalid.as_bytes()).is_err(),
                "accepted {invalid}"
            );
        }
        let data = parse_calendar_response(CALENDAR.as_bytes()).unwrap();
        assert_eq!(data[0].weekday.as_ref().unwrap().en, "Mon");
        assert_eq!(
            data[0].items.as_ref().unwrap()[0]
                .images
                .as_ref()
                .unwrap()
                .large
                .as_deref(),
            Some("https://example.com/poster.jpg")
        );
        assert!(parse_calendar_response(br#"[{"weekday":{"en":"Tue"},"items":[]}]"#).is_ok());
    }

    #[test]
    fn endpoint_configuration_is_deduplicated_and_isolates_cache_keys() {
        let first = bangumi_urls_for_proxy("https://api.bangumi.one/calendar");
        assert_eq!(first.len(), 2);
        assert_ne!(
            calendar_cache_key(&first),
            calendar_cache_key(&bangumi_urls_for_proxy(""))
        );
        assert!(!calendar_cache_key(&first).contains("https://"));
    }

    #[tokio::test]
    async fn cached_calendar_returns_without_network() {
        let (cache, _) = page_cache();
        let urls = vec!["http://127.0.0.1:1/unreachable".to_string()];
        cache.set(&calendar_cache_key(&urls), CALENDAR).unwrap();
        let data = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            get_calendar_cached_for_urls(&cache, urls),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(data[0].items.as_ref().unwrap()[0].id, 123);
    }

    #[tokio::test]
    async fn invalid_endpoint_falls_back_and_errors_hide_custom_urls() {
        let (bad, _, bad_server) = server("{}", 200, std::time::Duration::ZERO).await;
        let (good, count, good_server) = server(CALENDAR, 200, std::time::Duration::ZERO).await;
        let data = fetch_calendar(&[bad.clone(), good], std::time::Duration::from_secs(1))
            .await
            .unwrap();
        assert_eq!(data[0].items.as_ref().unwrap()[0].id, 123);
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
        let error = fetch_calendar(&[bad.clone()], std::time::Duration::from_secs(1))
            .await
            .unwrap_err();
        assert!(!error.contains(&bad));
        bad_server.abort();
        good_server.abort();
    }

    #[tokio::test]
    async fn calendar_fetch_obeys_total_budget() {
        let (url, _, task) = server(CALENDAR, 200, std::time::Duration::from_secs(10)).await;
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            fetch_calendar(&[url], std::time::Duration::from_millis(30)),
        )
        .await
        .expect("total timeout bounded");
        assert!(result.unwrap_err().contains("超时"));
        task.abort();
    }

    #[tokio::test]
    async fn endpoint_timeout_falls_back_to_next_endpoint() {
        let (slow, _, slow_server) =
            server(CALENDAR, 200, std::time::Duration::from_secs(10)).await;
        let (good, count, good_server) = server(CALENDAR, 200, std::time::Duration::ZERO).await;
        let data = fetch_calendar(&[slow, good], std::time::Duration::from_secs(7))
            .await
            .unwrap();
        assert_eq!(data[0].items.as_ref().unwrap()[0].id, 123);
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
        slow_server.abort();
        good_server.abort();
    }

    #[tokio::test]
    async fn old_configuration_cannot_populate_new_configuration_cache() {
        let (cache, _) = page_cache();
        let (old_url, count, old_server) =
            server(CALENDAR, 200, std::time::Duration::from_millis(100)).await;
        let old_urls = vec![old_url];
        let old_key = calendar_cache_key(&old_urls);
        let new_urls = vec!["http://127.0.0.1:1/new-config".to_string()];
        let new_key = calendar_cache_key(&new_urls);
        let worker_cache = cache.clone();
        let pending =
            tokio::spawn(
                async move { get_calendar_cached_for_urls(&worker_cache, old_urls).await },
            );
        wait_for_requests(&count, 1).await;
        assert!(get_calendar_cached_for_urls(&cache, new_urls)
            .await
            .is_err());
        assert!(pending.await.unwrap().is_ok());
        assert!(cache.get(&old_key).unwrap().is_some());
        assert!(cache.get_stale(&new_key).unwrap().is_none());
        old_server.abort();
    }

    #[tokio::test]
    async fn clearing_calendar_cache_discards_in_flight_refresh() {
        let (cache, conn) = page_cache();
        let (url, count, task) = server(CALENDAR, 200, std::time::Duration::from_millis(100)).await;
        let urls = vec![url];
        let key = calendar_cache_key(&urls);
        cache.set(&key, CALENDAR).unwrap();
        expire(&key, &conn);
        assert!(get_calendar_cached_for_urls(&cache, urls).await.is_ok());
        wait_for_requests(&count, 1).await;
        cache.clear_all().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let Some(guard) = cache.try_start_refresh(&key) {
                    drop(guard);
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(cache.get_stale(&key).unwrap().is_none());
        task.abort();
    }

    #[tokio::test]
    async fn concurrent_cold_calendar_requests_share_one_fetch() {
        let (cache, _) = page_cache();
        let (url, count, task) = server(CALENDAR, 200, std::time::Duration::from_millis(50)).await;
        let urls = vec![url];
        let (first, second) = tokio::join!(
            get_calendar_cached_for_urls(&cache, urls.clone()),
            get_calendar_cached_for_urls(&cache, urls)
        );
        assert!(first.is_ok() && second.is_ok());
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
        task.abort();
    }

    #[tokio::test]
    async fn stale_calendar_returns_immediately_and_refreshes_once() {
        let (cache, conn) = page_cache();
        let (url, count, task) = server(CALENDAR, 200, std::time::Duration::from_millis(100)).await;
        let urls = vec![url];
        let key = calendar_cache_key(&urls);
        cache.set(&key, CALENDAR).unwrap();
        expire(&key, &conn);
        for _ in 0..3 {
            let old = tokio::time::timeout(
                std::time::Duration::from_millis(50),
                get_calendar_cached_for_urls(&cache, urls.clone()),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(old[0].items.as_ref().unwrap()[0].id, 123);
        }
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while cache.get(&key).unwrap().is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
        task.abort();
    }

    #[tokio::test]
    async fn failed_refresh_preserves_stale_calendar() {
        let (cache, conn) = page_cache();
        let (url, count, task) = server("{}", 500, std::time::Duration::from_millis(30)).await;
        let urls = vec![url];
        let key = calendar_cache_key(&urls);
        cache.set(&key, CALENDAR).unwrap();
        expire(&key, &conn);
        assert!(get_calendar_cached_for_urls(&cache, urls).await.is_ok());
        wait_for_requests(&count, 1).await;
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let Some(guard) = cache.try_start_refresh(&key) {
                    drop(guard);
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(cache.get(&key).unwrap().is_none());
        assert_eq!(cache.get_stale(&key).unwrap().as_deref(), Some(CALENDAR));
        task.abort();
    }

    #[tokio::test]
    async fn clearing_calendar_cache_discards_in_flight_cold_result() {
        let (cache, _) = page_cache();
        let (url, count, task) = server(CALENDAR, 200, std::time::Duration::from_millis(100)).await;
        let urls = vec![url];
        let key = calendar_cache_key(&urls);
        let worker_cache = cache.clone();
        let pending =
            tokio::spawn(async move { get_calendar_cached_for_urls(&worker_cache, urls).await });
        wait_for_requests(&count, 1).await;
        cache.clear_all().unwrap();
        assert!(pending.await.unwrap().is_ok());
        assert!(cache.get_stale(&key).unwrap().is_none());
        task.abort();
    }

    #[test]
    fn saved_proxy_is_restored_before_calendar_requests() {
        initialize_bangumi_proxy(&serde_json::json!({
            "UserPreferences": { "bangumi_proxy_url": "https://saved.example/calendar" }
        }));
        assert_eq!(get_bangumi_urls()[0], "https://saved.example/calendar");
        initialize_bangumi_proxy(&serde_json::json!({}));
        assert_eq!(get_bangumi_urls()[0], "https://api.bgm.tv/calendar");
    }

    #[test]
    fn test_get_bangumi_urls_with_proxy() {
        let urls = bangumi_urls_for_proxy("https://custom.bangumi.com/calendar");
        assert_eq!(urls.len(), 3);
        assert_eq!(urls[0], "https://custom.bangumi.com/calendar");
        assert_eq!(urls[1], "https://api.bangumi.one/calendar");
        assert_eq!(urls[2], "https://bgmapi.anibt.net/calendar");
    }

    #[test]
    fn test_get_bangumi_urls_without_proxy() {
        let urls = bangumi_urls_for_proxy("");
        assert_eq!(urls.len(), 3);
        assert_eq!(urls[0], "https://api.bgm.tv/calendar");
        assert_eq!(urls[1], "https://api.bangumi.one/calendar");
        assert_eq!(urls[2], "https://bgmapi.anibt.net/calendar");
    }
}
