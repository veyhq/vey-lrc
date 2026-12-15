use base64::Engine;
use flate2::read::{DeflateDecoder, ZlibDecoder};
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
static KRC_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<(\d+),(\d+)(?:,\d+)?>").unwrap());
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
        {"id":"apple music","priority_weight":16000000,"origin":"https://amp-api.music.apple.com/v1/catalog/{storefront}/songs/{id}/syllable-lyrics (fallback /lyrics), web token scraped from music.apple.com; keyless fallback AMLL TTML Database am-lyrics/{appleId}.ttml","formats":["TTML with syllable/word timing (extend=ttmlLocalizations)"],"auth":"Web-player dev token scraped from music.apple.com for search; amp lyrics endpoints require a subscriber media-user-token via VEY_APPLE_MUSIC_USER_TOKEN (404 without it) — AMLL fallback needs no token","rate_limit":"No published numeric quota verified; token cached in-process, single lyrics fetch per lookup","license":"Apple Music terms apply (AMLL files CC0); no redistribution or ML training grant verified"},
        {"id":"spotify","priority_weight":14000000,"origin":"https://raw.githubusercontent.com/amll-dev/amll-ttml-db/refs/heads/main/spotify-lyrics/{spotifyId}.ttml","formats":["TTML word-timed (community AMLL database, CC0)"],"auth":"None (keyless); direct Spotify color-lyrics requires an account token and is not used","rate_limit":"GitHub rawusercontent fair-use; single fetch per lookup, only when query carries a Spotify id","license":"AMLL files CC0; Spotify/Musixmatch lyric rights remain with rights holders"},
        {"id":"deezer","priority_weight":5000000,"origin":"https://api.deezer.com/search/track (public search) + https://pipe.deezer.com/api GraphQL GetLyrics (LyricsPlus port)","formats":["word-by-word ms timings, synchronized lines, plain text"],"auth":"Lyrics GraphQL requires a JWT renewed from an arl/refresh-token cookie in VEY_DEEZER_ARL; silent no-op without it","rate_limit":"Public search quota unverified; low volume only","license":"Deezer terms apply; per-track licence/copyright metadata retained"},
        {"id":"lyrics.ovh","priority_weight":2000000,"origin":"https://api.lyrics.ovh/v1/{artist}/{title}","formats":["plain text only"],"auth":"None (public read-only API)","rate_limit":"No published numeric quota verified; single request per lookup, title/artist providers wave only","license":"Aggregated community/Musixmatch text; no redistribution or ML training grant verified"},
        {"id":"binilink","origin":"https://link.binimum.org/api/v1/","formats":[],"auth":"None","purpose":"Track-ID/ISRC linking; not a lyrics provider"}
    ]})
}

const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub fn http_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(8))
        .connect_timeout(Duration::from_secs(3))
        .user_agent(BROWSER_USER_AGENT)
        .build()
        .map_err(|e| e.to_string())
}

pub fn fast_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(3))
        .connect_timeout(Duration::from_secs(2))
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

fn encode_path_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Plain-text fallback via the public lyrics.ovh API
/// (`GET https://api.lyrics.ovh/v1/{artist}/{title}`). One keyless request;
/// unknown tracks answer 404, which `get_json` surfaces as `Value::Null`.
pub async fn fetch_lyricsovh(
    client: &Client,
    query: &LyricsQuery,
) -> Result<Vec<Alternative>, ProviderError> {
    if query.title.trim().is_empty() || query.artist.trim().is_empty() {
        return Ok(Vec::new());
    }
    let title = strip_parens(&query.title);
    let title = title.trim();
    let artist = primary_artist(&query.artist);
    let artist = artist.trim();
    if title.is_empty() || artist.is_empty() {
        return Ok(Vec::new());
    }
    let url = format!(
        "https://api.lyrics.ovh/v1/{}/{}",
        encode_path_segment(artist),
        encode_path_segment(title)
    );
    let body = get_json(client.get(&url), "lyrics.ovh").await?;
    let Some(raw) = body["lyrics"].as_str().filter(|s| !s.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let mut items = one(
        "lyrics.ovh",
        raw,
        Some(query.title.as_str()),
        Some(query.artist.as_str()),
        query.album.as_deref(),
    );
    for item in &mut items {
        item.source_url = url.clone();
    }
    Ok(items)
}

// ─── Apple Music (amp-api) ────────────────────────────────────────────────
// Flow ported from LyricsPlus (Apache-2.0): scrape the music.apple.com web
// player token, resolve the song via catalog search / ISRC / Apple id, then
// fetch `syllable-lyrics` TTML. The lyrics endpoints require a subscriber
// media-user-token: set `VEY_APPLE_MUSIC_USER_TOKEN` (the `media-user-token`
// value from a signed-in music.apple.com session) for timed lyrics. The
// scraped web token alone resolves search metadata, but Apple answers 404
// for lyrics without a user token — that maps to an empty result, never an
// error (same contract as LyricsPlus account rotation exhaustion).

const APPLE_STOREFRONT: &str = "us";
const APPLE_AMP_BASE: &str = "https://amp-api.music.apple.com/v1";
const APPLE_WEB_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

static APPLE_SCRIPT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"/assets/index[^"'\s]+\.js"#).unwrap());
static APPLE_JWT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}"#).unwrap()
});

struct AppleTokenState {
    token: Option<String>,
    expires_at: Option<Instant>,
    fail_until: Option<Instant>,
}

static APPLE_TOKEN_STATE: LazyLock<Mutex<AppleTokenState>> = LazyLock::new(|| {
    Mutex::new(AppleTokenState {
        token: None,
        expires_at: None,
        fail_until: None,
    })
});

