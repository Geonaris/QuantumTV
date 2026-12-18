use crate::commands::bangumi::{get_bangumi_calendar_data, BangumiCalendarData, Items};
use crate::commands::config::get_user_preferences;
use crate::commands::douban_client::{
    get_douban_categories, DoubanCategoriesParams, DoubanItem, DoubanResult, Kind,
};
use crate::db::db_client::Db;
use crate::db::page_cache::PageCacheManager;
use crate::storage::StorageManager;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomePageData {
    pub hot_movies: Vec<DoubanItem>,
    pub hot_tv_shows: Vec<DoubanItem>,
    pub hot_variety_shows: Vec<DoubanItem>,
    pub today_bangumi: Vec<Items>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeBootstrapResponse {
    pub resolved_weekday: String,
    pub home_data: HomePageData,
    pub has_seen_announcement: String,
    pub should_show_announcement: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortDramaItem {
    pub id: String,
    pub title: String,
    pub cover: String,
    pub heat: String,
    pub score: String,
}

const SHORT_DRAMA_RANK_URL: &str = "https://hongguoduanju.com/rank/hot-drama";
const SHORT_DRAMA_MAX_ITEMS: usize = 20;

fn short_drama_cache_key() -> String {
    "short-drama:hongguo-hot:v3".to_string()
}

#[derive(Debug, Serialize)]
pub struct FavoriteCard {
    pub id: String,
    pub source: String,
    pub title: String,
    pub year: String,
    pub poster: String,
    pub episodes: i32,
    pub source_name: String,
    #[serde(rename = "currentEpisode")]
    pub current_episode: Option<i32>,
    pub search_title: String,
}

#[derive(Debug, Serialize)]
pub struct ContinueWatchingItem {
    pub key: String,
    pub source: String,
    pub id: String,
    pub title: String,
    pub source_name: String,
    pub year: String,
    pub poster: String,
    pub progress: f64,
    pub episodes: i32,
    #[serde(rename = "currentEpisode")]
    pub current_episode: i32,
    pub query: String,
    #[serde(rename = "type")]
    pub video_type: String,
}

#[derive(Debug, Clone)]
struct FavoriteRecord {
    key: String,
    title: String,
    source_name: String,
    year: String,
    cover: String,
    total_episodes: i32,
    save_time: i32,
    search_title: String,
}

#[derive(Debug, Clone)]
struct PlayRecordMeta {
    key: String,
    episode_index: i32,
}

#[derive(Debug, Clone)]
struct ContinueWatchingRecord {
    key: String,
    title: String,
    source_name: String,
    year: String,
    cover: String,
    episode_index: i32,
    total_episodes: i32,
    play_time: i32,
    total_time: i32,
    save_time: i32,
    search_title: String,
}

fn split_storage_key(key: &str) -> (String, String) {
    if let Some((source, id)) = key.split_once('+') {
        (source.to_string(), id.to_string())
    } else {
        (key.to_string(), String::new())
    }
}

fn build_favorite_cards(
    mut favorites: Vec<FavoriteRecord>,
    play_records: Vec<PlayRecordMeta>,
) -> Vec<FavoriteCard> {
    favorites.sort_by(|a, b| b.save_time.cmp(&a.save_time));

    let mut play_map = std::collections::HashMap::new();
    for record in play_records {
        play_map.insert(record.key, record.episode_index);
    }

    favorites
        .into_iter()
        .map(|fav| {
            let (source, id) = split_storage_key(&fav.key);
            FavoriteCard {
                id,
                source,
                title: fav.title,
                year: fav.year,
                poster: fav.cover,
                episodes: fav.total_episodes,
                source_name: fav.source_name,
                current_episode: play_map.get(&fav.key).copied(),
                search_title: fav.search_title,
            }
        })
        .collect()
}

fn sort_continue_watching(mut records: Vec<ContinueWatchingRecord>) -> Vec<ContinueWatchingRecord> {
    records.sort_by(|a, b| b.save_time.cmp(&a.save_time));
    records
}

fn to_continue_watching_item(record: ContinueWatchingRecord) -> ContinueWatchingItem {
    let (source, id) = split_storage_key(&record.key);
    let progress = if record.total_time > 0 {
        (record.play_time as f64 / record.total_time as f64 * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };

    ContinueWatchingItem {
        key: record.key,
        source,
        id,
        title: record.title,
        source_name: record.source_name,
        year: record.year,
        poster: record.cover,
        progress,
        episodes: record.total_episodes,
        current_episode: record.episode_index,
        query: record.search_title,
        video_type: if record.total_episodes > 1 {
            "tv".to_string()
        } else {
            String::new()
        },
    }
}

fn select_bangumi_for_weekday(calendar: &[BangumiCalendarData], weekday_en: &str) -> Vec<Items> {
    calendar
        .iter()
        .find(|item| {
            item.weekday
                .as_ref()
                .map(|w| w.en.as_str() == weekday_en)
                .unwrap_or(false)
        })
        .and_then(|item| item.items.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|item| item.id != 0)
        .collect()
}

fn current_weekday_en() -> &'static str {
    const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 86_400;
    let index = ((now + 4) % 7) as usize;
    WEEKDAYS[index]
}

fn resolve_weekday_input(selected: Option<&str>, fallback: &str) -> String {
    selected
        .and_then(|value| {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        })
        .unwrap_or(fallback)
        .to_string()
}

fn extract_list_or_empty(result: DoubanResult) -> Vec<DoubanItem> {
    if result.code == 200 {
        result.list
    } else {
        Vec::new()
    }
}

fn should_show_announcement(announcement: Option<&str>, has_seen_announcement: &str) -> bool {
    let announcement = announcement.unwrap_or("").trim();
    if announcement.is_empty() {
        return false;
    }
    has_seen_announcement.trim() != announcement
}

fn home_cache_key(weekday: &str) -> String {
    format!("home:{}", weekday)
}

async fn fetch_home_data_for_weekday(weekday: &str) -> Result<HomePageData, String> {
    let movie_params = DoubanCategoriesParams::new(Kind::Movie, "热门", "全部", None, None);
    let tv_params = DoubanCategoriesParams::new(Kind::Tv, "tv", "tv", None, None);
    let show_params = DoubanCategoriesParams::new(Kind::Tv, "show", "show", None, None);

    let (movie_res, tv_res, show_res, bangumi) = tokio::try_join!(
        get_douban_categories(movie_params),
        get_douban_categories(tv_params),
        get_douban_categories(show_params),
        get_bangumi_calendar_data(),
    )?;

    let today_bangumi = select_bangumi_for_weekday(&bangumi, weekday);

    Ok(HomePageData {
        hot_movies: extract_list_or_empty(movie_res),
        hot_tv_shows: extract_list_or_empty(tv_res),
        hot_variety_shows: extract_list_or_empty(show_res),
        today_bangumi,
    })
}

fn parse_short_drama_rank_list(html: &str) -> Result<Vec<ShortDramaItem>, String> {
    let document = scraper::Html::parse_document(html);
    let selector = scraper::Selector::parse("script[data-script-src='modern-inline']")
        .map_err(|error| error.to_string())?;

    for script in document.select(&selector) {
        let Some((_, json)) = script
            .text()
            .next()
            .unwrap_or_default()
            .split_once("_ROUTER_DATA =")
        else {
            continue;
        };
        let mut deserializer = serde_json::Deserializer::from_str(json.trim());
        let data = Value::deserialize(&mut deserializer).map_err(|error| error.to_string())?;
        let rank_list = data
            .get("loaderData")
            .and_then(|loader| loader.get("rank_hot-drama/page"))
            .and_then(|page| page.get("content"))
            .and_then(|content| content.get("rankList"))
            .and_then(Value::as_array)
            .ok_or_else(|| "Hongguo ranking data missing".to_string())?;

        return Ok(rank_list
            .iter()
            .filter_map(|item| {
                let id = item.get("id")?.as_str()?.to_string();
                let title = item.get("title")?.as_str()?.to_string();
                let cover = item.get("cover")?.as_str()?.to_string();
                if id.is_empty()
                    || !id.chars().all(|character| character.is_ascii_digit())
                    || title.trim().is_empty()
                    || !cover.starts_with("https://")
                {
                    return None;
                }
                Some(ShortDramaItem {
                    id,
                    title,
                    cover,
                    heat: item
                        .get("heatText")
                        .or_else(|| item.get("primaryMetricText"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    score: item
                        .get("scoreText")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                })
            })
            .take(SHORT_DRAMA_MAX_ITEMS)
            .collect());
    }

    Err("Hongguo ranking payload missing".to_string())
}

async fn get_short_drama_data_cached(
    cache: &PageCacheManager,
) -> Result<Vec<ShortDramaItem>, String> {
    let cache_key = short_drama_cache_key();
    if let Ok(Some(cached)) = cache.get(&cache_key) {
        if let Ok(items) = serde_json::from_str::<Vec<ShortDramaItem>>(&cached) {
            if !items.is_empty() {
                return Ok(items.into_iter().take(SHORT_DRAMA_MAX_ITEMS).collect());
            }
        }
        let _ = cache.delete(&cache_key);
    }
    if let Ok(Some(stale)) = cache.get_stale(&cache_key) {
        if let Ok(items) = serde_json::from_str::<Vec<ShortDramaItem>>(&stale) {
            if !items.is_empty() {
                if let Some(guard) = cache.try_start_refresh(&cache_key) {
                    let cache = cache.clone();
                    let key = cache_key.clone();
                    tauri::async_runtime::spawn(async move {
                        let guard = guard;
                        match fetch_short_drama_rank().await {
                            Ok(items) => match serde_json::to_string(&items) {
                                Ok(serialized) => {
                                    if let Err(error) =
                                        cache.set_if_refresh_current(&guard, &key, &serialized)
                                    {
                                        log::warn!("保存后台短剧榜缓存失败: {error}");
                                    }
                                }
                                Err(error) => log::warn!("序列化后台短剧榜失败: {error}"),
                            },
                            Err(error) => log::warn!("后台刷新短剧榜失败: {error}"),
                        }
                    });
                }
                return Ok(items.into_iter().take(SHORT_DRAMA_MAX_ITEMS).collect());
            }
        }
    }

    let epoch = cache.refresh_epoch();
    let items = fetch_short_drama_rank().await?;
    if let Ok(serialized) = serde_json::to_string(&items) {
        let _ = cache.set_if_epoch(epoch, &cache_key, &serialized);
    }
    Ok(items)
}

async fn fetch_short_drama_rank() -> Result<Vec<ShortDramaItem>, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|error| error.to_string())?;
    let html = client
        .get(SHORT_DRAMA_RANK_URL)
        .header(reqwest::header::USER_AGENT, "Mozilla/5.0")
        .header(reqwest::header::REFERER, SHORT_DRAMA_RANK_URL)
        .send()
        .await
        .map_err(|error| error.to_string())?
        .error_for_status()
        .map_err(|error| error.to_string())?
        .text()
        .await
        .map_err(|error| error.to_string())?;
    let items = parse_short_drama_rank_list(&html)?;
    if items.is_empty() {
        return Err("Hongguo ranking returned no valid items".to_string());
    }
    Ok(items)
}

#[tauri::command]
pub async fn get_short_drama_recommendations(
    cache: State<'_, PageCacheManager>,
    limit: usize,
) -> Result<Vec<ShortDramaItem>, String> {
    Ok(get_short_drama_data_cached(&cache)
        .await?
        .into_iter()
        .take(limit.min(SHORT_DRAMA_MAX_ITEMS))
        .collect())
}

async fn get_home_data_cached(
    weekday: Option<String>,
    cache: &PageCacheManager,
) -> Result<HomePageData, String> {
    let resolved_weekday = resolve_weekday_input(weekday.as_deref(), current_weekday_en());
    let cache_key = home_cache_key(&resolved_weekday);

    if let Ok(Some(cached)) = cache.get(&cache_key) {
        if let Ok(mut parsed) = serde_json::from_str::<HomePageData>(&cached) {
            // 缓存命中：若 bangumi 为空（通常是上次拉取时 bgm.tv API 临时失败导致），
            // 单独再尝试一次，避免空数据被锁在缓存里 24 小时
            if parsed.today_bangumi.is_empty() {
                if let Ok(bangumi) = get_bangumi_calendar_data().await {
                    let fresh = select_bangumi_for_weekday(&bangumi, &resolved_weekday);
                    if !fresh.is_empty() {
                        parsed.today_bangumi = fresh;
                        if let Ok(serialized) = serde_json::to_string(&parsed) {
                            let _ = cache.set(&cache_key, &serialized);
                        }
                    }
                }
            }
            return Ok(parsed);
        }
    }

    if let Ok(Some(stale)) = cache.get_stale(&cache_key) {
        if let Ok(parsed) = serde_json::from_str::<HomePageData>(&stale) {
            if let Some(guard) = cache.try_start_refresh(&cache_key) {
                let cache = cache.clone();
                let key = cache_key.clone();
                let weekday = resolved_weekday.clone();
                tauri::async_runtime::spawn(async move {
                    let guard = guard;
                    match fetch_home_data_for_weekday(&weekday).await {
                        Ok(data) => match serde_json::to_string(&data) {
                            Ok(serialized) => {
                                if let Err(error) =
                                    cache.set_if_refresh_current(&guard, &key, &serialized)
                                {
                                    log::warn!("保存后台首页缓存失败: {error}");
                                }
                            }
                            Err(error) => log::warn!("序列化后台首页数据失败: {error}"),
                        },
                        Err(error) => log::warn!("后台刷新首页缓存失败: {error}"),
                    }
                });
            }
            return Ok(parsed);
        }
    }

    let epoch = cache.refresh_epoch();
    let data = fetch_home_data_for_weekday(&resolved_weekday).await?;
    if let Ok(serialized) = serde_json::to_string(&data) {
        let _ = cache.set_if_epoch(epoch, &cache_key, &serialized);
    }

    Ok(data)
}

#[tauri::command]
pub async fn get_home_data(
    weekday: Option<String>,
    cache: State<'_, PageCacheManager>,
) -> Result<HomePageData, String> {
    get_home_data_cached(weekday, &cache).await
}

#[tauri::command]
pub async fn get_home_bootstrap(
    weekday: Option<String>,
    announcement: Option<String>,
    cache: State<'_, PageCacheManager>,
    storage: State<'_, StorageManager>,
) -> Result<HomeBootstrapResponse, String> {
    let resolved_weekday = resolve_weekday_input(weekday.as_deref(), current_weekday_en());
    let home_data = get_home_data_cached(Some(resolved_weekday.clone()), &cache).await?;
    let user_prefs = get_user_preferences(storage).await?;
    let has_seen_announcement = user_prefs.has_seen_announcement;

    Ok(HomeBootstrapResponse {
        resolved_weekday,
        home_data,
        should_show_announcement: should_show_announcement(
            announcement.as_deref(),
            &has_seen_announcement,
        ),
        has_seen_announcement,
    })
}

#[tauri::command]
pub fn get_favorite_cards(db: State<'_, Db>) -> Result<Vec<FavoriteCard>, String> {
    let favorites = db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT key, title, source_name, year, cover, total_episodes, save_time, search_title FROM favorites",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(FavoriteRecord {
                key: row.get(0)?,
                title: row.get(1)?,
                source_name: row.get(2)?,
                year: row.get(3)?,
                cover: row.get(4)?,
                total_episodes: row.get(5)?,
                save_time: row.get(6)?,
                search_title: row.get(7)?,
            })
        })?;
        rows.collect::<Result<Vec<FavoriteRecord>, _>>()
    })?;

    let play_records = db.with_conn(|conn| {
        let mut stmt = conn.prepare("SELECT key, episode_index FROM play_records")?;
        let rows = stmt.query_map([], |row| {
            Ok(PlayRecordMeta {
                key: row.get(0)?,
                episode_index: row.get(1)?,
            })
        })?;
        rows.collect::<Result<Vec<PlayRecordMeta>, _>>()
    })?;

    Ok(build_favorite_cards(favorites, play_records))
}

