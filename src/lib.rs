use base64::Engine;
use flate2::read::ZlibDecoder;
use regex::Regex;
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    io::Read,
    net::IpAddr,
    sync::{LazyLock, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

pub mod validation;

static LRC_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[\d{1,4}:\d{2}(?:[.,:]\d{1,3})?\]").unwrap());
static ELRC_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<\d{1,4}:\d{2}(?:[.,:]\d{1,3})?>").unwrap());
static QRC_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\[(\d+),(\d+)\](.*)$").unwrap());
static QRC_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\((\d+),(\d+)(?:,\d+)?\)").unwrap());
static HTML_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<[^>]+>").unwrap());
static HTML_COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<!--.*?-->").unwrap());
static YT_VIDEO_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""videoId":"([A-Za-z0-9_-]{11})""#).unwrap());
/// Featuring credits ("feat. X", "ft. X", "Artist x Guest") are matching noise:
/// strip them so the primary artist/title matches upstream catalogs.
static FEAT_ARTIST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s+(?:feat\.?|ft\.?|x)\s+.+$").unwrap());

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct LyricsQuery {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    pub video_id: Option<String>,
    pub isrc: Option<String>,
    pub spotify_id: Option<String>,
    pub apple_music_id: Option<String>,
    pub track_url: Option<String>,
    #[serde(default, skip_serializing)]
    pub full: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Response {
    pub query: LyricsQuery,
    pub meta: TrackMeta,
    pub priority_order: Vec<PriorityEntry>,
    pub providers: BTreeMap<String, Vec<Alternative>>,
    pub errors: Vec<ProviderError>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TrackMeta {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub artists: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub isrc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub songwriters: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explicit: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bpm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub musical_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_number: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disc_number: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artwork_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copyright: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub ids: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub links: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Alternative {
    pub provider: &'static str,
    pub source_url: String,
    pub attribution: &'static str,
    pub license: &'static str,
    pub sync_type: &'static str,
    pub priority: u32,
    pub format: &'static str,
    pub ttml: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lyrics: Option<ParsedLyrics>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub raw: String,
    pub metadata: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParsedLyrics {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub lines: Vec<LyricLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricLine {
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub speaker: Option<String>,
    pub is_background: bool,
    pub text: String,
    pub words: Vec<LyricWord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricWord {
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub speaker: Option<String>,
    pub is_background: bool,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PriorityEntry {
    pub provider: &'static str,
    pub sync_type: &'static str,
    pub priority: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderError {
    pub provider: &'static str,
    pub message: String,
}

pub fn provider_catalog() -> Value {
    serde_json::json!({"providers":[
        {"id":"unison","priority_weight":18000000,"origin":"https://unison.betterlyrics.org/lyrics, /lyrics/variants/{videoId}, and /lyrics/search","formats":["TTML with line/word/syllable sync, singer/agent and background-vocal metadata; best-match variant selected"],"auth":"None (public lookup without API key or JWT)","rate_limit":"No published numeric quota verified; bounded candidate lookup","license":"Per-contribution metadata/attribution retained; no blanket redistribution or training grant verified"},
        {"id":"binimum","priority_weight":15000000,"origin":"https://lyrics-api.binimum.org/ and https://lrc.red/","formats":["TTML (line/word/syllable, singers, backing vocals) converted from TTML or LRC"],"auth":"None","rate_limit":"API docs warn that limits apply; exact quota unspecified","license":"No blanket reuse, redistribution, or ML training rights confirmed"},
        {"id":"qqmusic","priority_weight":12000000,"origin":"https://c.y.qq.com/soso/fcgi-bin/client_search_cp and https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg","formats":["QRC/timed lyrics, LRC, translation and romanization fields when available"],"auth":"None (legacy web endpoints; not an official developer API)","rate_limit":"No numeric public quota found; no bulk scraping","license":"QQ Music terms and lyric rights apply; redistribution/training permission unverified"},
        {"id":"lrclib","priority_weight":9000000,"origin":"https://lrclib.net/api/get, /api/get/{id}, and /api/search","formats":["Lyricsfile YAML (word-sync converted to TTML)","LRC","plain"],"auth":"None","rate_limit":"~45-90 req/min anonymous; identify client via User-Agent and honor Retry-After","license":"Server source is MIT; this does not grant rights to user-submitted lyrics"},
        {"id":"kugou","priority_weight":6000000,"origin":"https://mobileservice.kugou.com/api/v3/search/song and https://lyrics.kugou.com/search,/download","formats":["LRC returned by public download endpoint; word timing if source provides ELRC"],"auth":"None","rate_limit":"No public quota verified; sequential low-volume requests","license":"Kugou terms/source rights apply; no blanket redistribution or training grant"},
        {"id":"azlyrics","priority_weight":1000000,"origin":"https://www.azlyrics.com/","formats":["HTML/plain lyrics"],"auth":"None (standalone /api/v1/azlyrics route; refuses CAPTCHA bypass)","rate_limit":"No public quota; automated access may be restricted","license":"Copyrighted lyrics; redistribution/training rights not granted"},
        {"id":"binilink","origin":"https://link.binimum.org/api/v1/","formats":[],"auth":"None","purpose":"Track-ID/ISRC linking; not a lyrics provider"}
    ]})
}

const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub fn http_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent(BROWSER_USER_AGENT)
        .build()
        .map_err(|e| e.to_string())
}

pub fn fast_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(3))
        .user_agent(BROWSER_USER_AGENT)
        .build()
        .map_err(|e| e.to_string())
}

fn primary_artist(artist: &str) -> &str {
    artist
        .split([',', '&', '、', '/', ';'])
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| artist.trim())
}

pub async fn resolve_binilink(client: &Client, service: &str, id: &str) -> Result<Value, String> {
    if !matches!(
        service,
        "spotify" | "apple_music" | "tidal" | "deezer" | "soundcloud" | "amazon_music"
    ) {
        return Err("unsupported BiniLink service".into());
    }
    let url = format!("https://link.binimum.org/api/v1/resolve/{}/{}", service, id);
    let body = get_json(client.get(url), "binilink")
        .await
        .map_err(|error| error.message)?;
    if body.is_null() {
        return Err("track not found".into());
    }
    Ok(body)
}

pub async fn isrc_binilink(client: &Client, isrc: &str) -> Result<Value, String> {
    if !valid_isrc(isrc) {
        return Err("invalid ISRC".into());
    }
    let body = get_json(
        client.get(format!("https://link.binimum.org/api/v1/isrc/{isrc}")),
        "binilink",
    )
    .await
    .map_err(|error| error.message)?;
    if body.is_null() {
        return Err("ISRC not found".into());
    }
    Ok(body)
}

pub async fn fetch_azlyrics(
    client: &Client,
    query: &LyricsQuery,
) -> Result<Vec<Alternative>, String> {
    if query.title.trim().is_empty() || query.artist.trim().is_empty() {
        return Err("title and artist are required".into());
    }
    if query.title.len() > 256 || query.artist.len() > 256 {
        return Err("query fields must be 256 bytes or fewer".into());
    }
    let q = format!("{} {}", query.title, query.artist);
    let response = send_retry(
        client
            .get("https://www.azlyrics.com/search/")
            .query(&[("q", q)]),
        "azlyrics",
    )
    .await
    .map_err(|error| error.message)?;
    if !response.status().is_success() {
        return Err(format!("AZLyrics HTTP {}", response.status()));
    }
    let html = bounded_body(response, "azlyrics")
        .await
        .map_err(|error| error.message)?;
    let html = String::from_utf8_lossy(&html);
    let links = Regex::new(
        r#"(?i)href=[\"'](https?://www\.azlyrics\.com)?(/lyrics/[a-z0-9_-]+/[a-z0-9_-]+\.html)[\"']"#,
    )
    .unwrap();
    let Some(captures) = links.captures(&html) else {
        return Ok(Vec::new());
    };
    let path = captures.get(2).unwrap().as_str();
    let page = send_retry(
        client.get(format!("https://www.azlyrics.com{path}")),
        "azlyrics",
    )
    .await
    .map_err(|error| error.message)?;
    if !page.status().is_success() {
        return Ok(Vec::new());
    }
    let html = bounded_body(page, "azlyrics")
        .await
        .map_err(|error| error.message)?;
    let html = String::from_utf8_lossy(&html);
    let marker = "<!-- Usage of azlyrics.com content";
    if html.contains("request for access") || html.contains("az_unblock") {
        return Err("AZLyrics blocked automated access".into());
    }
    let Some(after) = html.split_once(marker).map(|(_, rest)| rest) else {
        return Ok(Vec::new());
    };
    let Some((_, block)) = after.split_once("-->") else {
        return Ok(Vec::new());
    };
    let block = block.split("<!--").next().unwrap_or(block);
    let text = HTML_COMMENT.replace_all(block, " ");
    let text = HTML_TAG.replace_all(&text, "\n");
    let text = decode_html(&text);
    let raw = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let mut items = one(
        "azlyrics",
        &raw,
        Some(&query.title),
        Some(&query.artist),
        query.album.as_deref(),
    );
    if !query.full {
        for item in &mut items {
            item.lyrics = None;
            item.raw.clear();
        }
    }
    Ok(items)
}

fn decode_html(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

pub fn parse_track_url(value: &str) -> Option<(&'static str, String)> {
    let without_scheme = value.split_once("://")?.1;
    let (host, rest) = without_scheme
        .find(['/', '?', '#'])
        .map_or((without_scheme, ""), |idx| {
            (&without_scheme[..idx], &without_scheme[idx..])
        });
    let host = host
        .split('@')
        .next()?
        .split(':')
        .next()?
        .to_ascii_lowercase();
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let query_str = rest
        .split_once('?')
        .map(|(_, q)| q.split('#').next().unwrap_or(q))
        .unwrap_or_default();
    let query_param = |key: &str| {
        query_str
            .split('&')
            .find_map(|pair| pair.strip_prefix(key).and_then(|v| v.strip_prefix('=')))
    };
    let segments = path
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    let id = match host.as_str() {
        "youtu.be" => segments.first().copied(),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => {
            query_param("v").or_else(|| {
                segments
                    .windows(2)
                    .find(|parts| matches!(parts[0], "embed" | "shorts" | "live"))
                    .map(|parts| parts[1])
            })
        }
        "open.spotify.com" => segments
            .windows(2)
            .find(|parts| parts[0] == "track")
            .map(|parts| parts[1]),
        "music.apple.com" => query_param("i")
            .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
            .or_else(|| {
                segments
                    .last()
                    .copied()
                    .filter(|id| id.bytes().all(|b| b.is_ascii_digit()))
            }),
        "tidal.com" | "listen.tidal.com" => segments
            .windows(2)
            .find(|parts| parts[0] == "track")
            .map(|parts| parts[1]),
        "deezer.com" | "www.deezer.com" => segments
            .windows(2)
            .find(|parts| parts[0] == "track")
            .map(|parts| parts[1]),
        "soundcloud.com" | "www.soundcloud.com" => Some(path.trim_matches('/')),
        "music.amazon.com" | "amazon.com" => query_param("trackAsin").or_else(|| {
            segments
                .iter()
                .find(|part| part.starts_with("B0") || part.starts_with("B00"))
                .copied()
        }),
        _ => None,
    }?;
    if id.is_empty()
        || id.len() > 256
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'/'))
    {
        return None;
    }
    let service = match host.as_str() {
        "youtu.be" | "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => {
            "youtube"
        }
        "open.spotify.com" => "spotify",
        "music.apple.com" => "apple_music",
        "tidal.com" | "listen.tidal.com" => "tidal",
        "deezer.com" | "www.deezer.com" => "deezer",
        "soundcloud.com" | "www.soundcloud.com" => "soundcloud",
        _ => "amazon_music",
    };
    Some((service, id.to_owned()))
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    let trimmed = value.trim();
    let norm = normalize(trimmed);
    if !trimmed.is_empty() && !list.iter().any(|item| normalize(item) == norm) {
        list.push(trimmed.to_owned());
    }
}

fn sync_links_from_ids(meta: &mut TrackMeta, query: &LyricsQuery) {
    if let Some(id) = query.video_id.as_deref().filter(|s| !s.is_empty()) {
        meta.ids.insert("youtube".into(), id.to_owned());
        meta.links.insert(
            "youtube".into(),
            format!("https://www.youtube.com/watch?v={id}"),
        );
    }
    if let Some(id) = query.spotify_id.as_deref().filter(|s| !s.is_empty()) {
        meta.ids.insert("spotify".into(), id.to_owned());
        meta.links.insert(
            "spotify".into(),
            format!("https://open.spotify.com/track/{id}"),
        );
    }
    if let Some(id) = query.apple_music_id.as_deref().filter(|s| !s.is_empty()) {
        meta.ids.insert("apple_music".into(), id.to_owned());
        meta.links.insert(
            "apple_music".into(),
            format!("https://music.apple.com/song/{id}"),
        );
    }
    if let Some(id) = meta.ids.get("tidal").cloned() {
        meta.links
            .entry("tidal".into())
            .or_insert_with(|| format!("https://tidal.com/browse/track/{id}"));
    }
    if let Some(id) = meta.ids.get("deezer").cloned() {
        meta.links
            .entry("deezer".into())
            .or_insert_with(|| format!("https://www.deezer.com/track/{id}"));
    }
    if let Some(id) = meta.ids.get("amazon_music").cloned() {
        meta.links
            .entry("amazon_music".into())
            .or_insert_with(|| format!("https://music.amazon.com/tracks/{id}"));
    }
}

fn apply_binilink_payload(query: &mut LyricsQuery, meta: &mut TrackMeta, response: &Value) {
    if query.video_id.is_none() {
        query.video_id = response["youtube"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    if query.spotify_id.is_none() {
        query.spotify_id = response["spotify"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    if query.apple_music_id.is_none() {
        query.apple_music_id = response["apple_music"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    if query.isrc.is_none() {
        query.isrc = response["isrc"]
            .as_str()
            .filter(|s| valid_isrc(s))
            .map(str::to_owned);
    }
    for svc in [
        "youtube",
        "spotify",
        "apple_music",
        "tidal",
        "deezer",
        "soundcloud",
        "amazon_music",
    ] {
        if let Some(id) = response[svc].as_str().filter(|s| !s.is_empty()) {
            meta.ids.entry(svc.into()).or_insert_with(|| id.to_owned());
        }
    }
    if let Some(services) = response.get("metadata").and_then(Value::as_object) {
        for service in ["apple_music", "spotify", "tidal", "amazon_music"] {
            let Some(entry) = services.get(service) else {
                continue;
            };
            if query.title.trim().is_empty() {
                if let Some(t) = entry["title"].as_str().filter(|s| !s.trim().is_empty()) {
                    query.title = t.to_owned();
                }
            }
            if let Some(artists) = entry["artists"].as_array() {
                let mut names = Vec::new();
                for a in artists {
                    if let Some(name) = a["name"].as_str() {
                        push_unique(&mut meta.artists, name);
                        push_unique(&mut names, name);
                    }
                }
                if query.artist.trim().is_empty() && !names.is_empty() {
                    query.artist = names.join(", ");
                }
            }
            if query.album.is_none() {
                query.album = entry["album"]["title"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned);
            }
            if query.duration_ms.is_none() {
                query.duration_ms = entry["duration_ms"].as_u64();
            }
            if meta.artwork_url.is_none() {
                meta.artwork_url = entry["album"]["artwork_url"]
                    .as_str()
                    .or_else(|| entry["extras"]["artwork_url"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
            if meta.release_date.is_none() {
                meta.release_date = entry["release_date"]
                    .as_str()
                    .or_else(|| entry["album"]["release_date"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
            if meta.preview_url.is_none() {
                meta.preview_url = entry["extras"]["preview"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
            if meta.upc.is_none() {
                meta.upc = entry["album"]["extras"]["upc"]
                    .as_str()
                    .or_else(|| entry["album"]["extras"]["barcode"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
            if meta.copyright.is_none() {
                meta.copyright = entry["extras"]["copyright"]
                    .as_str()
                    .or_else(|| entry["album"]["extras"]["copyright"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
            if meta.bpm.is_none() {
                meta.bpm = entry["extras"]["bpm"].as_f64();
            }
            if meta.musical_key.is_none() {
                meta.musical_key = entry["extras"]["musical_key"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
            if meta.track_number.is_none() {
                meta.track_number = entry["track_number"].as_u64();
            }
            if meta.disc_number.is_none() {
                meta.disc_number = entry["disc_number"].as_u64();
            }
            if meta.explicit.is_none() {
                meta.explicit = entry["advisory"].as_i64().map(|v| v > 0);
            }
            if let Some(genres) = entry["album"]["extras"]["genres"].as_array() {
                for g in genres {
                    if let Some(name) = g["name"].as_str().filter(|n| *n != "Music") {
                        push_unique(&mut meta.genres, name);
                    }
                }
            }
        }
    }
}

async fn fast_get_json(request: reqwest::RequestBuilder) -> Option<Value> {
    let response = request.send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = bounded_body(response, "meta").await.ok()?;
    serde_json::from_slice(&body).ok()
}

async fn search_youtube_video_id(client: &Client, title: &str, artist: &str) -> Option<String> {
    let q = format!("{} {}", title.trim(), artist.trim());
    if q.trim().is_empty() {
        return None;
    }
    let response = client
        .get("https://www.youtube.com/results")
        .query(&[("search_query", q.as_str())])
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = bounded_body(response, "youtube-search").await.ok()?;
    let html = String::from_utf8_lossy(&body);
    YT_VIDEO_ID
        .captures(&html)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_owned())
}

/// Search YouTube Music for `title` + `artist` and return up to `limit` unique
/// video ids in YTM result order. Deterministic: no AI, no re-ranking.
pub async fn search_youtube_music_video_ids(
    client: &Client,
    title: &str,
    artist: &str,
    limit: usize,
) -> Vec<String> {
    let text = format!("{} {}", title.trim(), artist.trim());
    if text.trim().is_empty() || limit == 0 {
        return Vec::new();
    }
    let context = serde_json::json!({
        "client": {
            "clientName": "WEB_REMIX",
            "clientVersion": YTM_CLIENT_VERSION,
            "hl": "en",
            "gl": "US",
            "originalUrl": "https://music.youtube.com"
        },
        "user": { "lockedSafetyMode": false }
    });
    let body = serde_json::json!({ "context": context, "query": text });
    let Ok(response) = ytm_post(client, "search", body).await else {
        return Vec::new();
    };
    let encoded = response.to_string();
    let mut ids: Vec<String> = Vec::new();
    for caps in YT_VIDEO_ID.captures_iter(&encoded) {
        let Some(id) = caps.get(1).map(|m| m.as_str()) else {
            continue;
        };
        if !is_valid_video_id(id) || ids.iter().any(|seen| seen == id) {
            continue;
        }
        ids.push(id.to_owned());
        if ids.len() >= limit.min(16) {
            break;
        }
    }
    ids
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UrlCandidate {
    pub video_id: String,
    pub url: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    #[serde(skip)]
    pub text: String,
    pub line_count: usize,
    pub char_count: usize,
    pub duration_ms: u64,
    pub consensus_similarity: Option<f64>,
    pub error: Option<String>,
    #[serde(skip)]
    pub alternatives: Vec<Alternative>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UrlPairwise {
    pub a: String,
    pub b: String,
    pub word_accuracy: f64,
    pub sequence_similarity: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UrlComparison {
    pub best_video_id: String,
    pub elapsed_ms: u64,
    pub candidates: Vec<UrlCandidate>,
    pub pairwise: Vec<UrlPairwise>,
}

impl UrlComparison {
    pub fn best_candidate(&self) -> Option<&UrlCandidate> {
        self.candidates
            .iter()
            .find(|candidate| candidate.video_id == self.best_video_id)
    }

    pub fn best_alternatives(&self) -> Vec<Alternative> {
        self.best_candidate()
            .map(|candidate| candidate.alternatives.clone())
            .unwrap_or_default()
    }
}

fn clean_youtube_oembed_title(raw_title: &str, artist: &str) -> String {
    let mut cleaned = raw_title.trim().to_owned();
    // Strip leading "<artist> - " / "<artist> – " if the upload title repeats the channel/artist.
    let artist_trimmed = artist.trim();
    if !artist_trimmed.is_empty() {
        for sep in [" - ", " – ", " — "] {
            if let Some((prefix, rest)) = cleaned.split_once(sep)
                && normalize(prefix) == normalize(artist_trimmed)
                && !rest.trim().is_empty()
            {
                cleaned = rest.trim().to_owned();
                break;
            }
        }
    }
    // Strip video-noise tags like (Official Video) or (4K Remaster) while keeping
    // musical version markers like (Live), (Remix), (Acoustic), (Slowed + Reverb).
    static VIDEO_NOISE_PARENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)\s*[\(\[（［]\s*(?:official(?:\s+music)?\s+(?:video|audio|lyric\s+video|visualizer)|music\s+video|lyric(?:s)?\s+video|visualizer|4k(?:\s+remaster(?:ed)?)?|hd(?:\s+remaster(?:ed)?)?|uhd|mv|m/v)\s*[\)\]）］]",
        )
        .unwrap()
    });
    VIDEO_NOISE_PARENS
        .replace_all(&cleaned, "")
        .trim()
        .to_owned()
}

/// Resolve title and artist (with `" - Topic"` / `"VEVO"` stripped) from
/// YouTube oEmbed for a single video id.
pub async fn oembed_youtube_meta(client: &Client, video_id: &str) -> Option<(String, String)> {
    let video_id = video_id.trim();
    if !is_valid_video_id(video_id) {
        return None;
    }
    let watch = format!("https%3A%2F%2Fmusic.youtube.com%2Fwatch%3Fv%3D{video_id}");
    let json = fast_get_json(client.get(format!(
        "https://www.youtube.com/oembed?url={watch}&format=json"
    )))
    .await?;
    let raw_title = json["title"].as_str()?.trim();
    let author = json["author_name"].as_str()?.trim();
    let author = author
        .strip_suffix(" - Topic")
        .or_else(|| author.strip_suffix("VEVO"))
        .unwrap_or(author)
        .trim()
        .to_owned();
    let title = clean_youtube_oembed_title(raw_title, &author);
    if title.is_empty() || author.is_empty() {
        return None;
    }
    Some((title, author))
}

fn plain_lyrics_text(lyrics: &ParsedLyrics) -> String {
    lyrics
        .lines
        .iter()
        .map(|line| line.text.trim())
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Fetch YouTube Music lyrics and oEmbed metadata concurrently across `ids`,
/// score pairwise text agreement via `validation::validate_lyrics_candidate`,
/// and select the highest-consensus video id (tie-broken by line count, then
/// input order).
pub async fn compare_youtube_music_urls(
    client: &Client,
    ids: &[String],
    album: Option<&str>,
) -> UrlComparison {
    compare_youtube_music_urls_with_progress(client, ids, album, |_, _, _| {}).await
}

/// Same as [`compare_youtube_music_urls`], invoking `on_progress(done, total, &candidate)`
/// as each concurrent fetch lands.
pub async fn compare_youtube_music_urls_with_progress<F>(
    client: &Client,
    ids: &[String],
    album: Option<&str>,
    mut on_progress: F,
) -> UrlComparison
where
    F: FnMut(usize, usize, &UrlCandidate),
{
    let started = Instant::now();
    let mut unique_ids = Vec::new();
    for raw in ids {
        let id = raw.trim();
        if is_valid_video_id(id) && !unique_ids.iter().any(|seen| seen == id) {
            unique_ids.push(id.to_owned());
        }
    }
    let total = unique_ids.len();
    let mut set = tokio::task::JoinSet::new();

    for id in &unique_ids {
        let client = client.clone();
        let id = id.clone();
        let album = album.map(str::to_owned);
        set.spawn(async move {
            let task_started = Instant::now();
            let (meta, fetched) = tokio::join!(oembed_youtube_meta(&client, &id), async {
                let query = LyricsQuery {
                    title: String::new(),
                    artist: String::new(),
                    album,
                    duration_ms: None,
                    video_id: Some(id.clone()),
                    isrc: None,
                    spotify_id: None,
                    apple_music_id: None,
                    track_url: None,
                    full: true,
                };
                fetch_youtube_music(&client, &query).await
            });
            let (title, artist) = match meta {
                Some((title, artist)) => (Some(title), Some(artist)),
                None => (None, None),
            };
            let mut text = String::new();
            let mut error = None;
            let mut alternatives = Vec::new();
            match fetched {
                Ok(mut items) => {
                    for item in &mut items {
                        if let Some(lyrics) = item.lyrics.as_mut() {
                            if lyrics.title.is_none() {
                                lyrics.title = title.clone();
                            }
                            if lyrics.artist.is_none() {
                                lyrics.artist = artist.clone();
                            }
                        }
                        if let Some(t) = title.as_deref() {
                            item.metadata
                                .entry("track_title".into())
                                .or_insert_with(|| Value::String(t.to_owned()));
                        }
                        if let Some(a) = artist.as_deref() {
                            item.metadata
                                .entry("track_artist".into())
                                .or_insert_with(|| Value::String(a.to_owned()));
                        }
                    }
                    if let Some(lyrics) = items.first().and_then(|item| item.lyrics.as_ref()) {
                        text = plain_lyrics_text(lyrics);
                    }
                    if text.is_empty() {
                        error = Some("no lyrics".to_owned());
                    } else {
                        alternatives = items;
                    }
                }
                Err(problem) => error = Some(problem.message),
            }
            UrlCandidate {
                url: format!("https://music.youtube.com/watch?v={id}"),
                video_id: id,
                title,
                artist,
                line_count: text.lines().filter(|line| !line.trim().is_empty()).count(),
                char_count: text.chars().count(),
                text,
                duration_ms: task_started.elapsed().as_millis() as u64,
                consensus_similarity: None,
                error,
                alternatives,
            }
        });
    }

    let mut fetched = Vec::with_capacity(total);
    while let Some(joined) = set.join_next().await {
        if let Ok(item) = joined {
            on_progress(fetched.len() + 1, total, &item);
            fetched.push(item);
        }
    }

    // JoinSet completes out of order; restore deterministic input order.
    fetched.sort_by_key(|item| {
        unique_ids
            .iter()
            .position(|id| id == &item.video_id)
            .unwrap_or(usize::MAX)
    });

    finalize_url_comparison(fetched, &unique_ids, started.elapsed().as_millis() as u64)
}

fn finalize_url_comparison(
    mut fetched: Vec<UrlCandidate>,
    order: &[String],
    elapsed_ms: u64,
) -> UrlComparison {
    let mut pairwise = Vec::new();
    for i in 0..fetched.len() {
        if fetched[i].text.is_empty() {
            continue;
        }
        for j in (i + 1)..fetched.len() {
            if fetched[j].text.is_empty() {
                continue;
            }
            let result = validation::validate_lyrics_candidate(&fetched[i].text, &fetched[j].text);
            pairwise.push(UrlPairwise {
                a: fetched[i].video_id.clone(),
                b: fetched[j].video_id.clone(),
                word_accuracy: result.word_accuracy,
                sequence_similarity: result.sequence_similarity,
            });
        }
    }

    for i in 0..fetched.len() {
        if fetched[i].text.is_empty() {
            continue;
        }
        let mut sum = 0.0;
        let mut peers = 0usize;
        for j in 0..fetched.len() {
            if i == j || fetched[j].text.is_empty() {
                continue;
            }
            let result = validation::validate_lyrics_candidate(&fetched[i].text, &fetched[j].text);
            sum += result.sequence_similarity;
            peers += 1;
        }
        if peers > 0 {
            fetched[i].consensus_similarity = Some(sum / peers as f64);
        }
    }

    let mut best: Option<(usize, f64, usize)> = None;
    for (index, item) in fetched.iter().enumerate() {
        if item.text.is_empty() {
            continue;
        }
        let score = item.consensus_similarity.unwrap_or(0.0);
        let replace = match best {
            None => true,
            Some((_, best_score, best_lines)) => {
                score > best_score + f64::EPSILON
                    || ((score - best_score).abs() <= f64::EPSILON && item.line_count > best_lines)
            }
        };
        if replace {
            best = Some((index, score, item.line_count));
        }
    }
    let best_video_id = best
        .map(|(index, _, _)| fetched[index].video_id.clone())
        .unwrap_or_else(|| order.first().cloned().unwrap_or_default());

    UrlComparison {
        best_video_id,
        elapsed_ms,
        candidates: fetched,
        pairwise,
    }
}

fn youtube_candidate_matches_query(
    candidate: &UrlCandidate,
    query: &LyricsQuery,
    meta: &TrackMeta,
) -> bool {
    if candidate.text.is_empty() || !has_lyric_words(&candidate.text) {
        return false;
    }
    let target_title = meta.title.as_deref().unwrap_or(&query.title);
    let target_artist = meta.artist.as_deref().unwrap_or(&query.artist);
    let wanted_title = normalize(target_title);
    let wanted_artist = normalize(target_artist);
    if let Some(title) = candidate.title.as_deref().filter(|t| !t.trim().is_empty()) {
        if !target_title.trim().is_empty() && version_tokens(title) != version_tokens(target_title)
        {
            return false;
        }
        let norm_title = normalize(title);
        if !wanted_title.is_empty()
            && !(norm_title == wanted_title
                || norm_title.contains(&wanted_title)
                || wanted_title.contains(&norm_title))
        {
            return false;
        }
    }
    if let Some(artist) = candidate.artist.as_deref().filter(|a| !a.trim().is_empty()) {
        let norm_artist = normalize(artist);
        let title_mentions_artist = candidate
            .title
            .as_deref()
            .is_some_and(|t| !wanted_artist.is_empty() && normalize(t).contains(&wanted_artist));
        if !wanted_artist.is_empty()
            && !title_mentions_artist
            && !(norm_artist == wanted_artist
                || norm_artist.contains(&wanted_artist)
                || wanted_artist.contains(&norm_artist))
        {
            return false;
        }
    }
    true
}

fn select_youtube_music_consensus_candidate(
    candidates: &[UrlCandidate],
    query: &LyricsQuery,
    meta: &TrackMeta,
) -> Option<(String, Vec<Alternative>)> {
    let matching: Vec<&UrlCandidate> = candidates
        .iter()
        .filter(|candidate| youtube_candidate_matches_query(candidate, query, meta))
        .collect();
    if matching.is_empty() {
        return None;
    }
    let mut best: Option<(usize, f64, usize)> = None;
    for (idx, item) in matching.iter().enumerate() {
        let mut sum = 0.0;
        let mut peers = 0usize;
        for (other_idx, other) in matching.iter().enumerate() {
            if idx == other_idx {
                continue;
            }
            let result = validation::validate_lyrics_candidate(&item.text, &other.text);
            sum += result.sequence_similarity;
            peers += 1;
        }
        let score = if peers > 0 { sum / peers as f64 } else { 0.0 };
        let replace = match best {
            None => true,
            Some((_, best_score, best_lines)) => {
                score > best_score + f64::EPSILON
                    || ((score - best_score).abs() <= f64::EPSILON && item.line_count > best_lines)
            }
        };
        if replace {
            best = Some((idx, score, item.line_count));
        }
    }
    let (best_idx, _, _) = best?;
    let winner = matching[best_idx];
    let mut alts = winner.alternatives.clone();
    if alts.is_empty() {
        return None;
    }
    // Keep the queried identity clean on the winning alternative so downstream
    // `alternative_matches_track` matches `meta` / `query`.
    for alt in &mut alts {
        if let Some(lyrics) = alt.lyrics.as_mut() {
            if !query.title.trim().is_empty() {
                lyrics.title = Some(query.title.clone());
            }
            if !query.artist.trim().is_empty() {
                lyrics.artist = Some(query.artist.clone());
            }
            if query.album.is_some() {
                lyrics.album = query.album.clone();
            }
        }
    }
    Some((winner.video_id.clone(), alts))
}

async fn resolve_youtube_music_ground_truth(
    client: &Client,
    fast: &Client,
    query: &LyricsQuery,
    meta: &TrackMeta,
) -> Option<(String, Vec<Alternative>)> {
    let title = meta
        .title
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&query.title);
    let artist = meta
        .artist
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&query.artist);
    if title.trim().is_empty() || artist.trim().is_empty() {
        return None;
    }
    let mut ids = search_youtube_music_video_ids(fast, title, artist, 6).await;
    if ids.is_empty() {
        let p_artist = primary_artist(artist);
        let base_title = strip_parens(title);
        if p_artist != artist.trim() || base_title.trim() != title.trim() {
            ids = search_youtube_music_video_ids(fast, base_title.trim(), p_artist, 6).await;
        }
    }
    if let Some(tried) = query.video_id.as_deref() {
        ids.retain(|id| id != tried);
    }
    ids.truncate(5);
    if ids.is_empty() {
        return None;
    }
    let comparison = compare_youtube_music_urls(client, &ids, query.album.as_deref()).await;
    select_youtube_music_consensus_candidate(&comparison.candidates, query, meta)
}

async fn itunes_lookup_or_search(
    client: &Client,
    apple_music_id: Option<&str>,
    title: &str,
    artist: &str,
) -> Option<Value> {
    if let Some(id) =
        apple_music_id.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    {
        let json = fast_get_json(
            client
                .get("https://itunes.apple.com/lookup")
                .query(&[("id", id), ("entity", "song")]),
        )
        .await?;
        if let Some(first) = json["results"].as_array().and_then(|a| a.first()) {
            return Some(first.clone());
        }
    }
    if title.trim().is_empty() || artist.trim().is_empty() {
        return None;
    }
    let term = format!("{} {}", title.trim(), artist.trim());
    let json = fast_get_json(client.get("https://itunes.apple.com/search").query(&[
        ("term", term.as_str()),
        ("media", "music"),
        ("entity", "song"),
        ("limit", "5"),
    ]))
    .await?;
    let wanted_title = normalize(title);
    let wanted_artist = normalize(artist);
    json["results"].as_array().and_then(|items| {
        items
            .iter()
            .find(|item| {
                let t = normalize(item["trackName"].as_str().unwrap_or_default());
                let a = normalize(item["artistName"].as_str().unwrap_or_default());
                t == wanted_title && (a.contains(&wanted_artist) || wanted_artist.contains(&a))
            })
            .or_else(|| items.first())
            .cloned()
    })
}

fn apply_itunes_payload(query: &mut LyricsQuery, meta: &mut TrackMeta, item: &Value) {
    if query.apple_music_id.is_none() {
        query.apple_music_id = item["trackId"].as_u64().map(|n| n.to_string());
    }
    if query.title.trim().is_empty() {
        if let Some(t) = item["trackName"].as_str().filter(|s| !s.trim().is_empty()) {
            query.title = t.to_owned();
        }
    }
    if query.artist.trim().is_empty() {
        if let Some(a) = item["artistName"].as_str().filter(|s| !s.trim().is_empty()) {
            query.artist = a.to_owned();
        }
    }
    if query.album.is_none() {
        query.album = item["collectionName"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
    }
    if query.duration_ms.is_none() {
        query.duration_ms = item["trackTimeMillis"].as_u64();
    }
    if meta.artwork_url.is_none() {
        meta.artwork_url = item["artworkUrl100"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| s.replace("100x100bb", "1000x1000bb"));
    }
    if meta.release_date.is_none() {
        meta.release_date = item["releaseDate"]
            .as_str()
            .map(|s| s.split('T').next().unwrap_or(s).to_owned());
    }
    if meta.preview_url.is_none() {
        meta.preview_url = item["previewUrl"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    if let Some(genre) = item["primaryGenreName"].as_str() {
        push_unique(&mut meta.genres, genre);
    }
    if meta.explicit.is_none() {
        meta.explicit = item["trackExplicitness"].as_str().map(|s| s == "explicit");
    }
    if meta.track_number.is_none() {
        meta.track_number = item["trackNumber"].as_u64();
    }
    if meta.disc_number.is_none() {
        meta.disc_number = item["discNumber"].as_u64();
    }
    if let Some(url) = item["trackViewUrl"].as_str().filter(|s| !s.is_empty()) {
        meta.links.insert("apple_music".into(), url.to_owned());
    }
}

pub async fn resolve_query_context(
    fast: &Client,
    query: &mut LyricsQuery,
    meta: &mut TrackMeta,
) -> Result<(), String> {
    let mut url_service: Option<(&'static str, String)> = None;
    if let Some(track_url) = query.track_url.as_deref() {
        if track_url.len() > 2048 {
            return Err("track_url is too long".into());
        }
        let (service, id) =
            parse_track_url(track_url).ok_or_else(|| "unsupported track_url".to_string())?;
        if service == "youtube" {
            if query.video_id.is_none() {
                query.video_id = Some(id);
            }
        } else {
            if service == "spotify" && query.spotify_id.is_none() {
                query.spotify_id = Some(id.clone());
            } else if service == "apple_music" && query.apple_music_id.is_none() {
                query.apple_music_id = Some(id.clone());
            }
            url_service = Some((service, id));
        }
    }
    let has_id = query.video_id.is_some()
        || query.spotify_id.is_some()
        || query.apple_music_id.is_some()
        || query.isrc.is_some();
    if !has_id && (query.title.trim().is_empty() || query.artist.trim().is_empty()) {
        return Err("provide title and artist, a supported track_url, or a track ID".into());
    }
    if query.title.len() > 256
        || query.artist.len() > 256
        || query.album.as_deref().is_some_and(|s| s.len() > 256)
    {
        return Err("query fields must be 256 bytes or fewer".into());
    }
    if query.video_id.as_deref().is_some_and(|s| s.len() > 128)
        || query.spotify_id.as_deref().is_some_and(|s| s.len() > 128)
        || query
            .apple_music_id
            .as_deref()
            .is_some_and(|s| s.len() > 128)
        || query.isrc.as_deref().is_some_and(|s| !valid_isrc(s))
    {
        return Err("invalid video_id, spotify_id, apple_music_id, or ISRC".into());
    }
    let service_target = url_service
        .as_ref()
        .map(|(s, i)| (*s, i.as_str()))
        .or_else(|| query.spotify_id.as_deref().map(|id| ("spotify", id)))
        .or_else(|| {
            query
                .apple_music_id
                .as_deref()
                .map(|id| ("apple_music", id))
        });
    let binilink_fut = async {
        if let Some(isrc) = query.isrc.as_deref().filter(|s| valid_isrc(s)) {
            fast_get_json(fast.get(format!("https://link.binimum.org/api/v1/isrc/{isrc}"))).await
        } else if let Some((service, id)) = service_target {
            fast_get_json(fast.get(format!(
                "https://link.binimum.org/api/v1/resolve/{service}/{id}"
            )))
            .await
        } else {
            None
        }
    };
    let lrc_red_fut = async {
        if let Some(isrc) = query.isrc.as_deref().filter(|s| valid_isrc(s)) {
            fast_get_json(fast.get(format!("https://lrc.red/s/{isrc}.json"))).await
        } else if !query.title.trim().is_empty() && !query.artist.trim().is_empty() {
            let q = format!("{} {}", query.title.trim(), query.artist.trim());
            let search = fast_get_json(
                fast.get("https://lrc.red/search.json")
                    .query(&[("q", q.as_str())]),
            )
            .await?;
            let wanted_title = normalize(&query.title);
            let wanted_artist = normalize(&query.artist);
            search["hits"].as_array().and_then(|hits| {
                hits.iter()
                    .find(|hit| {
                        normalize(hit["title"].as_str().unwrap_or_default()) == wanted_title
                            && normalize(hit["artist"].as_str().unwrap_or_default())
                                .contains(&wanted_artist)
                            && hit["isrc"].as_str().is_some_and(valid_isrc)
                    })
                    .cloned()
            })
        } else {
            None
        }
    };
    let unison_fut = async {
        if let Some(v) = query.video_id.as_deref() {
            let body = fast_get_json(
                fast.get("https://unison.betterlyrics.org/lyrics")
                    .query(&[("v", v)]),
            )
            .await?;
            return body["data"].is_object().then(|| body["data"].clone());
        }
        if let Some(isrc) = query.isrc.as_deref() {
            let body = fast_get_json(
                fast.get("https://unison.betterlyrics.org/lyrics")
                    .query(&[("isrc", isrc)]),
            )
            .await?;
            if body["data"].is_object() {
                return Some(body["data"].clone());
            }
        }
        if let Some(spotify) = query.spotify_id.as_deref() {
            let body = fast_get_json(
                fast.get("https://unison.betterlyrics.org/lyrics")
                    .query(&[("spotify", spotify)]),
            )
            .await?;
            if body["data"].is_object() {
                return Some(body["data"].clone());
            }
        }
        if !query.title.trim().is_empty() && !query.artist.trim().is_empty() {
            let body = fast_get_json(fast.get("https://unison.betterlyrics.org/lyrics").query(&[
                ("song", query.title.as_str()),
                ("artist", query.artist.as_str()),
            ]))
            .await?;
            if body["data"].is_object() {
                return Some(body["data"].clone());
            }
        }
        None
    };
    let yt_oembed_fut = async {
        let video_id = query.video_id.as_deref()?;
        fast_get_json(fast.get("https://www.youtube.com/oembed").query(&[
            (
                "url",
                format!("https://www.youtube.com/watch?v={video_id}").as_str(),
            ),
            ("format", "json"),
        ]))
        .await
    };
    let itunes_fut = itunes_lookup_or_search(
        fast,
        query.apple_music_id.as_deref(),
        &query.title,
        &query.artist,
    );
    let (binilink_meta, lrc_meta, unison_meta, yt_meta, itunes_meta) = tokio::join!(
        binilink_fut,
        lrc_red_fut,
        unison_fut,
        yt_oembed_fut,
        itunes_fut
    );
    if let Some(ref bini) = binilink_meta {
        apply_binilink_payload(query, meta, bini);
    }
    if let Some(data) = unison_meta {
        if let Some(lang) = data["language"].as_str().filter(|s| !s.is_empty()) {
            meta.language.get_or_insert_with(|| lang.to_owned());
        }
        if query.title.trim().is_empty() {
            if let Some(song) = data["song"].as_str().filter(|s| !s.trim().is_empty()) {
                query.title = song.to_owned();
            }
        }
        if query.artist.trim().is_empty() {
            if let Some(artist) = data["artist"].as_str().filter(|s| !s.trim().is_empty()) {
                query.artist = artist.to_owned();
            }
        }
        if query.album.is_none() {
            query.album = data["album"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned);
        }
        if query.isrc.is_none() {
            query.isrc = data["isrc"]
                .as_str()
                .filter(|s| valid_isrc(s))
                .map(str::to_owned);
        }
        if query.video_id.is_none() {
            query.video_id = data["videoId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
        }
        if query.duration_ms.is_none() {
            query.duration_ms = data["duration"]
                .as_f64()
                .map(|s| (s * 1000.0).round() as u64);
        }
    }
    if let Some(track) = lrc_meta {
        if let Some(lang) = track["language"].as_str().filter(|s| !s.is_empty()) {
            meta.language.get_or_insert_with(|| lang.to_owned());
        }
        if let Some(rel) = track["released"].as_str().filter(|s| !s.is_empty()) {
            meta.release_date.get_or_insert_with(|| rel.to_owned());
        }
        if let Some(writers) = track["songwriters"].as_array() {
            for w in writers {
                if let Some(name) = w.as_str() {
                    push_unique(&mut meta.songwriters, name);
                }
            }
        }
        if let Some(genres) = track["genres"].as_array() {
            for g in genres {
                if let Some(name) = g.as_str() {
                    push_unique(&mut meta.genres, name);
                }
            }
        }
        if query.isrc.is_none() {
            query.isrc = track["isrc"]
                .as_str()
                .filter(|s| valid_isrc(s))
                .map(str::to_owned);
        }
        if query.title.trim().is_empty() {
            if let Some(title) = track["title"].as_str().filter(|s| !s.trim().is_empty()) {
                query.title = title.to_owned();
            }
        }
        if query.artist.trim().is_empty() {
            if let Some(artist) = track["artist"].as_str().filter(|s| !s.trim().is_empty()) {
                query.artist = artist.to_owned();
            }
        }
        if query.album.is_none() {
            query.album = track["album"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned);
        }
        if query.duration_ms.is_none() {
            query.duration_ms = track["duration"]
                .as_f64()
                .map(|s| (s * 1000.0).round() as u64);
        }
    }
    if let Some(yt) = yt_meta {
        let yt_author = yt["author_name"]
            .as_str()
            .map(|author| {
                author
                    .strip_suffix(" - Topic")
                    .or_else(|| author.strip_suffix("VEVO"))
                    .unwrap_or(author)
                    .trim()
                    .to_owned()
            })
            .filter(|s| !s.is_empty());
        if query.artist.trim().is_empty()
            && let Some(author) = yt_author.as_ref()
        {
            query.artist = author.clone();
        }
        if query.title.trim().is_empty()
            && let Some(title) = yt["title"].as_str().filter(|s| !s.trim().is_empty())
        {
            let cleaned =
                clean_youtube_oembed_title(title, yt_author.as_deref().unwrap_or(&query.artist));
            if !cleaned.is_empty() {
                query.title = cleaned;
            }
        }
    }
    if let Some(itunes) = itunes_meta {
        apply_itunes_payload(query, meta, &itunes);
    }

    let need_bini_second_pass = binilink_meta.is_none()
        && (query.isrc.is_some()
            || ((query.spotify_id.is_some() || query.apple_music_id.is_some())
                && (query.spotify_id.is_none()
                    || query.apple_music_id.is_none()
                    || query.isrc.is_none())));
    let need_yt_search = query.video_id.is_none()
        && !query.title.trim().is_empty()
        && !query.artist.trim().is_empty();
    let need_itunes_second_pass = (query.apple_music_id.is_none() || meta.artwork_url.is_none())
        && !query.title.trim().is_empty()
        && !query.artist.trim().is_empty();

    if need_bini_second_pass || need_yt_search || need_itunes_second_pass {
        let bini2_fut = async {
            if !need_bini_second_pass {
                return None;
            }
            if let Some(isrc) = query.isrc.as_deref().filter(|s| valid_isrc(s)) {
                fast_get_json(fast.get(format!("https://link.binimum.org/api/v1/isrc/{isrc}")))
                    .await
            } else if let Some(id) = query.spotify_id.as_deref() {
                fast_get_json(fast.get(format!(
                    "https://link.binimum.org/api/v1/resolve/spotify/{id}"
                )))
                .await
            } else if let Some(id) = query.apple_music_id.as_deref() {
                fast_get_json(fast.get(format!(
                    "https://link.binimum.org/api/v1/resolve/apple_music/{id}"
                )))
                .await
            } else {
                None
            }
        };
        let yt2_fut = async {
            if need_yt_search {
                search_youtube_video_id(fast, &query.title, &query.artist).await
            } else {
                None
            }
        };
        let itunes2_fut = async {
            if need_itunes_second_pass {
                itunes_lookup_or_search(
                    fast,
                    query.apple_music_id.as_deref(),
                    &query.title,
                    &query.artist,
                )
                .await
            } else {
                None
            }
        };
        let (bini2, yt_vid, itunes2) = tokio::join!(bini2_fut, yt2_fut, itunes2_fut);
        if let Some(bini) = bini2 {
            apply_binilink_payload(query, meta, &bini);
        }
        if query.video_id.is_none() {
            query.video_id = yt_vid;
        }
        if let Some(itunes) = itunes2 {
            apply_itunes_payload(query, meta, &itunes);
        }
    }
    if !query.title.trim().is_empty() {
        meta.title.get_or_insert_with(|| query.title.clone());
    }
    if !query.artist.trim().is_empty() {
        meta.artist.get_or_insert_with(|| query.artist.clone());
        if meta.artists.is_empty() {
            for part in query.artist.split([',', '&']) {
                push_unique(&mut meta.artists, part);
            }
        }
    }
    if meta.album.is_none() {
        meta.album = query.album.clone();
    }
    if meta.duration_ms.is_none() {
        meta.duration_ms = query.duration_ms;
    }
    if meta.isrc.is_none() {
        meta.isrc = query.isrc.clone();
    }
    sync_links_from_ids(meta, query);
    Ok(())
}

fn collect_meta_from_alternatives(alternatives: &[Alternative], meta: &mut TrackMeta) {
    for item in alternatives {
        if meta.language.is_none() {
            if let Some(lang) = item.metadata.get("language").and_then(Value::as_str) {
                if !lang.is_empty() {
                    meta.language = Some(lang.to_owned());
                }
            }
        }
        if let Some(writers) = item.metadata.get("songwriters").and_then(Value::as_array) {
            for w in writers {
                if let Some(name) = w.as_str() {
                    push_unique(&mut meta.songwriters, name);
                }
            }
        }
        if let Some(writer) = item.metadata.get("songwriter").and_then(Value::as_str) {
            push_unique(&mut meta.songwriters, writer);
        }
        if let Some(writers) = item.metadata.get("songwriter").and_then(Value::as_array) {
            for w in writers {
                if let Some(name) = w.as_str() {
                    push_unique(&mut meta.songwriters, name);
                }
            }
        }
    }
}

fn clean_alternative_metadata(item: &mut Alternative) {
    for key in [
        "duplicate_count",
        "duplicate_sources",
        "file_url",
        "lrc_red_sync",
        "timing_type",
        "title",
        "name",
        "song",
        "artist",
        "artists",
        "album",
    ] {
        item.metadata.remove(key);
    }
    if let Some(display) = item
        .metadata
        .get("submitter")
        .and_then(|v| v["displayName"].as_str())
        .map(str::to_owned)
    {
        item.metadata
            .insert("submitter".into(), Value::String(display));
    }
}

/// Recording/release version markers that must agree between the queried
/// track and a candidate's claimed title. `normalize()` erases them, so
/// they are compared on the raw title separately (a studio candidate must
/// never validate against a live reference, and vice versa).
const VERSION_TOKEN_WORDS: &[&str] = &[
    "live",
    "remix",
    "remaster",
    "remastered",
    "acoustic",
    "instrumental",
    "karaoke",
    "sped",
    "slowed",
    "nightcore",
    "extended",
    "unplugged",
    "orchestral",
    "reprise",
    "demo",
    "cover",
];

fn version_tokens(title: &str) -> std::collections::BTreeSet<String> {
    let lowered = title.to_lowercase();
    let mut tokens = std::collections::BTreeSet::new();
    let words: Vec<&str> = lowered
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    for pair in words.windows(2) {
        if pair == ["sped", "up"] || pair == ["radio", "edit"] {
            tokens.insert(format!("{} {}", pair[0], pair[1]));
        }
    }
    for word in words {
        if VERSION_TOKEN_WORDS.contains(&word) {
            tokens.insert(word.to_owned());
        }
    }
    tokens
}

/// QQ translation/romanization derivatives are not original-language lyric
/// text: they are excluded from text validation (and never chosen as the
/// reference), but retained unverified to preserve existing behaviour.
fn is_derivative_provider(provider: &str) -> bool {
    let provider = provider.to_ascii_lowercase();
    provider.contains("translation") || provider.contains("romanization")
}

/// Plain lyric text of an alternative: `line.text` only. Timing fields
/// (line/word start/end, raw LRC stamps, TTML timing) are never read here,
/// so validation can neither depend on nor disturb synchronization.
fn alternative_text(item: &Alternative) -> String {
    item.lyrics
        .as_ref()
        .map(|lyrics| {
            lyrics
                .lines
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// True when the text contains at least one normalized word token.
/// Punctuation-only text (e.g. `"!!! ???"`) normalizes to nothing and must
/// never become a reference or an accepted candidate, even though the core
/// math scores two empty texts as 100/100.
fn has_lyric_words(text: &str) -> bool {
    !validation::tokenize_words(text).is_empty()
}

fn claimed_identity(item: &Alternative) -> (Option<String>, Option<String>, Option<String>) {
    let meta_str = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| item.metadata.get(*key).and_then(Value::as_str))
            .map(str::to_owned)
    };
    let (title, artist, album) = match item.lyrics.as_ref() {
        Some(lyrics) => (
            lyrics.title.clone(),
            lyrics.artist.clone(),
            lyrics.album.clone(),
        ),
        None => (None, None, None),
    };
    (
        title.or_else(|| meta_str(&["song", "name", "title"])),
        artist.or_else(|| meta_str(&["artist", "artists"])),
        album.or_else(|| meta_str(&["album"])),
    )
}

/// Verify a candidate claims the same recording as the queried track:
/// base title and artist must match (when the candidate claims them),
/// album must match when both sides have one, and raw version tokens
/// (live/remix/remaster/...) must agree exactly. Candidates that claim no
/// identity rely on their provider's own exact matching upstream.
fn alternative_matches_track(item: &Alternative, query: &LyricsQuery, meta: &TrackMeta) -> bool {
    let (claimed_title, claimed_artist, claimed_album) = claimed_identity(item);
    let target_title = meta.title.as_deref().unwrap_or(&query.title);
    let target_artist = meta
        .artist
        .as_deref()
        .unwrap_or(if query.artist.is_empty() {
            ""
        } else {
            &query.artist
        });
    let target_album = meta.album.as_deref().or(query.album.as_deref());

    if let Some(title) = claimed_title.as_deref().filter(|t| !t.trim().is_empty())
        && !target_title.trim().is_empty()
    {
        if normalize_folded(title) != normalize_folded(target_title) {
            return false;
        }
        if version_tokens(title) != version_tokens(target_title) {
            return false;
        }
    }
    if let Some(artist) = claimed_artist.as_deref().filter(|a| !a.trim().is_empty())
        && !target_artist.trim().is_empty()
    {
        let claimed = normalize_folded(artist);
        let wanted = normalize_folded(target_artist);
        // Prefix (not substring) containment: "Other Artist" must not
        // pass for wanted "Artist", while "Artist & Friends" may.
        if !(claimed == wanted
            || (!claimed.is_empty() && claimed.starts_with(&wanted))
            || (!wanted.is_empty() && wanted.starts_with(&claimed)))
        {
            return false;
        }
    }
    if query.album.is_some()
        && let (Some(album), Some(target)) = (
            claimed_album.as_deref().filter(|a| !a.trim().is_empty()),
            target_album.filter(|a| !a.trim().is_empty()),
        )
    {
        let claimed = normalize_folded(album);
        let wanted = normalize_folded(target);
        let title_norm = normalize_folded(target_title);
        let is_single_release = |value: &str| {
            !title_norm.is_empty()
                && (value == title_norm
                    || value == format!("{title_norm}single")
                    || value == format!("{title_norm}ep"))
        };
        let single_match = is_single_release(&claimed) || is_single_release(&wanted);
        if !single_match
            && !(claimed == wanted
                || (!claimed.is_empty() && claimed.starts_with(&wanted))
                || (!wanted.is_empty() && wanted.starts_with(&claimed)))
        {
            return false;
        }
        if !single_match && version_tokens(album) != version_tokens(target) {
            return false;
        }
    }
    true
}

/// Reference priority (lower is better). YouTube Music lyrics are the
/// ground truth when a provider supplies them; a Unison alternative keyed
/// by the exact queried `video_id` (or ISRC) is the closest existing
/// YouTube-sourced proxy and ranks next — it is *not* relabelled as
/// YouTube Music. Otherwise the spec-named reliable fallbacks
/// (Musixmatch, Apple Music, NetEase, KuGou) outrank generic aggregators.
fn reference_rank(item: &Alternative, query: &LyricsQuery) -> u32 {
    let provider = item.provider.to_ascii_lowercase();
    let video_match = query.video_id.as_deref().is_some_and(|video_id| {
        !video_id.is_empty()
            && (item
                .metadata
                .get("videoId")
                .and_then(Value::as_str)
                .is_some_and(|v| v == video_id)
                || item.source_url.contains(&format!("?v={video_id}"))
                || item.source_url.contains(&format!("video={video_id}")))
    });
    let isrc_match = query.isrc.as_deref().is_some_and(|isrc| {
        !isrc.is_empty()
            && item
                .metadata
                .get("isrc")
                .and_then(Value::as_str)
                .is_some_and(|v| v.eq_ignore_ascii_case(isrc))
    });
    match provider.as_str() {
        "youtube music" | "youtube-music" | "ytmusic" | "youtube" => 0,
        "unison" if video_match => 1,
        "unison" if isrc_match => 2,
        "musixmatch" => 3,
        "apple music" | "applemusic" => 4,
        "netease" | "music163" => 5,
        "kugou" => 6,
        "binimum" => 7,
        "qqmusic" => 8,
        "lrclib" => 9,
        "unison" => 10,
        "azlyrics" => 11,
        _ => 12,
    }
}

fn fnv1a_hex(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn annotate_validation(
    item: &mut Alternative,
    verified: bool,
    word_accuracy: Option<f64>,
    sequence_similarity: Option<f64>,
    reference_provider: Option<&str>,
    grade: &str,
) {
    // Track-identification provenance that survives `!full` cleaning.
    let (title, artist, album) = claimed_identity(item);
    if let Some(title) = title {
        item.metadata
            .entry("track_title".into())
            .or_insert_with(|| Value::String(title));
    }
    if let Some(artist) = artist {
        item.metadata
            .entry("track_artist".into())
            .or_insert_with(|| Value::String(artist));
    }
    if let Some(album) = album {
        item.metadata
            .entry("track_album".into())
            .or_insert_with(|| Value::String(album));
    }
    item.metadata
        .insert("verified".into(), Value::Bool(verified));
    item.metadata
        .insert("validation_grade".into(), Value::String(grade.to_owned()));
    if let Some(value) = word_accuracy {
        item.metadata
            .insert("word_accuracy".into(), serde_json::json!(value));
    }
    if let Some(value) = sequence_similarity {
        item.metadata
            .insert("sequence_similarity".into(), serde_json::json!(value));
    }
    if let Some(provider) = reference_provider {
        item.metadata.insert(
            "reference_provider".into(),
            Value::String(provider.to_owned()),
        );
    }
}

/// Orchestration: pick the ground-truth/fallback reference, validate every
/// other original-language candidate against its *text only* via the core
/// contract (`validation::validate_lyrics_candidate`), and keep only
/// accepted candidates (>=80% word accuracy and >=80% sequence
/// similarity). The reference itself is annotated 100/100. Lyrics, raw and
/// TTML timing payloads are never modified; only `metadata` gains
/// provenance keys. When no suitable reference exists every candidate is
/// passed through marked `verified=false` (never claimed verified). QQ
/// translation/romanization derivatives are excluded from validation and
/// retained unverified. De-duplication is by provider + normalized text.
pub(crate) fn apply_candidate_validation(
    alternatives: &mut Vec<Alternative>,
    query: &LyricsQuery,
    meta: &TrackMeta,
) {
    let reference_idx = alternatives
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            !is_derivative_provider(item.provider)
                && has_lyric_words(&alternative_text(item))
                && alternative_matches_track(item, query, meta)
        })
        .min_by_key(|(_, item)| {
            (
                reference_rank(item, query),
                std::cmp::Reverse(item.priority),
            )
        })
        .map(|(idx, _)| idx);
    let Some(reference_idx) = reference_idx else {
        // Wordless (e.g. punctuation-only) candidates are malformed and are
        // dropped even on the unverified pass-through path.
        alternatives.retain(|item| has_lyric_words(&alternative_text(item)));
        for item in alternatives.iter_mut() {
            annotate_validation(item, false, None, None, None, "unverified");
        }
        return;
    };
    let reference_text = alternative_text(&alternatives[reference_idx]);
    let reference_provider = alternatives[reference_idx].provider.to_owned();
    let reference_key = format!(
        "{}|{}",
        reference_provider,
        fnv1a_hex(&validation::normalize_lyrics_text(&reference_text))
    );
    let mut seen = std::collections::HashSet::from([reference_key]);
    let mut kept = Vec::with_capacity(alternatives.len());
    for (idx, mut item) in alternatives.drain(..).enumerate() {
        if idx == reference_idx {
            annotate_validation(
                &mut item,
                true,
                Some(100.0),
                Some(100.0),
                Some(&reference_provider),
                validation::ValidationGrade::Excellent.as_str(),
            );
            kept.push(item);
            continue;
        }
        if is_derivative_provider(item.provider) {
            if !has_lyric_words(&alternative_text(&item)) {
                continue;
            }
            annotate_validation(&mut item, false, None, None, None, "unverified");
            kept.push(item);
            continue;
        }
        let text = alternative_text(&item);
        if !has_lyric_words(&text) || !alternative_matches_track(&item, query, meta) {
            continue;
        }
        let result = validation::validate_lyrics_candidate(&reference_text, &text);
        if !result.accepted {
            continue;
        }
        let key = format!(
            "{}|{}",
            item.provider,
            fnv1a_hex(&result.normalized_candidate)
        );
        if !seen.insert(key) {
            continue;
        }
        annotate_validation(
            &mut item,
            true,
            Some(result.word_accuracy),
            Some(result.sequence_similarity),
            Some(&reference_provider),
            result.grade.as_str(),
        );
        kept.push(item);
    }
    *alternatives = kept;
}

const CACHE_TTL_HIT: Duration = Duration::from_secs(24 * 60 * 60);
const CACHE_TTL_MISS: Duration = Duration::from_secs(60);
/// Bounded growth ponytail: cache is unbounded today and expires entries by TTL
/// on read. Add an LRU eviction (e.g. `linked-hash-map` or size-capped drain)
/// when a single process resolves tens of thousands of distinct tracks.
const CACHE_MAX_ENTRIES: usize = 512;

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct CacheKey {
    title: String,
    artist: String,
    album: Option<String>,
    duration_ms: Option<u64>,
    video_id: Option<String>,
    isrc: Option<String>,
    spotify_id: Option<String>,
    apple_music_id: Option<String>,
    track_url: Option<String>,
}

impl CacheKey {
    fn from_query(query: &LyricsQuery) -> Self {
        CacheKey {
            title: normalize(&query.title),
            artist: normalize(&query.artist),
            album: query.album.as_ref().map(|a| normalize(a)),
            duration_ms: query.duration_ms,
            video_id: query.video_id.clone(),
            isrc: query.isrc.as_ref().map(|i| i.to_uppercase()),
            spotify_id: query.spotify_id.clone(),
            apple_music_id: query.apple_music_id.clone(),
            track_url: query.track_url.clone(),
        }
    }
}

struct CacheEntry {
    result: Result<Response, String>,
    stored_at: Instant,
}

impl CacheEntry {
    fn is_fresh(&self) -> bool {
        let ttl = match &self.result {
            Ok(_) => CACHE_TTL_HIT,
            Err(_) => CACHE_TTL_MISS,
        };
        self.stored_at.elapsed() < ttl
    }
}

struct CacheState {
    store: Mutex<HashMap<CacheKey, CacheEntry>>,
    pending: Mutex<HashMap<CacheKey, tokio::sync::broadcast::Sender<Result<Response, String>>>>,
}

static CACHE: OnceLock<CacheState> = OnceLock::new();

fn cache_state() -> &'static CacheState {
    CACHE.get_or_init(|| CacheState {
        store: Mutex::new(HashMap::new()),
        pending: Mutex::new(HashMap::new()),
    })
}

fn finalize_response_from_alternatives(
    query: LyricsQuery,
    meta: TrackMeta,
    mut alternatives: Vec<Alternative>,
    errors: Vec<ProviderError>,
) -> Response {
    let mut meta = meta;
    collect_meta_from_alternatives(&alternatives, &mut meta);
    for item in &mut alternatives {
        item.priority = compute_priority(item);
    }
    alternatives.sort_by_key(|item| std::cmp::Reverse(item.priority));
    deduplicate(&mut alternatives, query.full);
    // Validate before the `!full` strip below so accuracy provenance is
    // captured while lyrics are still present (the new metadata keys are
    // not removed by `clean_alternative_metadata`). Per-provider failures
    // were already isolated above (`errors`); validation is pure text.
    apply_candidate_validation(&mut alternatives, &query, &meta);
    let mut providers = BTreeMap::<String, Vec<Alternative>>::new();
    for mut item in alternatives {
        item.priority = compute_priority(&item);
        if !query.full {
            item.lyrics = None;
            item.raw.clear();
            clean_alternative_metadata(&mut item);
        }
        providers
            .entry(item.provider.to_owned())
            .or_default()
            .push(item);
    }
    for values in providers.values_mut() {
        values.sort_by_key(|item| std::cmp::Reverse(item.priority));
    }
    let mut priority_order = providers
        .values()
        .filter_map(|items| items.first())
        .map(|item| PriorityEntry {
            provider: item.provider,
            sync_type: item.sync_type,
            priority: item.priority,
        })
        .collect::<Vec<_>>();
    priority_order.sort_by_key(|entry| std::cmp::Reverse(entry.priority));
    Response {
        query,
        meta,
        priority_order,
        providers,
        errors,
    }
}

/// Network + parse path, unchanged. Callers go through `resolve_lyrics` which
/// wraps this with TTL cache + in-flight coalescing.
pub async fn resolve_uncached(
    client: &Client,
    fast: &Client,
    query: LyricsQuery,
) -> Result<Response, String> {
    resolve_uncached_streaming(client, fast, query, |_| {}).await
}

/// Streaming variant of [`resolve_uncached`]: spawns all providers concurrently
/// onto a `JoinSet` and emits a partial validated `Response` via `on_progress`
/// as each provider returns results.
pub async fn resolve_uncached_streaming<F>(
    client: &Client,
    fast: &Client,
    mut query: LyricsQuery,
    mut on_progress: F,
) -> Result<Response, String>
where
    F: FnMut(Response) + Send,
{
    let mut errors = Vec::new();
    let mut meta = TrackMeta::default();
    let caller_gave_album = query.album.is_some();
    resolve_query_context(fast, &mut query, &mut meta).await?;
    if !caller_gave_album {
        // Keep auto-discovered album in `meta` for display, without letting
        // a single/compilation difference reject valid studio lyrics.
        query.album = None;
    }

    let mut set = tokio::task::JoinSet::new();
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move { fetch_youtube_music(&c, &q).await });
    }
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move { fetch_unison(&c, &q).await });
    }
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move { fetch_lrclib(&c, &q).await });
    }
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move { fetch_binimum(&c, &q).await });
    }
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move { fetch_qqmusic(&c, &q).await });
    }
    {
        let c = client.clone();
        let q = query.clone();
        set.spawn(async move { fetch_kugou(&c, &q).await });
    }

    let mut alternatives = Vec::new();
    while let Some(joined) = set.join_next().await {
        let Ok(result) = joined else {
            continue;
        };
        match result {
            Ok(mut values) => {
                if !values.is_empty() {
                    alternatives.append(&mut values);
                    on_progress(finalize_response_from_alternatives(
                        query.clone(),
                        meta.clone(),
                        alternatives.clone(),
                        errors.clone(),
                    ));
                }
            }
            Err(error) => errors.push(error),
        }
    }
    if !alternatives
        .iter()
        .any(|item| item.provider == "youtube music")
        && let Some((winner_id, mut ytm_alts)) =
            resolve_youtube_music_ground_truth(client, fast, &query, &meta).await
    {
        errors.retain(|error| error.provider != "youtube music");
        if query.video_id.is_none() {
            query.video_id = Some(winner_id);
        }
        alternatives.append(&mut ytm_alts);
    }
    Ok(finalize_response_from_alternatives(
        query,
        meta,
        alternatives,
        errors,
    ))
}

/// Resolve lyrics with an in-memory TTL cache and in-flight request coalescing.
///
/// Hits return instantly without touching any upstream. Misses for the same key
/// issued concurrently share one upstream fetch (the first caller wins, the rest
/// receive its result via a broadcast channel). Negative results (errors) are
/// cached with a short TTL so a dead provider stops being re-hot on every retry.
pub async fn resolve_lyrics(
    client: &Client,
    fast: &Client,
    query: LyricsQuery,
) -> Result<Response, String> {
    resolve_lyrics_streaming(client, fast, query, |_| {}).await
}

/// Same as [`resolve_lyrics`], invoking `on_progress` with partial provider
/// snapshots as each upstream lands on cache misses.
pub async fn resolve_lyrics_streaming<F>(
    client: &Client,
    fast: &Client,
    query: LyricsQuery,
    mut on_progress: F,
) -> Result<Response, String>
where
    F: FnMut(Response) + Send,
{
    use tokio::sync::broadcast::error::RecvError;

    let key = CacheKey::from_query(&query);
    let state = cache_state();

    // Fast path: fresh cached entry (skip the whole context wave + providers).
    {
        let store = state.store.lock().await;
        if let Some(entry) = store.get(&key) {
            if entry.is_fresh() {
                if let Ok(resp) = &entry.result {
                    on_progress(resp.clone());
                }
                return entry.result.clone();
            }
        }
    }

    // Coalescing: join an in-flight fetch for the same key.
    {
        let pending = state.pending.lock().await;
        if let Some(sender) = pending.get(&key) {
            let sender = sender.clone();
            drop(pending);
            let mut rx = sender.subscribe();
            return match rx.recv().await {
                Ok(result) => {
                    if let Ok(resp) = &result {
                        on_progress(resp.clone());
                    }
                    result
                }
                Err(RecvError::Closed) | Err(RecvError::Lagged(_)) => {
                    Err("lyric request cancelled upstream".into())
                }
            };
        }
    }

    // Miss: create a channel, register its sender, fetch, broadcast to any
    // coalesced waiters, then store and return.
    let (tx, _rx) = tokio::sync::broadcast::channel(1);
    {
        let mut pending = state.pending.lock().await;
        pending.insert(key.clone(), tx.clone());
    }
    let result = resolve_uncached_streaming(client, fast, query, on_progress).await;
    let _ = tx.send(result.clone());
    {
        let mut pending = state.pending.lock().await;
        pending.remove(&key);
    }
    {
        let mut store = state.store.lock().await;
        if store.len() >= CACHE_MAX_ENTRIES {
            // Drop the oldest half arbitrarily to bound growth (ponytail: real LRU).
            let keys: Vec<CacheKey> = store.keys().cloned().collect();
            for k in keys.iter().take(keys.len() / 2) {
                store.remove(k);
            }
        }
        store.insert(
            key,
            CacheEntry {
                result: result.clone(),
                stored_at: Instant::now(),
            },
        );
    }
    result
}

pub async fn get_lyrics(query: LyricsQuery) -> Result<Response, String> {
    let client = http_client()?;
    let fast = fast_client()?;
    resolve_lyrics(&client, &fast, query).await
}

fn sync_priority_base(sync: &str) -> u32 {
    match sync {
        "richsync" => 75_000_000,
        "wordsync" => 50_000_000,
        "synced" => 25_000_000,
        _ => 0,
    }
}

pub fn provider_priority_base(provider: &str) -> u32 {
    match provider {
        "youtube music" => 20_000_000,
        "unison" => 18_000_000,
        "binimum" => 15_000_000,
        "qqmusic" => 12_000_000,
        "lrclib" => 9_000_000,
        "kugou" => 6_000_000,
        "qqmusic-romanization" => 4_000_000,
        "qqmusic-translation" => 3_000_000,
        "azlyrics" => 1_000_000,
        _ => 500_000,
    }
}

pub fn compute_priority(item: &Alternative) -> u32 {
    let type_base = sync_priority_base(item.sync_type);
    let provider_base = provider_priority_base(item.provider);
    let confidence = item
        .metadata
        .get("match_confidence")
        .and_then(Value::as_u64)
        .unwrap_or(50)
        .min(100) as u32;
    let vote = item
        .metadata
        .get("userVote")
        .and_then(Value::as_i64)
        .or_else(|| item.metadata.get("effectiveScore").and_then(Value::as_i64))
        .unwrap_or(0)
        .clamp(-100, 1000);
    let vote_bonus = (vote + 100) as u32 * 200;
    let richness_bonus = item.lyrics.as_ref().map_or(0, |lyrics| {
        let timed_words = lyrics.lines.iter().filter(|l| !l.words.is_empty()).count() as u32;
        let has_speakers = u32::from(lyrics.lines.iter().any(|l| l.speaker.is_some()));
        let has_bg = u32::from(
            lyrics
                .lines
                .iter()
                .any(|l| l.is_background || l.words.iter().any(|w| w.is_background)),
        );
        (timed_words.min(200) * 500) + has_speakers * 50_000 + has_bg * 50_000
    });
    let tie = (confidence * 5_000 + vote_bonus + richness_bonus).min(999_999);
    (type_base + provider_base + tie).min(99_999_999)
}

fn unison_confidence(data: &Value, query: &LyricsQuery) -> u8 {
    let id_bonus: u8 = if query
        .video_id
        .as_deref()
        .is_some_and(|v| data["videoId"].as_str() == Some(v))
    {
        30
    } else if query.isrc.as_deref().is_some_and(|isrc| {
        data["isrc"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(isrc))
    }) {
        25
    } else {
        0
    };
    let title = normalize(data["song"].as_str().unwrap_or_default());
    let artist = normalize(data["artist"].as_str().unwrap_or_default());
    let wanted_title = normalize(&query.title);
    let wanted_artist = normalize(&query.artist);
    let title_score = if !wanted_title.is_empty() && title == wanted_title {
        3
    } else if !wanted_title.is_empty()
        && (title.contains(&wanted_title) || wanted_title.contains(&title))
    {
        1
    } else {
        0
    };
    let artist_score = if !wanted_artist.is_empty() && artist == wanted_artist {
        3
    } else if !wanted_artist.is_empty()
        && (artist.contains(&wanted_artist) || wanted_artist.contains(&artist))
    {
        1
    } else {
        0
    };
    let raw_match = data["matchScore"].as_f64().unwrap_or(0.0);
    let provider_score = if raw_match <= 1.0 {
        (raw_match.clamp(0.0, 1.0) * 100.0).round() as u8
    } else {
        raw_match.clamp(0.0, 100.0).round() as u8
    };
    (id_bonus + title_score * 20 + artist_score * 20 + provider_score / 2).min(100)
}

fn unison_rank(item: &Alternative) -> (std::cmp::Reverse<u64>, u8) {
    let score = item
        .metadata
        .get("match_confidence")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let vote = item
        .metadata
        .get("userVote")
        .and_then(Value::as_i64)
        .or_else(|| item.metadata.get("effectiveScore").and_then(Value::as_i64))
        .unwrap_or(0);
    let votes = (vote + 1_000_000) as u64;
    (
        std::cmp::Reverse(score * 1_000_000 + votes),
        sync_rank(item.sync_type),
    )
}

pub fn sync_rank(sync: &str) -> u8 {
    match sync {
        "richsync" => 0,
        "wordsync" => 1,
        "synced" => 2,
        _ => 3,
    }
}

pub fn deduplicate(alternatives: &mut Vec<Alternative>, full: bool) {
    let mut merged = Vec::<Alternative>::new();
    let dedup_key = |item: &Alternative| {
        let Some(lyrics) = item.lyrics.as_ref() else {
            return String::new();
        };
        if full {
            serde_json::to_string(&lyrics.lines).unwrap_or_default()
        } else {
            lyrics
                .lines
                .iter()
                .map(|line| normalize(&line.text))
                .collect::<Vec<_>>()
                .join("\n")
        }
    };
    for mut item in alternatives.drain(..) {
        let key = dedup_key(&item);
        if key.is_empty() {
            continue;
        }
        if let Some(existing) = merged
            .iter_mut()
            .find(|candidate| candidate.provider == item.provider && dedup_key(candidate) == key)
        {
            let sources = existing
                .metadata
                .entry("duplicate_sources".into())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Some(sources) = sources.as_array_mut() {
                sources.push(serde_json::json!({"provider":item.provider,"source_url":item.source_url,"attribution":item.attribution,"format":item.format,"sync_type":item.sync_type}));
            }
            for (k, v) in item.metadata {
                existing.metadata.entry(k).or_insert(v);
            }
            existing
                .metadata
                .entry("duplicate_count".into())
                .and_modify(|v| *v = Value::from(v.as_u64().unwrap_or(1) + 1))
                .or_insert(Value::from(2));
        } else {
            item.metadata
                .insert("duplicate_count".into(), Value::from(1));
            merged.push(item);
        }
    }
    *alternatives = merged;
}

fn build_unison_alternatives(
    data: &Value,
    query: &LyricsQuery,
    fallback_video_id: Option<&str>,
    search_meta: Option<&Value>,
) -> Vec<Alternative> {
    if data["hidden"].as_bool() == Some(true) {
        return Vec::new();
    }
    let Some(raw) = data["lyrics"].as_str() else {
        return Vec::new();
    };
    let video_id = data["videoId"]
        .as_str()
        .or(fallback_video_id)
        .or(query.video_id.as_deref())
        .unwrap_or_default();
    let mut merged_data = data.clone();
    if let (Some(obj), Some(extra)) = (
        merged_data.as_object_mut(),
        search_meta.and_then(Value::as_object),
    ) {
        for (k, v) in extra {
            obj.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    let confidence = unison_confidence(&merged_data, query);
    let mut alternatives = one(
        "unison",
        raw,
        merged_data["song"]
            .as_str()
            .or((!query.title.is_empty()).then_some(query.title.as_str())),
        merged_data["artist"]
            .as_str()
            .or((!query.artist.is_empty()).then_some(query.artist.as_str())),
        merged_data["album"].as_str().or(query.album.as_deref()),
    );
    for alternative in &mut alternatives {
        alternative
            .metadata
            .insert("match_confidence".into(), Value::from(confidence));
        if !video_id.is_empty() {
            alternative.source_url = format!("https://unison.betterlyrics.org/lyrics?v={video_id}");
        }
        for key in [
            "id",
            "videoId",
            "isrc",
            "song",
            "artist",
            "album",
            "duration",
            "variant",
            "userVote",
            "score",
            "effectiveScore",
            "voteCount",
            "confidence",
            "language",
            "matchScore",
            "submitter",
        ] {
            if let Some(value) = merged_data.get(key) {
                alternative.metadata.insert(key.to_owned(), value.clone());
            }
        }
    }
    alternatives
}

async fn fetch_unison_variants(
    client: &Client,
    video_id: &str,
    query: &LyricsQuery,
) -> Result<Vec<Alternative>, ProviderError> {
    let body = get_json(
        client
            .get(format!(
                "https://unison.betterlyrics.org/lyrics/variants/{video_id}"
            ))
            .query(&[("limit", "50")]),
        "unison",
    )
    .await?;
    if body.is_null() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for item in body["data"].as_array().into_iter().flatten().take(50) {
        out.extend(build_unison_alternatives(item, query, Some(video_id), None));
    }
    Ok(out)
}

pub async fn fetch_unison(
    client: &Client,
    query: &LyricsQuery,
) -> Result<Vec<Alternative>, ProviderError> {
    let mut candidates = Vec::new();
    if let Some(video_id) = query.video_id.as_deref().filter(|s| !s.is_empty()) {
        candidates.extend(fetch_unison_variants(client, video_id, query).await?);
        if candidates.is_empty() {
            let body = get_json(
                client
                    .get("https://unison.betterlyrics.org/lyrics")
                    .query(&[("v", video_id)]),
                "unison",
            )
            .await?;
            if body["data"].is_object() {
                candidates.extend(build_unison_alternatives(
                    &body["data"],
                    query,
                    Some(video_id),
                    None,
                ));
            }
        }
    }
    if candidates.is_empty() {
        if let Some(isrc) = query.isrc.as_deref().filter(|s| valid_isrc(s)) {
            let body = get_json(
                client
                    .get("https://unison.betterlyrics.org/lyrics")
                    .query(&[("isrc", isrc)]),
                "unison",
            )
            .await?;
            if let Some(vid) = body["data"]["videoId"].as_str().filter(|s| !s.is_empty()) {
                candidates.extend(fetch_unison_variants(client, vid, query).await?);
            }
            if candidates.is_empty() && body["data"].is_object() {
                candidates.extend(build_unison_alternatives(&body["data"], query, None, None));
            }
        }
    }
    if candidates.is_empty() {
        if let Some(spotify_id) = query.spotify_id.as_deref().filter(|s| !s.is_empty()) {
            let body = get_json(
                client
                    .get("https://unison.betterlyrics.org/lyrics")
                    .query(&[("spotify", spotify_id)]),
                "unison",
            )
            .await?;
            if let Some(vid) = body["data"]["videoId"].as_str().filter(|s| !s.is_empty()) {
                candidates.extend(fetch_unison_variants(client, vid, query).await?);
            }
            if candidates.is_empty() && body["data"].is_object() {
                candidates.extend(build_unison_alternatives(&body["data"], query, None, None));
            }
        }
    }
    if candidates.is_empty() && !query.title.trim().is_empty() && !query.artist.trim().is_empty() {
        let mut params = vec![
            ("song", query.title.as_str().to_owned()),
            ("artist", query.artist.as_str().to_owned()),
        ];
        if let Some(album) = query.album.as_deref().filter(|s| !s.trim().is_empty()) {
            params.push(("album", album.to_owned()));
        }
        if let Some(duration) = query.duration_ms {
            params.push(("duration", ((duration as f64) / 1000.0).round().to_string()));
        }
        let body = get_json(
            client
                .get("https://unison.betterlyrics.org/lyrics")
                .query(&params),
            "unison",
        )
        .await?;
        if let Some(vid) = body["data"]["videoId"].as_str().filter(|s| !s.is_empty()) {
            candidates.extend(fetch_unison_variants(client, vid, query).await?);
        }
        if candidates.is_empty() && body["data"].is_object() {
            candidates.extend(build_unison_alternatives(&body["data"], query, None, None));
        }
    }
    if candidates.is_empty() && (!query.title.trim().is_empty() || !query.artist.trim().is_empty())
    {
        let keyword = format!("{} {}", query.title.trim(), query.artist.trim());
        let found = get_json(
            client
                .get("https://unison.betterlyrics.org/lyrics/search")
                .query(&[("q", keyword.trim())]),
            "unison",
        )
        .await?;
        let mut set = tokio::task::JoinSet::<Result<Vec<Alternative>, ProviderError>>::new();
        for hit in found["data"]
            .as_array()
            .into_iter()
            .flatten()
            .take(5)
            .cloned()
        {
            let Some(id) = hit["videoId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
            else {
                continue;
            };
            let client = client.clone();
            let query = query.clone();
            set.spawn(async move {
                let body = get_json(
                    client
                        .get("https://unison.betterlyrics.org/lyrics")
                        .query(&[("v", id.as_str())]),
                    "unison",
                )
                .await?;
                if body["data"].is_object() {
                    Ok(build_unison_alternatives(
                        &body["data"],
                        &query,
                        Some(&id),
                        Some(&hit),
                    ))
                } else {
                    Ok(Vec::new())
                }
            });
        }
        while let Some(joined) = set.join_next().await {
            if let Ok(Ok(items)) = joined {
                candidates.extend(items);
            }
        }
    }
    candidates.sort_by_key(unison_rank);
    candidates.truncate(1);
    Ok(candidates)
}

pub async fn fetch_lrclib(
    client: &Client,
    query: &LyricsQuery,
) -> Result<Vec<Alternative>, ProviderError> {
    if query.title.trim().is_empty() || query.artist.trim().is_empty() {
        return Ok(Vec::new());
    }
    let duration = query
        .duration_ms
        .map(|ms| ((ms as f64) / 1000.0).round() as u64);
    let mut get_req = client.get("https://lrclib.net/api/get").query(&[
        ("track_name", query.title.as_str()),
        ("artist_name", query.artist.as_str()),
    ]);
    if let Some(album) = query.album.as_deref() {
        get_req = get_req.query(&[("album_name", album)]);
    }
    if let Some(duration) = duration {
        get_req = get_req.query(&[("duration", duration)]);
    }
    let search_req = client.get("https://lrclib.net/api/search").query(&[
        ("track_name", query.title.as_str()),
        ("artist_name", query.artist.as_str()),
    ]);
    let (get_res, search_res) =
        tokio::join!(get_json(get_req, "lrclib"), get_json(search_req, "lrclib"));
    let mut record = match get_res {
        Ok(v) => v,
        Err(err) => {
            if let Ok(found) = &search_res {
                if !found.is_null() {
                    Value::Null
                } else {
                    return Err(err);
                }
            } else {
                return Err(err);
            }
        }
    };
    let search_match = search_res.ok().and_then(|found| {
        let wanted_title = normalize_folded(&query.title);
        let wanted_artist = normalize_folded(&query.artist);
        let p_artist = normalize_folded(primary_artist(&query.artist));
        let wanted_secs = duration.map(|d| d as f64);
        let mut matches = found
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| {
                let same_title = item["trackName"]
                    .as_str()
                    .is_some_and(|s| normalize_folded(s) == wanted_title);
                let same_artist = item["artistName"].as_str().is_some_and(|s| {
                    let norm = normalize_folded(s);
                    norm == wanted_artist
                        || norm.contains(&wanted_artist)
                        || wanted_artist.contains(&norm)
                        || (!p_artist.is_empty()
                            && (norm.contains(&p_artist) || p_artist.contains(&norm)))
                });
                let same_duration = wanted_secs.is_none_or(|target| {
                    item["duration"]
                        .as_f64()
                        .is_some_and(|secs| (secs - target).abs() <= 8.0)
                });
                let has_any = item["lyricsfile"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
                    || item["syncedLyrics"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty())
                    || item["plainLyrics"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty());
                same_title && same_artist && same_duration && has_any
            })
            .cloned()
            .collect::<Vec<_>>();
        matches.sort_by_key(|item| {
            (
                u8::from(item["hasWordSync"].as_bool() != Some(true)),
                u8::from(
                    item["syncedLyrics"]
                        .as_str()
                        .is_none_or(|s| s.trim().is_empty()),
                ),
            )
        });
        matches.into_iter().next()
    });
    let get_has_lyrics = !record.is_null()
        && (record["lyricsfile"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
            || record["syncedLyrics"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
            || record["plainLyrics"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()));
    if !get_has_lyrics {
        if let Some(matched) = search_match {
            record = matched;
        } else {
            // Deeper search: retry LRCLib with stripped title + primary artist when
            // featured credits or multi-artist commas blocked exact search.
            let p_artist = primary_artist(&query.artist);
            let base_title = strip_parens(&query.title);
            let clean_title = base_title.trim();
            if p_artist != query.artist.trim() || clean_title != query.title.trim() {
                if let Ok(found) = get_json(
                    client
                        .get("https://lrclib.net/api/search")
                        .query(&[("track_name", clean_title), ("artist_name", p_artist)]),
                    "lrclib",
                )
                .await
                {
                    let wanted_title = normalize(clean_title);
                    let wanted_artist = normalize(p_artist);
                    let wanted_secs = duration.map(|d| d as f64);
                    let mut matches: Vec<Value> = found
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|item| {
                            let same_title = item["trackName"]
                                .as_str()
                                .is_some_and(|s| normalize(s) == wanted_title);
                            let same_artist = item["artistName"].as_str().is_some_and(|s| {
                                let norm = normalize(s);
                                !norm.is_empty()
                                    && (norm.contains(&wanted_artist)
                                        || wanted_artist.contains(&norm))
                            });
                            let same_duration = wanted_secs.is_none_or(|target| {
                                item["duration"]
                                    .as_f64()
                                    .is_some_and(|secs| (secs - target).abs() <= 8.0)
                            });
                            let has_any = item["lyricsfile"]
                                .as_str()
                                .is_some_and(|s| !s.trim().is_empty())
                                || item["syncedLyrics"]
                                    .as_str()
                                    .is_some_and(|s| !s.trim().is_empty())
                                || item["plainLyrics"]
                                    .as_str()
                                    .is_some_and(|s| !s.trim().is_empty());
                            same_title && same_artist && same_duration && has_any
                        })
                        .cloned()
                        .collect();
                    matches.sort_by_key(|item| {
                        (
                            u8::from(item["hasWordSync"].as_bool() != Some(true)),
                            u8::from(
                                item["syncedLyrics"]
                                    .as_str()
                                    .is_none_or(|s| s.trim().is_empty()),
                            ),
                        )
                    });
                    if let Some(deep) = matches.into_iter().next() {
                        record = deep;
                    }
                }
            }
        }
    } else if record["hasWordSync"].as_bool() != Some(true) {
        if let Some(matched) = search_match.filter(|m| m["hasWordSync"].as_bool() == Some(true)) {
            record = matched;
        }
    }
    if record.is_null() {
        return Ok(Vec::new());
    }
    let mut results = Vec::new();
    let record_url = record["id"]
        .as_u64()
        .map(|id| format!("https://lrclib.net/api/get/{id}"));
    let mut has_synced_or_rich = false;
    if let Some(yaml) = record["lyricsfile"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
    {
        let parsed = one(
            "lrclib",
            yaml,
            record["trackName"].as_str().or(Some(&query.title)),
            record["artistName"].as_str().or(Some(&query.artist)),
            record["albumName"].as_str().or(query.album.as_deref()),
        );
        for mut a in parsed {
            if a.sync_type == "richsync" || a.sync_type == "wordsync" || a.sync_type == "synced" {
                has_synced_or_rich = true;
            }
            if let Some(url) = record_url.as_ref() {
                a.source_url = url.clone();
            }
            if let Some(id) = record.get("id") {
                a.metadata.insert("id".into(), id.clone());
            }
            if let Some(ws) = record.get("hasWordSync") {
                a.metadata.insert("has_word_sync".into(), ws.clone());
            }
            results.push(a);
        }
    }
    if query.full || !has_synced_or_rich {
        for (field, expected) in [("syncedLyrics", "synced"), ("plainLyrics", "plain")] {
            if field == "plainLyrics" && !query.full && !results.is_empty() {
                break;
            }
            if let Some(raw) = record[field].as_str().filter(|s| !s.trim().is_empty()) {
                results.extend(
                    one(
                        "lrclib",
                        raw,
                        record["trackName"].as_str().or(Some(&query.title)),
                        record["artistName"].as_str().or(Some(&query.artist)),
                        record["albumName"].as_str().or(query.album.as_deref()),
                    )
                    .into_iter()
                    .map(|mut a| {
                        a.sync_type = expected;
                        if let Some(url) = record_url.as_ref() {
                            a.source_url = url.clone();
                        }
                        if let Some(id) = record.get("id") {
                            a.metadata.insert("id".into(), id.clone());
                        }
                        a.priority = compute_priority(&a);
                        a
                    }),
                );
            }
        }
    }
    Ok(results)
}

pub async fn fetch_binimum(
    client: &Client,
    query: &LyricsQuery,
) -> Result<Vec<Alternative>, ProviderError> {
    let isrc = query
        .isrc
        .as_deref()
        .filter(|s| valid_isrc(s))
        .map(str::to_owned);
    let mut api_candidates = Vec::new();

    let api_fut = async {
        let mut value = Value::Null;
        if let Some(isrc) = isrc.as_deref() {
            value = get_json(
                client
                    .get("https://lyrics-api.binimum.org/")
                    .query(&[("isrc", isrc)]),
                "binimum",
            )
            .await
            .unwrap_or(Value::Null);
        }
        let has_results = value["results"].as_array().is_some_and(|a| !a.is_empty());
        if !has_results && !query.title.trim().is_empty() && !query.artist.trim().is_empty() {
            let mut request = client.get("https://lyrics-api.binimum.org/").query(&[
                ("track", query.title.as_str()),
                ("artist", query.artist.as_str()),
            ]);
            if let Some(album) = query.album.as_deref() {
                request = request.query(&[("album", album)]);
            }
            if let Some(duration) = query.duration_ms {
                request = request.query(&[("duration", (duration / 1000).to_string())]);
            }
            value = get_json(request, "binimum").await.unwrap_or(Value::Null);
            let still_empty = value["results"].as_array().is_none_or(|a| a.is_empty());
            if still_empty {
                let p_artist = primary_artist(&query.artist);
                let base_title = strip_parens(&query.title);
                let clean_title = base_title.trim();
                if p_artist != query.artist.trim() || clean_title != query.title.trim() {
                    let retry = client
                        .get("https://lyrics-api.binimum.org/")
                        .query(&[("track", clean_title), ("artist", p_artist)]);
                    value = get_json(retry, "binimum").await.unwrap_or(Value::Null);
                }
            }
        }
        let mut results: Vec<Value> = value["results"]
            .as_array()
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        // Prefer word-level richsync TTML over line-synced or plain entries.
        results.sort_by_key(|r| match r["timing_type"].as_str() {
            Some("word") => 0u8,
            Some("line") => 1u8,
            _ => 2u8,
        });
        let mut set = tokio::task::JoinSet::new();
        for result in results.into_iter().take(5) {
            let Some(url) = result["lyricsUrl"]
                .as_str()
                .filter(|u| is_safe_https_url(u))
                .map(str::to_owned)
            else {
                continue;
            };
            let client = client.clone();
            let query = query.clone();
            set.spawn(async move {
                let response = send_retry(client.get(&url), "binimum").await?;
                if response.status() == StatusCode::NOT_FOUND {
                    return Ok(Vec::new());
                }
                if !response.status().is_success() {
                    return Err(ProviderError {
                        provider: "binimum",
                        message: format!("lyrics HTTP {}", response.status()),
                    });
                }
                let raw =
                    String::from_utf8_lossy(&bounded_body(response, "binimum").await?).into_owned();
                let res_title = result["track_name"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| (!query.title.is_empty()).then_some(query.title.as_str()));
                let res_artist = result["artist_name"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| (!query.artist.is_empty()).then_some(query.artist.as_str()));
                let res_album = result["album_name"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .or(query.album.as_deref());
                let mut found = one("binimum", &raw, res_title, res_artist, res_album);
                for item in &mut found {
                    if let Some(timing) = result["timing_type"].as_str() {
                        item.metadata
                            .insert("timing_type".into(), Value::String(timing.into()));
                    }
                    if let Some(isrc_val) = result["isrc"].as_str().filter(|s| valid_isrc(s)) {
                        item.metadata
                            .insert("isrc".into(), Value::String(isrc_val.to_owned()));
                    }
                    item.source_url = url.clone();
                }
                Ok(found)
            });
        }
        let mut out = Vec::new();
        while let Some(joined) = set.join_next().await {
            if let Ok(Ok(found)) = joined {
                out.extend(found);
            }
        }
        out
    };

    let lrc_red_fut = async {
        let mut isrc_found = isrc.clone();
        if isrc_found.is_none()
            && (!query.title.trim().is_empty() || !query.artist.trim().is_empty())
        {
            let full_kw = format!("{} {}", query.title.trim(), query.artist.trim());
            let base_title = strip_parens(&query.title);
            let clean_title = base_title.trim();
            let p_artist = primary_artist(&query.artist);
            let deep_kw = format!("{clean_title} {p_artist}");
            let wanted_title = normalize_folded(&query.title);
            let wanted_artist = normalize_folded(&query.artist);
            let p_wanted_artist = normalize_folded(p_artist);
            let mut queries: Vec<&str> = Vec::new();
            for q in [full_kw.trim(), deep_kw.trim(), clean_title] {
                if !q.is_empty() && !queries.contains(&q) {
                    queries.push(q);
                }
            }
            for q in queries {
                let search = get_json(
                    client.get("https://lrc.red/search.json").query(&[("q", q)]),
                    "binimum",
                )
                .await?;
                let hit = search["hits"].as_array().into_iter().flatten().find(|hit| {
                    let hit_title = normalize_folded(hit["title"].as_str().unwrap_or_default());
                    let hit_artist = normalize_folded(hit["artist"].as_str().unwrap_or_default());
                    let title_ok = wanted_title.is_empty() || hit_title == wanted_title;
                    let artist_ok = wanted_artist.is_empty()
                        || hit_artist.contains(&wanted_artist)
                        || wanted_artist.contains(&hit_artist)
                        || (!p_wanted_artist.is_empty()
                            && (hit_artist.contains(&p_wanted_artist)
                                || p_wanted_artist.contains(&hit_artist)));
                    title_ok && artist_ok && hit["isrc"].as_str().is_some_and(valid_isrc)
                });
                if let Some(found_isrc) = hit.and_then(|h| h["isrc"].as_str()) {
                    isrc_found = Some(found_isrc.to_owned());
                    break;
                }
            }
        }
        let Some(isrc_str) = isrc_found else {
            return Ok(Vec::new());
        };
        let track = get_json(
            client.get(format!("https://lrc.red/s/{isrc_str}.json")),
            "binimum",
        )
        .await?;
        let Some(title) = track["title"].as_str() else {
            return Ok(Vec::new());
        };
        let artist = track["artist"].as_str().unwrap_or(&query.artist);
        let album = track["album"].as_str().or(query.album.as_deref());
        let fetch_ext = |ext: &'static str| {
            let client = client.clone();
            let isrc_str = isrc_str.clone();
            async move {
                let response = send_retry(
                    client.get(format!("https://lrc.red/s/{isrc_str}.{ext}")),
                    "binimum",
                )
                .await?;
                if response.status() == StatusCode::NOT_FOUND {
                    return Ok(None);
                }
                if !response.status().is_success() {
                    return Err(ProviderError {
                        provider: "binimum",
                        message: format!("{ext} HTTP {}", response.status()),
                    });
                }
                let raw =
                    String::from_utf8_lossy(&bounded_body(response, "binimum").await?).into_owned();
                Ok(Some((ext, raw)))
            }
        };
        let has_lrc = !track["files"]["lrc"].is_null();
        let (ttml_res, lrc_res) = tokio::join!(fetch_ext("ttml"), async {
            if has_lrc {
                fetch_ext("lrc").await
            } else {
                Ok(None)
            }
        });
        let mut alternatives = Vec::new();
        for res in [ttml_res, lrc_res] {
            if let Some((extension, raw)) = res? {
                let mut found = one("binimum", &raw, Some(title), Some(artist), album);
                for item in &mut found {
                    item.source_url = format!("https://lrc.red/s/{isrc_str}.{extension}");
                    item.metadata
                        .insert("isrc".into(), Value::String(isrc_str.clone()));
                    item.metadata
                        .insert("duration_seconds".into(), track["duration"].clone());
                    item.metadata
                        .insert("language".into(), track["language"].clone());
                    item.metadata
                        .insert("songwriters".into(), track["songwriters"].clone());
                    item.metadata
                        .insert("lrc_red_sync".into(), track["sync"].clone());
                    item.metadata.insert("page".into(), track["page"].clone());
                    item.metadata.insert(
                        "file_url".into(),
                        Value::String(format!("https://lrc.red/s/{isrc_str}.{extension}")),
                    );
                }
                alternatives.append(&mut found);
            }
        }
        Ok(alternatives)
    };

    let (api_res, lrc_res) = tokio::join!(api_fut, lrc_red_fut);
    api_candidates.extend(api_res);
    match lrc_res {
        Ok(lrc_items) => api_candidates.extend(lrc_items),
        Err(_) if !api_candidates.is_empty() => {}
        Err(err) => return Err(err),
    }
    Ok(api_candidates)
}

fn fold_latin_diacritic(ch: char) -> char {
    match ch {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ĥ' | 'ħ' => 'h',
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' => 's',
        'ţ' | 'ť' | 'ŧ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        other => other,
    }
}

fn normalize(value: &str) -> String {
    // Drop decorative parenthesized / bracketed suffixes ("(Remastered 2009)",
    // "[Deluxe]", "(Live)") and featuring credits ("feat. X", "ft. X", "x Guest")
    // so the clean title/artist matches upstream catalogs. Mirrors what QQ Music
    // already does via normalize(strip_parens(title)); folding it in here makes
    // every provider benefit instead of only QQ.
    let stripped = strip_parens(value);
    let without_feat = FEAT_ARTIST.replace_all(&stripped, "").trim().to_owned();
    without_feat
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn normalize_folded(value: &str) -> String {
    normalize(value).chars().map(fold_latin_diacritic).collect()
}

fn is_safe_https_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = authority.split(':').next().unwrap_or_default();
    !host.is_empty()
        && !host.eq_ignore_ascii_case("localhost")
        && host.contains('.')
        && host.parse::<IpAddr>().is_err()
        && !host.starts_with('[')
}

async fn kugou_json(response: reqwest::Response) -> Result<Value, ProviderError> {
    let body = String::from_utf8_lossy(&bounded_body(response, "kugou").await?).into_owned();
    let body = body.trim();
    let body = body
        .strip_prefix("callback(")
        .or_else(|| body.strip_prefix("jsonp("))
        .unwrap_or(body);
    let body = body
        .strip_suffix(");")
        .or_else(|| body.strip_suffix(')'))
        .unwrap_or(body);
    serde_json::from_str(body).map_err(|e| provider_error("kugou", e))
}

/// YouTube Music (InnerTube `WEB_REMIX`) ground-truth lyrics.
///
/// Protocol (live-verified against music.youtube.com): `POST /next` with a
/// `videoId` returns watch tabs; the "Lyrics" tab carries a `MPLY…` browse
/// id; `POST /browse` with that id returns a `musicDescriptionShelfRenderer`
/// whose description runs hold the plain lyric text. This needs only the
/// track's own `video_id` (vey-lrc queries derive it from the playing
/// track), so the returned text is for that exact recording; the queried
/// title/artist are stamped as its claimed identity and re-checked by
/// `alternative_matches_track`. Any failure (no tab, bot-gate, timeout)
/// yields `Ok(vec![])` or an isolated `Err`, never aborting other providers.
const YTM_API_KEY: &str = "AIzaSyAO_FJ2SlqU8Q4STEHLGCilw_Y9_11qcW8";
const YTM_CLIENT_VERSION: &str = "1.20250310.01.00";
const YTM_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
     AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

async fn ytm_post(client: &Client, endpoint: &str, body: Value) -> Result<Value, ProviderError> {
    let request = client
        .post(format!(
            "https://music.youtube.com/youtubei/v1/{endpoint}?prettyPrint=false&key={YTM_API_KEY}"
        ))
        .header("User-Agent", YTM_USER_AGENT)
        .header("x-youtube-client-name", "67")
        .header("x-youtube-client-version", YTM_CLIENT_VERSION)
        .header("Origin", "https://music.youtube.com")
        .header("Referer", "https://music.youtube.com/")
        .json(&body);
    get_json(request, "youtube music").await
}

/// Find the "Lyrics" watch-tab browse id (`MPLY…`) anywhere in a `/next`
/// response, tolerating both `watchNextTabbedResultsRenderer.tabs[]` and
/// legacy `watchEndpointTabs[]` layouts (both nest `tabRenderer` objects).
fn find_youtube_music_lyrics_browse_id(value: &Value) -> Option<String> {
    match value {
        Value::Object(map) => {
            if let Some(tab) = map.get("tabRenderer")
                && tab
                    .pointer("/title")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t.eq_ignore_ascii_case("lyrics"))
                && let Some(id) = tab
                    .pointer("/endpoint/browseEndpoint/browseId")
                    .and_then(Value::as_str)
                    .filter(|id| id.starts_with("MPLY"))
            {
                return Some(id.to_owned());
            }
            map.values().find_map(find_youtube_music_lyrics_browse_id)
        }
        Value::Array(items) => items.iter().find_map(find_youtube_music_lyrics_browse_id),
        _ => None,
    }
}

fn innertube_runs_text(value: &Value) -> String {
    if let Some(text) = value.get("simpleText").and_then(Value::as_str) {
        return text.to_owned();
    }
    value
        .get("runs")
        .and_then(Value::as_array)
        .map(|runs| {
            runs.iter()
                .filter_map(|run| run.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

/// Find the lyric text in a `/browse` response: the first
/// `musicDescriptionShelfRenderer` description runs (see protocol above).
fn find_music_description_text(value: &Value) -> Option<String> {
    match value {
        Value::Object(map) => {
            if let Some(renderer) = map.get("musicDescriptionShelfRenderer")
                && let Some(description) = renderer.get("description")
            {
                let text = innertube_runs_text(description);
                if !text.trim().is_empty() {
                    return Some(text);
                }
            }
            map.values().find_map(find_music_description_text)
        }
        Value::Array(items) => items.iter().find_map(find_music_description_text),
        _ => None,
    }
}

fn is_valid_video_id(value: &str) -> bool {
    value.len() == 11
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub async fn fetch_youtube_music(
    client: &Client,
    query: &LyricsQuery,
) -> Result<Vec<Alternative>, ProviderError> {
    let Some(video_id) = query
        .video_id
        .as_deref()
        .filter(|v| is_valid_video_id(v.trim()))
    else {
        return Ok(Vec::new());
    };
    let context = serde_json::json!({
        "client": {
            "clientName": "WEB_REMIX",
            "clientVersion": YTM_CLIENT_VERSION,
            "hl": "en",
            "gl": "US",
            "originalUrl": "https://music.youtube.com"
        },
        "user": { "lockedSafetyMode": false }
    });
    let next = ytm_post(
        client,
        "next",
        serde_json::json!({ "context": context, "videoId": video_id }),
    )
    .await?;
    let Some(browse_id) = find_youtube_music_lyrics_browse_id(&next) else {
        return Ok(Vec::new());
    };
    let context = serde_json::json!({
        "client": {
            "clientName": "WEB_REMIX",
            "clientVersion": YTM_CLIENT_VERSION,
            "hl": "en",
            "gl": "US",
            "originalUrl": "https://music.youtube.com"
        },
        "user": { "lockedSafetyMode": false }
    });
    let browse = ytm_post(
        client,
        "browse",
        serde_json::json!({ "context": context, "browseId": browse_id }),
    )
    .await?;
    let Some(text) = find_music_description_text(&browse) else {
        return Ok(Vec::new());
    };
    let text = text.trim();
    if !has_lyric_words(text) {
        return Ok(Vec::new());
    }
    // YouTube Music serves prose placeholders when a song has no lyrics;
    // never let one become a "verified" reference.
    let lowered = text.to_lowercase();
    if lowered.starts_with("lyrics not available") || lowered.starts_with("no lyrics") {
        return Ok(Vec::new());
    }
    let title = (!query.title.trim().is_empty()).then_some(query.title.trim());
    let artist = (!query.artist.trim().is_empty()).then_some(query.artist.trim());
    let mut alternatives = one("youtube music", text, title, artist, query.album.as_deref());
    for item in &mut alternatives {
        item.source_url = format!("https://music.youtube.com/watch?v={video_id}");
        item.metadata
            .insert("videoId".into(), Value::String(video_id.to_owned()));
    }
    Ok(alternatives)
}

pub async fn fetch_kugou(
    client: &Client,
    query: &LyricsQuery,
) -> Result<Vec<Alternative>, ProviderError> {
    if query.title.trim().is_empty() || query.artist.trim().is_empty() {
        return Ok(Vec::new());
    }
    let keyword = format!("{} - {}", query.title.trim(), query.artist.trim());
    let search = send_retry(
        client
            .get("https://mobileservice.kugou.com/api/v3/search/song")
            .query(&[
                ("version", "9108"),
                ("plat", "0"),
                ("pagesize", "8"),
                ("showtype", "0"),
                ("keyword", keyword.as_str()),
            ]),
        "kugou",
    )
    .await?;
    if !search.status().is_success() {
        return Err(ProviderError {
            provider: "kugou",
            message: format!("search HTTP {}", search.status()),
        });
    }
    let value = kugou_json(search).await?;
    let title = normalize(&query.title);
    let artist = normalize(&query.artist);
    let songs = value.pointer("/data/info").and_then(Value::as_array);
    let mut matched_hashes: Vec<String> = Vec::new();
    if let Some(songs) = songs {
        for exact_artist in [true, false] {
            for song in songs.iter().take(8) {
                let same_title = song["songname"]
                    .as_str()
                    .is_some_and(|s| normalize(s) == title);
                let same_artist = song["singername"].as_str().is_some_and(|s| {
                    let norm = normalize(s);
                    if exact_artist {
                        norm == artist
                    } else {
                        !norm.is_empty() && (norm.contains(&artist) || artist.contains(&norm))
                    }
                });
                let same_duration = query.duration_ms.is_none_or(|d| {
                    song["duration"]
                        .as_f64()
                        .is_some_and(|s| (s * 1000.0 - d as f64).abs() <= 8000.0)
                });
                if same_title
                    && same_artist
                    && same_duration
                    && let Some(hash) = song["hash"]
                        .as_str()
                        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    && !matched_hashes.iter().any(|seen| seen == hash)
                {
                    matched_hashes.push(hash.to_owned());
                }
            }
        }
    }
    let mut picked: Option<(String, String)> = None;
    for hash in matched_hashes.iter().take(3) {
        let response = send_retry(
            client.get("https://lyrics.kugou.com/search").query(&[
                ("ver", "1"),
                ("man", "yes"),
                ("client", "pc"),
                ("hash", hash.as_str()),
            ]),
            "kugou",
        )
        .await?;
        if !response.status().is_success() {
            return Err(ProviderError {
                provider: "kugou",
                message: format!("lyrics search HTTP {}", response.status()),
            });
        }
        let candidates = kugou_json(response).await?;
        if let Some(candidate) = candidates["candidates"].as_array().and_then(|v| v.first())
            && let Some(id) = candidate["id"]
                .as_u64()
                .map(|n| n.to_string())
                .or_else(|| candidate["id"].as_str().map(str::to_owned))
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            && let Some(accesskey) = candidate["accesskey"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() < 512)
        {
            picked = Some((id, accesskey.to_owned()));
            break;
        }
    }
    if picked.is_none() {
        let mut req = client.get("https://lyrics.kugou.com/search").query(&[
            ("ver", "1"),
            ("man", "yes"),
            ("client", "pc"),
            ("keyword", keyword.as_str()),
        ]);
        if let Some(d) = query.duration_ms {
            req = req.query(&[("duration", d.to_string())]);
        }
        let response = send_retry(req, "kugou").await?;
        if response.status().is_success() {
            let candidates = kugou_json(response).await?;
            if let Some(candidate) = candidates["candidates"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|c| {
                    let s_ok = c["song"]
                        .as_str()
                        .is_none_or(|s| s.trim().is_empty() || normalize(s) == title);
                    let a_ok = c["singer"].as_str().is_none_or(|a| {
                        let norm = normalize(a);
                        norm.is_empty() || norm.contains(&artist) || artist.contains(&norm)
                    });
                    s_ok && a_ok
                })
                && let Some(id) = candidate["id"]
                    .as_u64()
                    .map(|n| n.to_string())
                    .or_else(|| candidate["id"].as_str().map(str::to_owned))
                    .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                && let Some(accesskey) = candidate["accesskey"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() < 512)
            {
                picked = Some((id, accesskey.to_owned()));
            }
        }
    }
    let Some((id, accesskey)) = picked else {
        return Ok(Vec::new());
    };
    let response = send_retry(
        client.get("https://lyrics.kugou.com/download").query(&[
            ("fmt", "lrc"),
            ("charset", "utf8"),
            ("client", "pc"),
            ("ver", "1"),
            ("id", id.as_str()),
            ("accesskey", &accesskey),
        ]),
        "kugou",
    )
    .await?;
    if !response.status().is_success() {
        return Err(ProviderError {
            provider: "kugou",
            message: format!("lyrics download HTTP {}", response.status()),
        });
    }
    let value = kugou_json(response).await?;
    let Some(content) = value["content"].as_str() else {
        return Ok(Vec::new());
    };
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(content)
        .map_err(|e| provider_error("kugou", e))?;
    if decoded.len() > 2_000_000 {
        return Err(ProviderError {
            provider: "kugou",
            message: "decoded lyrics too large".into(),
        });
    }
    let raw = if decoded.starts_with(&[0x78, 0x9c]) || decoded.starts_with(&[0x78, 0xda]) {
        let mut decompressed = Vec::new();
        ZlibDecoder::new(decoded.as_slice())
            .take(2_000_001)
            .read_to_end(&mut decompressed)
            .map_err(|e| provider_error("kugou", e))?;
        if decompressed.len() > 2_000_000 {
            return Err(ProviderError {
                provider: "kugou",
                message: "decoded lyrics too large".into(),
            });
        }
        String::from_utf8_lossy(&decompressed).into_owned()
    } else {
        String::from_utf8_lossy(&decoded).into_owned()
    };
    let mut alternatives = one(
        "kugou",
        &raw,
        Some(&query.title),
        Some(&query.artist),
        query.album.as_deref(),
    );
    for item in &mut alternatives {
        item.source_url = format!("https://lyrics.kugou.com/download?id={id}");
    }
    Ok(alternatives)
}

fn qq_json(body: &[u8]) -> Result<Value, ProviderError> {
    let text = String::from_utf8_lossy(body);
    let trimmed = text.trim();
    let trimmed = trimmed
        .strip_prefix("MusicJsonCallback(")
        .or_else(|| trimmed.strip_prefix("callback("))
        .unwrap_or(trimmed);
    let trimmed = trimmed
        .strip_suffix(");")
        .or_else(|| trimmed.strip_suffix(')'))
        .unwrap_or(trimmed);
    serde_json::from_str(trimmed).map_err(|error| provider_error("qqmusic", error))
}

fn strip_parens(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut depth = 0usize;
    for ch in value.chars() {
        match ch {
            '(' | '[' | '（' => depth += 1,
            ')' | ']' | '）' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

pub async fn fetch_qqmusic(
    client: &Client,
    query: &LyricsQuery,
) -> Result<Vec<Alternative>, ProviderError> {
    if query.title.trim().is_empty() || query.artist.trim().is_empty() {
        return Ok(Vec::new());
    }
    let keyword = format!("{} {}", query.title.trim(), query.artist.trim());
    let mut songs = Vec::new();
    for term in [keyword.as_str(), query.title.trim()] {
        let search_res = send_retry(
            client
                .get("https://c.y.qq.com/splcloud/fcgi-bin/smartbox_new.fcg")
                .header("Referer", "https://y.qq.com/")
                .query(&[("format", "json"), ("key", term)]),
            "qqmusic",
        )
        .await?;
        if !search_res.status().is_success() {
            return Err(ProviderError {
                provider: "qqmusic",
                message: format!("HTTP {}", search_res.status()),
            });
        }
        let value = qq_json(&bounded_body(search_res, "qqmusic").await?)?;
        songs = value["data"]["song"]["itemlist"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if !songs.is_empty() {
            break;
        }
    }
    let wanted_title = normalize(&query.title);
    let wanted_base_title = normalize(&strip_parens(&query.title));
    let wanted_artist = normalize(&query.artist);
    let mut candidates = songs
        .iter()
        .filter(|song| {
            let raw_title = song["name"]
                .as_str()
                .or_else(|| song["songname"].as_str())
                .unwrap_or_default();
            let title = normalize(raw_title);
            let base_title = normalize(&strip_parens(raw_title));
            let title_ok = title == wanted_title
                || (!wanted_base_title.is_empty() && base_title == wanted_base_title);
            let singers: Vec<&str> = if let Some(arr) = song["singer"].as_array() {
                arr.iter().filter_map(|s| s["name"].as_str()).collect()
            } else if let Some(s) = song["singer"].as_str() {
                s.split(['/', '、', ',', '&']).map(str::trim).collect()
            } else {
                Vec::new()
            };
            let joined = normalize(&singers.join(""));
            let artist_ok = joined.contains(&wanted_artist)
                || wanted_artist.contains(&joined)
                || singers.iter().any(|s| {
                    let norm = normalize(s);
                    !norm.is_empty()
                        && (wanted_artist.contains(&norm) || norm.contains(&wanted_artist))
                });
            title_ok && artist_ok
        })
        .collect::<Vec<_>>();
    candidates.sort_by_key(|song| {
        let raw_title = song["name"]
            .as_str()
            .or_else(|| song["songname"].as_str())
            .unwrap_or_default();
        let title = normalize(raw_title);
        u8::from(title != wanted_title)
    });
    let mut set = tokio::task::JoinSet::new();
    for (idx, song) in candidates.into_iter().take(4).enumerate() {
        let Some(songmid) = song["mid"]
            .as_str()
            .or_else(|| song["songmid"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
        else {
            continue;
        };
        let songid = song["id"]
            .as_u64()
            .or_else(|| song["songid"].as_u64())
            .or_else(|| song["id"].as_str().and_then(|s| s.parse::<u64>().ok()));
        let song_title = song["name"]
            .as_str()
            .or_else(|| song["songname"].as_str())
            .map(str::to_owned);
        let song_album = song["albumname"].as_str().map(str::to_owned);
        let client = client.clone();
        let query = query.clone();
        set.spawn(async move {
            let fcg_fut = async {
                let res = send_retry(
                    client
                        .get("https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg")
                        .header("Referer", "https://y.qq.com/")
                        .query(&[
                            ("format", "json"),
                            ("songmid", songmid.as_str()),
                            ("pcachetime", "0"),
                            ("g_tk", "5381"),
                            ("loginUin", "0"),
                            ("hostUin", "0"),
                            ("inCharset", "utf8"),
                            ("outCharset", "utf-8"),
                            ("notice", "0"),
                            ("platform", "yqq"),
                            ("needNewCode", "0"),
                        ]),
                    "qqmusic",
                )
                .await
                .ok()?;
                if !res.status().is_success() {
                    return None;
                }
                let bytes = bounded_body(res, "qqmusic").await.ok()?;
                qq_json(&bytes).ok()
            };
            let musicu_body = serde_json::json!({
                "music.musichallSong.PlayLyricInfo.GetPlayLyricInfo": {
                    "module": "music.musichallSong.PlayLyricInfo",
                    "method": "GetPlayLyricInfo",
                    "param": {
                        "songMID": songmid,
                        "songID": songid.unwrap_or(0),
                        "qrc": 0,
                        "trans": 1,
                        "roma": 1,
                        "crypt": 0
                    }
                }
            });
            let musicu_fut = async {
                let resp = client
                    .post("https://u.y.qq.com/cgi-bin/musicu.fcg")
                    .header("Referer", "https://y.qq.com/")
                    .json(&musicu_body)
                    .send()
                    .await
                    .ok()?;
                if !resp.status().is_success() {
                    return None;
                }
                let bytes = bounded_body(resp, "qqmusic").await.ok()?;
                let json = qq_json(&bytes).ok()?;
                let data = &json["music.musichallSong.PlayLyricInfo.GetPlayLyricInfo"]["data"];
                data.is_object().then(|| data.clone())
            };
            let (fcg_opt, musicu_opt) = tokio::join!(fcg_fut, musicu_fut);
            let payload = fcg_opt
                .filter(|p| p["lyric"].as_str().is_some_and(|s| !s.is_empty()))
                .or(musicu_opt)
                .unwrap_or(Value::Null);
            let mut alternatives = Vec::new();
            for (field, provider_name) in [
                ("lyric", "qqmusic"),
                ("trans", "qqmusic-translation"),
                ("roma", "qqmusic-romanization"),
            ] {
                if let Some(encoded) = payload[field].as_str().filter(|s| !s.is_empty()) {
                    let decoded = base64::engine::general_purpose::STANDARD
                        .decode(encoded)
                        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(encoded));
                    let Ok(raw_bytes) = decoded else {
                        continue;
                    };
                    let raw = String::from_utf8_lossy(&raw_bytes);
                    let mut parsed = one(
                        provider_name,
                        &raw,
                        song_title.as_deref().or(Some(&query.title)),
                        Some(&query.artist),
                        song_album.as_deref().or(query.album.as_deref()),
                    );
                    if let Some(mut item) = parsed.pop() {
                        item.source_url = format!("https://y.qq.com/n/ryqq/songDetail/{songmid}");
                        item.metadata
                            .insert("songmid".into(), Value::String(songmid.clone()));
                        if let Some(id) = songid {
                            item.metadata.insert("songid".into(), Value::from(id));
                        }
                        alternatives.push(item);
                    }
                }
            }
            (idx, alternatives)
        });
    }
    let mut ranked = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok((idx, alts)) = joined {
            if !alts.is_empty() {
                ranked.push((idx, alts));
            }
        }
    }
    ranked.sort_by_key(|(idx, _)| *idx);
    Ok(ranked
        .into_iter()
        .next()
        .map(|(_, alts)| alts)
        .unwrap_or_default())
}

const MAX_PROVIDER_BODY: usize = 2_000_000;

async fn send_retry(
    request: reqwest::RequestBuilder,
    provider: &'static str,
) -> Result<reqwest::Response, ProviderError> {
    let mut last_error = None;
    for attempt in 0..3 {
        let response = match request
            .try_clone()
            .ok_or_else(|| provider_error(provider, "request cannot be retried"))?
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => {
                last_error = Some(error.to_string());
                if attempt < 2 {
                    tokio::time::sleep(Duration::from_millis(150 * (attempt + 1))).await;
                    continue;
                }
                break;
            }
        };
        let status = response.status();
        if status != StatusCode::TOO_MANY_REQUESTS && !status.is_server_error() {
            return Ok(response);
        }
        if attempt == 2 {
            return Ok(response);
        }
        let delay = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .map(|seconds| Duration::from_secs(seconds.min(2)))
            .unwrap_or_else(|| Duration::from_millis(150 * (attempt + 1)));
        tokio::time::sleep(delay).await;
    }
    Err(ProviderError {
        provider,
        message: last_error.unwrap_or_else(|| "request failed".into()),
    })
}

async fn bounded_body(
    mut response: reqwest::Response,
    provider: &'static str,
) -> Result<Vec<u8>, ProviderError> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_PROVIDER_BODY as u64)
    {
        return Err(provider_error(provider, "response exceeds 2 MB limit"));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| provider_error(provider, error))?
    {
        if body.len() + chunk.len() > MAX_PROVIDER_BODY {
            return Err(provider_error(provider, "response exceeds 2 MB limit"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn get_json(
    request: reqwest::RequestBuilder,
    provider: &'static str,
) -> Result<Value, ProviderError> {
    let response = send_retry(request, provider).await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(Value::Null);
    }
    if !response.status().is_success() {
        return Err(ProviderError {
            provider,
            message: format!("HTTP {}", response.status()),
        });
    }
    let body = bounded_body(response, provider).await?;
    serde_json::from_slice(&body).map_err(|error| provider_error(provider, error))
}

fn provider_error(provider: &'static str, error: impl std::fmt::Display) -> ProviderError {
    ProviderError {
        provider,
        message: error.to_string(),
    }
}

pub fn valid_isrc(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 12
        && bytes[..2].iter().all(u8::is_ascii_alphabetic)
        && bytes[2..5].iter().all(u8::is_ascii_alphanumeric)
        && bytes[5..].iter().all(u8::is_ascii_digit)
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn format_ttml_clock(ms: u64) -> String {
    let minutes = ms / 60_000;
    let seconds = (ms % 60_000) / 1000;
    let millis = ms % 1000;
    if minutes > 0 {
        format!("{minutes}:{seconds:02}.{millis:03}")
    } else {
        format!("{seconds}.{millis:03}s")
    }
}

pub fn to_ttml(lyrics: &ParsedLyrics, sync_type: &str, source_format: &str) -> String {
    let timing = match sync_type {
        "richsync" | "wordsync" => "Word",
        "synced" => "Line",
        _ => "None",
    };
    let mut xml = format!(
        r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" xmlns:ttp="http://www.w3.org/ns/ttml#parameter" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" xmlns:composer="https://composer.betterlyrics.org/ttml" ttp:timeBase="media" itunes:timing="{timing}">"#
    );
    let mut agents = Vec::<String>::new();
    for line in &lyrics.lines {
        if let Some(speaker) = line.speaker.as_deref().filter(|s| !s.is_empty()) {
            if !agents.iter().any(|a| a == speaker) {
                agents.push(speaker.to_owned());
            }
        }
        for word in &line.words {
            if let Some(speaker) = word.speaker.as_deref().filter(|s| !s.is_empty()) {
                if !agents.iter().any(|a| a == speaker) {
                    agents.push(speaker.to_owned());
                }
            }
        }
    }
    if lyrics.title.is_some()
        || lyrics.artist.is_some()
        || lyrics.album.is_some()
        || !agents.is_empty()
    {
        xml.push_str("<head><metadata>");
        if let Some(title) = lyrics.title.as_deref().filter(|s| !s.trim().is_empty()) {
            xml.push_str("<ttm:title>");
            xml.push_str(&xml_escape(title));
            xml.push_str("</ttm:title>");
        }
        if let Some(artist) = lyrics.artist.as_deref().filter(|s| !s.trim().is_empty()) {
            xml.push_str(&format!(
                r#"<composer:meta key="artists" value="{}"/>"#,
                xml_escape(artist)
            ));
        }
        if let Some(album) = lyrics.album.as_deref().filter(|s| !s.trim().is_empty()) {
            xml.push_str(&format!(
                r#"<composer:meta key="album" value="{}"/>"#,
                xml_escape(album)
            ));
        }
        for (idx, name) in agents.iter().enumerate() {
            xml.push_str(&format!(
                r#"<ttm:agent xml:id="v{}"><ttm:name>{}</ttm:name></ttm:agent>"#,
                idx + 1,
                xml_escape(name)
            ));
        }
        xml.push_str("</metadata></head>");
    }
    xml.push_str("<body><div>");
    for (idx, line) in lyrics.lines.iter().enumerate() {
        xml.push_str("<p");
        if let Some(start_ms) = line.start_ms {
            let inferred_end = line
                .end_ms
                .or_else(|| {
                    lyrics
                        .lines
                        .get(idx + 1)
                        .and_then(|next| next.start_ms)
                        .filter(|&next_start| next_start >= start_ms)
                })
                .or_else(|| {
                    line.words.last().and_then(|w| {
                        let abs = if source_format == "qrc" && w.start_ms < start_ms {
                            w.end_ms.map(|e| start_ms.saturating_add(e))
                        } else {
                            w.end_ms
                        };
                        abs.filter(|&end| end >= start_ms)
                    })
                })
                .unwrap_or_else(|| start_ms.saturating_add(3000));
            xml.push_str(&format!(
                r#" begin="{}" end="{}""#,
                format_ttml_clock(start_ms),
                format_ttml_clock(inferred_end)
            ));
        }
        if let Some(speaker) = line.speaker.as_deref() {
            if let Some(pos) = agents.iter().position(|a| a == speaker) {
                xml.push_str(&format!(r#" ttm:agent="v{}""#, pos + 1));
            }
        }
        if line.is_background {
            xml.push_str(r#" ttm:role="x-bg""#);
        }
        xml.push('>');
        if line.words.is_empty() {
            xml.push_str(&xml_escape(&line.text));
        } else {
            let line_start = line.start_ms.unwrap_or(0);
            for (w_idx, word) in line.words.iter().enumerate() {
                if w_idx > 0 {
                    xml.push(' ');
                }
                let abs_start = if source_format == "qrc" && word.start_ms < line_start {
                    line_start.saturating_add(word.start_ms)
                } else {
                    word.start_ms
                };
                let abs_end = word
                    .end_ms
                    .map(|end| {
                        if source_format == "qrc" && word.start_ms < line_start {
                            line_start.saturating_add(end)
                        } else {
                            end
                        }
                    })
                    .or_else(|| {
                        line.words.get(w_idx + 1).map(|next| {
                            if source_format == "qrc" && next.start_ms < line_start {
                                line_start.saturating_add(next.start_ms)
                            } else {
                                next.start_ms
                            }
                        })
                    })
                    .or_else(|| line.end_ms.filter(|&end| end >= abs_start))
                    .unwrap_or_else(|| abs_start.saturating_add(300));
                xml.push_str(&format!(
                    r#"<span begin="{}" end="{}""#,
                    format_ttml_clock(abs_start),
                    format_ttml_clock(abs_end)
                ));
                if word.is_background && !line.is_background {
                    xml.push_str(r#" ttm:role="x-bg""#);
                }
                xml.push('>');
                xml.push_str(&xml_escape(&word.text));
                xml.push_str("</span>");
            }
        }
        xml.push_str("</p>");
    }
    xml.push_str("</div></body></tt>");
    xml
}

pub fn one(
    provider: &'static str,
    raw: &str,
    title: Option<&str>,
    artist: Option<&str>,
    album: Option<&str>,
) -> Vec<Alternative> {
    parse(raw)
        .map(|(source_format, sync_type, lines)| {
            let mut metadata = BTreeMap::<String, Value>::new();
            metadata.insert(
                "source_format".into(),
                Value::String(source_format.to_owned()),
            );
            if source_format == "lyricsfile" {
                if let Some(lang) = extract_lyricsfile_language(raw) {
                    metadata.insert("language".into(), Value::String(lang));
                }
            }
            if source_format == "ttml" {
                if let Ok(document) = roxmltree::Document::parse(raw) {
                    for node in document.descendants().filter(|node| node.is_element()) {
                        let name = node.tag_name().name();
                        if matches!(name, "title" | "name" | "songwriter") {
                            let text = node.text().unwrap_or_default().trim();
                            if !text.is_empty() {
                                metadata
                                    .entry(name.to_owned())
                                    .and_modify(|value| {
                                        if let Some(items) = value.as_array_mut() {
                                            items.push(Value::String(text.to_owned()));
                                        }
                                    })
                                    .or_insert_with(|| {
                                        Value::Array(vec![Value::String(text.to_owned())])
                                    });
                            }
                        }
                        if name == "meta" {
                            if let (Some(key), Some(value)) =
                                (node.attribute("key"), node.attribute("value"))
                            {
                                metadata.insert(key.to_owned(), Value::String(value.to_owned()));
                            }
                        }
                    }
                }
            }
            let lyrics = ParsedLyrics {
                title: title.map(str::to_owned),
                artist: artist.map(str::to_owned),
                album: album.map(str::to_owned),
                lines,
            };
            let ttml = if source_format == "ttml" {
                raw.to_owned()
            } else {
                to_ttml(&lyrics, sync_type, source_format)
            };
            let mut item = Alternative {
                provider,
                source_url: provider_url(provider).to_owned(),
                attribution: provider,
                license: license_for(provider),
                sync_type,
                priority: 0,
                format: "ttml",
                ttml,
                raw: raw.to_owned(),
                lyrics: Some(lyrics),
                metadata,
            };
            item.priority = compute_priority(&item);
            vec![item]
        })
        .unwrap_or_default()
}

fn license_for(provider: &str) -> &'static str {
    match provider {
        "lrc.red" => {
            "lrc.red states API access; lyric-specific redistribution/training terms not established"
        }
        "azlyrics" => "copyrighted lyrics; access and redistribution restrictions apply",
        "qqmusic" | "qqmusic-translation" | "qqmusic-romanization" => {
            "QQ Music terms apply; redistribution/training rights not established"
        }
        "lrclib" => {
            "service is open/free; individual lyric rights and attribution remain with contributors"
        }
        "binimum" => {
            "source record/license metadata must be checked; no blanket redistribution/training grant"
        }
        "unison" => "Unison license and attribution vary by contribution; preserve record metadata",
        _ => "upstream terms apply; redistribution and ML training rights unverified",
    }
}

pub fn provider_url(provider: &str) -> &'static str {
    match provider {
        "lrclib" => "https://lrclib.net/",
        "binimum" => "https://lyrics-api.binimum.org/",
        "lrc.red" => "https://lrc.red/",
        "unison" => "https://unison.betterlyrics.org/",
        "youtube music" => "https://music.youtube.com/",
        "qqmusic" | "qqmusic-translation" | "qqmusic-romanization" => "https://y.qq.com/",
        "azlyrics" => "https://www.azlyrics.com/",
        _ => "",
    }
}

fn unquote_yaml(raw: &str) -> String {
    let s = raw.trim();
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        s[1..s.len() - 1].replace("''", "'")
    } else if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s[1..s.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
            .replace("\\n", "\n")
            .replace("\\t", "\t")
    } else {
        s.to_owned()
    }
}

fn extract_lyricsfile_language(raw: &str) -> Option<String> {
    let mut in_meta = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == "metadata:" {
            in_meta = true;
            continue;
        }
        if in_meta {
            if !line.starts_with(' ') && !line.starts_with('\t') && !trimmed.is_empty() {
                break;
            }
            if let Some(val) = trimmed.strip_prefix("language:") {
                let lang = unquote_yaml(val);
                if !lang.is_empty() && lang != "null" {
                    return Some(lang);
                }
            }
        }
    }
    None
}

fn parse_lyricsfile_yaml(raw: &str) -> Option<(&'static str, &'static str, Vec<LyricLine>)> {
    if !raw.trim_start().starts_with("version:") || !raw.contains("lines:") {
        return None;
    }
    let mut lines_out = Vec::<LyricLine>::new();
    let mut current_line: Option<LyricLine> = None;
    let mut current_word: Option<(String, Option<u64>, Option<u64>)> = None;
    let mut in_lines = false;
    let mut words_key_indent: Option<usize> = None;

    let flush_word = |word: &mut Option<(String, Option<u64>, Option<u64>)>,
                      line: &mut Option<LyricLine>| {
        if let (Some((text, Some(start_ms), end_ms)), Some(l)) = (word.take(), line.as_mut()) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                l.words.push(LyricWord {
                    start_ms,
                    end_ms,
                    speaker: l.speaker.clone(),
                    is_background: l.is_background,
                    text: trimmed.to_owned(),
                });
            }
        }
    };
    let flush_line = |line: &mut Option<LyricLine>,
                      word: &mut Option<(String, Option<u64>, Option<u64>)>,
                      out: &mut Vec<LyricLine>| {
        flush_word(word, line);
        if let Some(l) = line.take() {
            if !l.text.trim().is_empty() || !l.words.is_empty() {
                out.push(l);
            }
        }
    };

    for raw_line in raw.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !in_lines {
            if trimmed == "lines:" {
                in_lines = true;
            }
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start().len();
        if indent == 0 && !trimmed.starts_with('-') {
            break;
        }
        if let Some(after_dash) = trimmed.strip_prefix('-') {
            let item = after_dash.trim_start();
            if words_key_indent.is_some_and(|w_indent| indent >= w_indent) && current_line.is_some()
            {
                flush_word(&mut current_word, &mut current_line);
                current_word = Some((String::new(), None, None));
                if let Some((k, v)) = item.split_once(':') {
                    if let Some(w) = current_word.as_mut() {
                        match k.trim() {
                            "text" => w.0 = unquote_yaml(v),
                            "start_ms" => w.1 = v.trim().parse().ok(),
                            "end_ms" => w.2 = v.trim().parse().ok(),
                            _ => {}
                        }
                    }
                }
                continue;
            }
            flush_line(&mut current_line, &mut current_word, &mut lines_out);
            words_key_indent = None;
            current_line = Some(LyricLine {
                start_ms: None,
                end_ms: None,
                speaker: None,
                is_background: false,
                text: String::new(),
                words: Vec::new(),
            });
            if let Some((k, v)) = item.split_once(':') {
                if let Some(l) = current_line.as_mut() {
                    match k.trim() {
                        "text" => l.text = unquote_yaml(v).trim().to_owned(),
                        "start_ms" => l.start_ms = v.trim().parse().ok(),
                        "end_ms" => l.end_ms = v.trim().parse().ok(),
                        "speaker" | "part" | "agent" => {
                            let val = unquote_yaml(v);
                            if !val.is_empty() && val != "null" {
                                l.speaker = Some(val);
                            }
                        }
                        "background" | "is_background" => l.is_background = v.trim() == "true",
                        _ => {}
                    }
                }
            }
            continue;
        }
        if trimmed == "words:" {
            words_key_indent = Some(indent);
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if words_key_indent.is_some_and(|w_indent| indent > w_indent) && current_word.is_some()
            {
                if let Some(w) = current_word.as_mut() {
                    match k.trim() {
                        "text" => w.0 = unquote_yaml(v),
                        "start_ms" => w.1 = v.trim().parse().ok(),
                        "end_ms" => w.2 = v.trim().parse().ok(),
                        _ => {}
                    }
                }
            } else if let Some(l) = current_line.as_mut() {
                words_key_indent = None;
                match k.trim() {
                    "text" => l.text = unquote_yaml(v).trim().to_owned(),
                    "start_ms" => l.start_ms = v.trim().parse().ok(),
                    "end_ms" => l.end_ms = v.trim().parse().ok(),
                    "speaker" | "part" | "agent" => {
                        let val = unquote_yaml(v);
                        if !val.is_empty() && val != "null" {
                            l.speaker = Some(val);
                        }
                    }
                    "background" | "is_background" => l.is_background = v.trim() == "true",
                    "words" => words_key_indent = Some(indent),
                    _ => {}
                }
            }
        }
    }
    flush_line(&mut current_line, &mut current_word, &mut lines_out);
    if lines_out.is_empty() {
        return None;
    }
    let sync = if lines_out.iter().any(|l| !l.words.is_empty()) {
        "richsync"
    } else if lines_out.iter().any(|l| l.start_ms.is_some()) {
        "synced"
    } else {
        "plain"
    };
    Some(("lyricsfile", sync, lines_out))
}

pub fn parse(raw: &str) -> Option<(&'static str, &'static str, Vec<LyricLine>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(parsed) = parse_lyricsfile_yaml(trimmed) {
        return Some(parsed);
    }
    if QRC_LINE.is_match(trimmed) {
        let mut lines = Vec::new();
        for capture in QRC_LINE.captures_iter(trimmed) {
            let start_ms = capture.get(1)?.as_str().parse::<u64>().ok()?;
            let content = capture.get(3)?.as_str();
            let words = QRC_WORD
                .captures_iter(content)
                .filter_map(|word| {
                    let tag = word.get(0)?;
                    let relative = word.get(1)?.as_str().parse::<u64>().ok()?;
                    let next = QRC_WORD
                        .find_at(content, tag.end())
                        .map(|m| m.start())
                        .unwrap_or(content.len());
                    let text = content[tag.end()..next].trim();
                    let duration = word.get(2)?.as_str().parse::<u64>().ok()?;
                    (!text.is_empty()).then(|| LyricWord {
                        start_ms: relative,
                        end_ms: Some(relative.saturating_add(duration)),
                        speaker: None,
                        is_background: false,
                        text: text.to_owned(),
                    })
                })
                .collect::<Vec<_>>();
            let text = QRC_WORD.replace_all(content, "").to_string();
            if !text.trim().is_empty() {
                lines.push(LyricLine {
                    start_ms: Some(start_ms),
                    end_ms: Some(
                        start_ms.saturating_add(capture.get(2)?.as_str().parse::<u64>().ok()?),
                    ),
                    speaker: None,
                    is_background: false,
                    text: text.trim().to_owned(),
                    words,
                });
            }
        }
        return (!lines.is_empty()).then_some(("qrc", "richsync", lines));
    }
    if trimmed.starts_with("{\\\\rtf") {
        let plain =
            Regex::new(r"\\\\(?:par|line)\\b|\\\\'[0-9a-fA-F]{2}|\\\\[a-zA-Z]+-?\\d* ?|[{}]")
                .ok()?
                .replace_all(trimmed, " ");
        let plain = plain.replace("\\r", "").replace("\\n", "");
        return parse(&plain);
    }
    if trimmed.starts_with("<") {
        if let Ok(doc) = roxmltree::Document::parse(trimmed) {
            let mut lines = Vec::new();
            let mut agent_names = BTreeMap::new();
            for agent in doc
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "agent")
            {
                if let Some(id) = agent.attribute(("http://www.w3.org/XML/1998/namespace", "id")) {
                    let name = agent
                        .descendants()
                        .filter(|n| n.is_text())
                        .filter_map(|n| n.text())
                        .collect::<String>()
                        .trim()
                        .to_owned();
                    if !name.is_empty() {
                        agent_names.insert(id.to_owned(), name);
                    }
                }
            }
            let is_non_lyric_role = |node: roxmltree::Node<'_, '_>| {
                node.ancestors().filter(|a| a.is_element()).any(|a| {
                    a.attribute(("http://www.w3.org/ns/ttml#metadata", "role"))
                        .is_some_and(|role| {
                            role.contains("x-translation") || role.contains("x-roman")
                        })
                })
            };
            for node in doc
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "p")
            {
                if is_non_lyric_role(node) {
                    continue;
                }
                let text = node
                    .descendants()
                    .filter(|n| n.is_text() && !is_non_lyric_role(*n))
                    .filter_map(|n| n.text())
                    .collect::<String>()
                    .trim()
                    .to_owned();
                if text.is_empty() {
                    continue;
                }
                let agent = node
                    .attribute(("http://www.w3.org/ns/ttml#metadata", "agent"))
                    .map(|id| id.trim_start_matches('#'))
                    .and_then(|id| agent_names.get(id))
                    .cloned();
                let is_background = node
                    .attribute(("http://www.w3.org/ns/ttml#metadata", "role"))
                    .is_some_and(|role| role.contains("x-bg"));
                let words: Vec<LyricWord> = node
                    .descendants()
                    .filter(|n| {
                        n.is_element()
                            && n.tag_name().name() == "span"
                            && !is_non_lyric_role(*n)
                            && !n.children().any(|child| {
                                child.is_element()
                                    && child.tag_name().name() == "span"
                                    && child.attribute("begin").is_some()
                            })
                    })
                    .filter_map(|n| {
                        let start_ms = n.attribute("begin").and_then(parse_clock)?;
                        let word_text = n
                            .descendants()
                            .filter(|d| d.is_text() && !is_non_lyric_role(*d))
                            .filter_map(|d| d.text())
                            .collect::<String>();
                        let text = word_text.trim();
                        if text.is_empty() {
                            return None;
                        }
                        let end_ms = n.attribute("end").and_then(parse_clock).or_else(|| {
                            n.attribute("dur")
                                .and_then(parse_clock)
                                .map(|duration| start_ms.saturating_add(duration))
                        });
                        let speaker = n
                            .attribute(("http://www.w3.org/ns/ttml#metadata", "agent"))
                            .map(|id| id.trim_start_matches('#'))
                            .and_then(|id| agent_names.get(id))
                            .cloned()
                            .or_else(|| agent.clone());
                        let is_background =
                            n.ancestors().filter(|ancestor| ancestor.is_element()).any(
                                |ancestor| {
                                    ancestor
                                        .attribute(("http://www.w3.org/ns/ttml#metadata", "role"))
                                        .is_some_and(|role| role.contains("x-bg"))
                                },
                            ) || is_background;
                        Some(LyricWord {
                            start_ms,
                            end_ms,
                            speaker,
                            is_background,
                            text: text.to_owned(),
                        })
                    })
                    .collect();
                let start = node
                    .attribute("begin")
                    .and_then(parse_clock)
                    .or_else(|| words.first().map(|w| w.start_ms));
                let end = node
                    .attribute("end")
                    .and_then(parse_clock)
                    .or_else(|| {
                        node.attribute("dur")
                            .and_then(parse_clock)
                            .zip(start)
                            .map(|(duration, start)| start.saturating_add(duration))
                    })
                    .or_else(|| words.last().and_then(|w| w.end_ms));
                lines.push(LyricLine {
                    start_ms: start,
                    end_ms: end,
                    speaker: agent,
                    is_background,
                    text,
                    words,
                });
            }
            if !lines.is_empty() {
                let sync = if lines.iter().any(|l| !l.words.is_empty()) {
                    "richsync"
                } else if lines.iter().any(|l| l.start_ms.is_some()) {
                    "synced"
                } else {
                    "plain"
                };
                return Some(("ttml", sync, lines));
            }
        }
        return None;
    }
    if LRC_LINE.is_match(trimmed) {
        let mut lines = Vec::new();
        for line in trimmed.lines() {
            let mut rest = line.trim();
            let mut timestamps = Vec::new();
            while let Some(mat) = LRC_LINE.find(rest) {
                if mat.start() != 0 {
                    break;
                }
                timestamps.push(parse_lrc_time(mat.as_str()));
                rest = rest[mat.end()..].trim_start();
            }
            if timestamps.is_empty() || rest.is_empty() {
                continue;
            }
            let words = ELRC_WORD
                .captures_iter(rest)
                .filter_map(|c| {
                    let tag = c.get(0)?.as_str();
                    let start_ms = parse_lrc_time(tag.strip_prefix('<')?.strip_suffix('>')?);
                    let idx = c.get(0)?.end();
                    let end = ELRC_WORD
                        .find_at(rest, idx)
                        .map(|m| m.start())
                        .unwrap_or(rest.len());
                    let text = rest[idx..end].trim();
                    let next_start = ELRC_WORD.find_at(rest, idx).and_then(|next| {
                        let tag = next.as_str().trim_matches(['<', '>']);
                        parse_lrc_time(tag).into()
                    });
                    (!text.is_empty()).then(|| LyricWord {
                        start_ms,
                        end_ms: next_start,
                        speaker: None,
                        is_background: false,
                        text: text.to_owned(),
                    })
                })
                .collect::<Vec<_>>();
            let text = ELRC_WORD.replace_all(rest, "").trim().to_string();
            for start_ms in timestamps {
                lines.push(LyricLine {
                    start_ms: Some(start_ms),
                    end_ms: None,
                    speaker: None,
                    is_background: false,
                    text: text.clone(),
                    words: words.clone(),
                });
            }
        }
        lines.sort_by_key(|line| line.start_ms);
        if lines.is_empty() {
            return None;
        }
        let rich = lines.iter().any(|l| !l.words.is_empty());
        return Some((
            if rich { "elrc" } else { "lrc" },
            if rich { "wordsync" } else { "synced" },
            lines,
        ));
    }
    let lines = trimmed
        .lines()
        .filter(|s| !s.trim().is_empty())
        .map(|text| LyricLine {
            start_ms: None,
            end_ms: None,
            speaker: None,
            is_background: false,
            text: text.trim().into(),
            words: Vec::new(),
        })
        .collect::<Vec<_>>();
    (!lines.is_empty()).then_some(("plain", "plain", lines))
}

pub fn parse_lrc_time(tag: &str) -> u64 {
    let value = tag.trim_matches(['[', ']', '<', '>']).replace(',', ".");
    let mut parts = value.split(':');
    let minutes = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let seconds_str = parts.next().unwrap_or("0");
    let millis = if let Some(frac_str) = parts.next() {
        let secs = seconds_str.parse::<u64>().unwrap_or(0);
        let frac = format!("0.{frac_str}").parse::<f64>().unwrap_or(0.0);
        secs * 1000 + (frac * 1000.0).round() as u64
    } else {
        (seconds_str.parse::<f64>().unwrap_or(0.0) * 1000.0).round() as u64
    };
    minutes * 60_000 + millis
}

pub fn parse_clock(value: &str) -> Option<u64> {
    let trimmed = value.trim();
    if let Some(ms) = trimmed.strip_suffix("ms") {
        return Some(ms.trim().parse::<f64>().ok()?.round().max(0.0) as u64);
    }
    let value = trimmed.strip_suffix('s').unwrap_or(trimmed).trim();
    let parts: Vec<&str> = value.split(':').collect();
    match parts.as_slice() {
        [seconds] => Some((seconds.parse::<f64>().ok()? * 1000.0).round().max(0.0) as u64),
        [minutes, seconds] => Some(
            minutes.parse::<u64>().ok()? * 60_000
                + (seconds.parse::<f64>().ok()? * 1000.0).round().max(0.0) as u64,
        ),
        [hours, minutes, seconds] => Some(
            hours.parse::<u64>().ok()? * 3_600_000
                + minutes.parse::<u64>().ok()? * 60_000
                + (seconds.parse::<f64>().ok()? * 1000.0).round().max(0.0) as u64,
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_provider_variants_and_word_timing() {
        let result = one(
            "lrclib",
            "[00:01.00]<00:01.20>Hello <00:01.50>world",
            None,
            None,
            None,
        );
        assert_eq!(result[0].sync_type, "wordsync");
        assert_eq!(result[0].lyrics.as_ref().unwrap().lines[0].words.len(), 2);
        assert_eq!(
            result[0].lyrics.as_ref().unwrap().lines[0].start_ms,
            Some(1000)
        );
    }

    #[test]
    fn parses_qq_qrc_relative_word_times() {
        let (_, sync, lines) = parse("[1000,3000](0,500,0)Hello(500,700,0) world").unwrap();
        assert_eq!(sync, "richsync");
        assert_eq!(lines[0].start_ms, Some(1000));
        assert_eq!(lines[0].words[0].start_ms, 0);
        assert_eq!(lines[0].words[1].start_ms, 500);
        assert_eq!(lines[0].words[0].end_ms, Some(500));
    }

    #[test]
    fn ttml_preserves_singers_background_and_timing_metadata() {
        let raw = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" xmlns:composer="https://composer.betterlyrics.org/ttml"><head><metadata><ttm:agent xml:id="v1"><ttm:name>Lead</ttm:name></ttm:agent><composer:meta key="isrc" value="USRC17607839"/></metadata></head><body><p begin="1.000s" end="2.000s" ttm:agent="v1"><span begin="1.000s" end="1.500s">Hi</span><span ttm:role="x-bg"><span begin="1.500s" end="2.000s">oh</span></span></p></body></tt>"#;
        let item = one("unison", raw, None, None, None).pop().unwrap();
        let lyrics = item.lyrics.as_ref().unwrap();
        assert_eq!(lyrics.lines[0].speaker.as_deref(), Some("Lead"));
        assert_eq!(lyrics.lines[0].end_ms, Some(2000));
        assert!(lyrics.lines[0].words.iter().any(|word| word.is_background));
        assert_eq!(item.metadata["isrc"], "USRC17607839");
    }

    #[test]
    fn dedup_only_merges_within_provider() {
        let mut results = one("lrclib", "[00:01.00]Hello", None, None, None);
        let mut extra = one("lrclib", "[00:01.00]Hello", None, None, None);
        extra[0]
            .metadata
            .insert("isrc".into(), Value::String("RUA1D2669815".into()));
        results.append(&mut extra);
        deduplicate(&mut results, false);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].metadata["isrc"], "RUA1D2669815");
    }

    #[test]
    fn dedup_collapses_same_text_across_sync_levels_in_compact_mode() {
        let mut results = one("binimum", "[00:01.00]Hello", None, None, None);
        results.extend(one(
            "binimum",
            "[00:01.05]<00:01.10>Hello",
            None,
            None,
            None,
        ));
        results.sort_by_key(|item| sync_rank(item.sync_type));
        deduplicate(&mut results, false);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].sync_type, "wordsync");
    }

    #[test]
    fn dedup_does_not_merge_word_timing_variants() {
        let mut results = one("lrclib", "[00:01.00]Hello", None, None, None);
        results.extend(one("unison", "[00:01.00]<00:01.20>Hello", None, None, None));
        deduplicate(&mut results, true);
        assert_eq!(results.len(), 2);
    }

    #[test]
    fn converts_lrc_qrc_and_plain_to_valid_ttml() {
        let lrc_item = one(
            "lrclib",
            "[00:01.00]Line one\n[00:05.00]Line two",
            Some("T"),
            None,
            None,
        )
        .pop()
        .unwrap();
        assert_eq!(lrc_item.format, "ttml");
        assert_eq!(lrc_item.metadata["source_format"], "lrc");
        let reparsed = parse(&lrc_item.ttml).unwrap();
        assert_eq!(reparsed.0, "ttml");
        assert_eq!(reparsed.2.len(), 2);
        assert_eq!(reparsed.2[0].start_ms, Some(1000));
        assert_eq!(reparsed.2[0].end_ms, Some(5000));

        let qrc_item = one(
            "qqmusic",
            "[1000,3000](0,500,0)Hi(500,700,0)ya",
            None,
            None,
            None,
        )
        .pop()
        .unwrap();
        assert_eq!(qrc_item.format, "ttml");
        assert_eq!(qrc_item.metadata["source_format"], "qrc");
        let reparsed_qrc = parse(&qrc_item.ttml).unwrap();
        assert_eq!(reparsed_qrc.1, "richsync");
        assert_eq!(reparsed_qrc.2[0].words[0].start_ms, 1000);
        assert_eq!(reparsed_qrc.2[0].words[1].start_ms, 1500);

        let plain_item = one("lrclib", "Hello", None, None, None).pop().unwrap();
        assert_eq!(plain_item.format, "ttml");
        assert_eq!(plain_item.metadata["source_format"], "plain");
        assert_eq!(parse(&plain_item.ttml).unwrap().1, "plain");
    }

    #[test]
    fn parses_qq_jsonp_and_strips_parens() {
        let v = qq_json(br#"MusicJsonCallback({"retcode":0});"#).unwrap();
        assert_eq!(v["retcode"], 0);
        assert_eq!(
            strip_parens("Never Gonna Give You Up (2022 Remaster)").trim(),
            "Never Gonna Give You Up"
        );
    }

    #[test]
    fn ttml_only_default_omits_lyrics_and_raw() {
        let mut item = one("lrclib", "[00:01.00]Hello", Some("T"), Some("A"), None)
            .pop()
            .unwrap();
        item.lyrics = None;
        item.raw.clear();
        let json = serde_json::to_value(item).unwrap();
        assert!(json.get("raw").is_none());
        assert!(json.get("lyrics").is_none());
        assert_eq!(json["format"], "ttml");
        assert!(json["ttml"].as_str().unwrap().contains("<tt "));
        assert_eq!(json["provider"], "lrclib");
    }

    #[test]
    fn priority_orders_by_sync_type_then_provider_within_bounds() {
        let unison_rich = one(
            "unison",
            r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><p begin="1s" end="2s"><span begin="1s" end="2s">Hi</span></p></body></tt>"#,
            None,
            None,
            None,
        )
        .pop()
        .unwrap();
        let binimum_rich = one(
            "binimum",
            r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><p begin="1s" end="2s"><span begin="1s" end="2s">Hi</span></p></body></tt>"#,
            None,
            None,
            None,
        )
        .pop()
        .unwrap();
        let unison_plain = one("unison", "Just plain", None, None, None).pop().unwrap();
        let qq_synced = one("qqmusic", "[00:01.00]Synced", None, None, None)
            .pop()
            .unwrap();
        let lrclib_synced = one("lrclib", "[00:01.00]Synced", None, None, None)
            .pop()
            .unwrap();
        let kugou_synced = one("kugou", "[00:01.00]Synced", None, None, None)
            .pop()
            .unwrap();

        assert!(unison_rich.priority <= 99_999_999);
        assert!(unison_rich.priority > binimum_rich.priority);
        assert!(binimum_rich.priority > qq_synced.priority);
        assert!(qq_synced.priority > lrclib_synced.priority);
        assert!(lrclib_synced.priority > kugou_synced.priority);
        assert!(kugou_synced.priority > unison_plain.priority);
    }

    #[test]
    fn parses_lrclib_lyricsfile_yaml_to_word_ttml() {
        let yaml = r#"version: '1.0'
metadata:
  title: Explorer
  artist: Justice
  language: en
lines:
- text: Step out
  start_ms: 150060
  end_ms: 151660
  words:
  - text: 'Step '
    start_ms: 150060
  - text: out
    start_ms: 150400
"#;
        let item = one("lrclib", yaml, Some("Explorer"), Some("Justice"), None)
            .pop()
            .unwrap();
        assert_eq!(item.sync_type, "richsync");
        assert_eq!(item.format, "ttml");
        assert_eq!(item.metadata["source_format"], "lyricsfile");
        assert_eq!(item.metadata["language"], "en");
        let reparsed = parse(&item.ttml).unwrap();
        assert_eq!(reparsed.0, "ttml");
        assert_eq!(reparsed.1, "richsync");
        assert_eq!(reparsed.2[0].words.len(), 2);
        assert_eq!(reparsed.2[0].words[0].start_ms, 150_060);
        assert_eq!(reparsed.2[0].words[1].end_ms, Some(151_660));
    }

    #[test]
    fn enriches_ids_and_metadata_from_binilink_and_itunes() {
        let mut query = LyricsQuery {
            title: String::new(),
            artist: String::new(),
            album: None,
            duration_ms: None,
            video_id: None,
            isrc: None,
            spotify_id: None,
            apple_music_id: None,
            track_url: None,
            full: false,
        };
        let mut meta = TrackMeta::default();
        let bini = serde_json::json!({
            "isrc": "FR8EU2300090",
            "spotify": "2L4XgrYkmihRb0wNLe2qUu",
            "apple_music": "1724935872",
            "youtube": "Ugr4KKK_SqY",
            "metadata": {
                "apple_music": {
                    "title": "Explorer",
                    "artists": [{"name": "Justice"}, {"name": "Connan Mockasin"}],
                    "album": {"title": "Hyperdrama", "artwork_url": "https://example.com/art.jpg", "extras": {"genres": [{"name": "Electronic"}]}},
                    "duration_ms": 249467
                }
            }
        });
        apply_binilink_payload(&mut query, &mut meta, &bini);
        sync_links_from_ids(&mut meta, &query);
        assert_eq!(query.video_id.as_deref(), Some("Ugr4KKK_SqY"));
        assert_eq!(query.spotify_id.as_deref(), Some("2L4XgrYkmihRb0wNLe2qUu"));
        assert_eq!(query.apple_music_id.as_deref(), Some("1724935872"));
        assert_eq!(query.title, "Explorer");
        assert_eq!(query.artist, "Justice, Connan Mockasin");
        assert_eq!(query.album.as_deref(), Some("Hyperdrama"));
        assert_eq!(query.duration_ms, Some(249467));
        assert_eq!(
            meta.artwork_url.as_deref(),
            Some("https://example.com/art.jpg")
        );
        assert_eq!(meta.genres, vec!["Electronic"]);
        assert_eq!(
            meta.links["spotify"],
            "https://open.spotify.com/track/2L4XgrYkmihRb0wNLe2qUu"
        );

        let mut query2 = LyricsQuery {
            title: String::new(),
            artist: String::new(),
            album: None,
            duration_ms: None,
            video_id: None,
            isrc: None,
            spotify_id: None,
            apple_music_id: None,
            track_url: None,
            full: false,
        };
        let mut meta2 = TrackMeta::default();
        apply_itunes_payload(
            &mut query2,
            &mut meta2,
            &serde_json::json!({
                "trackId": 1438556832,
                "trackName": "Never Gonna Give You Up",
                "artistName": "Rick Astley",
                "collectionName": "The Hit Factory",
                "trackTimeMillis": 213573,
                "artworkUrl100": "https://is1.mzstatic.com/image/thumb/x/100x100bb.jpg",
                "primaryGenreName": "Pop"
            }),
        );
        assert_eq!(query2.apple_music_id.as_deref(), Some("1438556832"));
        assert_eq!(query2.title, "Never Gonna Give You Up");
        assert_eq!(query2.duration_ms, Some(213573));
        assert_eq!(
            meta2.artwork_url.as_deref(),
            Some("https://is1.mzstatic.com/image/thumb/x/1000x1000bb.jpg")
        );
        assert_eq!(meta2.genres, vec!["Pop"]);
    }

    #[test]
    fn unison_prefers_exact_title_artist_then_richer_sync() {
        let query = LyricsQuery {
            title: "Explorer".into(),
            artist: "Justice".into(),
            album: None,
            duration_ms: None,
            video_id: None,
            isrc: None,
            spotify_id: None,
            apple_music_id: None,
            track_url: None,
            full: false,
        };
        let exact = unison_confidence(
            &serde_json::json!({"song":"Explorer","artist":"Justice","matchScore":70}),
            &query,
        );
        let partial = unison_confidence(
            &serde_json::json!({"song":"Explorer Remix","artist":"Other","matchScore":99}),
            &query,
        );
        assert!(exact > partial);
        let mut candidates = vec![
            one(
                "unison",
                "[00:01.00]line",
                Some("Explorer"),
                Some("Justice"),
                None,
            )
            .pop()
            .unwrap(),
            one(
                "unison",
                "[00:01.00]<00:01.10>word",
                Some("Explorer"),
                Some("Justice"),
                None,
            )
            .pop()
            .unwrap(),
        ];
        candidates[0]
            .metadata
            .insert("match_confidence".into(), Value::from(100));
        candidates[1]
            .metadata
            .insert("match_confidence".into(), Value::from(100));
        candidates.sort_by_key(unison_rank);
        assert_eq!(candidates[0].sync_type, "wordsync");
    }

    #[test]
    fn parses_supported_track_urls() {
        assert_eq!(
            parse_track_url("https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC?si=x"),
            Some(("spotify", "4uLU6hMCjMI75M1A2tKUQC".into()))
        );
        assert_eq!(
            parse_track_url("https://youtu.be/lYBUbBu4W08"),
            Some(("youtube", "lYBUbBu4W08".into()))
        );
        assert_eq!(
            parse_track_url("https://music.apple.com/us/album/song/1438556832"),
            Some(("apple_music", "1438556832".into()))
        );
        assert_eq!(
            parse_track_url("https://music.apple.com/us/album/hyperdrama/1736835201?i=1736835209"),
            Some(("apple_music", "1736835209".into()))
        );
        assert_eq!(
            parse_track_url("https://music.youtube.com/watch?v=Ugr4KKK_SqY&list=RDAMVM"),
            Some(("youtube", "Ugr4KKK_SqY".into()))
        );
        assert!(parse_track_url("https://evil.example/track/123").is_none());
    }

    #[test]
    fn parses_colon_and_multi_timestamp_lrc() {
        assert_eq!(parse_lrc_time("[01:23:45]"), 83_450);
        let (fmt, sync, lines) = parse("[00:10.00][00:50.00]Chorus").unwrap();
        assert_eq!(fmt, "lrc");
        assert_eq!(sync, "synced");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].start_ms, Some(10_000));
        assert_eq!(lines[1].start_ms, Some(50_000));
    }

    #[test]
    fn ttml_without_word_spans_is_line_synced() {
        let raw = r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><p begin="1.000s" end="2.000s">Hello</p></body></tt>"#;
        let item = one("binimum", raw, None, None, None).pop().unwrap();
        assert_eq!(item.sync_type, "synced");
    }

    #[test]
    fn validates_safe_https_urls() {
        assert!(is_safe_https_url("https://lrc.red/s/GBARL9300135.ttml"));
        assert!(!is_safe_https_url("http://lrc.red/s/GBARL9300135.ttml"));
        assert!(!is_safe_https_url("https://127.0.0.1/secret"));
        assert!(!is_safe_https_url("https://localhost/secret"));
        assert!(!is_safe_https_url("https://user@lrc.red/test"));
    }

    #[test]
    fn validates_isrc_shape() {
        assert!(valid_isrc("USRC17607839"));
        assert!(!valid_isrc("invalid"));
        assert!(!valid_isrc("USRC1760783X"));
    }

    #[test]
    fn selects_matching_isrc_hit() {
        let hits = serde_json::json!({"hits":[
            {"isrc":"USRC17607839","title":"Track Deluxe","artist":"Wrong Person"},
            {"isrc":"USRC17607840","title":"Track","artist":"Artist"}
        ]});
        let title = normalize("Track");
        let artist = normalize("Artist");
        let hit = hits["hits"]
            .as_array()
            .unwrap()
            .iter()
            .find(|hit| {
                normalize(hit["title"].as_str().unwrap()) == title
                    && normalize(hit["artist"].as_str().unwrap()).contains(&artist)
            })
            .unwrap();
        assert_eq!(hit["isrc"], "USRC17607840");
    }

    #[test]
    fn parses_plain_lyrics_as_untimed() {
        let result = one("lrclib", "one\ntwo", None, None, None);
        assert_eq!(result[0].sync_type, "plain");
        assert_eq!(result[0].lyrics.as_ref().unwrap().lines[0].start_ms, None);
    }

    #[test]
    fn normalize_strips_parenthesized_suffixes() {
        assert_eq!(normalize("Track (Remastered 2009)"), "track");
        assert_eq!(normalize("Track [Deluxe Edition]"), "track");
        assert_eq!(normalize("Song (Live)"), "song");
        assert_eq!(normalize("Track（Live）"), "track"); // fullwidth parens
        assert_eq!(normalize("Artist (feat. Guest)"), "artist");
    }

    #[test]
    fn normalize_strips_featuring_credits() {
        assert_eq!(normalize("Song feat. Guest Artist"), "song");
        assert_eq!(normalize("Song ft Guest Artist"), "song");
        assert_eq!(normalize("Primary x Guest"), "primary");
        assert_eq!(normalize("Artist ft. X (Remaster)"), "artist");
    }

    #[test]
    fn normalize_preserves_ambiguous_titles() {
        // "with" and a bare "x" inside a word are not featuring credits.
        assert_eq!(normalize("With or Without You"), "withorwithoutyou");
        assert_eq!(normalize("Box Set"), "boxset");
        assert_eq!(normalize("Max"), "max");
        // Existing behavior: lowercase + drop punctuation/accents-as-is.
        assert_eq!(normalize("Beyoncé"), "beyoncé");
        assert_eq!(normalize("A,B! C?"), "abc");
    }

    #[test]
    fn cache_key_normalizes_title_artist_and_isrc() {
        let query = LyricsQuery {
            title: "Track (Remastered 2009)".into(),
            artist: "Artist feat. Guest".into(),
            isrc: Some("usrc17607839".into()),
            ..Default::default()
        };
        let key = CacheKey::from_query(&query);
        assert_eq!(key.title, "track");
        assert_eq!(key.artist, "artist");
        assert_eq!(key.isrc.as_deref(), Some("USRC17607839"));
        // `full` is input-only and must not change the key.
        let mut full_query = query.clone();
        full_query.full = true;
        assert_eq!(CacheKey::from_query(&full_query), key);
    }

    fn test_response() -> Response {
        Response {
            query: LyricsQuery::default(),
            meta: TrackMeta::default(),
            priority_order: Vec::new(),
            providers: BTreeMap::new(),
            errors: Vec::new(),
        }
    }

    #[test]
    fn cache_entry_freshness_uses_hit_and_miss_ttls() {
        let fresh_hit = CacheEntry {
            result: Ok(test_response()),
            stored_at: Instant::now(),
        };
        assert!(fresh_hit.is_fresh());

        let fresh_miss = CacheEntry {
            result: Err("no lyrics".into()),
            stored_at: Instant::now(),
        };
        assert!(fresh_miss.is_fresh());

        // Negative TTL is intentionally short so a dead provider stops being
        // re-hot on every retry, while hits stay cached for a day.
        assert!(CACHE_TTL_MISS < CACHE_TTL_HIT);
    }

    #[tokio::test]
    async fn cache_store_and_get_returns_clone() {
        let state = cache_state();
        let key = CacheKey {
            title: "track".into(),
            artist: "artist".into(),
            album: None,
            duration_ms: None,
            video_id: None,
            isrc: None,
            spotify_id: None,
            apple_music_id: None,
            track_url: None,
        };
        let result = Ok(test_response());
        state.store.lock().await.insert(
            key.clone(),
            CacheEntry {
                result: result.clone(),
                stored_at: Instant::now(),
            },
        );
        let store = state.store.lock().await;
        let entry = store.get(&key).unwrap();
        assert!(entry.is_fresh());
        assert!(matches!(entry.result, Ok(_)));
    }

    fn cand(provider: &'static str, title: &str, artist: &str, lrc: &str) -> Alternative {
        one(provider, lrc, Some(title), Some(artist), None)
            .into_iter()
            .next()
            .unwrap()
    }

    fn query_meta() -> (LyricsQuery, TrackMeta) {
        (
            LyricsQuery {
                title: "Song".into(),
                artist: "Artist".into(),
                full: true,
                ..Default::default()
            },
            TrackMeta::default(),
        )
    }

    #[test]
    fn candidate_validation_ground_truth_wins_over_fallbacks() {
        let (query, meta) = query_meta();
        let text = "[00:01.00]one two three four five six seven eight nine ten";
        let mut alts = vec![
            cand("kugou", "Song", "Artist", text),
            cand("youtube music", "Song", "Artist", text),
            cand("lrclib", "Song", "Artist", text),
        ];
        apply_candidate_validation(&mut alts, &query, &meta);
        assert_eq!(alts.len(), 3);
        let reference = alts.iter().find(|a| a.provider == "youtube music").unwrap();
        assert_eq!(reference.metadata["reference_provider"], "youtube music");
        assert_eq!(reference.provider, "youtube music");
        assert_eq!(reference.metadata["word_accuracy"], 100.0);
        assert_eq!(reference.metadata["verified"], true);
        assert_eq!(reference.metadata["validation_grade"], "excellent");
        // Timing payloads untouched by validation.
        assert_eq!(
            reference.lyrics.as_ref().unwrap().lines[0].start_ms,
            Some(1000)
        );
    }

    #[test]
    fn candidate_validation_fallback_selection_without_ground_truth() {
        let (query, meta) = query_meta();
        let text = "[00:01.00]one two three four five six seven eight nine ten";
        // KuGou is a spec-named reliable fallback and outranks LRCLib.
        let mut alts = vec![
            cand("lrclib", "Song", "Artist", text),
            cand("kugou", "Song", "Artist", text),
        ];
        apply_candidate_validation(&mut alts, &query, &meta);
        assert!(
            alts.iter()
                .all(|a| a.metadata["reference_provider"] == "kugou")
        );
        // Unison keyed by the exact video_id outranks KuGou (YouTube proxy),
        // without being relabelled as YouTube Music.
        let mut query = query;
        query.video_id = Some("abcdefghijk".into());
        let mut unison = cand("unison", "Song", "Artist", text);
        unison
            .metadata
            .insert("videoId".into(), Value::String("abcdefghijk".into()));
        let mut alts = vec![cand("kugou", "Song", "Artist", text), unison];
        apply_candidate_validation(&mut alts, &query, &meta);
        assert!(
            alts.iter()
                .all(|a| a.metadata["reference_provider"] == "unison")
        );
    }

    #[test]
    fn candidate_validation_rejects_version_and_track_mismatch() {
        let (query, meta) = query_meta();
        let text = "[00:01.00]one two three four five six seven eight nine ten";
        let mut alts = vec![
            cand("youtube music", "Song", "Artist", text),
            cand("kugou", "Song (Live)", "Artist", text),
            cand("lrclib", "Song", "Other Artist", text),
            cand("binimum", "Different Song", "Artist", text),
            cand("qqmusic", "Song (Cover)", "Artist", text),
        ];
        apply_candidate_validation(&mut alts, &query, &meta);
        assert_eq!(alts.len(), 1);
        assert_eq!(alts[0].provider, "youtube music");
    }

    #[test]
    fn candidate_validation_accepts_only_above_eighty_percent() {
        let (query, meta) = query_meta();
        let reference = "[00:01.00]one two three four five six seven eight nine ten";
        let mut kugou = cand(
            "kugou",
            "Song",
            "Artist",
            "[00:01.00]one two three four five six seven eight",
        );
        kugou.source_url = "https://example.invalid/kugou/song".into();
        let mut alts = vec![
            cand("youtube music", "Song", "Artist", reference),
            // 8/10 reference words: word_accuracy 80, sequence ~88.9 -> accept.
            kugou,
            // Unrelated text -> reject.
            cand(
                "lrclib",
                "Song",
                "Artist",
                "[00:01.00]alpha beta gamma delta epsilon zeta eta theta iota kappa",
            ),
        ];
        apply_candidate_validation(&mut alts, &query, &meta);
        let providers: Vec<_> = alts.iter().map(|a| a.provider).collect();
        assert_eq!(providers, ["youtube music", "kugou"]);
        let kugou = &alts[1];
        assert_eq!(kugou.metadata["word_accuracy"], 80.0);
        assert_eq!(kugou.metadata["validation_grade"], "acceptable");
        assert_eq!(kugou.metadata["track_title"], "Song");
        // Provider reference URL preserved and candidate timing verbatim.
        assert_eq!(kugou.source_url, "https://example.invalid/kugou/song");
        assert_eq!(kugou.lyrics.as_ref().unwrap().lines[0].start_ms, Some(1000));
    }

    #[test]
    fn candidate_validation_no_reference_never_claims_verified() {
        let (query, meta) = query_meta();
        let mut alts = vec![
            cand("kugou", "Song (Live)", "Artist", "[00:01.00]one two"),
            cand("lrclib", "Other", "Someone Else", "[00:01.00]three four"),
        ];
        apply_candidate_validation(&mut alts, &query, &meta);
        // Pass-through preserves functionality; nothing is marked verified.
        assert_eq!(alts.len(), 2);
        assert!(
            alts.iter()
                .all(|a| a.metadata["verified"] == false
                    && !a.metadata.contains_key("word_accuracy"))
        );
    }

    #[test]
    fn candidate_validation_excludes_derivatives_and_dedups() {
        let (query, meta) = query_meta();
        let text = "[00:01.00]one two three four five";
        let mut alts = vec![
            cand("youtube music", "Song", "Artist", text),
            cand("qqmusic-translation", "Song", "Artist", text),
            cand("kugou", "Song", "Artist", text),
            cand("kugou", "Song", "Artist", text),
        ];
        apply_candidate_validation(&mut alts, &query, &meta);
        // Duplicate KuGou (same provider + normalized text) collapsed;
        // the translation derivative is retained but unverified.
        assert_eq!(alts.len(), 3);
        let translation = alts
            .iter()
            .find(|a| a.provider == "qqmusic-translation")
            .unwrap();
        assert_eq!(translation.metadata["verified"], false);
        assert_eq!(alts.iter().filter(|a| a.provider == "kugou").count(), 1);
    }

    #[test]
    fn candidate_validation_isolates_malformed_candidate() {
        let (query, meta) = query_meta();
        let mut broken = cand("lrclib", "Song", "Artist", "[00:01.00]one two");
        broken.lyrics = Some(ParsedLyrics {
            title: Some("Song".into()),
            artist: Some("Artist".into()),
            album: None,
            lines: vec![],
        });
        let mut alts = vec![
            cand("kugou", "Song", "Artist", "[00:01.00]one two three"),
            broken,
        ];
        apply_candidate_validation(&mut alts, &query, &meta);
        assert_eq!(alts.len(), 1);
        assert_eq!(alts[0].provider, "kugou");
        assert_eq!(alts[0].metadata["verified"], true);
    }

    #[test]
    fn candidate_validation_rejects_punctuation_only_candidates() {
        let (query, meta) = query_meta();
        let text = "[00:01.00]one two three four five six seven eight nine ten";
        let mut alts = vec![
            cand("youtube music", "Song", "Artist", text),
            cand("kugou", "Song", "Artist", "[00:01.00]!!! ??? ---"),
            cand("lrclib", "Song", "Artist", text),
        ];
        apply_candidate_validation(&mut alts, &query, &meta);
        let providers: Vec<_> = alts.iter().map(|a| a.provider).collect();
        assert_eq!(providers, ["youtube music", "lrclib"]);
        // Punctuation-only input alone never becomes a reference either.
        let mut wordless = vec![cand("kugou", "Song", "Artist", "[00:01.00]!!! ??? ---")];
        apply_candidate_validation(&mut wordless, &query, &meta);
        assert!(wordless.is_empty());
    }

    #[test]
    fn youtube_music_response_parsing_extracts_browse_id_and_text() {
        let next: Value = serde_json::from_str(
            r#"{"contents":{"singleColumnMusicWatchNextResultsRenderer":{"tabbedRenderer":{"watchNextTabbedResultsRenderer":{"tabs":[{"tabRenderer":{"title":"Up next"}},{"tabRenderer":{"title":"Lyrics","endpoint":{"browseEndpoint":{"browseId":"MPLYt_abc123"}}}}]}}}}}"#,
        )
        .unwrap();
        assert_eq!(
            find_youtube_music_lyrics_browse_id(&next).as_deref(),
            Some("MPLYt_abc123")
        );
        let browse: Value = serde_json::from_str(
            r#"{"contents":{"sectionListRenderer":{"contents":[{"musicDescriptionShelfRenderer":{"description":{"runs":[{"text":"line one\n"},{"text":"line two"}]}}}]}}}"#,
        )
        .unwrap();
        assert_eq!(
            find_music_description_text(&browse).as_deref(),
            Some("line one\nline two")
        );
        // No Lyrics tab / no shelf -> None (caller falls back gracefully).
        let plain: Value = serde_json::from_str(r#"{"contents":{}}"#).unwrap();
        assert_eq!(find_youtube_music_lyrics_browse_id(&plain), None);
        assert_eq!(find_music_description_text(&plain), None);
        assert!(is_valid_video_id("dQw4w9WgXcQ"));
        assert!(!is_valid_video_id("too-short"));
        assert!(!is_valid_video_id("has spaces!"));
    }

    #[tokio::test]
    #[ignore = "live network probe against music.youtube.com"]
    async fn youtube_music_live_probe() {
        let client = http_client().unwrap();
        let query = LyricsQuery {
            title: "Never Gonna Give You Up".into(),
            artist: "Rick Astley".into(),
            video_id: Some("dQw4w9WgXcQ".into()),
            full: true,
            ..Default::default()
        };
        let alts = fetch_youtube_music(&client, &query).await.unwrap();
        assert_eq!(alts.len(), 1);
        assert_eq!(alts[0].provider, "youtube music");
        let text = alternative_text(&alts[0]);
        assert!(text.contains("Never gonna give you up"), "text: {text:.80}");
        assert_eq!(
            alts[0].source_url,
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ"
        );
    }

    #[test]
    fn url_comparison_consensus_picks_agreeing_version_and_filters_variants() {
        let make_cand = |id: &str, title: &str, artist: &str, text: &str| {
            let mut alts = if text.is_empty() {
                Vec::new()
            } else {
                one("youtube music", text, Some(title), Some(artist), None)
            };
            for alt in &mut alts {
                alt.source_url = format!("https://music.youtube.com/watch?v={id}");
            }
            UrlCandidate {
                video_id: id.into(),
                url: format!("https://music.youtube.com/watch?v={id}"),
                title: Some(title.into()),
                artist: Some(artist.into()),
                line_count: text.lines().filter(|l| !l.trim().is_empty()).count(),
                char_count: text.chars().count(),
                text: text.into(),
                duration_ms: 10,
                consensus_similarity: None,
                error: text.is_empty().then(|| "no lyrics".into()),
                alternatives: alts,
            }
        };

        let lyrics_good = "Sweet little bumblebee\nI know what you want from me\nDoo bi doo da da";
        let lyrics_other = "Dark shadows in the night\nRunning down the empty street";
        let candidates = vec![
            make_cand(
                "slowed00001",
                "Bumble Bee (slowed + reverb)",
                "Bambee",
                lyrics_good,
            ),
            make_cand(
                "other000002",
                "Night Lovell - BUMBLE BEE",
                "Night Lovell",
                lyrics_other,
            ),
            make_cand("studio00003", "Bumble Bee", "Bambee", lyrics_good),
            make_cand(
                "studio00004",
                "Bumble Bee (Official Audio)",
                "Bambee",
                lyrics_good,
            ),
        ];

        let query = LyricsQuery {
            title: "Bumble Bee".into(),
            artist: "Bambee".into(),
            full: true,
            ..Default::default()
        };
        let meta = TrackMeta::default();
        let (winner_id, alts) =
            select_youtube_music_consensus_candidate(&candidates, &query, &meta).unwrap();
        assert_eq!(winner_id, "studio00003");
        assert_eq!(alts.len(), 1);

        let comparison = finalize_url_comparison(
            candidates,
            &[
                "slowed00001".into(),
                "other000002".into(),
                "studio00003".into(),
                "studio00004".into(),
            ],
            42,
        );
        // Generic `UrlComparison` scores every lyric-bearing candidate without filtering.
        assert_eq!(comparison.pairwise.len(), 6);
        assert!(comparison.candidates[2].consensus_similarity.unwrap() > 60.0);
    }

    #[test]
    fn youtube_oembed_title_cleaning_and_single_album_matching() {
        assert_eq!(
            clean_youtube_oembed_title(
                "Rick Astley - Never Gonna Give You Up (Official Video) (4K Remaster)",
                "Rick Astley"
            ),
            "Never Gonna Give You Up"
        );
        assert_eq!(
            clean_youtube_oembed_title("Song (Live) [Official Video]", "Artist"),
            "Song (Live)"
        );

        let query = LyricsQuery {
            title: "Blinding Lights".into(),
            artist: "The Weeknd".into(),
            album: Some("After Hours".into()),
            full: true,
            ..Default::default()
        };
        let meta = TrackMeta {
            album: Some("After Hours".into()),
            ..Default::default()
        };
        let single_tagged = one(
            "kugou",
            "[00:10.00]I said ooh",
            Some("Blinding Lights"),
            Some("The Weeknd"),
            Some("Blinding Lights"),
        )
        .pop()
        .unwrap();
        assert!(alternative_matches_track(&single_tagged, &query, &meta));
    }

    #[test]
    fn parses_apple_music_ttml_nested_spans_translations_and_clocks() {
        let ttml = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata">
            <body><div>
                <p><span begin="1500ms" end="2.0s">Hello</span> <span begin="00:00:02.000" end="00:00:03.500"><span>world</span></span> <span ttm:role="x-bg"><span begin="3.600" end="4.100">(yeah)</span></span><span ttm:role="x-translation">Привіт світ</span><span ttm:role="x-roman">Pryvit svit</span></p>
            </div></body>
        </tt>"#;
        let (fmt, sync, lines) = parse(ttml).unwrap();
        assert_eq!(fmt, "ttml");
        assert_eq!(sync, "richsync");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Hello world (yeah)");
        assert_eq!(lines[0].start_ms, Some(1500));
        assert_eq!(lines[0].end_ms, Some(4100));
        assert_eq!(lines[0].words.len(), 3);
        assert_eq!(lines[0].words[0].text, "Hello");
        assert_eq!(lines[0].words[1].text, "world");
        assert!(!lines[0].words[1].is_background);
        assert_eq!(lines[0].words[2].text, "(yeah)");
        assert!(lines[0].words[2].is_background);
    }
}
