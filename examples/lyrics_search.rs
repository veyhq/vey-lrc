//! Deterministic lyrics search CLI over the real `vey_lrc` provider stack.
//!
//! No AI, no heuristics beyond the provider pipeline itself: the same fetchers,
//! identity checks and text validation the player uses at runtime.
//!
//! ```text
//! cargo run --example lyrics_search -- --name "Never Gonna Give You Up" --artist "Rick Astley"
//! cargo run --example lyrics_search -- --url "https://music.youtube.com/watch?v=KEfYI_jvk4s" --multi 3
//! cargo run --example lyrics_search -- --name "Монополія" --artist "Монеточка" --text
//! cargo run --example lyrics_search -- --name Song --artist Artist --json
//! ```
//!
//! Exit codes: `0` results found, `1` bad usage/provider error, `2` no results.

use std::collections::BTreeMap;

use vey_lrc::{
    LyricsQuery, UrlComparison, compare_youtube_music_urls_with_progress, get_lyrics, http_client,
    oembed_youtube_meta, parse_track_url, search_youtube_music_video_ids,
};

const USAGE: &str = "\
lyrics_search - deterministic lyrics lookup across every vey provider

USAGE:
    cargo run --example lyrics_search -- [track] [options]

TRACK (one of):
    -n, --name <TITLE>        Track title
    -a, --artist <ARTIST>     Artist name
    -u, --url <URL>           YouTube / YouTube Music URL (repeatable). When
                              --name/--artist are omitted, they are resolved
                              from the first URL via oEmbed.
                              A bare URL is accepted as a positional argument.

OPTIONS:
        --multi [N]           Search YouTube Music for up to N video candidates
                              and compare their lyric texts in parallel.
                              Default N = 3, max 8. Candidate URLs are fetched
                              concurrently and streamed to stderr as they land.
        --album <ALBUM>       Album title (sharpens provider matching)
        --duration <VALUE>    Track length: seconds (`215`) or clock (`3:35`, `1:02:03`)
        --video-id <ID>       YouTube video id (unlocks the YouTube Music reference)
        --isrc <ISRC>         ISRC code
        --provider <NAME>     Only show one provider (e.g. `lrclib`)
        --limit <N>           Max provider candidates to print (default: 5)
        --lines <N>           Lyric lines to preview per candidate (default: 12, 0 = none)
    -t, --text                Print the full text of the best candidate
    -j, --json                Machine-readable JSON instead of a table
    -h, --help                Show this help

NOTES:
    - Word accuracy / similarity come from the built-in validation engine.
    - Multi-URL comparison picks the video whose text agrees best with its
      peers; the provider pipeline is then validated against that reference.
    - Timing metadata is preserved but never part of the accuracy score.
";

fn main() {
    let code = match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("error: {message}");
            1
        }
    };
    std::process::exit(code);
}