fn jwt_json_part(token: &str, part: usize) -> Option<Value> {
    let segment = token.split('.').nth(part)?;
    let mut padded = segment.to_owned();
    while padded.len() % 4 != 0 {
        padded.push('=');
    }
    let bytes = base64::engine::general_purpose::URL_SAFE
        .decode(padded.as_bytes())
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn jwt_kid(token: &str) -> Option<String> {
    jwt_json_part(token, 0).and_then(|v| v.get("kid").and_then(Value::as_str).map(str::to_owned))
}

/// Cached-until instant derived from the JWT `exp` claim (2 min early), or
/// `None` when the claim is missing/unparseable.
fn jwt_expiry(token: &str) -> Option<Instant> {
    let exp = jwt_json_part(token, 1)?.get("exp")?.as_u64()?;
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    if exp <= now_unix + 120 {
        return None;
    }
    Some(Instant::now() + Duration::from_secs(exp - now_unix - 120))
}

async fn fetch_text_capped(client: &Client, url: &str, cap: usize) -> Option<String> {
    let mut response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len() + chunk.len() > cap {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(String::from_utf8_lossy(&body).into_owned())
}

/// Scrape the web-player JWT from the music.apple.com index bundle and pick
/// the `WebPlayKid` token (falling back to the first live JWT), mirroring
/// LyricsPlus `getWebToken`.
async fn apple_scrape_token(client: &Client) -> Option<(String, Option<Instant>)> {
    let html = fetch_text_capped(client, "https://music.apple.com/", 4_000_000).await?;
    let script_path = APPLE_SCRIPT_RE.find(&html)?.as_str().to_owned();
    let js = fetch_text_capped(
        client,
        &format!("https://music.apple.com{script_path}"),
        8_000_000,
    )
    .await?;
    let mut fallback: Option<String> = None;
    for matched in APPLE_JWT_RE.find_iter(&js) {
        let candidate = matched.as_str();
        let expiry = jwt_expiry(candidate);
        if jwt_kid(candidate).as_deref() == Some("WebPlayKid") {
            if expiry.is_some() {
                return Some((candidate.to_owned(), expiry));
            }
            if fallback.is_none() {
                fallback = Some(candidate.to_owned());
            }
        } else if fallback.is_none() && expiry.is_some() {
            fallback = Some(candidate.to_owned());
        }
    }
    fallback.map(|tok| {
        let expiry = jwt_expiry(&tok);
        (tok, expiry)
    })
}

async fn apple_web_token(client: &Client) -> Option<String> {
    let mut guard = APPLE_TOKEN_STATE.lock().await;
    if let Some(token) = guard.token.clone()
        && guard
            .expires_at
            .is_some_and(|expires| Instant::now() < expires)
    {
        return Some(token);
    }
    if guard.fail_until.is_some_and(|until| Instant::now() < until) {
        return None;
    }
    match apple_scrape_token(client).await {
        Some((token, expiry)) => {
            guard.token = Some(token.clone());
            guard.expires_at = expiry;
            guard.fail_until = None;
            Some(token)
        }
        None => {
            guard.fail_until = Some(Instant::now() + Duration::from_secs(30));
            None
        }
    }
}

fn apple_user_token() -> Option<String> {
    std::env::var("VEY_APPLE_MUSIC_USER_TOKEN")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn apple_request(client: &Client, url: String, token: &str) -> reqwest::RequestBuilder {
    let mut request = client
        .get(url)
        .header("Authorization", format!("Bearer {token}"))
        .header("User-Agent", APPLE_WEB_UA)
        .header("Accept", "application/json")
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("Origin", "https://music.apple.com")
        .header("Referer", "https://music.apple.com/");
    if let Some(user_token) = apple_user_token() {
        request = request
            .header("music-user-token", &user_token)
            .header("media-user-token", &user_token);
    }
    request
}

async fn apple_get_json(client: &Client, token: &str, url: String) -> Result<Value, ProviderError> {
    let response = send_retry(apple_request(client, url, token), "apple music").await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(Value::Null);
    }
    if !response.status().is_success() {
        return Err(provider_error(
            "apple music",
            format!("HTTP {}", response.status()),
        ));
    }
    let body = bounded_body(response, "apple music").await?;
    serde_json::from_slice(&body).map_err(|e| provider_error("apple music", e))
}

fn apple_song_has_lyrics(song: &Value) -> bool {
    // LyricsPlus `songHasLyrics`: missing flag counts as having lyrics.
    song["attributes"]["hasLyrics"].as_bool().unwrap_or(true)
}

/// Best catalog match for the query: identity-title equality and artist
/// corroboration required, ranked by lyrics availability, then duration
/// closeness (same policy as the LRCLib search matcher).
fn apple_best_match(songs: &[Value], query: &LyricsQuery) -> Option<Value> {
    let wanted_title = normalize_folded(&identity_title(&query.title));
    let wanted_artist = normalize_folded(&query.artist);
    let p_artist = normalize_folded(primary_artist(&query.artist));
    let wanted_ms = query.duration_ms.map(|d| d as f64);
    let mut ranked: Vec<(u8, u64, Value)> = songs
        .iter()
        .filter(|song| {
            let attrs = &song["attributes"];
            let title_ok = attrs["name"].as_str().is_some_and(|s| {
                !wanted_title.is_empty() && normalize_folded(&identity_title(s)) == wanted_title
            });
            // Prefix (not substring) containment, matching
            // `alternative_matches_track`: "Other Artist" must not pass
            // for wanted "Artist", while "Artist & Friends" may.
            let artist_ok = attrs["artistName"].as_str().is_some_and(|s| {
                let norm = normalize_folded(s);
                let prefix_match = |a: &str, b: &str| {
                    !a.is_empty()
                        && !b.is_empty()
                        && (a == b || a.starts_with(b) || b.starts_with(a))
                };
                prefix_match(&norm, &wanted_artist) || prefix_match(&norm, &p_artist)
            });
            title_ok && artist_ok
        })
        .map(|song| {
            let duration_diff = match (wanted_ms, song["attributes"]["durationInMillis"].as_f64()) {
                (Some(target), Some(ms)) => (ms - target).abs(),
                _ => 0.0,
            };
            (
                u8::from(!apple_song_has_lyrics(song)),
                (duration_diff / 1000.0) as u64,
                song.clone(),
            )
        })
        .collect();
    ranked.sort_by_key(|(no_lyrics, diff_secs, _)| (*no_lyrics, *diff_secs));
    ranked.into_iter().next().map(|(_, _, song)| song)
}

fn apple_ttml_from_payload(body: &Value) -> Option<String> {
    let attrs = &body["data"][0]["attributes"];
    let ttml = attrs["ttml"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            attrs["ttmlLocalizations"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
        })?;
    ttml.contains("<tt").then(|| ttml.to_owned())
}

/// Resolve the best lyrics-enabled Apple song for the query: direct Apple id,
/// then ISRC, then catalog search spellings (LyricsPlus resolution order).
async fn apple_resolve_song(client: &Client, token: &str, query: &LyricsQuery) -> Option<Value> {
    let mut fallback: Option<Value> = None;
    if let Some(id) = query
        .apple_music_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let url = format!("{APPLE_AMP_BASE}/catalog/{APPLE_STOREFRONT}/songs/{id}");
        if let Ok(body) = apple_get_json(client, token, url).await
            && let Some(song) = body["data"].as_array().and_then(|a| a.first()).cloned()
        {
            if apple_song_has_lyrics(&song) {
                return Some(song);
            }
            fallback = Some(song);
        }
    }
    if let Some(isrc) = query.isrc.as_deref().filter(|s| valid_isrc(s)) {
        let url = format!("{APPLE_AMP_BASE}/catalog/{APPLE_STOREFRONT}/songs?filter[isrc]={isrc}");
        if let Ok(body) = apple_get_json(client, token, url).await
            && let Some(songs) = body["data"].as_array()
        {
            let picked = songs
                .iter()
                .find(|song| apple_song_has_lyrics(song))
                .or_else(|| songs.first());
            if let Some(song) = picked {
                if apple_song_has_lyrics(song) {
                    return Some(song.clone());
                }
                fallback = fallback.or_else(|| Some(song.clone()));
            }
        }
    }
    if !query.title.trim().is_empty() && !query.artist.trim().is_empty() {
        let primary = primary_artist(&query.artist);
        let mut terms: Vec<String> = Vec::new();
        for term in [
            format!("{} {}", query.title.trim(), query.artist.trim()),
            format!("{} {}", query.artist.trim(), query.title.trim()),
            format!("{} {}", query.title.trim(), primary.trim()),
            query.title.trim().to_owned(),
        ] {
            if !term.trim().is_empty() && !terms.contains(&term) {
                terms.push(term);
            }
        }
        for term in terms.into_iter().take(3) {
            let url = format!(
                "{APPLE_AMP_BASE}/catalog/{APPLE_STOREFRONT}/search?types=songs&limit=25&term={}",
                encode_path_segment(&term).replace("%20", "+")
            );
            let Ok(body) = apple_get_json(client, token, url).await else {
                continue;
            };
            let Some(songs) = body["results"]["songs"]["data"].as_array() else {
                continue;
            };
            if let Some(best) = apple_best_match(songs, query) {
                if apple_song_has_lyrics(&best) {
                    return Some(best);
                }
                fallback = fallback.or(Some(best));
            }
        }
    }
    fallback
}

async fn apple_fetch_ttml(
    client: &Client,
    token: &str,
    song_id: &str,
) -> Result<Option<String>, ProviderError> {
    for endpoint in ["syllable-lyrics", "lyrics"] {
        let url = format!("{APPLE_AMP_BASE}/catalog/{APPLE_STOREFRONT}/songs/{song_id}/{endpoint}");
        let request = apple_request(client, url, token).query(&[
            ("l[lyrics]", "en-US"),
            ("extend", "ttmlLocalizations"),
            ("l[script]", "en-Latn"),
        ]);
        let response = send_retry(request, "apple music").await?;
        if response.status() == StatusCode::NOT_FOUND {
            continue;
        }
        if !response.status().is_success() {
            return Err(provider_error(
                "apple music",
                format!("{endpoint} HTTP {}", response.status()),
            ));
        }
        let body = bounded_body(response, "apple music").await?;
        let parsed: Value =
            serde_json::from_slice(&body).map_err(|e| provider_error("apple music", e))?;
        if let Some(ttml) = apple_ttml_from_payload(&parsed) {
            return Ok(Some(ttml));
        }
    }
    Ok(None)
}

fn apple_alternatives(
    ttml: &str,
    song: Option<&Value>,
    song_id: &str,
    query: &LyricsQuery,
    source_url: String,
    aggregator: Option<&str>,
) -> Vec<Alternative> {
    let attrs = song.map(|s| &s["attributes"]);
    let title = attrs
        .and_then(|a| a["name"].as_str())
        .unwrap_or(&query.title);
    let artist = attrs
        .and_then(|a| a["artistName"].as_str())
        .unwrap_or(&query.artist);
    let album = attrs
        .and_then(|a| a["albumName"].as_str())
        .or(query.album.as_deref());
    let mut items = one("apple music", ttml, Some(title), Some(artist), album);
    for item in &mut items {
        item.source_url = source_url.clone();
        item.metadata
            .insert("apple_music_id".into(), Value::String(song_id.to_owned()));
        if let Some(agg) = aggregator {
            item.metadata
                .insert("aggregator".into(), Value::String(agg.to_owned()));
        }
        if let Some(isrc) = attrs
            .and_then(|a| a["isrc"].as_str().filter(|s| valid_isrc(s)))
            .or_else(|| query.isrc.as_deref().filter(|s| valid_isrc(s)))
        {
            item.metadata
                .insert("isrc".into(), Value::String(isrc.to_owned()));
        }
        if let Some(dur) = attrs.and_then(|a| a["durationInMillis"].as_u64()) {
            item.metadata.insert("duration_ms".into(), Value::from(dur));
        }
    }
    items
}

/// Real Apple Music timed lyrics (syllable TTML, parsed by the normal TTML
/// parser). Two keyless/subscriber paths, in order:
/// 1. amp-api `syllable-lyrics` — only attempted with a subscriber
///    `VEY_APPLE_MUSIC_USER_TOKEN` (Apple 404s the lyrics endpoints for the
///    anonymous web token; verified live).
/// 2. AMLL TTML Database (`am-lyrics/{appleId}.ttml`, CC0 community TTML) —
///    no token of any kind; the Apple id comes from the scraped-token
///    catalog resolution above or from `query.apple_music_id`.
pub async fn fetch_apple_music(
    client: &Client,
    query: &LyricsQuery,
) -> Result<Vec<Alternative>, ProviderError> {
    let has_identity = query
        .apple_music_id
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || query.isrc.as_deref().is_some_and(valid_isrc)
        || (!query.title.trim().is_empty() && !query.artist.trim().is_empty());
    if !has_identity {
        return Ok(Vec::new());
    }
    let token = apple_web_token(client).await;
    let song = match &token {
        Some(tok) => apple_resolve_song(client, tok, query).await,
        None => None,
    };
    let song_id = song
        .as_ref()
        .and_then(|s| {
            s["id"]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        })
        .or_else(|| {
            query
                .apple_music_id
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        });
    let Some(song_id) = song_id else {
        return Ok(Vec::new());
    };
    // Path 1: direct amp-api TTML (subscriber token required by Apple).
    if apple_user_token().is_some()
        && let Some(tok) = &token
        && let Some(ttml) = apple_fetch_ttml(client, tok, &song_id).await?
    {
        let source_url = song
            .as_ref()
            .and_then(|s| {
                s["attributes"]["url"]
                    .as_str()
                    .filter(|u| !u.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| format!("https://music.apple.com/us/song/{song_id}"));
        return Ok(apple_alternatives(
            &ttml,
            song.as_ref(),
            &song_id,
            query,
            source_url,
            None,
        ));
    }
    // Path 2: keyless AMLL TTML Database by Apple Music id.
    if let Some(ttml) = fetch_amll_ttml(client, "am-lyrics", &song_id).await {
        let source_url = amll_ttml_url("am-lyrics", &song_id);
        return Ok(apple_alternatives(
            &ttml,
            song.as_ref(),
            &song_id,
            query,
            source_url,
            Some("amll-ttml-db"),
        ));
    }
    Ok(Vec::new())
}

// ─── AMLL TTML Database (keyless community TTML by platform id) ──────────
// https://github.com/amll-dev/amll-ttml-db (CC0): word-timed TTML files
// addressed by platform track id under raw.githubusercontent.com.

const AMLL_RAW_BASE: &str =
    "https://raw.githubusercontent.com/amll-dev/amll-ttml-db/refs/heads/main";

fn amll_ttml_url(folder: &str, id: &str) -> String {
    format!("{AMLL_RAW_BASE}/{folder}/{}.ttml", encode_path_segment(id))
}

async fn fetch_amll_ttml(client: &Client, folder: &str, id: &str) -> Option<String> {
    let url = amll_ttml_url(folder, id);
    let response = send_retry(client.get(&url), "amll").await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = bounded_body(response, "amll").await.ok()?;
    let text = String::from_utf8_lossy(&body).into_owned();
    text.contains("<tt").then_some(text)
}

/// Spotify timed lyrics via the AMLL TTML Database (`spotify-lyrics/{id}`).
/// Direct Spotify color-lyrics requires an account token (LyricsPlus uses a
/// `sp_dc` cookie + TOTP flow; anonymous tokens are rejected, verified
/// live), so the keyless source is the community TTML indexed by Spotify id.
/// Resolves only when the query carries a Spotify id (track_url/context).
pub async fn fetch_spotify(
    client: &Client,
    query: &LyricsQuery,
) -> Result<Vec<Alternative>, ProviderError> {
    let Some(id) = query
        .spotify_id
        .as_deref()
        .filter(|s| s.len() == 22 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
    else {
        return Ok(Vec::new());
    };
    let Some(ttml) = fetch_amll_ttml(client, "spotify-lyrics", id).await else {
        return Ok(Vec::new());
    };
    let mut items = one(
        "spotify",
        &ttml,
        Some(&query.title),
        Some(&query.artist),
        query.album.as_deref(),
    );
    for item in &mut items {
        item.source_url = format!("https://open.spotify.com/track/{id}");
        item.metadata
            .insert("spotify_id".into(), Value::String(id.to_owned()));
        item.metadata
            .insert("aggregator".into(), Value::String("amll-ttml-db".into()));
    }
    Ok(items)
}

// ─── Deezer (LyricsPlus port, env-gated like their account model) ────────
// Public search (api.deezer.com) is keyless; the pipe GraphQL lyrics query
// needs a JWT renewed from an `arl` / `refresh-token` cookie supplied via
// `VEY_DEEZER_ARL`. Without it this provider is a silent no-op.

const DEEZER_GRAPHQL_QUERY: &str = r#"query GetLyrics($trackId: String!) {
  track(trackId: $trackId) {
    id
    lyrics {
      id
      text
      ...SynchronizedWordByWordLines
      ...SynchronizedLines
      licence
      copyright
      writers
      __typename
    }
    __typename
  }
}

fragment SynchronizedWordByWordLines on Lyrics {
  id
  synchronizedWordByWordLines {
    start
    end
    words {
      start
      end
      word
      __typename
    }
    __typename
  }
  __typename
}

fragment SynchronizedLines on Lyrics {
  id
  synchronizedLines {
    lrcTimestamp
    line
    lineTranslated
    milliseconds
    duration
    __typename
  }
  __typename
}"#;

const DEEZER_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/144.0.0.0 Safari/537.36";

struct DeezerTokenState {
    jwt: Option<String>,
    expires_at: Option<Instant>,
    fail_until: Option<Instant>,
}

static DEEZER_TOKEN_STATE: LazyLock<Mutex<DeezerTokenState>> = LazyLock::new(|| {
    Mutex::new(DeezerTokenState {
        jwt: None,
        expires_at: None,
        fail_until: None,
    })
});

fn deezer_env_cookie() -> Option<String> {
    let raw = std::env::var("VEY_DEEZER_ARL").ok()?;
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(token) = raw.strip_prefix("refresh-token=") {
        let token = token.trim();
        return (!token.is_empty()).then(|| format!("refresh-token={token}"));
    }
    let token = raw.strip_prefix("arl=").unwrap_or(raw).trim();
    (!token.is_empty()).then(|| format!("arl={token}"))
}

async fn deezer_jwt(client: &Client) -> Option<String> {
    let cookie = deezer_env_cookie()?;
    let mut guard = DEEZER_TOKEN_STATE.lock().await;
    if let Some(jwt) = guard.jwt.clone()
        && guard
            .expires_at
            .is_some_and(|expires| Instant::now() < expires)
    {
        return Some(jwt);
    }
    if guard.fail_until.is_some_and(|until| Instant::now() < until) {
        return None;
    }
    let renewed = async {
        let response = client
            .post("https://auth.deezer.com/login/renew?jo=p&rto=c&i=c")
            .header("User-Agent", DEEZER_USER_AGENT)
            .header("Content-Type", "application/json")
            .header("Accept", "*/*")
            .header("Cookie", &cookie)
            .body("{}")
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body = bounded_body(response, "deezer").await.ok()?;
        let parsed: Value = serde_json::from_slice(&body).ok()?;
        parsed["jwt"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    }
    .await;
    match renewed {
        Some(jwt) => {
            guard.expires_at = Some(
                jwt_expiry(&jwt).unwrap_or_else(|| Instant::now() + Duration::from_secs(50 * 60)),
            );
            guard.jwt = Some(jwt.clone());
            guard.fail_until = None;
            Some(jwt)
        }
        None => {
            guard.fail_until = Some(Instant::now() + Duration::from_secs(20));
            None
        }
    }
}

fn deezer_best_match(tracks: &[Value], query: &LyricsQuery) -> Option<Value> {
    let wanted_title = normalize_folded(&identity_title(&query.title));
    let wanted_artist = normalize_folded(&query.artist);
    let p_artist = normalize_folded(primary_artist(&query.artist));
    let wanted_secs = query.duration_ms.map(|d| (d as f64) / 1000.0);
    let prefix_match = |a: &str, b: &str| {
        !a.is_empty() && !b.is_empty() && (a == b || a.starts_with(b) || b.starts_with(a))
    };
    let mut ranked: Vec<(u64, Value)> = tracks
        .iter()
        .filter(|track| {
            let title_ok = track["title"].as_str().is_some_and(|s| {
                !wanted_title.is_empty() && normalize_folded(&identity_title(s)) == wanted_title
            });
            let artist_ok = track["artist"]["name"].as_str().is_some_and(|s| {
                let norm = normalize_folded(s);
                prefix_match(&norm, &wanted_artist) || prefix_match(&norm, &p_artist)
            });
            title_ok && artist_ok
        })
        .map(|track| {
            let diff = match (wanted_secs, track["duration"].as_f64()) {
                (Some(target), Some(secs)) => (secs - target).abs(),
                _ => 0.0,
            };
            (diff as u64, track.clone())
        })
        .collect();
    ranked.sort_by_key(|(diff, _)| *diff);
    ranked.into_iter().next().map(|(_, track)| track)
}

/// Parse Deezer GraphQL `track.lyrics` into timed lines (word-by-word >
/// synchronized lines > plain text; millisecond ints), mirroring
/// LyricsPlus `NormalizeDeezerLyrics`.
fn parse_deezer_lyrics(
    lyrics: &Value,
    title: Option<&str>,
    artist: Option<&str>,
    album: Option<&str>,
) -> Option<(ParsedLyrics, &'static str)> {
    let ms = |v: &Value| v.as_f64().map(|f| f.round() as u64);
    let mut lines: Vec<LyricLine> = Vec::new();
    let mut sync_type = "plain";
    if let Some(word_lines) = lyrics["synchronizedWordByWordLines"].as_array() {
        for line in word_lines {
            let words: Vec<LyricWord> = line["words"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .enumerate()
                        .filter_map(|(i, w)| {
                            let text = w["word"].as_str()?;
                            let start = ms(&w["start"]).unwrap_or(0);
                            let end = ms(&w["end"]);
                            let text = if i + 1 < arr.len() {
                                format!("{text} ")
                            } else {
                                text.to_owned()
                            };
                            Some(LyricWord {
                                start_ms: start,
                                end_ms: end,
                                speaker: None,
                                is_background: false,
                                text,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let text: String = words.iter().map(|w| w.text.as_str()).collect();
            if text.trim().is_empty() {
                continue;
            }
            lines.push(LyricLine {
                start_ms: ms(&line["start"]),
                end_ms: ms(&line["end"]),
                speaker: None,
                is_background: false,
                text,
                words,
            });
        }
        if !lines.is_empty() {
            sync_type = "wordsync";
        }
    }
    if lines.is_empty()
        && let Some(synced) = lyrics["synchronizedLines"].as_array()
    {
        for line in synced {
            let text = line["line"].as_str().unwrap_or_default().trim();
            if text.is_empty() {
                continue;
            }
            let start = ms(&line["milliseconds"]);
            lines.push(LyricLine {
                start_ms: start,
                end_ms: start.zip(ms(&line["duration"])).map(|(s, d)| s + d),
                speaker: None,
                is_background: false,
                text: text.to_owned(),
                words: Vec::new(),
            });
        }
        if !lines.is_empty() {
            sync_type = "synced";
        }
    }
    if lines.is_empty()
        && let Some(text) = lyrics["text"].as_str().filter(|s| !s.trim().is_empty())
    {
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if !line.trim().is_empty() {
                lines.push(LyricLine {
                    start_ms: None,
                    end_ms: None,
                    speaker: None,
                    is_background: false,
                    text: line.to_owned(),
                    words: Vec::new(),
                });
            }
        }
        sync_type = "plain";
    }
    if lines.is_empty() {
        return None;
    }
    Some((
        ParsedLyrics {
            title: title.map(str::to_owned),
            artist: artist.map(str::to_owned),
            album: album.map(str::to_owned),
            lines,
        },
        sync_type,
    ))
}

/// Deezer timed lyrics via pipe GraphQL (LyricsPlus port). Keyless search
/// resolves the track; lyrics require `VEY_DEEZER_ARL` (renewed to a JWT).
/// Without the env credential this is a silent no-op.
pub async fn fetch_deezer(
    client: &Client,
    query: &LyricsQuery,
) -> Result<Vec<Alternative>, ProviderError> {
    if deezer_env_cookie().is_none() {
        return Ok(Vec::new());
    }
    if query.title.trim().is_empty() || query.artist.trim().is_empty() {
        return Ok(Vec::new());
    }
    let Some(jwt) = deezer_jwt(client).await else {
        return Ok(Vec::new());
    };
    let term = format!("{} {}", query.title.trim(), query.artist.trim());
    let search = get_json(
        client
            .get("https://api.deezer.com/search/track")
            .query(&[("q", term.as_str()), ("limit", "10")]),
        "deezer",
    )
    .await?;
    let Some(tracks) = search["data"].as_array() else {
        return Ok(Vec::new());
    };
    let Some(track) = deezer_best_match(tracks, query) else {
        return Ok(Vec::new());
    };
    let track_id = track["id"]
        .as_u64()
        .map(|n| n.to_string())
        .or_else(|| track["id"].as_str().map(str::to_owned));
    let Some(track_id) = track_id.filter(|s| !s.is_empty()) else {
        return Ok(Vec::new());
    };
    let payload = serde_json::json!({
        "operationName": "GetLyrics",
        "variables": {"trackId": track_id},
        "query": DEEZER_GRAPHQL_QUERY,
    });
    let response = send_retry(
        client
            .post("https://pipe.deezer.com/api")
            .header("Authorization", format!("Bearer {jwt}"))
            .header("Content-Type", "application/json")
            .header("Accept", "*/*")
            .header("User-Agent", DEEZER_USER_AGENT)
            .json(&payload),
        "deezer",
    )
    .await?;
    if !response.status().is_success() {
        return Err(provider_error(
            "deezer",
            format!("lyrics HTTP {}", response.status()),
        ));
    }
    let body = bounded_body(response, "deezer").await?;
    let parsed: Value = serde_json::from_slice(&body).map_err(|e| provider_error("deezer", e))?;
    if let Some(message) = parsed["errors"][0]["message"].as_str() {
        let lowered = message.to_ascii_lowercase();
        if lowered.contains("token") || lowered.contains("unauthorized") {
            let mut guard = DEEZER_TOKEN_STATE.lock().await;
            guard.jwt = None;
            guard.expires_at = None;
            return Ok(Vec::new());
        }
        return Err(provider_error("deezer", message.to_owned()));
    }
    let lyrics = &parsed["data"]["track"]["lyrics"];
    let title = track["title"].as_str().unwrap_or(&query.title);
    let artist = track["artist"]["name"].as_str().unwrap_or(&query.artist);
    let album = track["album"]["title"].as_str().or(query.album.as_deref());
    let Some((parsed_lyrics, sync_type)) =
        parse_deezer_lyrics(lyrics, Some(title), Some(artist), album)
    else {
        return Ok(Vec::new());
    };
    let ttml = to_ttml(&parsed_lyrics, sync_type, "deezer-graphql");
    let mut item = Alternative {
        provider: "deezer",
        source_url: track["link"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("https://www.deezer.com/track/{track_id}")),
        attribution: "deezer",
        license: license_for("deezer"),
        sync_type,
        priority: 0,
        format: "ttml",
        ttml,
        raw: lyrics.to_string(),
        lyrics: Some(parsed_lyrics),
        metadata: BTreeMap::new(),
    };
    item.metadata
        .insert("deezer_id".into(), Value::String(track_id.clone()));
    if let Some(isrc) = track["isrc"].as_str().filter(|s| valid_isrc(s)) {
        item.metadata
            .insert("isrc".into(), Value::String(isrc.to_owned()));
    }
    if let Some(writers) = lyrics["writers"].as_str().filter(|s| !s.trim().is_empty()) {
        let names: Vec<Value> = writers
            .split(", ")
            .map(|w| Value::String(w.trim().to_owned()))
            .filter(|w| w.as_str().is_some_and(|s| !s.is_empty()))
            .collect();
        if !names.is_empty() {
            item.metadata
                .insert("songwriters".into(), Value::Array(names));
        }
    }
    if let Some(copyright) = lyrics["copyright"].as_str().filter(|s| !s.is_empty()) {
        item.metadata
            .insert("copyright".into(), Value::String(copyright.to_owned()));
    }
    item.priority = compute_priority(&item);
    Ok(vec![item])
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

/// One Unison `/lyrics` probe by a single identity parameter; returns the
/// `data` object when the service resolves it.
async fn unison_data_probe(fast: &Client, params: &[(&str, &str)]) -> Option<Value> {
    let body = fast_get_json(
        fast.get("https://unison.betterlyrics.org/lyrics")
            .query(params),
    )
    .await?;
    body["data"].is_object().then(|| body["data"].clone())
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
        // Probe every known identity in parallel and keep the first hit in
        // priority order (video > ISRC > Spotify > title/artist). The old
        // sequential chain could burn up to four 3 s timeouts back to back
        // before the provider wave even started.
        let by_video = async {
            match query.video_id.as_deref() {
                Some(v) => unison_data_probe(fast, &[("v", v)]).await,
                None => None,
            }
        };
        let by_isrc = async {
            match query.isrc.as_deref() {
                Some(v) => unison_data_probe(fast, &[("isrc", v)]).await,
                None => None,
            }
        };
        let by_spotify = async {
            match query.spotify_id.as_deref() {
                Some(v) => unison_data_probe(fast, &[("spotify", v)]).await,
                None => None,
            }
        };
        let by_song = async {
            if !query.title.trim().is_empty() && !query.artist.trim().is_empty() {
                unison_data_probe(
                    fast,
                    &[
                        ("song", query.title.as_str()),
                        ("artist", query.artist.as_str()),
                    ],
                )
                .await
            } else {
                None
            }
        };
        let (by_video, by_isrc, by_spotify, by_song) =
            tokio::join!(by_video, by_isrc, by_spotify, by_song);
        by_video.or(by_isrc).or(by_spotify).or(by_song)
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
    // Snapshot wave-1 inputs so the second pass below only re-runs lookups
    // whose inputs actually changed (previously iTunes search ran twice with
    // identical arguments on most queries).
    let wave1_deferred_identity = query.title.trim().is_empty() || query.artist.trim().is_empty();
    let wave1_ids = (
        query.isrc.clone(),
        query.spotify_id.clone(),
        query.apple_music_id.clone(),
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
    let wave1_itunes_none = itunes_meta.is_none();
    if let Some(itunes) = itunes_meta {
        apply_itunes_payload(query, meta, &itunes);
    }

    let ids_changed_in_wave1 = wave1_ids.0 != query.isrc
        || wave1_ids.1 != query.spotify_id
        || wave1_ids.2 != query.apple_music_id;
    let need_bini_second_pass = binilink_meta.is_none()
        && ids_changed_in_wave1
        && (query.isrc.is_some() || query.spotify_id.is_some() || query.apple_music_id.is_some());
    let need_yt_search = query.video_id.is_none()
        && !query.title.trim().is_empty()
        && !query.artist.trim().is_empty();
    // Wave 1 already ran the iTunes search whenever title/artist were known;
    // only re-run it when identity was deferred to wave-1 discoveries.
    let need_itunes_second_pass = wave1_deferred_identity
        && wave1_itunes_none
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
    if let Some(key_id) = item
        .metadata
        .get("submitter")
        .and_then(|v| v["keyId"].as_str())
        .map(str::to_owned)
    {
        item.metadata
            .entry("submitter_key_id".into())
            .or_insert(Value::String(key_id));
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

/// Title form used only for identity matching: cosmetic bracketed segments
/// (`(feat. X)`, `(Remastered 2011)`, `(1987)`) and a trailing
/// ` - Remastered ...` suffix are dropped, while segments carrying other
/// version tokens (live/remix/acoustic/...) are kept so `version_tokens`
/// still distinguishes those recordings.
fn identity_title(title: &str) -> String {
    let mut base = title;
    if let Some(idx) = title.rfind(" - ") {
        let suffix = &title[idx + 3..];
        let toks = version_tokens(suffix);
        if !toks.is_empty() && toks.iter().all(|t| t == "remaster" || t == "remastered") {
            base = &title[..idx];
        }
    }
    let mut out = String::with_capacity(base.len());
    let mut depth = 0usize;
    let mut segment = String::new();
    for ch in base.chars() {
        match ch {
            '(' | '[' | '（' => {
                depth += 1;
                segment.push(ch);
            }
            ')' | ']' | '）' if depth > 0 => {
                segment.push(ch);
                depth -= 1;
                if depth == 0 {
                    let toks = version_tokens(&segment);
                    let cosmetic = toks.iter().all(|t| t == "remaster" || t == "remastered");
                    if !cosmetic {
                        out.push_str(&segment);
                    }
                    segment.clear();
                }
            }
            _ if depth > 0 => segment.push(ch),
            _ => out.push(ch),
        }
    }
    if depth > 0 {
        out.push_str(&segment);
    }
    out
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
        if normalize_folded(&identity_title(title))
            != normalize_folded(&identity_title(target_title))
        {
            return false;
        }
        if version_tokens(&identity_title(title)) != version_tokens(&identity_title(target_title)) {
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
        // De-duplicate by provider + normalized text, keeping the highest
        // priority variant (input is priority-sorted by the caller, so the
        // first occurrence wins); previously duplicates passed through here.
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        alternatives.retain(|item| {
            let key = format!(
                "{}|{}",
                item.provider,
                fnv1a_hex(&validation::normalize_lyrics_text(&alternative_text(item)))
            );
            seen.insert(key)
        });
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
            let text = alternative_text(&item);
            if !has_lyric_words(&text) {
                continue;
            }
            // Record the provider+text key so a later original-language
            // candidate with the same text cannot slip in as a duplicate
            // of a retained derivative (and vice versa).
            let key = format!(
                "{}|{}",
                item.provider,
                fnv1a_hex(&validation::normalize_lyrics_text(&text))
            );
            if !seen.insert(key) {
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
    // Accepted near-duplicates with different timings (same normalized
    // text from the same provider) collapse here; the text key makes this
    // safe in both modes and keeps the richest variant.
    deduplicate(&mut alternatives, query.full);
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

/// Per-provider wall-clock budget in the resolve pipeline. Multi-step
/// providers normally finish in a few seconds; without a cap a retry storm
/// (3 attempts x 8 s timeouts per step) can stall the final response long
/// after every other provider has landed.
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(12);

fn spawn_provider<Fut>(
    set: &mut tokio::task::JoinSet<Result<Vec<Alternative>, ProviderError>>,
    provider: &'static str,
    fut: Fut,
) where
    Fut: std::future::Future<Output = Result<Vec<Alternative>, ProviderError>> + Send + 'static,
{
    set.spawn(async move {
        match tokio::time::timeout(PROVIDER_TIMEOUT, fut).await {
            Ok(result) => result,
            Err(_) => Err(ProviderError {
                provider,
                message: "provider timeout".into(),
            }),
        }
    });
}

/// Reject queries `resolve_query_context` would reject, without any network
/// traffic, so the early provider wave can start before context resolution.
fn validate_query_early(query: &LyricsQuery) -> Result<(), String> {
    let mut has_id = query.video_id.is_some()
        || query.spotify_id.is_some()
        || query.apple_music_id.is_some()
        || query.isrc.is_some();
    if let Some(track_url) = query.track_url.as_deref() {
        if track_url.len() > 2048 {
            return Err("track_url is too long".into());
        }
        if parse_track_url(track_url).is_none() {
            return Err("unsupported track_url".into());
        }
        has_id = true;
    }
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
    Ok(())
}

/// Streaming variant of [`resolve_uncached`]: title/artist-only providers
/// start immediately on the caller's query while context resolution runs in
/// parallel; ID-aware providers spawn onto the same `JoinSet` once the
/// enriched query lands. A partial validated `Response` is emitted via
/// `on_progress` as each provider returns results (snapshots taken before
/// enrichment completes use the caller's original query/meta).
pub async fn resolve_uncached_streaming<F>(
    client: &Client,
    fast: &Client,
    query: LyricsQuery,
    mut on_progress: F,
) -> Result<Response, String>
where
    F: FnMut(Response) + Send,
{
    validate_query_early(&query)?;
    let mut errors = Vec::new();
    let caller_gave_album = query.album.is_some();

    let pre_query = query.clone();
    let pre_meta = TrackMeta::default();
    let mut set = tokio::task::JoinSet::new();
    // Early wave: title/artist-only providers on the caller's query,
    // overlapping context resolution instead of waiting behind it.
    {
        let c = client.clone();
        let q = pre_query.clone();
        spawn_provider(
            &mut set,
            "lrclib",
            async move { fetch_lrclib(&c, &q).await },
        );
    }
    {
        let c = client.clone();
        let q = pre_query.clone();
        spawn_provider(
            &mut set,
            "qqmusic",
            async move { fetch_qqmusic(&c, &q).await },
        );
    }
    {
        let c = client.clone();
        let q = pre_query.clone();
        spawn_provider(&mut set, "kugou", async move { fetch_kugou(&c, &q).await });
    }
    {
        let c = client.clone();
        let q = pre_query.clone();
        spawn_provider(&mut set, "lyrics.ovh", async move {
            fetch_lyricsovh(&c, &q).await
        });
    }
    {
        let c = client.clone();
        let q = pre_query.clone();
        spawn_provider(&mut set, "apple music", async move {
            fetch_apple_music(&c, &q).await
        });
    }
    {
        let c = client.clone();
        let q = pre_query.clone();
        spawn_provider(
            &mut set,
            "spotify",
            async move { fetch_spotify(&c, &q).await },
        );
    }
    {
        let c = client.clone();
        let q = pre_query.clone();
        spawn_provider(
            &mut set,
            "deezer",
            async move { fetch_deezer(&c, &q).await },
        );
    }

    // Context resolution owns the (mutated) query/meta in a spawned task so
    // early results can stream out while it runs.
    let mut ctx_handle = tokio::spawn({
        let fast = fast.clone();
        let mut query = query;
        async move {
            let mut meta = TrackMeta::default();
            let res = resolve_query_context(&fast, &mut query, &mut meta).await;
            (res, query, meta)
        }
    });

    let mut alternatives: Vec<Alternative> = Vec::new();
    let mut enriched: Option<(LyricsQuery, TrackMeta)> = None;
    while enriched.is_none() || !set.is_empty() {
        tokio::select! {
            biased;
            joined = set.join_next(), if !set.is_empty() => {
                match joined {
                    Some(Ok(Ok(mut values))) if !values.is_empty() => {
                        alternatives.append(&mut values);
                        let (snap_query, snap_meta) = match &enriched {
                            Some((q, m)) => (q.clone(), m.clone()),
                            None => (pre_query.clone(), pre_meta.clone()),
                        };
                        on_progress(finalize_response_from_alternatives(
                            snap_query,
                            snap_meta,
                            alternatives.clone(),
                            errors.clone(),
                        ));
                    }
                    Some(Ok(Err(error))) => errors.push(error),
                    _ => {}
                }
            }
            joined_ctx = &mut ctx_handle, if enriched.is_none() => {
                let (res, mut ctx_query, ctx_meta) =
                    joined_ctx.map_err(|e| e.to_string())?;
                res?;
                if !caller_gave_album {
                    // Keep auto-discovered album in `meta` for display,
                    // without letting a single/compilation difference
                    // reject valid studio lyrics.
                    ctx_query.album = None;
                }
                let late_query = ctx_query.clone();
                enriched = Some((ctx_query, ctx_meta));
                // Late wave: ID-aware providers benefit from the enriched
                // query (discovered video_id / ISRC / Spotify / Apple IDs).
                {
                    let c = client.clone();
                    let q = late_query.clone();
                    spawn_provider(&mut set, "youtube music", async move {
                        fetch_youtube_music(&c, &q).await
                    });
                }
                {
                    let c = client.clone();
                    let q = late_query.clone();
                    spawn_provider(&mut set, "unison", async move {
                        fetch_unison(&c, &q).await
                    });
                }
                {
                    let c = client.clone();
                    let q = late_query.clone();
                    spawn_provider(&mut set, "binimum", async move {
                        fetch_binimum(&c, &q).await
                    });
                }
            }
        }
    }

    let (mut query, meta) = enriched.expect("context resolution completed");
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
    if alternatives.is_empty() && !query.title.trim().is_empty() && !query.artist.trim().is_empty()
    {
        // Last resort: AZLyrics HTML scrape (never bypasses access
        // challenges; `fetch_azlyrics` errors out cleanly when blocked).
        match tokio::time::timeout(PROVIDER_TIMEOUT, fetch_azlyrics(client, &query)).await {
            Ok(Ok(mut az)) => alternatives.append(&mut az),
            Ok(Err(message)) => errors.push(ProviderError {
                provider: "azlyrics",
                message,
            }),
            Err(_) => errors.push(ProviderError {
                provider: "azlyrics",
                message: "provider timeout".into(),
            }),
        }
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
        "apple music" => 16_000_000,
        "binimum" => 15_000_000,
        "spotify" => 14_000_000,
        "qqmusic" => 12_000_000,
        "lrclib" => 9_000_000,
        "kugou" => 6_000_000,
        "deezer" => 5_000_000,
        "qqmusic-romanization" => 4_000_000,
        "lyrics.ovh" => 2_000_000,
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

/// Timing richness of one alternative (higher is richer): word/syllable
/// timings beat line timings, which beat plain text/no timings. Within a
/// class, more word-timed lines and more lines win. `sync_rank` (lower is
/// richer) is folded in inverted so equal word coverage still prefers the
/// richer sync type. Used to keep the best variant of a duplicate group.
fn timing_richness_rank(item: &Alternative) -> (u8, u64, u64, std::cmp::Reverse<u8>) {
    let Some(lyrics) = item.lyrics.as_ref() else {
        return (0, 0, 0, std::cmp::Reverse(3));
    };
    let word_lines = lyrics.lines.iter().filter(|l| !l.words.is_empty()).count() as u64;
    let timed_lines = lyrics.lines.iter().filter(|l| l.start_ms.is_some()).count() as u64;
    let class = if word_lines > 0 {
        2
    } else if timed_lines > 0 {
        1
    } else {
        0
    };
    (
        class,
        word_lines,
        timed_lines,
        std::cmp::Reverse(sync_rank(item.sync_type)),
    )
}

/// Normalized lyric text used as the duplicate-group key in both modes.
/// `full` mode previously keyed on the serde_json of the full lines, so
/// the same text with different timings/word spans never merged (which,
/// with vey always sending `full: true`, surfaced as e.g. three identical
/// "LRCLib · RichSync" entries). Keying on the normalized text — the same
/// `validation::normalize_lyrics_text` the `!full` branch conceptually
/// targets — collapses those regardless of timing. `!full` keeps its
/// historical `normalize` key semantics unchanged.
fn dedup_text_key(item: &Alternative, full: bool) -> String {
    let Some(lyrics) = item.lyrics.as_ref() else {
        return String::new();
    };
    if full {
        validation::normalize_lyrics_text(&alternative_text(item))
    } else {
        lyrics
            .lines
            .iter()
            .map(|line| normalize(&line.text))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub fn deduplicate(alternatives: &mut Vec<Alternative>, full: bool) {
    // Keep the best variant per (provider, normalized-text) group: richest
    // timing first, then the caller's existing order (callers sort by
    // priority before calling, so the earliest — highest-priority —
    // variant wins ties). The sort is stable, so equal-richness variants
    // retain their incoming priority order; the winner is then moved to
    // the position of the group's first occurrence so output ordering is
    // unchanged for non-duplicate groups.
    let mut indexed: Vec<(usize, Alternative)> = alternatives.drain(..).enumerate().collect();
    indexed.sort_by(|a, b| {
        timing_richness_rank(&b.1)
            .cmp(&timing_richness_rank(&a.1))
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut merged: Vec<(usize, String, Alternative)> = Vec::new();
    for (orig_idx, mut item) in indexed {
        let key = dedup_text_key(&item, full);
        if key.is_empty() {
            // No lyric text (missing/wordless lines): pass through as its
            // own singleton rather than dropping it on a shared empty key.
            merged.push((orig_idx, String::new(), item));
            continue;
        }
        if let Some((_, _, existing)) = merged.iter_mut().find(|(_, k, candidate)| {
            !k.is_empty() && candidate.provider == item.provider && *k == key
        }) {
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
            merged.push((orig_idx, key, item));
        }
    }
    // Restore first-occurrence order of the surviving groups.
    merged.sort_by_key(|(orig_idx, _, _)| *orig_idx);
    *alternatives = merged.into_iter().map(|(_, _, item)| item).collect();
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
        // Keyword search can return unrelated popular uploads for obscure
        // queries; with no title/artist/ID corroboration (`match_confidence`
        // near zero) they must not become unverified pass-through results.
        candidates.retain(|item| {
            item.metadata
                .get("match_confidence")
                .and_then(Value::as_u64)
                .is_some_and(|confidence| confidence >= 25)
        });
    }
    candidates.sort_by_key(unison_rank);
    // Keep up to three distinct-text variants (previously only the single
    // best): identical texts merge downstream in `deduplicate`, while
    // different texts are genuine recording/edit alternatives.
    let mut seen_texts: Vec<String> = Vec::new();
    candidates.retain(|item| {
        let key = fnv1a_hex(&validation::normalize_lyrics_text(&alternative_text(item)));
        if seen_texts.contains(&key) {
            false
        } else {
            seen_texts.push(key);
            true
        }
    });
    candidates.truncate(3);
    Ok(candidates)
}

/// Normalized-text hash of a raw LRCLib record's best lyric field
/// (lyricsfile, then syncedLyrics, then plainLyrics — richest first).
/// Empty when the record carries no lyric text. Used to de-duplicate
/// records across `/api/get` + `/api/search` results before expansion:
/// different uploads of the same song frequently repeat identical text,
/// which would otherwise reappear as duplicate alternatives downstream.
fn lrclib_record_text_key(record: &Value) -> String {
    for field in ["lyricsfile", "syncedLyrics", "plainLyrics"] {
        if let Some(raw) = record[field].as_str().filter(|s| !s.trim().is_empty()) {
            // Key on parsed line text (timings stripped), so the same lyric
            // text in a differently-timed LRC/YAML field still collides.
            let text = parse(raw).map_or_else(
                || raw.to_owned(),
                |(_, _, lines)| {
                    lines
                        .iter()
                        .map(|line| line.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                },
            );
            let key = fnv1a_hex(&validation::normalize_lyrics_text(&text));
            if !key.is_empty() {
                return key;
            }
        }
    }
    String::new()
}

/// Build every alternative (richsync/wordsync/synced/plain as available)
/// contributed by one LRCLib record. A record often carries the *same*
/// text in `lyricsfile`, `syncedLyrics` and `plainLyrics`; only the
/// richest representation of each distinct normalized text is kept
/// (YAML first, then synced, then plain), so one record contributes at
/// most one alternative per distinct text.
fn lrclib_record_alternatives(record: &Value, query: &LyricsQuery) -> Vec<Alternative> {
    let mut results = Vec::new();
    let mut seen_texts: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut push_unique = |results: &mut Vec<Alternative>, item: Alternative| {
        let key = fnv1a_hex(&validation::normalize_lyrics_text(&alternative_text(&item)));
        if !key.is_empty() && !seen_texts.insert(key) {
            return;
        }
        results.push(item);
    };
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
            push_unique(&mut results, a);
        }
    }
    if query.full || !has_synced_or_rich {
        for (field, expected) in [("syncedLyrics", "synced"), ("plainLyrics", "plain")] {
            if field == "plainLyrics" && !query.full && !results.is_empty() {
                break;
            }
            if let Some(raw) = record[field].as_str().filter(|s| !s.trim().is_empty()) {
                for mut a in one(
                    "lrclib",
                    raw,
                    record["trackName"].as_str().or(Some(&query.title)),
                    record["artistName"].as_str().or(Some(&query.artist)),
                    record["albumName"].as_str().or(query.album.as_deref()),
                ) {
                    a.sync_type = expected;
                    if let Some(url) = record_url.as_ref() {
                        a.source_url = url.clone();
                    }
                    if let Some(id) = record.get("id") {
                        a.metadata.insert("id".into(), id.clone());
                    }
                    a.priority = compute_priority(&a);
                    push_unique(&mut results, a);
                }
            }
        }
    }
    results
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
    let record = match get_res {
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
    let search_matches: Vec<Value> = search_res
        .ok()
        .map(|found| {
            let wanted_title = normalize_folded(&identity_title(&query.title));
            let wanted_artist = normalize_folded(&query.artist);
            let p_artist = normalize_folded(primary_artist(&query.artist));
            let wanted_secs = duration.map(|d| d as f64);
            let duration_diff = |item: &Value| -> f64 {
                match (wanted_secs, item["duration"].as_f64()) {
                    (Some(target), Some(secs)) => (secs - target).abs(),
                    _ => 0.0,
                }
            };
            let mut matches = found
                .as_array()
                .into_iter()
                .flatten()
                .filter(|item| {
                    let same_title = item["trackName"]
                        .as_str()
                        .is_some_and(|s| normalize_folded(&identity_title(s)) == wanted_title);
                    let same_artist = item["artistName"].as_str().is_some_and(|s| {
                        let norm = normalize_folded(s);
                        norm == wanted_artist
                            || norm.contains(&wanted_artist)
                            || wanted_artist.contains(&norm)
                            || (!p_artist.is_empty()
                                && (norm.contains(&p_artist) || p_artist.contains(&norm)))
                    });
                    // Accept ±20 s (radio/single edits) but rank closeness
                    // below sync quality when picking records.
                    let same_duration = wanted_secs.is_none_or(|target| {
                        item["duration"]
                            .as_f64()
                            .is_some_and(|secs| (secs - target).abs() <= 20.0)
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
                    (duration_diff(item) * 10.0) as u64,
                )
            });
            // Keep the best few distinct LRCLib records (different uploads
            // of the same song with different sync quality). De-duplicate
            // by id *and* by normalized-text hash: different upload ids
            // frequently carry identical text, which would otherwise
            // expand into duplicate alternatives downstream.
            let mut seen_ids: Vec<Value> = Vec::new();
            let mut seen_texts: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            let mut distinct = Vec::new();
            for matched in matches {
                let id = matched.get("id").cloned().unwrap_or(Value::Null);
                if seen_ids.contains(&id) {
                    continue;
                }
                let text_key = lrclib_record_text_key(&matched);
                if !text_key.is_empty() && !seen_texts.insert(text_key) {
                    continue;
                }
                seen_ids.push(id);
                distinct.push(matched);
                if distinct.len() >= 3 {
                    break;
                }
            }
            distinct
        })
        .unwrap_or_default();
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
    // Candidate records, best first: the exact `/api/get` hit (when it has
    // lyrics) plus up to two further distinct search matches. Previously
    // only a single record survived, discarding other sync-quality uploads.
    let mut records: Vec<Value> = Vec::new();
    let mut record_texts: std::collections::HashSet<String> = std::collections::HashSet::new();
    if get_has_lyrics {
        record_texts.insert(lrclib_record_text_key(&record));
        records.push(record.clone());
    }
    for matched in &search_matches {
        if records.len() >= 3 {
            break;
        }
        let duplicate = matched.get("id").is_some()
            && records
                .iter()
                .any(|seen| seen.get("id") == matched.get("id"));
        if duplicate {
            continue;
        }
        // Different upload ids carrying identical text would expand into
        // duplicate alternatives; keep only the first (best) record.
        let text_key = lrclib_record_text_key(matched);
        if !text_key.is_empty() && !record_texts.insert(text_key) {
            continue;
        }
        records.push(matched.clone());
    }
    if records.is_empty() {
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
                let wanted_title = normalize_folded(&identity_title(clean_title));
                let wanted_artist = normalize_folded(p_artist);
                let wanted_secs = duration.map(|d| d as f64);
                let mut matches: Vec<Value> = found
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| {
                        let same_title = item["trackName"]
                            .as_str()
                            .is_some_and(|s| normalize_folded(&identity_title(s)) == wanted_title);
                        let same_artist = item["artistName"].as_str().is_some_and(|s| {
                            let norm = normalize_folded(s);
                            !norm.is_empty()
                                && (norm.contains(&wanted_artist) || wanted_artist.contains(&norm))
                        });
                        let same_duration = wanted_secs.is_none_or(|target| {
                            item["duration"]
                                .as_f64()
                                .is_some_and(|secs| (secs - target).abs() <= 20.0)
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
                        wanted_secs.map_or(0, |target| {
                            (item["duration"]
                                .as_f64()
                                .map_or(0.0, |secs| (secs - target).abs())
                                * 10.0) as u64
                        }),
                    )
                });
                // Take up to two records with distinct ids and texts.
                let mut taken = 0;
                for matched in matches {
                    if taken >= 2 {
                        break;
                    }
                    let text_key = lrclib_record_text_key(&matched);
                    if !text_key.is_empty() && !record_texts.insert(text_key) {
                        continue;
                    }
                    records.push(matched);
                    taken += 1;
                }
            }
        }
    }
    if records.is_empty() {
        // Free-text fallback: `/api/search?q=...` also surfaces records whose
        // trackName embeds the artist ("Artist - Title") or other exports
        // that exact track/artist search misses.
        let p_artist = primary_artist(&query.artist);
        let base_title = strip_parens(&query.title);
        let q = format!("{} {}", base_title.trim(), p_artist.trim());
        if let Ok(found) = get_json(
            client
                .get("https://lrclib.net/api/search")
                .query(&[("q", q.as_str())]),
            "lrclib",
        )
        .await
        {
            let wanted_title = normalize_folded(&identity_title(&query.title));
            let wanted_artist = normalize_folded(&query.artist);
            let p_wanted = normalize_folded(p_artist);
            let wanted_secs = duration.map(|d| d as f64);
            let mut matches: Vec<Value> = found
                .as_array()
                .into_iter()
                .flatten()
                .filter(|item| {
                    let title_ok = !wanted_title.is_empty()
                        && item["trackName"].as_str().is_some_and(|s| {
                            let t = normalize_folded(&identity_title(s));
                            t == wanted_title || t.ends_with(&wanted_title)
                        });
                    let artist_ok = item["artistName"].as_str().is_some_and(|s| {
                        let norm = normalize_folded(s);
                        !norm.is_empty()
                            && (norm == wanted_artist
                                || norm.contains(&wanted_artist)
                                || wanted_artist.contains(&norm)
                                || (!p_wanted.is_empty()
                                    && (norm.contains(&p_wanted) || p_wanted.contains(&norm))))
                    });
                    let same_duration = wanted_secs.is_none_or(|target| {
                        item["duration"]
                            .as_f64()
                            .is_some_and(|secs| (secs - target).abs() <= 20.0)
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
                    title_ok && artist_ok && same_duration && has_any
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
                    wanted_secs.map_or(0, |target| {
                        (item["duration"]
                            .as_f64()
                            .map_or(0.0, |secs| (secs - target).abs())
                            * 10.0) as u64
                    }),
                )
            });
            // Take up to two records with distinct texts.
            let mut taken = 0;
            for matched in matches {
                if taken >= 2 {
                    break;
                }
                let text_key = lrclib_record_text_key(&matched);
                if !text_key.is_empty() && !record_texts.insert(text_key) {
                    continue;
                }
                records.push(matched);
                taken += 1;
            }
        }
    }
    let mut results = Vec::new();
    for candidate in &records {
        results.extend(lrclib_record_alternatives(candidate, query));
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
        // ISRC and title/artist lookups are independent: race them and merge
        // (previously an ISRC miss serially fell through to title, then a
        // cleaned retry, each replacing the previous result set).
        let isrc_fut = async {
            match isrc.as_deref() {
                Some(code) => get_json(
                    client
                        .get("https://lyrics-api.binimum.org/")
                        .query(&[("isrc", code)]),
                    "binimum",
                )
                .await
                .unwrap_or(Value::Null),
                None => Value::Null,
            }
        };
        let title_fut = async {
            if query.title.trim().is_empty() || query.artist.trim().is_empty() {
                return Value::Null;
            }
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
            get_json(request, "binimum").await.unwrap_or(Value::Null)
        };
        let (isrc_value, title_value) = tokio::join!(isrc_fut, title_fut);
        let mut results: Vec<Value> = Vec::new();
        for source in [&isrc_value, &title_value] {
            if let Some(items) = source["results"].as_array() {
                for item in items {
                    let duplicate = item["lyricsUrl"].as_str().is_some_and(|url| {
                        results
                            .iter()
                            .any(|seen| seen["lyricsUrl"].as_str() == Some(url))
                    });
                    if !duplicate {
                        results.push(item.clone());
                    }
                }
            }
        }
        if results.is_empty() && !query.title.trim().is_empty() && !query.artist.trim().is_empty() {
            let p_artist = primary_artist(&query.artist);
            let base_title = strip_parens(&query.title);
            let clean_title = base_title.trim();
            if p_artist != query.artist.trim() || clean_title != query.title.trim() {
                let retry = client
                    .get("https://lyrics-api.binimum.org/")
                    .query(&[("track", clean_title), ("artist", p_artist)]);
                let retry_value = get_json(retry, "binimum").await.unwrap_or(Value::Null);
                if let Some(items) = retry_value["results"].as_array() {
                    results.extend(items.iter().cloned());
                }
            }
        }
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
            // Race the search spellings in parallel and keep the hit from
            // the highest-priority query that produced one.
            let mut search_set = tokio::task::JoinSet::new();
            for (qi, q) in queries.iter().enumerate() {
                let client = client.clone();
                let q = (*q).to_owned();
                let wanted_title = wanted_title.clone();
                let wanted_artist = wanted_artist.clone();
                let p_wanted_artist = p_wanted_artist.clone();
                search_set.spawn(async move {
                    let search = get_json(
                        client
                            .get("https://lrc.red/search.json")
                            .query(&[("q", q.as_str())]),
                        "binimum",
                    )
                    .await
                    .ok()?;
                    let hit = search["hits"].as_array().into_iter().flatten().find(|hit| {
                        let hit_title = normalize_folded(hit["title"].as_str().unwrap_or_default());
                        let hit_artist =
                            normalize_folded(hit["artist"].as_str().unwrap_or_default());
                        let title_ok = wanted_title.is_empty() || hit_title == wanted_title;
                        let artist_ok = wanted_artist.is_empty()
                            || hit_artist.contains(&wanted_artist)
                            || wanted_artist.contains(&hit_artist)
                            || (!p_wanted_artist.is_empty()
                                && (hit_artist.contains(&p_wanted_artist)
                                    || p_wanted_artist.contains(&hit_artist)));
                        title_ok && artist_ok && hit["isrc"].as_str().is_some_and(valid_isrc)
                    });
                    hit.and_then(|h| h["isrc"].as_str())
                        .map(|found| (qi, found.to_owned()))
                });
            }
            let mut best_hit: Option<(usize, String)> = None;
            while let Some(joined) = search_set.join_next().await {
                if let Ok(Some((qi, found))) = joined
                    && best_hit.as_ref().is_none_or(|(best_qi, _)| qi < *best_qi)
                {
                    best_hit = Some((qi, found));
                }
            }
            if let Some((_, found)) = best_hit {
                isrc_found = Some(found);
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

/// KuGou KRC payloads arrive as `krc1` + XOR-obfuscated zlib stream
/// (repeating 16-byte key, index resets at the payload start).
// Fixed 16-byte XOR key from LyricDecoder (MIT), via UniLyric.
const KUGOU_KRC_KEY: [u8; 16] = [
    0x40, 0x47, 0x61, 0x77, 0x5E, 0x32, 0x74, 0x47, 0x51, 0x36, 0x31, 0x2D, 0xCE, 0xD2, 0x6E, 0x69,
];

fn decrypt_kugou_krc(bytes: &[u8]) -> Option<String> {
    if !bytes.starts_with(b"krc") {
        return None;
    }
    let payload = bytes.strip_prefix(b"krc1").unwrap_or(bytes);
    let decoded: Vec<u8> = payload
        .iter()
        .enumerate()
        .map(|(i, b)| b ^ KUGOU_KRC_KEY[i % 16])
        .collect();
    // KuGou's zlib stream sometimes carries a bad/extra trailer that strict
    // decoders reject after producing the full plaintext — collect whatever
    // was inflated before giving up, across zlib/raw-deflate variants.
    fn inflate_collect<R: Read>(reader: R) -> Vec<u8> {
        let mut reader = reader.take(2_000_001);
        let mut out = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
            }
            if out.len() > 2_000_000 {
                break;
            }
        }
        out
    }
    let out = inflate_collect(ZlibDecoder::new(decoded.as_slice()));
    let out = if out.is_empty() {
        inflate_collect(DeflateDecoder::new(decoded.as_slice()))
    } else {
        out
    };
    let out = if out.is_empty() && decoded.len() > 2 {
        inflate_collect(DeflateDecoder::new(&decoded[2..]))
    } else {
        out
    };
    if out.is_empty() || out.len() > 2_000_000 {
        return None;
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

async fn kugou_download_raw(
    client: &Client,
    id: &str,
    accesskey: &str,
    fmt: &str,
) -> Result<Option<String>, ProviderError> {
    let response = send_retry(
        client.get("https://lyrics.kugou.com/download").query(&[
            ("fmt", fmt),
            ("charset", "utf8"),
            ("client", "pc"),
            ("ver", "1"),
            ("id", id),
            ("accesskey", accesskey),
        ]),
        "kugou",
    )
    .await?;
    if !response.status().is_success() {
        return Ok(None);
    }
    let value = kugou_json(response).await?;
    let Some(content) = value["content"].as_str() else {
        return Ok(None);
    };
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(content)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(content))
        .map_err(|e| provider_error("kugou", e))?;
    if decoded.len() > 2_000_000 {
        return Err(provider_error("kugou", "decoded lyrics too large"));
    }
    if decoded.starts_with(b"krc") {
        return Ok(decrypt_kugou_krc(&decoded));
    }
    if decoded.starts_with(&[0x78, 0x9c]) || decoded.starts_with(&[0x78, 0xda]) {
        let mut decompressed = Vec::new();
        ZlibDecoder::new(decoded.as_slice())
            .take(2_000_001)
            .read_to_end(&mut decompressed)
            .map_err(|e| provider_error("kugou", e))?;
        if decompressed.len() > 2_000_000 {
            return Err(provider_error("kugou", "decoded lyrics too large"));
        }
        return Ok(Some(String::from_utf8_lossy(&decompressed).into_owned()));
    }
    Ok(Some(String::from_utf8_lossy(&decoded).into_owned()))
}

pub async fn fetch_kugou(
    client: &Client,
    query: &LyricsQuery,
) -> Result<Vec<Alternative>, ProviderError> {
    if query.title.trim().is_empty() || query.artist.trim().is_empty() {
        return Ok(Vec::new());
    }
    let keyword = format!("{} - {}", query.title.trim(), query.artist.trim());
    // NOTE: build this URL by hand with %20 spaces — reqwest's form encoding
    // turns spaces into `+`, which KuGou's search treats as a literal plus
    // and silently degrades to cover-only results (verified live).
    let search_url = format!(
        "https://mobileservice.kugou.com/api/v3/search/song?version=9108&plat=0&pagesize=8&showtype=0&keyword={}",
        encode_path_segment(&keyword)
    );
    let search = send_retry(client.get(search_url), "kugou").await?;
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
    // Resolve up to three matched hashes in parallel (previously up to
    // three sequential round trips) and keep every usable pick in order.
    let mut pick_set = tokio::task::JoinSet::new();
    for (idx, hash) in matched_hashes.iter().take(3).enumerate() {
        let client = client.clone();
        let hash = hash.clone();
        pick_set.spawn(async move {
            let picked: Option<(String, String)> = async {
                let response = send_retry(
                    client.get("https://lyrics.kugou.com/search").query(&[
                        ("ver", "1"),
                        ("man", "yes"),
                        ("client", "pc"),
                        ("hash", hash.as_str()),
                    ]),
                    "kugou",
                )
                .await
                .ok()?;
                if !response.status().is_success() {
                    return None;
                }
                let candidates = kugou_json(response).await.ok()?;
                let candidate = candidates["candidates"]
                    .as_array()
                    .and_then(|v| v.first())?;
                let id = candidate["id"]
                    .as_u64()
                    .map(|n| n.to_string())
                    .or_else(|| candidate["id"].as_str().map(str::to_owned))
                    .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))?;
                let accesskey = candidate["accesskey"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() < 512)?;
                Some((id, accesskey.to_owned()))
            }
            .await;
            (idx, picked)
        });
    }
    let mut indexed_picks: Vec<(usize, (String, String))> = Vec::new();
    while let Some(joined) = pick_set.join_next().await {
        if let Ok((idx, Some(pick))) = joined {
            indexed_picks.push((idx, pick));
        }
    }
    indexed_picks.sort_by_key(|(idx, _)| *idx);
    let mut picked_list: Vec<(String, String)> =
        indexed_picks.into_iter().map(|(_, pick)| pick).collect();
    if picked_list.is_empty() {
        // %20 keyword encoding here too (see search note above).
        let mut search_url = format!(
            "https://lyrics.kugou.com/search?ver=1&man=yes&client=pc&keyword={}",
            encode_path_segment(&keyword)
        );
        if let Some(d) = query.duration_ms {
            search_url.push_str(&format!("&duration={d}"));
        }
        let req = client.get(search_url);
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
                picked_list.push((id, accesskey.to_owned()));
            }
        }
    }
    if picked_list.is_empty() {
        return Ok(Vec::new());
    }
    // Download up to the two best picks in parallel; identical texts merge
    // downstream in `deduplicate`.
    let mut dl_set = tokio::task::JoinSet::new();
    for (id, accesskey) in picked_list.iter().take(2).cloned() {
        let client = client.clone();
        let query = query.clone();
        dl_set.spawn(async move {
            // Word-timed KRC first (XOR+zlib, decrypted above), plain LRC
            // as fallback. A KRC transport failure must not abort the LRC try.
            let mut alternatives = Vec::new();
            let mut used_fmt = "lrc";
            for fmt in ["krc", "lrc"] {
                let raw = match kugou_download_raw(&client, &id, &accesskey, fmt).await {
                    Ok(Some(raw)) => raw,
                    Ok(None) => continue,
                    Err(error) => {
                        if fmt == "krc" {
                            continue;
                        }
                        return Err(error);
                    }
                };
                alternatives = one(
                    "kugou",
                    &raw,
                    Some(&query.title),
                    Some(&query.artist),
                    query.album.as_deref(),
                );
                if !alternatives.is_empty() {
                    used_fmt = fmt;
                    break;
                }
            }
            for item in &mut alternatives {
                item.source_url =
                    format!("https://lyrics.kugou.com/download?fmt={used_fmt}&id={id}");
            }
            Ok(alternatives)
        });
    }
    let mut alternatives = Vec::new();
    let mut first_error: Option<ProviderError> = None;
    while let Some(joined) = dl_set.join_next().await {
        match joined {
            Ok(Ok(mut values)) => alternatives.append(&mut values),
            Ok(Err(error)) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
            Err(join_error) => {
                if first_error.is_none() {
                    first_error = Some(provider_error("kugou", join_error));
                }
            }
        }
    }
    if alternatives.is_empty()
        && let Some(error) = first_error
    {
        return Err(error);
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

// ─── QQ QRC decryption (ported from LyricsPlus qqmusic_crypto.go, Apache-2.0) ──
// QQ returns word-timed QRC as hex-encoded 3DES ciphertext over zlibbed
// text. Bug-compatible Rust port of their bit-level DES tables and key
// schedule; verified against a captured live payload (see tests).

const QQ_QRC_KEY: &[u8; 24] = b"!@#)(*$%123ZXC!@!@#)(NHL";

const QQ_DES_SBOX: [[u32; 64]; 8] = [
    [
        14, 4, 13, 1, 2, 15, 11, 8, 3, 10, 6, 12, 5, 9, 0, 7, 0, 15, 7, 4, 14, 2, 13, 1, 10, 6, 12,
        11, 9, 5, 3, 8, 4, 1, 14, 8, 13, 6, 2, 11, 15, 12, 9, 7, 3, 10, 5, 0, 15, 12, 8, 2, 4, 9,
        1, 7, 5, 11, 3, 14, 10, 0, 6, 13,
    ],
    [
        15, 1, 8, 14, 6, 11, 3, 4, 9, 7, 2, 13, 12, 0, 5, 10, 3, 13, 4, 7, 15, 2, 8, 15, 12, 0, 1,
        10, 6, 9, 11, 5, 0, 14, 7, 11, 10, 4, 13, 1, 5, 8, 12, 6, 9, 3, 2, 15, 13, 8, 10, 1, 3, 15,
        4, 2, 11, 6, 7, 12, 0, 5, 14, 9,
    ],
    [
        10, 0, 9, 14, 6, 3, 15, 5, 1, 13, 12, 7, 11, 4, 2, 8, 13, 7, 0, 9, 3, 4, 6, 10, 2, 8, 5,
        14, 12, 11, 15, 1, 13, 6, 4, 9, 8, 15, 3, 0, 11, 1, 2, 12, 5, 10, 14, 7, 1, 10, 13, 0, 6,
        9, 8, 7, 4, 15, 14, 3, 11, 5, 2, 12,
    ],
    [
        7, 13, 14, 3, 0, 6, 9, 10, 1, 2, 8, 5, 11, 12, 4, 15, 13, 8, 11, 5, 6, 15, 0, 3, 4, 7, 2,
        12, 1, 10, 14, 9, 10, 6, 9, 0, 12, 11, 7, 13, 15, 1, 3, 14, 5, 2, 8, 4, 3, 15, 0, 6, 10,
        10, 13, 8, 9, 4, 5, 11, 12, 7, 2, 14,
    ],
    [
        2, 12, 4, 1, 7, 10, 11, 6, 8, 5, 3, 15, 13, 0, 14, 9, 14, 11, 2, 12, 4, 7, 13, 1, 5, 0, 15,
        10, 3, 9, 8, 6, 4, 2, 1, 11, 10, 13, 7, 8, 15, 9, 12, 5, 6, 3, 0, 14, 11, 8, 12, 7, 1, 14,
        2, 13, 6, 15, 0, 9, 10, 4, 5, 3,
    ],
    [
        12, 1, 10, 15, 9, 2, 6, 8, 0, 13, 3, 4, 14, 7, 5, 11, 10, 15, 4, 2, 7, 12, 9, 5, 6, 1, 13,
        14, 0, 11, 3, 8, 9, 14, 15, 5, 2, 8, 12, 3, 7, 0, 4, 10, 1, 13, 11, 6, 4, 3, 2, 12, 9, 5,
        15, 10, 11, 14, 1, 7, 6, 0, 8, 13,
    ],
    [
        4, 11, 2, 14, 15, 0, 8, 13, 3, 12, 9, 7, 5, 10, 6, 1, 13, 0, 11, 7, 4, 9, 1, 10, 14, 3, 5,
        12, 2, 15, 8, 6, 1, 4, 11, 13, 12, 3, 7, 14, 10, 15, 6, 8, 0, 5, 9, 2, 6, 11, 13, 8, 1, 4,
        10, 7, 9, 5, 0, 15, 14, 2, 3, 12,
    ],
    [
        13, 2, 8, 4, 6, 15, 11, 1, 10, 9, 3, 14, 5, 0, 12, 7, 1, 15, 13, 8, 10, 3, 7, 4, 12, 5, 6,
        11, 0, 14, 9, 2, 7, 11, 4, 1, 9, 12, 14, 2, 0, 6, 10, 13, 15, 3, 5, 8, 2, 1, 14, 7, 4, 10,
        8, 13, 15, 12, 9, 0, 3, 5, 6, 11,
    ],
];

const QQ_KEY_PERM_C: [usize; 28] = [
    56, 48, 40, 32, 24, 16, 8, 0, 57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59,
    51, 43, 35,
];
const QQ_KEY_PERM_D: [usize; 28] = [
    62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29, 21, 13, 5, 60, 52, 44, 36, 28, 20, 12, 4,
    27, 19, 11, 3,
];
const QQ_KEY_COMPRESSION: [usize; 48] = [
    13, 16, 10, 23, 0, 4, 2, 27, 14, 5, 20, 9, 22, 18, 11, 3, 25, 7, 15, 6, 26, 19, 12, 1, 40, 51,
    30, 36, 46, 54, 29, 39, 50, 44, 32, 47, 43, 48, 38, 55, 33, 52, 45, 41, 49, 35, 28, 31,
];
const QQ_KEY_RND_SHIFT: [u32; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];

fn qq_bitnum(a: &[u8], b: usize, c: u32) -> u32 {
    let byte_idx = (b / 32) * 4 + 3 - ((b % 32) / 8);
    (((a[byte_idx] >> (7 - (b % 8))) & 1) as u32) << c
}

fn qq_bitnum_intr(a: u32, b: u32, c: u32) -> u32 {
    ((a >> (31 - b)) & 1) << c
}

fn qq_bitnum_intl(a: u32, b: u32, c: u32) -> u32 {
    ((a << b) & 0x8000_0000) >> c
}

fn qq_sbox_bit(a: u8) -> usize {
    ((a & 32) | ((a & 31) >> 1) | ((a & 1) << 4)) as usize
}

fn qq_initial_permutation(input: &[u8]) -> (u32, u32) {
    let s0 = qq_bitnum(input, 57, 31)
        | qq_bitnum(input, 49, 30)
        | qq_bitnum(input, 41, 29)
        | qq_bitnum(input, 33, 28)
        | qq_bitnum(input, 25, 27)
        | qq_bitnum(input, 17, 26)
        | qq_bitnum(input, 9, 25)
        | qq_bitnum(input, 1, 24)
        | qq_bitnum(input, 59, 23)
        | qq_bitnum(input, 51, 22)
        | qq_bitnum(input, 43, 21)
        | qq_bitnum(input, 35, 20)
        | qq_bitnum(input, 27, 19)
        | qq_bitnum(input, 19, 18)
        | qq_bitnum(input, 11, 17)
        | qq_bitnum(input, 3, 16)
        | qq_bitnum(input, 61, 15)
        | qq_bitnum(input, 53, 14)
        | qq_bitnum(input, 45, 13)
        | qq_bitnum(input, 37, 12)
        | qq_bitnum(input, 29, 11)
        | qq_bitnum(input, 21, 10)
        | qq_bitnum(input, 13, 9)
        | qq_bitnum(input, 5, 8)
        | qq_bitnum(input, 63, 7)
        | qq_bitnum(input, 55, 6)
        | qq_bitnum(input, 47, 5)
        | qq_bitnum(input, 39, 4)
        | qq_bitnum(input, 31, 3)
        | qq_bitnum(input, 23, 2)
        | qq_bitnum(input, 15, 1)
        | qq_bitnum(input, 7, 0);
    let s1 = qq_bitnum(input, 56, 31)
        | qq_bitnum(input, 48, 30)
        | qq_bitnum(input, 40, 29)
        | qq_bitnum(input, 32, 28)
        | qq_bitnum(input, 24, 27)
        | qq_bitnum(input, 16, 26)
        | qq_bitnum(input, 8, 25)
        | qq_bitnum(input, 0, 24)
        | qq_bitnum(input, 58, 23)
        | qq_bitnum(input, 50, 22)
        | qq_bitnum(input, 42, 21)
        | qq_bitnum(input, 34, 20)
        | qq_bitnum(input, 26, 19)
        | qq_bitnum(input, 18, 18)
        | qq_bitnum(input, 10, 17)
        | qq_bitnum(input, 2, 16)
        | qq_bitnum(input, 60, 15)
        | qq_bitnum(input, 52, 14)
        | qq_bitnum(input, 44, 13)
        | qq_bitnum(input, 36, 12)
        | qq_bitnum(input, 28, 11)
        | qq_bitnum(input, 20, 10)
        | qq_bitnum(input, 12, 9)
        | qq_bitnum(input, 4, 8)
        | qq_bitnum(input, 62, 7)
        | qq_bitnum(input, 54, 6)
        | qq_bitnum(input, 46, 5)
        | qq_bitnum(input, 38, 4)
        | qq_bitnum(input, 30, 3)
        | qq_bitnum(input, 22, 2)
        | qq_bitnum(input, 14, 1)
        | qq_bitnum(input, 6, 0);
    (s0, s1)
}

fn qq_inverse_permutation(s0: u32, s1: u32) -> [u8; 8] {
    let mut data = [0u8; 8];
    data[3] = (qq_bitnum_intr(s1, 7, 7)
        | qq_bitnum_intr(s0, 7, 6)
        | qq_bitnum_intr(s1, 15, 5)
        | qq_bitnum_intr(s0, 15, 4)
        | qq_bitnum_intr(s1, 23, 3)
        | qq_bitnum_intr(s0, 23, 2)
        | qq_bitnum_intr(s1, 31, 1)
        | qq_bitnum_intr(s0, 31, 0)) as u8;
    data[2] = (qq_bitnum_intr(s1, 6, 7)
        | qq_bitnum_intr(s0, 6, 6)
        | qq_bitnum_intr(s1, 14, 5)
        | qq_bitnum_intr(s0, 14, 4)
        | qq_bitnum_intr(s1, 22, 3)
        | qq_bitnum_intr(s0, 22, 2)
        | qq_bitnum_intr(s1, 30, 1)
        | qq_bitnum_intr(s0, 30, 0)) as u8;
    data[1] = (qq_bitnum_intr(s1, 5, 7)
        | qq_bitnum_intr(s0, 5, 6)
        | qq_bitnum_intr(s1, 13, 5)
        | qq_bitnum_intr(s0, 13, 4)
        | qq_bitnum_intr(s1, 21, 3)
        | qq_bitnum_intr(s0, 21, 2)
        | qq_bitnum_intr(s1, 29, 1)
        | qq_bitnum_intr(s0, 29, 0)) as u8;
    data[0] = (qq_bitnum_intr(s1, 4, 7)
        | qq_bitnum_intr(s0, 4, 6)
        | qq_bitnum_intr(s1, 12, 5)
        | qq_bitnum_intr(s0, 12, 4)
        | qq_bitnum_intr(s1, 20, 3)
        | qq_bitnum_intr(s0, 20, 2)
        | qq_bitnum_intr(s1, 28, 1)
        | qq_bitnum_intr(s0, 28, 0)) as u8;
    data[7] = (qq_bitnum_intr(s1, 3, 7)
        | qq_bitnum_intr(s0, 3, 6)
        | qq_bitnum_intr(s1, 11, 5)
        | qq_bitnum_intr(s0, 11, 4)
        | qq_bitnum_intr(s1, 19, 3)
        | qq_bitnum_intr(s0, 19, 2)
        | qq_bitnum_intr(s1, 27, 1)
        | qq_bitnum_intr(s0, 27, 0)) as u8;
    data[6] = (qq_bitnum_intr(s1, 2, 7)
        | qq_bitnum_intr(s0, 2, 6)
        | qq_bitnum_intr(s1, 10, 5)
        | qq_bitnum_intr(s0, 10, 4)
        | qq_bitnum_intr(s1, 18, 3)
        | qq_bitnum_intr(s0, 18, 2)
        | qq_bitnum_intr(s1, 26, 1)
        | qq_bitnum_intr(s0, 26, 0)) as u8;
    data[5] = (qq_bitnum_intr(s1, 1, 7)
        | qq_bitnum_intr(s0, 1, 6)
        | qq_bitnum_intr(s1, 9, 5)
        | qq_bitnum_intr(s0, 9, 4)
        | qq_bitnum_intr(s1, 17, 3)
        | qq_bitnum_intr(s0, 17, 2)
        | qq_bitnum_intr(s1, 25, 1)
        | qq_bitnum_intr(s0, 25, 0)) as u8;
    data[4] = (qq_bitnum_intr(s1, 0, 7)
        | qq_bitnum_intr(s0, 0, 6)
        | qq_bitnum_intr(s1, 8, 5)
        | qq_bitnum_intr(s0, 8, 4)
        | qq_bitnum_intr(s1, 16, 3)
        | qq_bitnum_intr(s0, 16, 2)
        | qq_bitnum_intr(s1, 24, 1)
        | qq_bitnum_intr(s0, 24, 0)) as u8;
    data
}

fn qq_des_f(state: u32, key: &[u8; 6]) -> u32 {
    let t1 = qq_bitnum_intl(state, 31, 0)
        | ((state & 0xF000_0000) >> 1)
        | qq_bitnum_intl(state, 4, 5)
        | qq_bitnum_intl(state, 3, 6)
        | ((state & 0x0F00_0000) >> 3)
        | qq_bitnum_intl(state, 8, 11)
        | qq_bitnum_intl(state, 7, 12)
        | ((state & 0x00F0_0000) >> 5)
        | qq_bitnum_intl(state, 12, 17)
        | qq_bitnum_intl(state, 11, 18)
        | ((state & 0x000F_0000) >> 7)
        | qq_bitnum_intl(state, 16, 23);
    let t2 = qq_bitnum_intl(state, 15, 0)
        | ((state & 0x0000_F000) << 15)
        | qq_bitnum_intl(state, 20, 5)
        | qq_bitnum_intl(state, 19, 6)
        | ((state & 0x0000_0F00) << 13)
        | qq_bitnum_intl(state, 24, 11)
        | qq_bitnum_intl(state, 23, 12)
        | ((state & 0x0000_00F0) << 11)
        | qq_bitnum_intl(state, 28, 17)
        | qq_bitnum_intl(state, 27, 18)
        | ((state & 0x0000_000F) << 9)
        | qq_bitnum_intl(state, 0, 23);
    let mut lrgstate = [
        (t1 >> 24) as u8,
        (t1 >> 16) as u8,
        (t1 >> 8) as u8,
        (t2 >> 24) as u8,
        (t2 >> 16) as u8,
        (t2 >> 8) as u8,
    ];
    for i in 0..6 {
        lrgstate[i] ^= key[i];
    }
    let state_res = (QQ_DES_SBOX[0][qq_sbox_bit(lrgstate[0] >> 2)] << 28)
        | (QQ_DES_SBOX[1][qq_sbox_bit(((lrgstate[0] & 0x03) << 4) | (lrgstate[1] >> 4))] << 24)
        | (QQ_DES_SBOX[2][qq_sbox_bit(((lrgstate[1] & 0x0F) << 2) | (lrgstate[2] >> 6))] << 20)
        | (QQ_DES_SBOX[3][qq_sbox_bit(lrgstate[2] & 0x3F)] << 16)
        | (QQ_DES_SBOX[4][qq_sbox_bit(lrgstate[3] >> 2)] << 12)
        | (QQ_DES_SBOX[5][qq_sbox_bit(((lrgstate[3] & 0x03) << 4) | (lrgstate[4] >> 4))] << 8)
        | (QQ_DES_SBOX[6][qq_sbox_bit(((lrgstate[4] & 0x0F) << 2) | (lrgstate[5] >> 6))] << 4)
        | QQ_DES_SBOX[7][qq_sbox_bit(lrgstate[5] & 0x3F)];
    qq_bitnum_intl(state_res, 15, 0)
        | qq_bitnum_intl(state_res, 6, 1)
        | qq_bitnum_intl(state_res, 19, 2)
        | qq_bitnum_intl(state_res, 20, 3)
        | qq_bitnum_intl(state_res, 28, 4)
        | qq_bitnum_intl(state_res, 11, 5)
        | qq_bitnum_intl(state_res, 27, 6)
        | qq_bitnum_intl(state_res, 16, 7)
        | qq_bitnum_intl(state_res, 0, 8)
        | qq_bitnum_intl(state_res, 14, 9)
        | qq_bitnum_intl(state_res, 22, 10)
        | qq_bitnum_intl(state_res, 25, 11)
        | qq_bitnum_intl(state_res, 4, 12)
        | qq_bitnum_intl(state_res, 17, 13)
        | qq_bitnum_intl(state_res, 30, 14)
        | qq_bitnum_intl(state_res, 9, 15)
        | qq_bitnum_intl(state_res, 1, 16)
        | qq_bitnum_intl(state_res, 7, 17)
        | qq_bitnum_intl(state_res, 23, 18)
        | qq_bitnum_intl(state_res, 13, 19)
        | qq_bitnum_intl(state_res, 31, 20)
        | qq_bitnum_intl(state_res, 26, 21)
        | qq_bitnum_intl(state_res, 2, 22)
        | qq_bitnum_intl(state_res, 8, 23)
        | qq_bitnum_intl(state_res, 18, 24)
        | qq_bitnum_intl(state_res, 12, 25)
        | qq_bitnum_intl(state_res, 29, 26)
        | qq_bitnum_intl(state_res, 5, 27)
        | qq_bitnum_intl(state_res, 21, 28)
        | qq_bitnum_intl(state_res, 10, 29)
        | qq_bitnum_intl(state_res, 3, 30)
        | qq_bitnum_intl(state_res, 24, 31)
}

fn qq_des_crypt_block(input: &[u8], key: &[[u8; 6]; 16]) -> [u8; 8] {
    let (mut s0, mut s1) = qq_initial_permutation(input);
    for idx in 0..15 {
        let prev_s1 = s1;
        s1 = qq_des_f(s1, &key[idx]) ^ s0;
        s0 = prev_s1;
    }
    s0 = qq_des_f(s1, &key[15]) ^ s0;
    qq_inverse_permutation(s0, s1)
}

fn qq_key_schedule(key: &[u8], decrypt: bool) -> [[u8; 6]; 16] {
    let mut schedule = [[0u8; 6]; 16];
    let mut c: u32 = 0;
    let mut d: u32 = 0;
    for i in 0..28 {
        c += qq_bitnum(key, QQ_KEY_PERM_C[i], (31 - i) as u32);
        d += qq_bitnum(key, QQ_KEY_PERM_D[i], (31 - i) as u32);
    }
    for i in 0..16 {
        let shift = QQ_KEY_RND_SHIFT[i];
        c = ((c << shift) | (c >> (28 - shift))) & 0xFFFF_FFF0;
        d = ((d << shift) | (d >> (28 - shift))) & 0xFFFF_FFF0;
        let togen = if decrypt { 15 - i } else { i };
        for j in 0..24 {
            schedule[togen][j / 8] |=
                qq_bitnum_intr(c, QQ_KEY_COMPRESSION[j] as u32, (7 - (j % 8)) as u32) as u8;
        }
        for j in 24..48 {
            schedule[togen][j / 8] |=
                qq_bitnum_intr(d, (QQ_KEY_COMPRESSION[j] - 27) as u32, (7 - (j % 8)) as u32) as u8;
        }
    }
    schedule
}

fn qq_decrypt_qrc_hex(hex: &str) -> Option<String> {
    fn nibble(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let bytes = hex.as_bytes();
    if bytes.len() < 16 || bytes.len() % 16 != 0 {
        return None;
    }
    let mut cipher = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        cipher.push((nibble(pair[0])? << 4) | nibble(pair[1])?);
    }
    if cipher.len() < 8 || cipher.len() % 8 != 0 {
        return None;
    }
    let sched = [
        qq_key_schedule(&QQ_QRC_KEY[16..24], true),
        qq_key_schedule(&QQ_QRC_KEY[8..16], false),
        qq_key_schedule(&QQ_QRC_KEY[0..8], true),
    ];
    let mut plain = Vec::with_capacity(cipher.len());
    for block in cipher.chunks_exact(8) {
        let b0 = qq_des_crypt_block(block, &sched[0]);
        let b1 = qq_des_crypt_block(&b0, &sched[1]);
        let b2 = qq_des_crypt_block(&b1, &sched[2]);
        plain.extend_from_slice(&b2);
    }
    let mut decompressed = Vec::new();
    if ZlibDecoder::new(plain.as_slice())
        .take(2_000_001)
        .read_to_end(&mut decompressed)
        .is_ok()
        && !decompressed.is_empty()
    {
        return Some(String::from_utf8_lossy(&decompressed).into_owned());
    }
    decompressed.clear();
    if DeflateDecoder::new(plain.as_slice())
        .take(2_000_001)
        .read_to_end(&mut decompressed)
        .is_ok()
        && !decompressed.is_empty()
    {
        return Some(String::from_utf8_lossy(&decompressed).into_owned());
    }
    None
}

fn xml_unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Normalize a QQ lyric payload (QRC text, QrcInfos XML, encrypted hex, or
/// base64) into parseable lyric text. Mirrors LyricsPlus `processLyric`.
fn process_qq_lyric_content(content: &str) -> Option<String> {
    let content = content.trim();
    if content.is_empty() {
        return None;
    }
    if content.contains("<QrcInfos>") {
        let marker = "LyricContent=\"";
        let start = content.find(marker)? + marker.len();
        let rest = &content[start..];
        let end = rest.find('"')?;
        return Some(xml_unescape(&rest[..end]));
    }
    if content.starts_with('[') {
        return Some(content.to_owned());
    }
    if content.len() % 2 == 0 && content.bytes().all(|b| b.is_ascii_hexdigit()) {
        if let Some(decrypted) = qq_decrypt_qrc_hex(content) {
            return Some(decrypted);
        }
    }
    if let Ok(bytes) = base64::engine::general_purpose::STANDARD
        .decode(content)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(content))
    {
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let trimmed = text.trim();
        if trimmed.starts_with('[') || trimmed.contains("<QrcInfos>") {
            return process_qq_lyric_content(&text).or(Some(text));
        }
        if trimmed.len() % 2 == 0
            && !trimmed.is_empty()
            && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
        {
            if let Some(decrypted) = qq_decrypt_qrc_hex(trimmed) {
                return Some(decrypted);
            }
        }
        return Some(text);
    }
    Some(content.to_owned())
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
                        "crypt": 1,
                        "ct": 11,
                        "cv": 20090008,
                        "lrc_t": 0,
                        "qrc": 1,
                        "qrc_t": 0,
                        "roma": 1,
                        "roma_t": 0,
                        "trans": 1,
                        "trans_t": 0,
                        "type": 1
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
            let mut alternatives = Vec::new();
            // Richsync first: word-timed QRC from musicu (`qrc` field, else
            // `lyric`), hex-decrypted + decompressed when encrypted
            // (LyricsPlus flow). Falls through to the LRC paths below.
            let qrc_raw = musicu_opt.as_ref().and_then(|data| {
                let content = data["qrc"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| data["lyric"].as_str().filter(|s| !s.is_empty()))?;
                process_qq_lyric_content(content)
            });
            if let Some(raw) = qrc_raw {
                let mut parsed = one(
                    "qqmusic",
                    &raw,
                    song_title.as_deref().or(Some(&query.title)),
                    Some(&query.artist),
                    song_album.as_deref().or(query.album.as_deref()),
                );
                if let Some(mut item) = parsed.pop()
                    && (item.sync_type == "richsync" || item.sync_type == "wordsync")
                {
                    item.source_url = format!("https://y.qq.com/n/ryqq/songDetail/{songmid}");
                    item.metadata
                        .insert("songmid".into(), Value::String(songmid.clone()));
                    item.metadata.insert("qrc".into(), Value::Bool(true));
                    if let Some(id) = songid {
                        item.metadata.insert("songid".into(), Value::from(id));
                    }
                    alternatives.push(item);
                }
            }
            let payload = fcg_opt
                .filter(|p| p["lyric"].as_str().is_some_and(|s| !s.is_empty()))
                .or(musicu_opt)
                .unwrap_or(Value::Null);
            for (field, provider_name) in [
                ("lyric", "qqmusic"),
                ("trans", "qqmusic-translation"),
                ("roma", "qqmusic-romanization"),
            ] {
                // QRC already produced the timed original; skip the plain
                // lyric duplicate (translation/romanization still kept).
                if field == "lyric" && !alternatives.is_empty() {
                    continue;
                }
                if let Some(encoded) = payload[field].as_str().filter(|s| !s.is_empty()) {
                    let Some(raw) = process_qq_lyric_content(encoded) else {
                        continue;
                    };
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
            // Keyless AMLL fallback by QQ mid when neither QRC nor LRC
            // produced anything for this candidate.
            if alternatives.is_empty()
                && let Some(ttml) = fetch_amll_ttml(&client, "qq-lyrics", &songmid).await
            {
                let mut parsed = one(
                    "qqmusic",
                    &ttml,
                    song_title.as_deref().or(Some(&query.title)),
                    Some(&query.artist),
                    song_album.as_deref().or(query.album.as_deref()),
                );
                for mut item in parsed.drain(..) {
                    item.source_url = amll_ttml_url("qq-lyrics", &songmid);
                    item.metadata
                        .insert("songmid".into(), Value::String(songmid.clone()));
                    item.metadata
                        .insert("aggregator".into(), Value::String("amll-ttml-db".into()));
                    alternatives.push(item);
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
    // Keep the two best-ranked candidates (already fetched in parallel);
    // identical texts merge downstream in `deduplicate`.
    Ok(ranked
        .into_iter()
        .take(2)
        .flat_map(|(_, alts)| alts)
        .collect())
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
                        let abs = if matches!(source_format, "qrc" | "krc") && w.start_ms < start_ms
                        {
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
                let abs_start =
                    if matches!(source_format, "qrc" | "krc") && word.start_ms < line_start {
                        line_start.saturating_add(word.start_ms)
                    } else {
                        word.start_ms
                    };
                let abs_end = word
                    .end_ms
                    .map(|end| {
                        if matches!(source_format, "qrc" | "krc") && word.start_ms < line_start {
                            line_start.saturating_add(end)
                        } else {
                            end
                        }
                    })
                    .or_else(|| {
                        line.words.get(w_idx + 1).map(|next| {
                            if matches!(source_format, "qrc" | "krc") && next.start_ms < line_start
                            {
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
        "lyrics.ovh" => {
            "lyrics.ovh aggregates Musixmatch/community text; upstream terms apply, rights unverified"
        }
        "qqmusic" | "qqmusic-translation" | "qqmusic-romanization" => {
            "QQ Music terms apply; redistribution/training rights not established"
        }
        "lrclib" => {
            "service is open/free; individual lyric rights and attribution remain with contributors"
        }
        "spotify" => {
            "AMLL TTML Database (CC0) community timing; Spotify/Musixmatch lyric rights remain with rights holders"
        }
        "deezer" => {
            "Deezer terms apply; licence/copyright metadata retained per track, redistribution rights unverified"
        }
        "binimum" => {
            "source record/license metadata must be checked; no blanket redistribution/training grant"
        }
        "unison" => "Unison license and attribution vary by contribution; preserve record metadata",
        "apple music" => {
            "Apple Music terms apply; lyrics are Apple/Musixmatch content, redistribution/training rights unverified"
        }
        _ => "upstream terms apply; redistribution and ML training rights unverified",
    }
}

pub fn provider_url(provider: &str) -> &'static str {
    match provider {
        "lrclib" => "https://lrclib.net/",
        "binimum" => "https://lyrics-api.binimum.org/",
        "lrc.red" => "https://lrc.red/",
        "unison" => "https://unison.betterlyrics.org/",
        "apple music" => "https://music.apple.com/",
        "youtube music" => "https://music.youtube.com/",
        "spotify" => "https://open.spotify.com/",
        "deezer" => "https://www.deezer.com/",
        "qqmusic" | "qqmusic-translation" | "qqmusic-romanization" => "https://y.qq.com/",
        "azlyrics" => "https://www.azlyrics.com/",
        "lyrics.ovh" => "https://lyrics.ovh/",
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
    // KuGou KRC: same `[start,duration]` line headers as QRC but word tags
    // use `<offset,duration,0>` instead of `(offset,duration,0)`.
    if QRC_LINE.is_match(trimmed) && KRC_WORD.is_match(trimmed) && !QRC_WORD.is_match(trimmed) {
        let mut lines = Vec::new();
        for capture in QRC_LINE.captures_iter(trimmed) {
            let start_ms = capture.get(1)?.as_str().parse::<u64>().ok()?;
            let content = capture.get(3)?.as_str();
            let words = KRC_WORD
                .captures_iter(content)
                .filter_map(|word| {
                    let tag = word.get(0)?;
                    let relative = word.get(1)?.as_str().parse::<u64>().ok()?;
                    let next = KRC_WORD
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
            let text = KRC_WORD.replace_all(content, "").to_string();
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
        return (!lines.is_empty()).then_some(("krc", "richsync", lines));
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

    #[tokio::test]
    #[ignore = "live Apple Music network probe; run with --ignored"]
    async fn apple_music_live_token_scrape() {
        let client = http_client().expect("http client");
        let token = apple_web_token(&client).await.expect("web token scraped");
        assert_eq!(jwt_kid(&token).as_deref(), Some("WebPlayKid"));
        let query = LyricsQuery {
            title: "Blinding Lights".into(),
            artist: "The Weeknd".into(),
            ..Default::default()
        };
        let song = apple_resolve_song(&client, &token, &query)
            .await
            .expect("catalog song resolved live");
        assert!(!song["id"].as_str().unwrap_or_default().is_empty());
        // Without VEY_APPLE_MUSIC_USER_TOKEN the lyrics call 404s by design;
        // with a subscriber token this returns timed TTML alternatives.
        let alts = fetch_apple_music(&client, &query)
            .await
            .expect("apple fetch does not error");
        for alt in &alts {
            assert_eq!(alt.provider, "apple music");
            assert_ne!(alt.sync_type, "plain");
        }
    }

    #[test]
    fn jwt_kid_and_expiry_parse() {
        use base64::Engine;
        let enc = |s: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s.as_bytes());
        let live = format!(
            "{}.{}.sig",
            enc(r#"{"kid":"WebPlayerKid","typ":"JWT"}"#),
            enc(r#"{"exp":4102444800}"#)
        );
        assert_eq!(jwt_kid(&live).as_deref(), Some("WebPlayerKid"));
        assert!(jwt_expiry(&live).is_some());
        let dead = format!(
            "{}.{}.sig",
            enc(r#"{"kid":"WebPlayerKid"}"#),
            enc(r#"{"exp":1}"#)
        );
        assert!(jwt_expiry(&dead).is_none());
        assert!(jwt_expiry("not-a-jwt").is_none());
    }

    #[test]
    fn apple_ttml_extracted_from_amp_payload() {
        let body = serde_json::json!({
            "data": [{"attributes": {"ttml": "<tt><body><p>la</p></body></tt>"}}]
        });
        assert_eq!(
            apple_ttml_from_payload(&body).as_deref(),
            Some("<tt><body><p>la</p></body></tt>")
        );
        let localized = serde_json::json!({
            "data": [{"attributes": {"ttmlLocalizations": "<tt>loc</tt>"}}]
        });
        assert_eq!(
            apple_ttml_from_payload(&localized).as_deref(),
            Some("<tt>loc</tt>")
        );
        let empty = serde_json::json!({"data": [{"attributes": {}}]});
        assert!(apple_ttml_from_payload(&empty).is_none());
        let plain = serde_json::json!({"data": [{"attributes": {"ttml": "not xml"}}]});
        assert!(apple_ttml_from_payload(&plain).is_none());
    }

    #[tokio::test]
    #[ignore = "live KuGou network probe; run with --ignored"]
    async fn kugou_live_krc_probe() {
        let client = http_client().expect("http client");
        let query = LyricsQuery {
            title: "Blinding Lights".into(),
            artist: "The Weeknd".into(),
            ..Default::default()
        };
        let alts = fetch_kugou(&client, &query).await.expect("kugou fetch");
        eprintln!("DEBUG kugou alts={}", alts.len());
        for alt in &alts {
            let lines = alt.lyrics.as_ref().map(|l| l.lines.len()).unwrap_or(0);
            let words = alt
                .lyrics
                .as_ref()
                .map(|l| l.lines.iter().filter(|line| !line.words.is_empty()).count())
                .unwrap_or(0);
            eprintln!(
                "DEBUG alt sync={} lines={lines} wordLines={words} url={}",
                alt.sync_type, alt.source_url
            );
        }
        assert!(!alts.is_empty(), "kugou returns raw alternatives");
    }

    #[test]
    fn kugou_krc_decrypts_and_parses_to_richsync() {
        use base64::Engine;
        // Real captured KuGou download payload (Blinding Lights): base64 of
        // `krc1` + XOR-obfuscated zlib stream.
        let b64 = include_str!("../tests/fixtures/kugou_blinding_lights_krc_b64.txt").trim();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .expect("fixture base64 decodes");
        assert!(bytes.starts_with(b"krc1"));
        let text = decrypt_kugou_krc(&bytes).expect("krc decrypts");
        assert!(
            text.contains("[ti:"),
            "expected KRC text, got: {}",
            &text[..64.min(text.len())]
        );
        let items = one(
            "kugou",
            &text,
            Some("Blinding Lights"),
            Some("The Weeknd"),
            None,
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].sync_type, "richsync");
        assert_eq!(items[0].metadata["source_format"], "krc");
        let lines = &items[0].lyrics.as_ref().unwrap().lines;
        assert!(
            lines.iter().any(|l| !l.words.is_empty()),
            "word timings present"
        );
        // TTML conversion must absolutize line-relative word offsets.
        let reparsed = parse(&items[0].ttml).expect("ttml reparses");
        assert!(reparsed.2.iter().any(|l| !l.words.is_empty()));
    }

    #[test]
    fn krc_synthetic_lines_parse() {
        let raw = "[1000,2000]<0,500,0>Hello<500,700,0> world\n[4000,1000]<0,1000,0>Again";
        let (format, sync, lines) = parse(raw).expect("krc parses");
        assert_eq!(format, "krc");
        assert_eq!(sync, "richsync");
        assert_eq!(lines[0].start_ms, Some(1000));
        assert_eq!(lines[0].words.len(), 2);
        assert_eq!(lines[0].words[1].text, "world");
        assert_eq!(lines[0].words[1].start_ms, 500);
    }

    #[test]
    fn qq_qrc_hex_decrypts_and_parses_to_richsync() {
        // Real captured musicu payload (Blinding Lights, mid 000th8ka2NdnID):
        // hex 3DES ciphertext over zlibbed QRC text.
        let hex = include_str!("../tests/fixtures/qq_blinding_lights_qrc_hex.txt").trim();
        let decrypted = qq_decrypt_qrc_hex(hex).expect("fixture decrypts");
        assert!(
            decrypted.contains("<QrcInfos>"),
            "expected QrcInfos XML, got: {}",
            &decrypted[..64.min(decrypted.len())]
        );
        let processed = process_qq_lyric_content(&decrypted).expect("xml unwraps");
        assert!(
            processed.starts_with('['),
            "expected raw QRC text after unwrap"
        );
        let items = one(
            "qqmusic",
            &processed,
            Some("Blinding Lights"),
            Some("The Weeknd"),
            None,
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].sync_type, "richsync");
        let lines = &items[0].lyrics.as_ref().unwrap().lines;
        assert!(!lines.is_empty());
        assert!(
            lines.iter().any(|l| !l.words.is_empty()),
            "word timings present"
        );
    }

    #[test]
    fn deezer_word_by_word_lines_parse_with_timings() {
        let lyrics = serde_json::json!({
            "synchronizedWordByWordLines": [{
                "start": 1000, "end": 3000,
                "words": [
                    {"start": 1000, "end": 1500, "word": "Hello"},
                    {"start": 1500, "end": 3000, "word": "world"}
                ]
            }],
            "writers": "Writer One, Writer Two"
        });
        let (parsed, sync) = parse_deezer_lyrics(&lyrics, Some("Song"), Some("Artist"), None)
            .expect("word-by-word lyrics parse");
        assert_eq!(sync, "wordsync");
        assert_eq!(parsed.lines.len(), 1);
        assert_eq!(parsed.lines[0].start_ms, Some(1000));
        assert_eq!(parsed.lines[0].end_ms, Some(3000));
        assert_eq!(parsed.lines[0].text, "Hello world");
        assert_eq!(parsed.lines[0].words.len(), 2);
        assert_eq!(parsed.lines[0].words[0].text, "Hello ");
        assert_eq!(parsed.lines[0].words[1].text, "world");
        assert_eq!(parsed.lines[0].words[1].start_ms, 1500);
    }

    #[test]
    fn deezer_synced_lines_and_plain_text_fallbacks() {
        let synced = serde_json::json!({
            "synchronizedLines": [
                {"milliseconds": 2000, "duration": 1500, "line": "First line"},
                {"milliseconds": 4000, "duration": 1000, "line": "Second line"}
            ]
        });
        let (parsed, sync) =
            parse_deezer_lyrics(&synced, None, None, None).expect("synced lines parse");
        assert_eq!(sync, "synced");
        assert_eq!(parsed.lines[0].start_ms, Some(2000));
        assert_eq!(parsed.lines[0].end_ms, Some(3500));
        assert_eq!(parsed.lines[1].text, "Second line");

        let plain = serde_json::json!({"text": "La la\n\nLa la la"});
        let (parsed, sync) =
            parse_deezer_lyrics(&plain, None, None, None).expect("plain text parses");
        assert_eq!(sync, "plain");
        assert_eq!(parsed.lines.len(), 2);

        let empty = serde_json::json!({});
        assert!(parse_deezer_lyrics(&empty, None, None, None).is_none());
    }

    #[test]
    fn amll_ttml_url_points_at_raw_github_by_platform_id() {
        assert_eq!(
            amll_ttml_url("am-lyrics", "1488408568"),
            "https://raw.githubusercontent.com/amll-dev/amll-ttml-db/refs/heads/main/am-lyrics/1488408568.ttml"
        );
        assert_eq!(
            amll_ttml_url("spotify-lyrics", "0VjIjW4GlUZAMYd2vXMi3b"),
            "https://raw.githubusercontent.com/amll-dev/amll-ttml-db/refs/heads/main/spotify-lyrics/0VjIjW4GlUZAMYd2vXMi3b.ttml"
        );
    }

    #[test]
    fn apple_ttml_payload_parses_to_timed_alternative() {
        let ttml = r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div><p begin="1.000s" end="3.000s"><span begin="1.000s" end="1.500s">Hello</span><span begin="1.500s" end="3.000s"> world</span></p></div></body></tt>"#;
        let body = serde_json::json!({"data": [{"attributes": {"ttml": ttml}}]});
        let extracted = apple_ttml_from_payload(&body).expect("ttml extracted");
        let items = one(
            "apple music",
            &extracted,
            Some("Song"),
            Some("Artist"),
            None,
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].provider, "apple music");
        assert!(
            items[0].sync_type == "richsync" || items[0].sync_type == "wordsync",
            "expected timed sync, got {}",
            items[0].sync_type
        );
        let lines = &items[0].lyrics.as_ref().unwrap().lines;
        assert_eq!(lines[0].start_ms, Some(1000));
        assert!(!lines[0].words.is_empty());
    }

    #[test]
    fn apple_best_match_prefers_lyrics_enabled_exact_match() {
        let query = LyricsQuery {
            title: "Song".into(),
            artist: "Artist".into(),
            duration_ms: Some(200_000),
            ..Default::default()
        };
        let song = |id: &str, artist: &str, ms: u64, has_lyrics: bool| {
            serde_json::json!({
                "id": id,
                "attributes": {
                    "name": "Song",
                    "artistName": artist,
                    "durationInMillis": ms,
                    "hasLyrics": has_lyrics,
                }
            })
        };
        let songs = vec![
            song("1", "Other Artist", 200_000, true),
            song("2", "Artist", 200_000, false),
            song("3", "Artist", 205_000, true),
        ];
        let best = apple_best_match(&songs, &query).expect("a match exists");
        assert_eq!(best["id"].as_str(), Some("3"));
    }

    #[test]
    fn identity_title_strips_cosmetic_segments_but_keeps_version_tokens() {
        assert_eq!(identity_title("Song (feat. Guest)"), "Song ");
        assert_eq!(identity_title("Song (Remastered 2011)"), "Song ");
        assert_eq!(identity_title("Song (1987)"), "Song ");
        assert_eq!(identity_title("Song - 2016 Remaster"), "Song");
        assert_eq!(identity_title("Song (Live)"), "Song (Live)");
        assert_eq!(identity_title("Song (Acoustic)"), "Song (Acoustic)");
        assert_eq!(identity_title("Plain Title"), "Plain Title");
    }

    #[test]
    fn remaster_claimed_title_matches_studio_query_but_live_does_not() {
        let query = LyricsQuery {
            title: "Song".into(),
            artist: "Artist".into(),
            ..Default::default()
        };
        let meta = TrackMeta::default();
        let remaster = one(
            "lrclib",
            "la la la la",
            Some("Song (Remastered 2011)"),
            Some("Artist"),
            None,
        )
        .pop()
        .unwrap();
        assert!(alternative_matches_track(&remaster, &query, &meta));
        let live = one(
            "lrclib",
            "la la la la",
            Some("Song (Live)"),
            Some("Artist"),
            None,
        )
        .pop()
        .unwrap();
        assert!(!alternative_matches_track(&live, &query, &meta));
    }

    #[test]
    fn path_segment_encoding_escapes_spaces_and_slashes() {
        assert_eq!(encode_path_segment("Rick Astley"), "Rick%20Astley");
        assert_eq!(encode_path_segment("AC/DC"), "AC%2FDC");
        assert_eq!(encode_path_segment("Beyoncé"), "Beyonc%C3%A9");
        assert_eq!(encode_path_segment("a.b-c_d~e"), "a.b-c_d~e");
    }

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
    fn dedup_does_not_merge_word_timing_variants_across_providers() {
        // Same text from *different* providers stays separate in full mode:
        // de-duplication is per provider (alternatives are grouped by
        // provider downstream), only within-provider timing variants merge.
        let mut results = one("lrclib", "[00:01.00]Hello", None, None, None);
        results.extend(one("unison", "[00:01.00]<00:01.20>Hello", None, None, None));
        deduplicate(&mut results, true);
        assert_eq!(results.len(), 2);
    }

    #[test]
    fn dedup_full_mode_merges_same_text_with_different_timings() {
        // Same normalized text, different line timings / word spans, same
        // provider: full mode must collapse to one (the word-timed variant).
        let mut results = one(
            "lrclib",
            "[00:01.00]Hello world\n[00:05.00]Second line",
            None,
            None,
            None,
        );
        results.extend(one(
            "lrclib",
            "[00:02.00]<00:02.10>Hello <00:02.60>world\n[00:07.00]Second line",
            None,
            None,
            None,
        ));
        assert_eq!(results.len(), 2);
        deduplicate(&mut results, true);
        assert_eq!(results.len(), 1);
        let lines = &results[0].lyrics.as_ref().unwrap().lines;
        assert!(
            lines.iter().any(|line| !line.words.is_empty()),
            "word-timed variant kept"
        );
        assert_eq!(
            results[0].metadata["duplicate_count"]
                .as_u64()
                .unwrap_or_default(),
            2
        );
    }

    #[test]
    fn dedup_keeps_best_variant_regardless_of_input_order() {
        // Plain variant first, word-timed second: the word-timed one wins
        // even though the plain one arrived first (richness beats position
        // only within the same provider+text group).
        let mut results = one("lrclib", "Hello world", None, None, None);
        results.extend(one(
            "lrclib",
            "[00:02.00]<00:02.10>Hello <00:02.60>world",
            None,
            None,
            None,
        ));
        deduplicate(&mut results, true);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].sync_type, "wordsync");
        assert!(
            results[0]
                .lyrics
                .as_ref()
                .unwrap()
                .lines
                .iter()
                .any(|line| !line.words.is_empty())
        );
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
    fn clean_metadata_flattens_submitter_keeping_key_id() {
        let mut item = one(
            "unison",
            "[00:01.00]line",
            Some("Song"),
            Some("Artist"),
            None,
        )
        .pop()
        .unwrap();
        item.metadata.insert(
            "submitter".into(),
            serde_json::json!({"displayName": "boidu", "keyId": "deadbeef42"}),
        );
        clean_alternative_metadata(&mut item);
        assert_eq!(item.metadata["submitter"], Value::String("boidu".into()));
        assert_eq!(
            item.metadata["submitter_key_id"],
            Value::String("deadbeef42".into())
        );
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
    fn lrclib_record_alternatives_emit_one_per_distinct_text() {
        let query = LyricsQuery {
            title: "Song".into(),
            artist: "Artist".into(),
            full: true,
            ..Default::default()
        };
        let yaml = "version: '1.0'\nmetadata:\n  title: Song\n  artist: Artist\n  language: en\nlines:\n- text: Hello world\n  start_ms: 1000\n  end_ms: 3000\n  words:\n  - text: 'Hello '\n    start_ms: 1000\n  - text: world\n    start_ms: 1500\n";
        let record = serde_json::json!({
            "id": 42,
            "trackName": "Song",
            "artistName": "Artist",
            "lyricsfile": yaml,
            "syncedLyrics": "[00:01.00]Hello world",
            "plainLyrics": "Hello world",
        });
        let alts = lrclib_record_alternatives(&record, &query);
        assert_eq!(alts.len(), 1, "same text in all fields yields one");
        assert_eq!(alts[0].sync_type, "richsync");

        // Distinct synced text (different words) is a genuine alternative.
        let record2 = serde_json::json!({
            "id": 43,
            "trackName": "Song",
            "artistName": "Artist",
            "syncedLyrics": "[00:01.00]Line one\n[00:05.00]Line two",
            "plainLyrics": "Completely different words here",
        });
        let alts2 = lrclib_record_alternatives(&record2, &query);
        assert_eq!(alts2.len(), 2);
    }

    #[test]
    fn candidate_validation_no_reference_dedups_by_provider_and_text() {
        let (query, meta) = query_meta();
        // No candidate matches the query identity, so there is no reference;
        // the pass-through must still collapse same-provider duplicates
        // (keeping the highest-priority/first of each group).
        let mut alts = vec![
            cand("kugou", "Other Song", "Other Artist", "[00:01.00]one two"),
            cand("kugou", "Other Song", "Other Artist", "[00:09.00]one two"),
            cand("lrclib", "Other Song", "Other Artist", "[00:01.00]one two"),
        ];
        apply_candidate_validation(&mut alts, &query, &meta);
        assert_eq!(alts.len(), 2);
        assert_eq!(alts.iter().filter(|a| a.provider == "kugou").count(), 1);
        assert!(
            alts.iter()
                .all(|a| a.metadata["verified"] == false
                    && !a.metadata.contains_key("word_accuracy"))
        );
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