#[tauri::command]
pub fn get_continue_watching(db: State<'_, Db>) -> Result<Vec<ContinueWatchingItem>, String> {
    let records = db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT key, title, source_name, year, cover, episode_index, total_episodes, play_time, total_time, save_time, search_title FROM play_records",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ContinueWatchingRecord {
                key: row.get(0)?,
                title: row.get(1)?,
                source_name: row.get(2)?,
                year: row.get(3)?,
                cover: row.get(4)?,
                episode_index: row.get(5)?,
                total_episodes: row.get(6)?,
                play_time: row.get(7)?,
                total_time: row.get(8)?,
                save_time: row.get(9)?,
                search_title: row.get(10)?,
            })
        })?;
        rows.collect::<Result<Vec<ContinueWatchingRecord>, _>>()
    })?;

    Ok(sort_continue_watching(records)
        .into_iter()
        .map(to_continue_watching_item)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::bangumi::Weekday;
    use crate::db::page_cache::PageCacheManager;
    use rusqlite::Connection;
    use std::sync::{Arc, Mutex};

    fn setup_page_cache() -> PageCacheManager {
        let conn = Connection::open_in_memory().expect("open cache db");
        let shared_conn = Arc::new(Mutex::new(conn));
        let cache = PageCacheManager::from_shared(shared_conn);
        cache.init_table().expect("init cache table");
        cache
    }

    #[test]
    fn short_drama_cache_key_is_stable() {
        assert_eq!(short_drama_cache_key(), "short-drama:hongguo-hot:v3");
    }

    #[test]
    fn parse_short_drama_rank_list_returns_at_most_twenty_items() {
        let rank_list: Vec<_> = (1..=25)
            .map(|rank| {
                serde_json::json!({
                    "id": rank.to_string(),
                    "title": format!("Drama {rank}"),
                    "cover": format!("https://img.example/{rank}.webp"),
                    "heatText": "100万热度",
                    "scoreText": "9.4分"
                })
            })
            .collect();
        let payload = serde_json::json!({
            "loaderData": {
                "rank_hot-drama/page": {
                    "content": { "isSuccess": true, "rankList": rank_list }
                }
            }
        });
        let html =
            format!("<script data-script-src=\"modern-inline\">_ROUTER_DATA = {payload}</script>");

        let items = parse_short_drama_rank_list(&html).expect("parse rank list");

        assert_eq!(items.len(), 20);
        assert_eq!(items[0].id, "1");
        assert_eq!(items[0].title, "Drama 1");
        assert_eq!(items[0].heat, "100万热度");
    }

    #[test]
    fn parse_short_drama_rank_list_rejects_missing_payload() {
        assert!(parse_short_drama_rank_list("<html></html>").is_err());
    }

    #[test]
    fn build_favorite_cards_sorts_and_maps_episode() {
        let favorites = vec![
            FavoriteRecord {
                key: "s1+id1".to_string(),
                title: "A".to_string(),
                source_name: "S1".to_string(),
                year: "2024".to_string(),
                cover: "c1".to_string(),
                total_episodes: 10,
                save_time: 100,
                search_title: "A".to_string(),
            },
            FavoriteRecord {
                key: "s2+id2".to_string(),
                title: "B".to_string(),
                source_name: "S2".to_string(),
                year: "2023".to_string(),
                cover: "c2".to_string(),
                total_episodes: 1,
                save_time: 200,
                search_title: "B".to_string(),
            },
        ];
        let play_records = vec![PlayRecordMeta {
            key: "s1+id1".to_string(),
            episode_index: 3,
        }];

        let cards = build_favorite_cards(favorites, play_records);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].source, "s2");
        assert_eq!(cards[0].id, "id2");
        assert_eq!(cards[1].current_episode, Some(3));
    }

    #[test]
    fn sort_continue_watching_orders_desc() {
        let records = vec![
            ContinueWatchingRecord {
                key: "k1".to_string(),
                title: "A".to_string(),
                source_name: "S".to_string(),
                year: "2020".to_string(),
                cover: "c1".to_string(),
                episode_index: 1,
                total_episodes: 10,
                play_time: 10,
                total_time: 100,
                save_time: 1,
                search_title: "A".to_string(),
            },
            ContinueWatchingRecord {
                key: "k2".to_string(),
                title: "B".to_string(),
                source_name: "S".to_string(),
                year: "2021".to_string(),
                cover: "c2".to_string(),
                episode_index: 2,
                total_episodes: 2,
                play_time: 20,
                total_time: 100,
                save_time: 5,
                search_title: "B".to_string(),
            },
        ];

        let sorted = sort_continue_watching(records);
        assert_eq!(sorted[0].key, "k2");
        assert_eq!(sorted[1].key, "k1");
    }

    #[test]
    fn to_continue_watching_item_maps_display_fields() {
        let record = ContinueWatchingRecord {
            key: "src+abc".to_string(),
            title: "Demo".to_string(),
            source_name: "Source".to_string(),
            year: "2024".to_string(),
            cover: "poster.png".to_string(),
            episode_index: 3,
            total_episodes: 12,
            play_time: 50,
            total_time: 100,
            save_time: 9,
            search_title: "demo".to_string(),
        };

        let item = to_continue_watching_item(record);
        assert_eq!(item.source, "src");
        assert_eq!(item.id, "abc");
        assert_eq!(item.poster, "poster.png");
        assert_eq!(item.episodes, 12);
        assert_eq!(item.current_episode, 3);
        assert_eq!(item.query, "demo");
        assert_eq!(item.video_type, "tv");
        assert!((item.progress - 50.0).abs() < f64::EPSILON);
    }

    #[test]
    fn select_bangumi_for_weekday_returns_items() {
        let calendar = vec![
            BangumiCalendarData {
                weekday: Some(Weekday {
                    en: "Mon".to_string(),
                }),
                items: Some(vec![Items {
                    id: 1,
                    name: "A".to_string(),
                    name_cn: "".to_string(),
                    rating: None,
                    air_date: None,
                    images: None,
                }]),
            },
            BangumiCalendarData {
                weekday: Some(Weekday {
                    en: "Tue".to_string(),
                }),
                items: Some(vec![
                    Items {
                        id: 0,
                        name: "Invalid".to_string(),
                        name_cn: "".to_string(),
                        rating: None,
                        air_date: None,
                        images: None,
                    },
                    Items {
                        id: 2,
                        name: "B".to_string(),
                        name_cn: "".to_string(),
                        rating: None,
                        air_date: None,
                        images: None,
                    },
                ]),
            },
        ];

        let items = select_bangumi_for_weekday(&calendar, "Tue");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, 2);
    }

    #[test]
    fn resolve_weekday_input_prefers_trimmed_value() {
        let resolved = resolve_weekday_input(Some("  Mon  "), "Thu");
        assert_eq!(resolved, "Mon");
    }

    #[test]
    fn resolve_weekday_input_uses_fallback_for_empty() {
        let resolved = resolve_weekday_input(Some("   "), "Thu");
        assert_eq!(resolved, "Thu");
    }

    #[test]
    fn should_show_announcement_when_not_seen() {
        assert!(should_show_announcement(Some("new"), ""));
        assert!(should_show_announcement(Some("new"), "old"));
        assert!(!should_show_announcement(Some("new"), "new"));
        assert!(!should_show_announcement(Some(""), "new"));
        assert!(!should_show_announcement(None, "new"));
    }

    #[tokio::test]
    async fn get_home_data_uses_cache_when_available() {
        let cache = setup_page_cache();
        let cached = HomePageData {
            hot_movies: vec![DoubanItem {
                id: "1".to_string(),
                title: "cached".to_string(),
                poster: "p".to_string(),
                rate: "9.0".to_string(),
                year: "2024".to_string(),
            }],
            hot_tv_shows: Vec::new(),
            hot_variety_shows: Vec::new(),
            today_bangumi: Vec::new(),
        };

        let key = home_cache_key("Mon");
        let payload = serde_json::to_string(&cached).expect("serialize cached data");
        cache.set(&key, &payload).expect("seed cache");

        let data = get_home_data_cached(Some("Mon".to_string()), &cache)
            .await
            .expect("get home data");

        assert_eq!(data.hot_movies.len(), 1);
        assert_eq!(data.hot_movies[0].title, "cached");
    }
}