#[tokio::main(flavor = "current_thread")]
async fn run() -> Result<i32, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match Options::parse(&args) {
        Ok(opts) => opts,
        Err(message) => {
            if message == "__help__" {
                print!("{USAGE}");
                return Ok(0);
            }
            return Err(message);
        }
    };

    let client = http_client().map_err(|error| format!("http client: {error}"))?;

    // Seed video ids from explicit URLs and `--video-id` (order preserved).
    let mut seed_ids: Vec<String> = Vec::new();
    for raw in &opts.urls {
        let (service, id) =
            parse_track_url(raw).ok_or_else(|| format!("unrecognized URL `{raw}`"))?;
        if service != "youtube" {
            return Err(format!(
                "`--url` supports YouTube / YouTube Music links only, got `{service}`: {raw}"
            ));
        }
        if !seed_ids.contains(&id) {
            seed_ids.push(id);
        }
    }
    if let Some(id) = opts
        .video_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        && !seed_ids.iter().any(|seen| seen == id)
    {
        seed_ids.push(id.to_owned());
    }

    // Resolve missing identity from the first URL (fast oEmbed lookup).
    let mut name = opts.name.clone().unwrap_or_default();
    let mut artist = opts.artist.clone().unwrap_or_default();
    if (name.trim().is_empty() || artist.trim().is_empty()) && !seed_ids.is_empty() {
        if let Some((title, author)) = oembed_youtube_meta(&client, &seed_ids[0]).await {
            if name.trim().is_empty() {
                name = title;
            }
            if artist.trim().is_empty() {
                artist = author;
            }
        }
    }
    let name = name.trim().to_owned();
    let artist = artist.trim().to_owned();
    if name.is_empty() || artist.is_empty() {
        return Err(
            "missing track identity: pass --name/--artist, or a YouTube URL that oEmbed can resolve"
                .to_owned(),
        );
    }

    // Multi-URL mode: seed URLs first, then YT Music search results.
    let mut ids = seed_ids.clone();
    if let Some(limit) = opts.multi {
        let wanted = limit.max(ids.len()).min(8);
        let found = search_youtube_music_video_ids(&client, &name, &artist, wanted).await;
        for id in found {
            if ids.len() >= wanted {
                break;
            }
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }

    let compare = opts.multi.is_some() || !opts.urls.is_empty() || ids.len() > 1;
    let comparison = if compare && !ids.is_empty() {
        Some(
            compare_youtube_music_urls_with_progress(
                &client,
                &ids,
                opts.album.as_deref(),
                |done, total, item| {
                    let status = item
                        .error
                        .as_deref()
                        .map(|error| format!("error: {error}"))
                        .unwrap_or_else(|| format!("{} lines", item.line_count));
                    eprintln!("[url] {done}/{total} {} - {status}", item.video_id);
                },
            )
            .await,
        )
    } else {
        None
    };
    let canonical = comparison
        .as_ref()
        .map(|cmp| cmp.best_video_id.clone())
        .or_else(|| ids.first().cloned());

    let query = LyricsQuery {
        title: name.clone(),
        artist: artist.clone(),
        album: opts.album.clone(),
        duration_ms: opts.duration_ms,
        video_id: canonical.clone(),
        isrc: opts.isrc.clone(),
        spotify_id: None,
        apple_music_id: None,
        track_url: None,
        full: true,
    };

    let response = get_lyrics(query)
        .await
        .map_err(|error| format!("provider pipeline failed: {error}"))?;

    let mut candidates = flatten(&response);

    if let Some(wanted) = &opts.provider {
        let needle = wanted.to_ascii_lowercase();
        candidates.retain(|candidate| candidate.provider.contains(needle.as_str()));
    }
    // Ground truth first: every candidate validated against the same reference
    // reports it in `reference_provider`, so the reference row leads the table
    // even when another provider carries a richer sync type.
    let reference_name = candidates
        .iter()
        .find_map(|candidate| candidate.reference_provider.clone());
    candidates.sort_by(|a, b| {
        let a_ref = reference_name.as_deref() == Some(a.provider.as_str());
        let b_ref = reference_name.as_deref() == Some(b.provider.as_str());
        b_ref
            .cmp(&a_ref)
            .then(b.verified.cmp(&a.verified))
            .then(b.priority.cmp(&a.priority))
            .then(a.provider.cmp(&b.provider))
    });

    if opts.json {
        print_json(
            &opts,
            &name,
            &artist,
            canonical.as_deref(),
            comparison.as_ref(),
            &candidates,
            &response,
        );
    } else {
        print_table(
            &opts,
            &name,
            &artist,
            canonical.as_deref(),
            comparison.as_ref(),
            &candidates,
            &response,
            reference_name.as_deref(),
        );
    }

    if candidates.is_empty() {
        eprintln!("no candidates for \"{name}\" by \"{artist}\"");
        return Ok(2);
    }
    Ok(0)
}

struct Candidate {
    provider: String,
    sync_type: String,
    format: String,
    source_url: String,
    priority: u32,
    verified: bool,
    grade: Option<String>,
    word_accuracy: Option<f64>,
    sequence_similarity: Option<f64>,
    reference_provider: Option<String>,
    line_count: usize,
    text: String,
}

fn lyrics_text(lyrics: &vey_lrc::ParsedLyrics) -> String {
    lyrics
        .lines
        .iter()
        .map(|line| line.text.trim())
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn flatten(response: &vey_lrc::Response) -> Vec<Candidate> {
    let mut out = Vec::new();
    for group in response.providers.values() {
        for alternative in group {
            let metadata = &alternative.metadata;
            let text = alternative
                .lyrics
                .as_ref()
                .map(lyrics_text)
                .unwrap_or_default();
            out.push(Candidate {
                provider: alternative.provider.to_owned(),
                sync_type: alternative.sync_type.to_owned(),
                format: alternative.format.to_owned(),
                source_url: alternative.source_url.clone(),
                priority: alternative.priority,
                verified: metadata
                    .get("verified")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false),
                grade: string_meta(metadata, "validation_grade"),
                word_accuracy: number_meta(metadata, "word_accuracy"),
                sequence_similarity: number_meta(metadata, "sequence_similarity"),
                reference_provider: string_meta(metadata, "reference_provider"),
                line_count: alternative
                    .lyrics
                    .as_ref()
                    .map(|lyrics| {
                        lyrics
                            .lines
                            .iter()
                            .filter(|line| !line.text.trim().is_empty())
                            .count()
                    })
                    .unwrap_or(0),
                text,
            });
        }
    }
    out
}

