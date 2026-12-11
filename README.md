# vey-lrc

Async Rust library for querying keyless lyric providers. No HTTP server or credentials required.

```toml
[dependencies]
vey-lrc = { path = "../vey-lrc" }
```

```rust,no_run
use vey_lrc::{LyricsQuery, get_lyrics};

# async fn example() -> Result<(), String> {
let result = get_lyrics(LyricsQuery {
    title: "Example Track".into(),
    artist: "Example Artist".into(),
    ..Default::default()
}).await?;
# Ok(())
# }
```

For shared connection pools, use `resolve_lyrics(&client, &fast_client, query)`. Create clients with `http_client()` and `fast_client()`. `Response` contains resolved track metadata, provider-grouped alternatives, errors, and priority order. Alternatives retain source URLs, attribution, sync type, TTML, metadata, plus parsed lyrics/raw payload when `query.full` is true. Unison contributes only its best variant; other providers retain their available distinct alternatives.

`parse`, `to_ttml`, `parse_track_url`, and provider-specific fetch functions are also public. `provider_catalog()` describes origins, known formats, access limits, and rights caveats.

## Providers

- **Unison** — `https://unison.betterlyrics.org/lyrics`, `/lyrics/variants/{videoId}`, and `/lyrics/search`; TTML with word/syllable timing and singer/background annotations where returned. Keyless public lookup; best-confidence variant selected.
- **LRCLIB** — `https://lrclib.net/api/get`, `/api/get/{id}`, and `/api/search`; Lyricsfile YAML word-sync converted to TTML, with LRC/plain fallback.
- **Binimum** — `https://lyrics-api.binimum.org/` plus `https://lrc.red/`; TTML and timed LRC converted to TTML. Results grouped under `binimum`.
- **QQ Music** — legacy public web endpoints; QRC/timed lyrics, translation and romanization when available. API stability and quotas are unverified.
- **Kugou** — public mobile search/download endpoints; LRC, with word timing only when available.
- **AZLyrics** — HTML adapter; access challenges are not bypassed. Call `fetch_azlyrics` separately.
- **BiniLink** — `resolve_binilink` and `isrc_binilink` resolve track IDs only, not lyrics.

All endpoints and terms can change. Provider access does not grant lyric redistribution or machine-learning rights; verify rights for each use. Keep traffic low and honor upstream `Retry-After` responses.
