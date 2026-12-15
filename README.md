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

For shared connection pools, use `resolve_lyrics(&client, &fast_client, query)`. Create clients with `http_client()` and `fast_client()`. `Response` contains resolved track metadata, provider-grouped alternatives, errors, and priority order. Alternatives retain source URLs, attribution, sync type, TTML, metadata, plus parsed lyrics/raw payload when `query.full` is true. Unison contributes up to three best distinct-text variants; other providers retain their available distinct alternatives.

Resolution overlaps query-context discovery (BiniLink/iTunes/oEmbed/Unison probes) with the title/artist-only providers, then runs the ID-aware providers (YouTube Music, Unison, Binimum) on the enriched query. Each provider has a 12 s wall-clock budget so one hanging upstream cannot stall the final response.

`parse`, `to_ttml`, `parse_track_url`, and provider-specific fetch functions are also public. `provider_catalog()` describes origins, known formats, access limits, and rights caveats.

## Providers

- **Unison** — `https://unison.betterlyrics.org/lyrics`, `/lyrics/variants/{videoId}`, and `/lyrics/search`; TTML with word/syllable timing and singer/background annotations where returned. Keyless public lookup; best-confidence variant selected.
- **LRCLIB** — `https://lrclib.net/api/get`, `/api/get/{id}`, and `/api/search` (exact, cleaned, and free-text `q=` searches); up to three distinct records (best sync quality first) converted from Lyricsfile YAML/LRC/plain.
- **Binimum** — `https://lyrics-api.binimum.org/` plus `https://lrc.red/`; TTML and timed LRC converted to TTML. Results grouped under `binimum`.
- **QQ Music** — legacy public web endpoints; QRC/timed lyrics, translation and romanization when available. API stability and quotas are unverified.
- **Kugou** — public mobile search/download endpoints; word-timed KRC (XOR+zlib decrypted) with LRC fallback.
- **Lyrics.ovh** — `https://api.lyrics.ovh/v1/{artist}/{title}`; plain text only, one request per lookup.
- **Apple Music** — amp-api (`syllable-lyrics` TTML with word timing, flow ported from LyricsPlus under Apache-2.0); song resolved by Apple id / ISRC / catalog search with a web token scraped from music.apple.com. The amp lyrics endpoints require a subscriber token (`VEY_APPLE_MUSIC_USER_TOKEN`); without it the provider falls back keylessly to the AMLL TTML Database (`am-lyrics/{appleId}.ttml`, CC0) — no manual token needed.
- **Spotify** — AMLL TTML Database (`spotify-lyrics/{spotifyId}.ttml`, CC0); word-timed TTML when the query carries a Spotify id. Direct Spotify color-lyrics needs an account token, so it is not used.
- **Deezer** — public `api.deezer.com` search + pipe GraphQL word-by-word timings (LyricsPlus port). The GraphQL lyrics call needs a JWT renewed from an `arl`/`refresh-token` cookie in `VEY_DEEZER_ARL`; without it this provider is a silent no-op.
- **AZLyrics** — HTML adapter used as a last resort when every other provider returns nothing; access challenges are not bypassed. Also callable directly via `fetch_azlyrics`.
- **BiniLink** — `resolve_binilink` and `isrc_binilink` resolve track IDs only, not lyrics.

All endpoints and terms can change. Provider access does not grant lyric redistribution or machine-learning rights; verify rights for each use. Keep traffic low and honor upstream `Retry-After` responses.