fn string_meta(metadata: &BTreeMap<String, serde_json::Value>, key: &str) -> Option<String> {
    metadata
        .get(key)
        .and_then(|value| value.as_str())
        .map(str::to_owned)
}

fn number_meta(metadata: &BTreeMap<String, serde_json::Value>, key: &str) -> Option<f64> {
    metadata.get(key).and_then(|value| value.as_f64())
}

fn print_table(
    opts: &Options,
    name: &str,
    artist: &str,
    canonical: Option<&str>,
    comparison: Option<&UrlComparison>,
    candidates: &[Candidate],
    response: &vey_lrc::Response,
    reference_name: Option<&str>,
) {
    println!("Lyrics search — \"{name}\" / \"{artist}\"");
    let mut scope = vec![format!("title: {name}"), format!("artist: {artist}")];
    if let Some(album) = &opts.album {
        scope.push(format!("album: {album}"));
    }
    if let Some(ms) = opts.duration_ms {
        scope.push(format!("duration: {}", clock(ms / 1000)));
    }
    if let Some(video) = canonical {
        scope.push(format!("video: {video}"));
    }
    println!("query: {}", scope.join(" · "));

    if let Some(cmp) = comparison {
        println!(
            "\nurls: {} candidate(s) compared in {} ms (parallel)",
            cmp.candidates.len(),
            cmp.elapsed_ms
        );
        println!(
            "{:>2}  {:<11} {:<26} {:>5} {:>6} {:>9}  {}",
            "#", "video", "title", "lines", "chars", "consensus", "status"
        );
        for (index, item) in cmp.candidates.iter().enumerate() {
            let mark = if item.video_id == cmp.best_video_id {
                "*"
            } else {
                " "
            };
            println!(
                "{:>2}{} {:<11} {:<26} {:>5} {:>6} {:>9}  {}",
                index + 1,
                mark,
                truncate(&item.video_id, 11),
                truncate(item.title.as_deref().unwrap_or("-"), 26),
                item.line_count,
                item.char_count,
                optional_percent(item.consensus_similarity),
                item.error.as_deref().unwrap_or("ok"),
            );
        }
        println!(
            "[best url] https://music.youtube.com/watch?v={}",
            cmp.best_video_id
        );
        if !cmp.pairwise.is_empty() {
            println!("pairs:");
            for pair in &cmp.pairwise {
                println!(
                    "  {} ↔ {}  seq {:.1}%  words {:.1}%",
                    pair.a, pair.b, pair.sequence_similarity, pair.word_accuracy
                );
            }
        }
        println!();
    }

    let reference = reference_name
        .map(|provider| {
            let accuracy = candidates
                .iter()
                .find(|candidate| candidate.provider == provider)
                .and_then(|candidate| candidate.word_accuracy);
            match accuracy {
                Some(accuracy) => format!("{provider} ({accuracy:.1}% words)"),
                None => provider.to_owned(),
            }
        })
        .unwrap_or_else(|| "no validated reference".to_owned());
    println!("reference: {reference}");
    println!("providers: {} candidate(s)\n", candidates.len());

    if !candidates.is_empty() {
        println!(
            "{:>2}  {:<16} {:<9} {:>6} {:>6}  {:<15} {:>5}  {}",
            "#", "provider", "sync", "word%", "seq%", "grade", "lines", "url"
        );
        for (index, candidate) in candidates.iter().take(opts.limit).enumerate() {
            println!(
                "{:>2}  {:<16} {:<9} {:>6} {:>6}  {:<15} {:>5}  {}",
                index + 1,
                truncate(&candidate.provider, 16),
                truncate(&candidate.sync_type, 9),
                percent(candidate.word_accuracy),
                percent(candidate.sequence_similarity),
                truncate(candidate.grade.as_deref().unwrap_or("-"), 15),
                candidate.line_count,
                candidate.source_url,
            );
        }
    }

    if !response.errors.is_empty() {
        println!("\nfailed providers:");
        for error in &response.errors {
            println!("  - {}: {}", error.provider, error.message);
        }
    }

    let best = candidates
        .iter()
        .find(|candidate| candidate.verified && candidate.sync_type != "plain")
        .or_else(|| candidates.iter().find(|candidate| candidate.verified))
        .or_else(|| candidates.first());

    if let Some(best) = best {
        println!(
            "\n[best] {} · {} · {}",
            best.provider, best.sync_type, best.format
        );
        if let Some(reference) = &best.reference_provider {
            println!("reference used: {reference}");
        }
        let preview = if opts.text {
            best.text.clone()
        } else if opts.preview_lines == 0 {
            String::new()
        } else {
            best.text
                .lines()
                .take(opts.preview_lines)
                .collect::<Vec<_>>()
                .join("\n")
        };
        if !preview.is_empty() {
            println!("---");
            println!("{preview}");
            if !opts.text && best.text.lines().count() > opts.preview_lines {
                println!(
                    "... (+{} more lines; rerun with --text)",
                    best.text.lines().count() - opts.preview_lines
                );
            }
        }
    }
}

fn print_json(
    opts: &Options,
    name: &str,
    artist: &str,
    canonical: Option<&str>,
    comparison: Option<&UrlComparison>,
    candidates: &[Candidate],
    response: &vey_lrc::Response,
) {
    let items: Vec<serde_json::Value> = candidates
        .iter()
        .map(|candidate| {
            serde_json::json!({
                "provider": candidate.provider,
                "syncType": candidate.sync_type,
                "format": candidate.format,
                "sourceUrl": candidate.source_url,
                "priority": candidate.priority,
                "verified": candidate.verified,
                "grade": candidate.grade,
                "wordAccuracy": candidate.word_accuracy,
                "sequenceSimilarity": candidate.sequence_similarity,
                "referenceProvider": candidate.reference_provider,
                "lineCount": candidate.line_count,
                "text": candidate.text,
            })
        })
        .collect();

    let url_comparison = comparison.map(|cmp| {
        serde_json::json!({
            "bestVideoId": cmp.best_video_id,
            "elapsedMs": cmp.elapsed_ms,
            "candidates": cmp.candidates.iter().map(|item| {
                serde_json::json!({
                    "videoId": item.video_id,
                    "url": format!("https://music.youtube.com/watch?v={}", item.video_id),
                    "title": item.title,
                    "artist": item.artist,
                    "lineCount": item.line_count,
                    "charCount": item.char_count,
                    "durationMs": item.duration_ms,
                    "consensusSimilarity": item.consensus_similarity,
                    "error": item.error,
                })
            }).collect::<Vec<_>>(),
            "pairwise": cmp.pairwise.iter().map(|pair| {
                serde_json::json!({
                    "a": pair.a,
                    "b": pair.b,
                    "wordAccuracy": pair.word_accuracy,
                    "sequenceSimilarity": pair.sequence_similarity,
                })
            }).collect::<Vec<_>>(),
        })
    });

    let payload = serde_json::json!({
        "query": {
            "title": name,
            "artist": artist,
            "album": opts.album,
            "durationMs": opts.duration_ms,
            "videoId": canonical,
            "urls": opts.urls,
            "multi": opts.multi,
            "isrc": opts.isrc,
        },
        "urlComparison": url_comparison,
        "priorityOrder": response.priority_order,
        "candidates": items,
        "errors": response.errors,
    });
    match serde_json::to_string_pretty(&payload) {
        Ok(text) => println!("{text}"),
        Err(error) => eprintln!("failed to serialise result: {error}"),
    }
}

fn percent(value: Option<f64>) -> String {
    match value {
        Some(value) => format!("{value:.1}"),
        None => "-".to_owned(),
    }
}

fn optional_percent(value: Option<f64>) -> String {
    match value {
        Some(value) => format!("{value:.1}"),
        None => "-".to_owned(),
    }
}

fn truncate(value: &str, width: usize) -> String {
    let mut chars = value.chars();
    let mut out: String = chars.by_ref().take(width).collect();
    if chars.next().is_some() {
        out.pop();
        out.push('…');
    }
    out
}

fn clock(total_secs: u64) -> String {
    let seconds = total_secs % 60;
    let minutes = (total_secs / 60) % 60;
    let hours = total_secs / 3600;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[derive(Debug)]
struct Options {
    name: Option<String>,
    artist: Option<String>,
    urls: Vec<String>,
    multi: Option<usize>,
    album: Option<String>,
    duration_ms: Option<u64>,
    video_id: Option<String>,
    isrc: Option<String>,
    provider: Option<String>,
    limit: usize,
    preview_lines: usize,
    text: bool,
    json: bool,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self, String> {
        if args.is_empty() {
            return Err("__help__".to_owned());
        }
        let mut name = None;
        let mut artist = None;
        let mut urls: Vec<String> = Vec::new();
        let mut multi = None;
        let mut album = None;
        let mut duration = None;
        let mut video_id = None;
        let mut isrc = None;
        let mut provider = None;
        let mut limit = 5usize;
        let mut preview_lines = 12usize;
        let mut text = false;
        let mut json = false;

        let mut index = 0;
        while index < args.len() {
            let raw = args[index].as_str();
            let (flag, inline) = match raw.split_once('=') {
                Some((flag, value)) => (flag, Some(value.to_owned())),
                None => (raw, None),
            };

            match flag {
                "-h" | "--help" => {
                    print!("{USAGE}");
                    std::process::exit(0);
                }
                "-n" | "--name" | "--title" => {
                    name = Some(take_value(args, &mut index, inline.clone(), "--name")?)
                }
                "-a" | "--artist" => {
                    artist = Some(take_value(args, &mut index, inline.clone(), "--artist")?)
                }
                "-u" | "--url" => urls.push(take_value(args, &mut index, inline.clone(), "--url")?),
                "--multi" => {
                    let value = if let Some(raw_value) = inline.clone() {
                        parse_multi(&raw_value)?
                    } else if let Some(next) = args
                        .get(index + 1)
                        .filter(|next| next.chars().all(|c| c.is_ascii_digit()))
                    {
                        index += 1;
                        parse_multi(next)?
                    } else {
                        3
                    };
                    multi = Some(value);
                }
                "--album" => album = Some(take_value(args, &mut index, inline.clone(), "--album")?),
                "--duration" | "--length" => {
                    let value = take_value(args, &mut index, inline.clone(), "--duration")?;
                    duration = Some(parse_duration(&value)?);
                }
                "--video-id" | "--video" => {
                    video_id = Some(take_value(args, &mut index, inline.clone(), "--video-id")?)
                }
                "--isrc" => isrc = Some(take_value(args, &mut index, inline.clone(), "--isrc")?),
                "--provider" => {
                    provider = Some(
                        take_value(args, &mut index, inline.clone(), "--provider")?
                            .to_ascii_lowercase(),
                    )
                }
                "--limit" => {
                    let value = take_value(args, &mut index, inline.clone(), "--limit")?;
                    limit = value
                        .parse::<usize>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or_else(|| {
                            format!("--limit expects a positive integer, got `{value}`")
                        })?;
                }
                "--lines" => {
                    let value = take_value(args, &mut index, inline.clone(), "--lines")?;
                    preview_lines = value
                        .parse::<usize>()
                        .map_err(|_| format!("--lines expects an integer, got `{value}`"))?;
                }
                "-t" | "--text" => text = true,
                "-j" | "--json" => json = true,
                other if other.starts_with("http://") || other.starts_with("https://") => {
                    urls.push(other.to_owned())
                }
                other => {
                    return Err(format!("unknown argument `{other}`\n\n{USAGE}"));
                }
            }
            index += 1;
        }

        if name.as_deref().is_some_and(|value| value.trim().is_empty())
            || artist
                .as_deref()
                .is_some_and(|value| value.trim().is_empty())
        {
            return Err("--name and --artist cannot be empty".to_owned());
        }
        if name.is_none() && artist.is_none() && urls.is_empty() && video_id.is_none() {
            return Err(
                "missing track identity: pass --name/--artist, --url, or --video-id".to_owned(),
            );
        }

        Ok(Self {
            name,
            artist,
            urls,
            multi,
            album,
            duration_ms: duration,
            video_id,
            isrc,
            provider,
            limit,
            preview_lines,
            text,
            json,
        })
    }
}

fn take_value(
    args: &[String],
    index: &mut usize,
    inline: Option<String>,
    label: &str,
) -> Result<String, String> {
    if let Some(value) = inline {
        return Ok(value);
    }
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{label} needs a value"))
}

fn parse_multi(raw: &str) -> Result<usize, String> {
    let value = raw
        .parse::<usize>()
        .map_err(|_| format!("--multi expects a positive integer, got `{raw}`"))?;
    if value == 0 {
        return Err("--multi expects a positive integer".to_owned());
    }
    Ok(value.min(8))
}

fn parse_duration(raw: &str) -> Result<u64, String> {
    let trimmed = raw.trim();
    if let Ok(seconds) = trimmed.parse::<u64>() {
        return Ok(seconds.saturating_mul(1000));
    }
    let mut total = 0u64;
    let mut parts = 0u64;
    for chunk in trimmed.split(':') {
        let value = chunk
            .trim()
            .parse::<u64>()
            .map_err(|_| format!("invalid --duration `{raw}` (use seconds or mm:ss)"))?;
        total = total.saturating_mul(60).saturating_add(value);
        parts += 1;
    }
    if !(2..=3).contains(&parts) {
        return Err(format!("invalid --duration `{raw}` (use seconds or mm:ss)"));
    }
    Ok(total.saturating_mul(1000))
}
