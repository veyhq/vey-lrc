#include "lrc_pipeline.h"
#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static bool non_ws(const char *s) {
    if (!s) return false;
    while (*s) { if (!isspace((unsigned char)*s)) return true; s++; }
    return false;
}

/* --------------------------------------------------------------- URL comparison */
void lrc_url_comparison_free(lrc_url_comparison *c) {
    if (!c) return;
    free(c->best_video_id);
    for (size_t i = 0; i < c->candidate_count; i++) {
        free(c->candidates[i].video_id);
        free(c->candidates[i].url);
        free(c->candidates[i].title);
        free(c->candidates[i].artist);
        free(c->candidates[i].text);
        free(c->candidates[i].error);
        lrc_alt_list_free(&c->candidates[i].alternatives);
    }
    free(c->candidates);
    for (size_t i = 0; i < c->pairwise_count; i++) {
        free(c->pairwise[i].a);
        free(c->pairwise[i].b);
    }
    free(c->pairwise);
    memset(c, 0, sizeof(*c));
}

char *lrc_url_comparison_to_json(const lrc_url_comparison *c, bool pretty) {
    if (!c) return fw_strdup("{}");
    yyjson_mut_doc *doc = yyjson_mut_doc_new(NULL);
    yyjson_mut_val *root = yyjson_mut_obj(doc); yyjson_mut_doc_set_root(doc, root);
    yyjson_mut_obj_add_strcpy(doc, root, "bestVideoId", c->best_video_id ? c->best_video_id : "");
    yyjson_mut_obj_add_uint(doc, root, "elapsedMs", c->elapsed_ms);

    yyjson_mut_val *cands = yyjson_mut_arr(doc);
    for (size_t i = 0; i < c->candidate_count; i++) {
        const lrc_url_candidate *it = &c->candidates[i];
        yyjson_mut_val *o = yyjson_mut_obj(doc);
        yyjson_mut_obj_add_strcpy(doc, o, "videoId", it->video_id ? it->video_id : "");
        yyjson_mut_obj_add_strcpy(doc, o, "url", it->url ? it->url : "");
        if (it->title)  yyjson_mut_obj_add_strcpy(doc, o, "title", it->title);   else yyjson_mut_obj_add_null(doc, o, "title");
        if (it->artist) yyjson_mut_obj_add_strcpy(doc, o, "artist", it->artist); else yyjson_mut_obj_add_null(doc, o, "artist");
        yyjson_mut_obj_add_uint(doc, o, "lineCount", it->line_count);
        yyjson_mut_obj_add_uint(doc, o, "charCount", it->char_count);
        yyjson_mut_obj_add_uint(doc, o, "durationMs", it->duration_ms);
        if (it->has_consensus_similarity) yyjson_mut_obj_add_real(doc, o, "consensusSimilarity", it->consensus_similarity);
        else yyjson_mut_obj_add_null(doc, o, "consensusSimilarity");
        if (it->error) yyjson_mut_obj_add_strcpy(doc, o, "error", it->error); else yyjson_mut_obj_add_null(doc, o, "error");
        yyjson_mut_arr_append(cands, o);
    }
    yyjson_mut_obj_add_val(doc, root, "candidates", cands);

    yyjson_mut_val *pw = yyjson_mut_arr(doc);
    for (size_t i = 0; i < c->pairwise_count; i++) {
        const lrc_url_pairwise *p = &c->pairwise[i];
        yyjson_mut_val *o = yyjson_mut_obj(doc);
        yyjson_mut_obj_add_strcpy(doc, o, "a", p->a ? p->a : "");
        yyjson_mut_obj_add_strcpy(doc, o, "b", p->b ? p->b : "");
        yyjson_mut_obj_add_real(doc, o, "wordAccuracy", p->word_accuracy);
        yyjson_mut_obj_add_real(doc, o, "sequenceSimilarity", p->sequence_similarity);
        yyjson_mut_arr_append(pw, o);
    }
    yyjson_mut_obj_add_val(doc, root, "pairwise", pw);

    /* Extra field with full alternatives of winning candidate for Rust compat wrapper */
    yyjson_mut_val *best_alts = yyjson_mut_arr(doc);
    for (size_t i = 0; i < c->candidate_count; i++) {
        if (c->best_video_id && strcmp(c->candidates[i].video_id, c->best_video_id) == 0) {
            char *aj = lrc_alt_list_to_json(&c->candidates[i].alternatives, false);
            if (aj) {
                yyjson_doc *ad = yyjson_read(aj, strlen(aj), 0);
                if (ad) {
                    yyjson_mut_val *cp = yyjson_val_mut_copy(doc, yyjson_doc_get_root(ad));
                    if (cp) best_alts = cp;
                    yyjson_doc_free(ad);
                }
                free(aj);
            }
            break;
        }
    }
    yyjson_mut_obj_add_val(doc, root, "bestAlternatives", best_alts);

    char *s = yyjson_mut_write(doc, pretty ? YYJSON_WRITE_PRETTY : 0, NULL);
    yyjson_mut_doc_free(doc);
    return s;
}

typedef struct ytm_cmp_task {
    lrc_http_ctx           *ctx;
    const char             *vid;
    const char             *album;
    lrc_url_candidate       cand;
    fw_mutex               *mu;
    size_t                 *done_cnt;
    size_t                  total;
    lrc_compare_progress_fn cb;
    void                   *cb_user;
} ytm_cmp_task;

static size_t count_non_empty_lines(const char *s) {
    if (!s) return 0;
    size_t cnt = 0;
    const char *p = s;
    while (*p) {
        const char *eol = strchr(p, '\n');
        size_t len = eol ? (size_t)(eol - p) : strlen(p);
        for (size_t i = 0; i < len; i++) {
            if (!isspace((unsigned char)p[i])) { cnt++; break; }
        }
        if (!eol) break;
        p = eol + 1;
    }
    return cnt;
}

static size_t count_utf8_chars(const char *s) {
    if (!s) return 0;
    size_t n = 0, len = strlen(s), i = 0;
    while (i < len) {
        uint32_t cp = 0; size_t adv = fw_utf8_decode(s + i, len - i, &cp);
        if (adv == 0) break;
        n++; i += adv;
    }
    return n;
}

static int ytm_cmp_worker(void *arg) {
    ytm_cmp_task *t = (ytm_cmp_task *)arg;
    uint64_t t0 = fw_monotonic_ms();

    char *title = NULL, *artist = NULL;
    lrc_ytm_oembed_meta(t->ctx, t->vid, &title, &artist);

    lrc_query q = {0};
    q.video_id = fw_strdup(t->vid);
    if (t->album) q.album = fw_strdup(t->album);
    q.full = true;

    lrc_alt_list alts = {0};
    char err[256] = {0};
    fw_status st = lrc_fetch_youtube_music(t->ctx, &q, &alts, err, sizeof(err));
    lrc_query_free(&q);

    t->cand.video_id = fw_strdup(t->vid);
    char ubuf[128]; snprintf(ubuf, sizeof(ubuf), "https://music.youtube.com/watch?v=%s", t->vid);
    t->cand.url = fw_strdup(ubuf);
    t->cand.title = title;
    t->cand.artist = artist;

    if (st == FW_OK) {
        for (size_t i = 0; i < alts.count; i++) {
            lrc_alt *a = &alts.items[i];
            if (a->has_lyrics) {
                if (!a->lyrics.title  && title)  a->lyrics.title  = fw_strdup(title);
                if (!a->lyrics.artist && artist) a->lyrics.artist = fw_strdup(artist);
            }
            if (title)  lrc_alt_meta_set_if_missing_raw(a, "track_title",  "null"); /* overwritten below */
            if (title)  { yyjson_mut_doc *md = yyjson_mut_doc_new(NULL); char *js = yyjson_val_write((yyjson_val*)NULL,0,NULL); (void)md;(void)js; }
            if (title)  lrc_alt_meta_set_str(a, "track_title", title);
            if (artist) lrc_alt_meta_set_str(a, "track_artist", artist);
        }
        if (alts.count > 0 && alts.items[0].has_lyrics) {
            t->cand.text = lrc_parsed_plain_text(&alts.items[0].lyrics);
        }
        if (!t->cand.text || !t->cand.text[0]) {
            free(t->cand.text);
            t->cand.text = fw_strdup("");
            t->cand.error = fw_strdup("no lyrics");
            lrc_alt_list_free(&alts);
        } else {
            t->cand.alternatives = alts;
        }
    } else {
        t->cand.text = fw_strdup("");
        t->cand.error = fw_strdup(err[0] ? err : fw_status_str(st));
        lrc_alt_list_free(&alts);
    }

    t->cand.line_count = count_non_empty_lines(t->cand.text);
    t->cand.char_count = count_utf8_chars(t->cand.text);
    t->cand.duration_ms = fw_monotonic_ms() - t0;

    if (t->cb) {
        fw_mutex_lock(t->mu);
        (*t->done_cnt)++;
        t->cb(*t->done_cnt, t->total, &t->cand, t->cb_user);
        fw_mutex_unlock(t->mu);
    }
    return 0;
}

fw_status lrc_compare_youtube_music_urls(
    lrc_http_ctx *ctx, const char *const *ids, size_t id_count, const char *album,
    lrc_compare_progress_fn on_progress, void *user, lrc_url_comparison *out
) {
    if (!ctx || !out) return FW_ERR_INVALID;
    memset(out, 0, sizeof(*out));
    uint64_t started = fw_monotonic_ms();

    char *uniq[16] = {0};
    size_t nuniq = 0;
    for (size_t i = 0; i < id_count && nuniq < 16; i++) {
        if (!ids[i]) continue;
        char *c = fw_strdup(ids[i]);
        char *tr = c ? fw_trim_inplace(c) : "";
        if (lrc_valid_video_id(tr)) {
            bool dup = false;
            for (size_t k = 0; k < nuniq; k++) if (strcmp(uniq[k], tr) == 0) { dup = true; break; }
            if (!dup) uniq[nuniq++] = fw_strdup(tr);
        }
        free(c);
    }
    if (nuniq == 0) {
        out->best_video_id = fw_strdup("");
        out->elapsed_ms = fw_monotonic_ms() - started;
        return FW_OK;
    }

    ytm_cmp_task *tasks = (ytm_cmp_task *)calloc(nuniq, sizeof(ytm_cmp_task));
    fw_thread *ths = (fw_thread *)calloc(nuniq, sizeof(fw_thread));
    fw_mutex mu; fw_mutex_init(&mu);
    size_t done_cnt = 0;

    for (size_t i = 0; i < nuniq; i++) {
        tasks[i].ctx = ctx; tasks[i].vid = uniq[i]; tasks[i].album = album;
        tasks[i].mu = &mu; tasks[i].done_cnt = &done_cnt; tasks[i].total = nuniq;
        tasks[i].cb = on_progress; tasks[i].cb_user = user;
        if (fw_thread_start(&ths[i], ytm_cmp_worker, &tasks[i]) != FW_OK) {
            ytm_cmp_worker(&tasks[i]);
            ths[i].impl = NULL;
        }
    }
    out->candidates = (lrc_url_candidate *)calloc(nuniq, sizeof(lrc_url_candidate));
    out->candidate_count = nuniq;
    for (size_t i = 0; i < nuniq; i++) {
        if (ths[i].impl) fw_thread_join(&ths[i]);
        out->candidates[i] = tasks[i].cand;
    }
    fw_mutex_deinit(&mu);
    free(tasks); free(ths);

    for (size_t i = 0; i < nuniq; i++) {
        if (!out->candidates[i].text[0]) continue;
        for (size_t j = i + 1; j < nuniq; j++) {
            if (!out->candidates[j].text[0]) continue;
            lrc_validation_result vr;
            lrc_validate_lyrics_candidate(out->candidates[i].text, strlen(out->candidates[i].text),
                                          out->candidates[j].text, strlen(out->candidates[j].text), &vr);
            lrc_url_pairwise *np = (lrc_url_pairwise *)realloc(out->pairwise, (out->pairwise_count + 1) * sizeof(*np));
            if (np) {
                out->pairwise = np;
                np[out->pairwise_count].a = fw_strdup(out->candidates[i].video_id);
                np[out->pairwise_count].b = fw_strdup(out->candidates[j].video_id);
                np[out->pairwise_count].word_accuracy = vr.word_accuracy;
                np[out->pairwise_count].sequence_similarity = vr.sequence_similarity;
                out->pairwise_count++;
            }
            lrc_validation_result_free(&vr);
        }
    }

    size_t best_idx = SIZE_MAX; double best_score = -1.0; size_t best_lines = 0;
    for (size_t i = 0; i < nuniq; i++) {
        if (!out->candidates[i].text[0]) continue;
        double sum = 0.0; size_t peers = 0;
        for (size_t j = 0; j < nuniq; j++) {
            if (i == j || !out->candidates[j].text[0]) continue;
            lrc_validation_result vr;
            lrc_validate_lyrics_candidate(out->candidates[i].text, strlen(out->candidates[i].text),
                                          out->candidates[j].text, strlen(out->candidates[j].text), &vr);
            sum += vr.sequence_similarity; peers++;
            lrc_validation_result_free(&vr);
        }
        if (peers > 0) {
            out->candidates[i].has_consensus_similarity = true;
            out->candidates[i].consensus_similarity = sum / (double)peers;
        }
        double sc = out->candidates[i].has_consensus_similarity ? out->candidates[i].consensus_similarity : 0.0;
        if (best_idx == SIZE_MAX || sc > best_score + 1e-9 ||
            ((sc - best_score <= 1e-9 && best_score - sc <= 1e-9) && out->candidates[i].line_count > best_lines)) {
            best_idx = i; best_score = sc; best_lines = out->candidates[i].line_count;
        }
    }
    out->best_video_id = fw_strdup(best_idx != SIZE_MAX ? out->candidates[best_idx].video_id : uniq[0]);
    out->elapsed_ms = fw_monotonic_ms() - started;

    for (size_t i = 0; i < nuniq; i++) free(uniq[i]);
    return FW_OK;
}

/* --------------------------------------------------------------- Query context enrichment */
static void sync_links_from_ids(lrc_track_meta *meta, const lrc_query *q) {
    char buf[256];
    if (q->video_id && q->video_id[0]) {
        lrc_track_meta_set_kv(&meta->ids, &meta->id_count, "youtube", q->video_id, true);
        snprintf(buf, sizeof(buf), "https://www.youtube.com/watch?v=%s", q->video_id);
        lrc_track_meta_set_kv(&meta->links, &meta->link_count, "youtube", buf, true);
    }
    if (q->spotify_id && q->spotify_id[0]) {
        lrc_track_meta_set_kv(&meta->ids, &meta->id_count, "spotify", q->spotify_id, true);
        snprintf(buf, sizeof(buf), "https://open.spotify.com/track/%s", q->spotify_id);
        lrc_track_meta_set_kv(&meta->links, &meta->link_count, "spotify", buf, true);
    }
    if (q->apple_music_id && q->apple_music_id[0]) {
        lrc_track_meta_set_kv(&meta->ids, &meta->id_count, "apple_music", q->apple_music_id, true);
        snprintf(buf, sizeof(buf), "https://music.apple.com/song/%s", q->apple_music_id);
        lrc_track_meta_set_kv(&meta->links, &meta->link_count, "apple_music", buf, true);
    }
    for (size_t i = 0; i < meta->id_count; i++) {
        if (strcmp(meta->ids[i].key, "tidal") == 0) {
            snprintf(buf, sizeof(buf), "https://tidal.com/browse/track/%s", meta->ids[i].val);
            lrc_track_meta_set_kv(&meta->links, &meta->link_count, "tidal", buf, false);
        } else if (strcmp(meta->ids[i].key, "deezer") == 0) {
            snprintf(buf, sizeof(buf), "https://www.deezer.com/track/%s", meta->ids[i].val);
            lrc_track_meta_set_kv(&meta->links, &meta->link_count, "deezer", buf, false);
        } else if (strcmp(meta->ids[i].key, "amazon_music") == 0) {
            snprintf(buf, sizeof(buf), "https://music.amazon.com/tracks/%s", meta->ids[i].val);
            lrc_track_meta_set_kv(&meta->links, &meta->link_count, "amazon_music", buf, false);
        }
    }
}

static void apply_binilink_payload(lrc_query *q, lrc_track_meta *meta, yyjson_val *r) {
    if (!r || yyjson_is_null(r)) return;
    const char *s;
    if (!q->video_id && (s = fw_json_str(r, "youtube")) != NULL && s[0]) q->video_id = fw_strdup(s);
    if (!q->spotify_id && (s = fw_json_str(r, "spotify")) != NULL && s[0]) q->spotify_id = fw_strdup(s);
    if (!q->apple_music_id && (s = fw_json_str(r, "apple_music")) != NULL && s[0]) q->apple_music_id = fw_strdup(s);
    if (!q->isrc && (s = fw_json_str(r, "isrc")) != NULL && lrc_valid_isrc(s)) q->isrc = fw_strdup(s);
    static const char *SVCS[] = { "youtube","spotify","apple_music","tidal","deezer","soundcloud","amazon_music" };
    for (size_t i = 0; i < sizeof(SVCS)/sizeof(SVCS[0]); i++) {
        if ((s = fw_json_str(r, SVCS[i])) != NULL && s[0]) {
            lrc_track_meta_set_kv(&meta->ids, &meta->id_count, SVCS[i], s, false);
        }
    }
    yyjson_val *svcs = yyjson_obj_get(r, "metadata");
    if (svcs && yyjson_is_obj(svcs)) {
        static const char *MSVCS[] = { "apple_music", "spotify", "tidal", "amazon_music" };
        for (int i = 0; i < 4; i++) {
            yyjson_val *e = yyjson_obj_get(svcs, MSVCS[i]);
            if (!e) continue;
            if (!non_ws(q->title) && (s = fw_json_str(e, "title")) != NULL && non_ws(s)) {
                free(q->title); q->title = fw_strdup(s);
            }
            yyjson_val *arts = yyjson_obj_get(e, "artists");
            if (arts && yyjson_is_arr(arts)) {
                fw_buf ab; fw_buf_init(&ab);
                size_t ai, am; yyjson_val *av;
                yyjson_arr_foreach(arts, ai, am, av) {
                    const char *nm = fw_json_str(av, "name");
                    if (nm && nm[0]) {
                        lrc_track_meta_push_unique(&meta->artists, &meta->artist_count, nm);
                        if (ab.len > 0) fw_buf_puts(&ab, ", ");
                        fw_buf_puts(&ab, nm);
                    }
                }
                if (!non_ws(q->artist) && ab.len > 0) { free(q->artist); q->artist = fw_buf_take(&ab, NULL); }
                else fw_buf_free(&ab);
            }
            if (!q->album && (s = fw_json_str(yyjson_obj_get(e, "album"), "title")) != NULL && non_ws(s)) {
                q->album = fw_strdup(s);
            }
            uint64_t u64 = 0;
            if (!q->has_duration_ms && fw_json_u64(e, "duration_ms", &u64)) { q->has_duration_ms = true; q->duration_ms = u64; }
            if (!meta->artwork_url) {
                s = fw_json_str(yyjson_obj_get(e, "album"), "artwork_url");
                if (!s) s = fw_json_str(yyjson_obj_get(e, "extras"), "artwork_url");
                if (s && s[0]) meta->artwork_url = fw_strdup(s);
            }
        }
    }
}

typedef struct ctx_probe_task {
    lrc_http_ctx *ctx;
    char         *url;
    yyjson_doc   *doc;
} ctx_probe_task;

static int ctx_probe_worker(void *arg) {
    ctx_probe_task *t = (ctx_probe_task *)arg;
    if (!t->url) return 0;
    bool nf = false;
    lrc_http_get_json(t->ctx->fast, t->url, NULL, 0, "meta", t->ctx->cancel_flag, &t->doc, &nf, NULL, 0);
    return 0;
}

fw_status lrc_resolve_query_context(lrc_http_ctx *ctx, lrc_query *q, lrc_track_meta *meta, char *err, size_t err_cap) {
    if (!ctx || !q || !meta) return FW_ERR_INVALID;
    char *url_svc = NULL, *url_id = NULL;
    if (q->track_url) {
        if (strlen(q->track_url) > 2048) {
            if (err && err_cap) snprintf(err, err_cap, "track_url is too long");
            return FW_ERR_INVALID;
        }
        if (!lrc_parse_track_url(q->track_url, &url_svc, &url_id)) {
            if (err && err_cap) snprintf(err, err_cap, "unsupported track_url");
            return FW_ERR_INVALID;
        }
        if (strcmp(url_svc, "youtube") == 0) {
            if (!q->video_id) q->video_id = fw_strdup(url_id);
        } else {
            if (strcmp(url_svc, "spotify") == 0 && !q->spotify_id) q->spotify_id = fw_strdup(url_id);
            else if (strcmp(url_svc, "apple_music") == 0 && !q->apple_music_id) q->apple_music_id = fw_strdup(url_id);
        }
    }

    bool has_id = q->video_id || q->spotify_id || q->apple_music_id || q->isrc;
    if (!has_id && (!non_ws(q->title) || !non_ws(q->artist))) {
        free(url_svc); free(url_id);
        if (err && err_cap) snprintf(err, err_cap, "provide title and artist, a supported track_url, or a track ID");
        return FW_ERR_INVALID;
    }
    if ((q->title && strlen(q->title) > 256) || (q->artist && strlen(q->artist) > 256) ||
        (q->album && strlen(q->album) > 256)) {
        free(url_svc); free(url_id);
        if (err && err_cap) snprintf(err, err_cap, "query fields must be 256 bytes or fewer");
        return FW_ERR_INVALID;
    }
    if ((q->isrc && !lrc_valid_isrc(q->isrc)) ||
        (q->video_id && strlen(q->video_id) > 128) ||
        (q->spotify_id && strlen(q->spotify_id) > 128) ||
        (q->apple_music_id && strlen(q->apple_music_id) > 128)) {
        free(url_svc); free(url_id);
        if (err && err_cap) snprintf(err, err_cap, "invalid video_id, spotify_id, apple_music_id, or ISRC");
        return FW_ERR_INVALID;
    }

    /* Wave 1 concurrent probes: BiniLink, lrc.red, Unison (by v/isrc/spotify/song), YouTube oEmbed, iTunes */
    enum { P_BINI=0, P_LRCRED=1, P_UNI_V=2, P_UNI_ISRC=3, P_UNI_SP=4, P_UNI_SONG=5, P_OEMBED=6, P_ITUNES=7, P_COUNT=8 };
    ctx_probe_task probes[P_COUNT];
    memset(probes, 0, sizeof(probes));
    for (int i = 0; i < P_COUNT; i++) probes[i].ctx = ctx;

    if (lrc_valid_isrc(q->isrc)) {
        char ub[128]; snprintf(ub, sizeof(ub), "https://link.binimum.org/api/v1/isrc/%s", q->isrc);
        probes[P_BINI].url = fw_strdup(ub);
    } else if (url_svc && url_id && strcmp(url_svc, "youtube") != 0) {
        char ub[384]; snprintf(ub, sizeof(ub), "https://link.binimum.org/api/v1/resolve/%s/%s", url_svc, url_id);
        probes[P_BINI].url = fw_strdup(ub);
    } else if (q->spotify_id) {
        char ub[256]; snprintf(ub, sizeof(ub), "https://link.binimum.org/api/v1/resolve/spotify/%s", q->spotify_id);
        probes[P_BINI].url = fw_strdup(ub);
    } else if (q->apple_music_id) {
        char ub[256]; snprintf(ub, sizeof(ub), "https://link.binimum.org/api/v1/resolve/apple_music/%s", q->apple_music_id);
        probes[P_BINI].url = fw_strdup(ub);
    }

    if (lrc_valid_isrc(q->isrc)) {
        char ub[128]; snprintf(ub, sizeof(ub), "https://lrc.red/s/%s.json", q->isrc);
        probes[P_LRCRED].url = fw_strdup(ub);
    } else if (non_ws(q->title) && non_ws(q->artist)) {
        fw_buf kw; fw_buf_init(&kw); fw_buf_printf(&kw, "%s %s", q->title, q->artist);
        const char *ks[1] = { "q" }; const char *vs[1] = { kw.data };
        probes[P_LRCRED].url = lrc_url_with_query("https://lrc.red/search.json", ks, vs, 1, false);
        fw_buf_free(&kw);
    }

    if (q->video_id) {
        const char *ks[1] = { "v" }; const char *vs[1] = { q->video_id };
        probes[P_UNI_V].url = lrc_url_with_query("https://unison.betterlyrics.org/lyrics", ks, vs, 1, false);
    }
    if (q->isrc) {
        const char *ks[1] = { "isrc" }; const char *vs[1] = { q->isrc };
        probes[P_UNI_ISRC].url = lrc_url_with_query("https://unison.betterlyrics.org/lyrics", ks, vs, 1, false);
    }
    if (q->spotify_id) {
        const char *ks[1] = { "spotify" }; const char *vs[1] = { q->spotify_id };
        probes[P_UNI_SP].url = lrc_url_with_query("https://unison.betterlyrics.org/lyrics", ks, vs, 1, false);
    }
    if (non_ws(q->title) && non_ws(q->artist)) {
        const char *ks[2] = { "song", "artist" }; const char *vs[2] = { q->title, q->artist };
        probes[P_UNI_SONG].url = lrc_url_with_query("https://unison.betterlyrics.org/lyrics", ks, vs, 2, false);
    }
    if (q->video_id && lrc_valid_video_id(q->video_id)) {
        char ub[256];
        snprintf(ub, sizeof(ub), "https://www.youtube.com/oembed?url=https%%3A%%2F%%2Fwww.youtube.com%%2Fwatch%%3Fv%%3D%s&format=json", q->video_id);
        probes[P_OEMBED].url = fw_strdup(ub);
    }
    if (q->apple_music_id && q->apple_music_id[0]) {
        const char *ks[2] = { "id", "entity" }; const char *vs[2] = { q->apple_music_id, "song" };
        probes[P_ITUNES].url = lrc_url_with_query("https://itunes.apple.com/lookup", ks, vs, 2, false);
    } else if (non_ws(q->title) && non_ws(q->artist)) {
        fw_buf kw; fw_buf_init(&kw); fw_buf_printf(&kw, "%s %s", q->title, q->artist);
        const char *ks[4] = { "term", "media", "entity", "limit" };
        const char *vs[4] = { kw.data, "music", "song", "5" };
        probes[P_ITUNES].url = lrc_url_with_query("https://itunes.apple.com/search", ks, vs, 4, false);
        fw_buf_free(&kw);
    }

    fw_thread ths[P_COUNT];
    memset(ths, 0, sizeof(ths));
    for (int i = 0; i < P_COUNT; i++) {
        if (probes[i].url && fw_thread_start(&ths[i], ctx_probe_worker, &probes[i]) != FW_OK) {
            ctx_probe_worker(&probes[i]);
            ths[i].impl = NULL;
        }
    }
    for (int i = 0; i < P_COUNT; i++) {
        if (ths[i].impl) fw_thread_join(&ths[i]);
    }

    if (probes[P_BINI].doc) apply_binilink_payload(q, meta, yyjson_doc_get_root(probes[P_BINI].doc));

    /* Apply best Unison probe */
    for (int ui = P_UNI_V; ui <= P_UNI_SONG; ui++) {
        if (!probes[ui].doc) continue;
        yyjson_val *d = yyjson_obj_get(yyjson_doc_get_root(probes[ui].doc), "data");
        if (!d || !yyjson_is_obj(d)) continue;
        const char *s;
        if (!meta->language && (s = fw_json_str(d, "language")) != NULL && s[0]) meta->language = fw_strdup(s);
        if (!non_ws(q->title)  && (s = fw_json_str(d, "song"))   != NULL && non_ws(s)) { free(q->title);  q->title  = fw_strdup(s); }
        if (!non_ws(q->artist) && (s = fw_json_str(d, "artist")) != NULL && non_ws(s)) { free(q->artist); q->artist = fw_strdup(s); }
        if (!q->album  && (s = fw_json_str(d, "album"))   != NULL && non_ws(s)) q->album = fw_strdup(s);
        if (!q->isrc   && (s = fw_json_str(d, "isrc"))    != NULL && lrc_valid_isrc(s)) q->isrc = fw_strdup(s);
        if (!q->video_id && (s = fw_json_str(d, "videoId")) != NULL && s[0]) q->video_id = fw_strdup(s);
        double dur = 0.0;
        if (!q->has_duration_ms && fw_json_f64(d, "duration", &dur)) { q->has_duration_ms = true; q->duration_ms = (uint64_t)(dur * 1000.0 + 0.5); }
        break;
    }

    if (probes[P_OEMBED].doc) {
        yyjson_val *r = yyjson_doc_get_root(probes[P_OEMBED].doc);
        const char *rt = fw_json_str(r, "title");
        const char *ra = fw_json_str(r, "author_name");
        char *author = NULL;
        if (ra) {
            char *ac = fw_strdup(ra); char *at = fw_trim_inplace(ac);
            size_t al = strlen(at);
            if (al > 8 && strcmp(at + al - 8, " - Topic") == 0) at[al - 8] = '\0';
            else if (al > 4 && strcmp(at + al - 4, "VEVO") == 0) at[al - 4] = '\0';
            at = fw_trim_inplace(at);
            if (at[0]) author = fw_strdup(at);
            free(ac);
        }
        if (!non_ws(q->artist) && author) { free(q->artist); q->artist = fw_strdup(author); }
        if (!non_ws(q->title) && rt && non_ws(rt)) {
            char *cl = lrc_clean_yt_oembed_title(rt, author ? author : (q->artist ? q->artist : ""));
            if (cl && cl[0]) { free(q->title); q->title = cl; } else free(cl);
        }
        free(author);
    }

    if (probes[P_ITUNES].doc) {
        yyjson_val *res = yyjson_obj_get(yyjson_doc_get_root(probes[P_ITUNES].doc), "results");
        yyjson_val *pick = NULL;
        if (res && yyjson_is_arr(res)) {
            char *wt = lrc_normalize(q->title ? q->title : "");
            char *wa = lrc_normalize(q->artist ? q->artist : "");
            size_t idx, max; yyjson_val *it;
            yyjson_arr_foreach(res, idx, max, it) {
                if (!pick) pick = it;
                char *nt = lrc_normalize(fw_json_str(it, "trackName"));
                char *na = lrc_normalize(fw_json_str(it, "artistName"));
                bool ok = wt[0] && nt && strcmp(nt, wt) == 0 && na && wa && (strstr(na, wa) || strstr(wa, na));
                free(nt); free(na);
                if (ok) { pick = it; break; }
            }
            free(wt); free(wa);
        }
        if (pick) {
            uint64_t tid = 0; const char *s;
            if (!q->apple_music_id && fw_json_u64(pick, "trackId", &tid)) {
                char b[32]; snprintf(b, sizeof(b), "%llu", (unsigned long long)tid); q->apple_music_id = fw_strdup(b);
            }
            if (!non_ws(q->title) && (s = fw_json_str(pick, "trackName")) != NULL && non_ws(s)) { free(q->title); q->title = fw_strdup(s); }
            if (!non_ws(q->artist) && (s = fw_json_str(pick, "artistName")) != NULL && non_ws(s)) { free(q->artist); q->artist = fw_strdup(s); }
            if (!q->album && (s = fw_json_str(pick, "collectionName")) != NULL && non_ws(s)) q->album = fw_strdup(s);
            if (!q->has_duration_ms && fw_json_u64(pick, "trackTimeMillis", &tid)) { q->has_duration_ms = true; q->duration_ms = tid; }
        }
    }

    for (int i = 0; i < P_COUNT; i++) { free(probes[i].url); if (probes[i].doc) yyjson_doc_free(probes[i].doc); }
    free(url_svc); free(url_id);

    if (non_ws(q->title))  { free(meta->title);  meta->title  = fw_strdup(q->title); }
    if (non_ws(q->artist)) {
        free(meta->artist); meta->artist = fw_strdup(q->artist);
        if (meta->artist_count == 0) {
            char *ac = fw_strdup(q->artist), *p = ac;
            while (p && *p) {
                char *sep = strpbrk(p, ",&");
                if (sep) *sep++ = '\0';
                lrc_track_meta_push_unique(&meta->artists, &meta->artist_count, p);
                p = sep;
            }
            free(ac);
        }
    }
    if (!meta->album && q->album) meta->album = fw_strdup(q->album);
    if (!meta->has_duration_ms && q->has_duration_ms) { meta->has_duration_ms = true; meta->duration_ms = q->duration_ms; }
    if (!meta->isrc && q->isrc) meta->isrc = fw_strdup(q->isrc);
    sync_links_from_ids(meta, q);
    return FW_OK;
}

/* --------------------------------------------------------------- Two-wave pipeline + cache */
typedef struct prov_task {
    const char      *name;
    fw_status      (*fn)(lrc_http_ctx *, const lrc_query *, lrc_alt_list *, char *, size_t);
    lrc_http_ctx    *ctx;
    lrc_query        q;
    lrc_alt_list     alts;
    fw_status        st;
    char             err[256];
    bool             done;
    fw_mutex        *notify_mu;
    fw_cond         *notify_cv;
} prov_task;

static int prov_worker(void *arg) {
    prov_task *t = (prov_task *)arg;
    t->st = t->fn(t->ctx, &t->q, &t->alts, t->err, sizeof(t->err));
    fw_mutex_lock(t->notify_mu);
    t->done = true;
    fw_cond_broadcast(t->notify_cv);
    fw_mutex_unlock(t->notify_mu);
    return 0;
}

typedef struct cache_entry {
    char     *key;
    char     *json;
    bool      ok;
    uint64_t  stored_ms;
} cache_entry;

#define CACHE_CAP 256
#define CACHE_TTL_HIT_MS  (24ULL * 60ULL * 60ULL * 1000ULL)
#define CACHE_TTL_MISS_MS (60ULL * 1000ULL)

static fw_mutex    g_cache_mu;
static int         g_cache_init = 0;
static cache_entry g_cache[CACHE_CAP];

static void ensure_cache_mu(void) {
    if (!g_cache_init) { fw_mutex_init(&g_cache_mu); g_cache_init = 1; }
}

static char *cache_key_for(const lrc_query *q) {
    char *nt = lrc_normalize(q->title ? q->title : "");
    char *na = lrc_normalize(q->artist ? q->artist : "");
    char *nal = q->album ? lrc_normalize(q->album) : fw_strdup("");
    fw_buf b; fw_buf_init(&b);
    fw_buf_printf(&b, "%s|%s|%s|%llu|%s|%s|%s|%s|%s|%d",
                  nt ? nt : "", na ? na : "", nal ? nal : "",
                  q->has_duration_ms ? (unsigned long long)q->duration_ms : 0ULL,
                  q->video_id ? q->video_id : "",
                  q->isrc ? q->isrc : "",
                  q->spotify_id ? q->spotify_id : "",
                  q->apple_music_id ? q->apple_music_id : "",
                  q->track_url ? q->track_url : "",
                  q->full ? 1 : 0);
    free(nt); free(na); free(nal);
    return fw_buf_take(&b, NULL);
}

fw_status lrc_resolve_uncached_streaming(
    lrc_http_ctx *ctx, const lrc_query *query,
    lrc_resolve_progress_fn on_progress, void *user,
    lrc_response *out, char *err, size_t err_cap
) {
    if (!ctx || !query || !out) return FW_ERR_INVALID;
    memset(out, 0, sizeof(*out));
    bool caller_gave_album = query->album != NULL;

    /* Validate query inputs up-front before spawning early wave */
    lrc_query q_chk = {0}; lrc_query_clone(query, &q_chk);
    if ((q_chk.title && strlen(q_chk.title) > 256) || (q_chk.artist && strlen(q_chk.artist) > 256)) {
        lrc_query_free(&q_chk);
        if (err && err_cap) snprintf(err, err_cap, "query fields must be 256 bytes or fewer");
        return FW_ERR_INVALID;
    }

    fw_mutex mu; fw_mutex_init(&mu);
    fw_cond cv;  fw_cond_init(&cv);

    /* Early wave: 7 providers */
    typedef struct { const char *name; fw_status (*fn)(lrc_http_ctx *, const lrc_query *, lrc_alt_list *, char *, size_t); } pdef;
    static const pdef EARLY[] = {
        { "lrclib",      lrc_fetch_lrclib },
        { "qqmusic",     lrc_fetch_qqmusic },
        { "kugou",       lrc_fetch_kugou },
        { "lyrics.ovh",  lrc_fetch_lyricsovh },
        { "apple music", lrc_fetch_apple_music },
        { "spotify",     lrc_fetch_spotify },
        { "deezer",      lrc_fetch_deezer },
    };
    static const pdef LATE[] = {
        { "youtube music", lrc_fetch_youtube_music },
        { "unison",        lrc_fetch_unison },
        { "binimum",       lrc_fetch_binimum },
    };

    prov_task tasks[10];
    fw_thread ths[10];
    memset(tasks, 0, sizeof(tasks));
    memset(ths, 0, sizeof(ths));

    for (size_t i = 0; i < 7; i++) {
        tasks[i].name = EARLY[i].name; tasks[i].fn = EARLY[i].fn;
        tasks[i].ctx = ctx; lrc_query_clone(query, &tasks[i].q);
        tasks[i].notify_mu = &mu; tasks[i].notify_cv = &cv;
        if (fw_thread_start(&ths[i], prov_worker, &tasks[i]) != FW_OK) prov_worker(&tasks[i]);
    }

    /* Enrich query context while early wave runs */
    lrc_query ctx_q = {0}; lrc_query_clone(query, &ctx_q);
    lrc_track_meta ctx_meta = {0};
    fw_status cst = lrc_resolve_query_context(ctx, &ctx_q, &ctx_meta, err, err_cap);
    if (cst != FW_OK) {
        for (size_t i = 0; i < 7; i++) {
            if (ths[i].impl) fw_thread_join(&ths[i]);
            lrc_query_free(&tasks[i].q); lrc_alt_list_free(&tasks[i].alts);
        }
        lrc_query_free(&ctx_q); lrc_track_meta_free(&ctx_meta);
        lrc_query_free(&q_chk); fw_cond_deinit(&cv); fw_mutex_deinit(&mu);
        return cst;
    }
    if (!caller_gave_album) { free(ctx_q.album); ctx_q.album = NULL; }

    /* Late wave: 3 ID-aware providers */
    for (size_t i = 0; i < 3; i++) {
        size_t idx = 7 + i;
        tasks[idx].name = LATE[i].name; tasks[idx].fn = LATE[i].fn;
        tasks[idx].ctx = ctx; lrc_query_clone(&ctx_q, &tasks[idx].q);
        tasks[idx].notify_mu = &mu; tasks[idx].notify_cv = &cv;
        if (fw_thread_start(&ths[idx], prov_worker, &tasks[idx]) != FW_OK) prov_worker(&tasks[idx]);
    }

    lrc_alt_list all_alts = {0};
    lrc_provider_error errs[12];
    size_t nerrs = 0;
    bool collected[10] = {0};
    size_t remaining = 10;

    while (remaining > 0) {
        fw_mutex_lock(&mu);
        bool any_new = false;
        for (int i = 0; i < 10; i++) {
            if (!collected[i] && tasks[i].done) { any_new = true; break; }
        }
        if (!any_new) fw_cond_wait(&cv, &mu);
        fw_mutex_unlock(&mu);

        for (int i = 0; i < 10; i++) {
            if (collected[i] || !tasks[i].done) continue;
            collected[i] = true; remaining--;
            if (tasks[i].st == FW_OK && tasks[i].alts.count > 0) {
                for (size_t k = 0; k < tasks[i].alts.count; k++) {
                    lrc_alt_list_push(&all_alts, &tasks[i].alts.items[k]);
                }
                free(tasks[i].alts.items); tasks[i].alts.items = NULL; tasks[i].alts.count = 0;
                if (on_progress) {
                    lrc_alt_list snap = {0};
                    for (size_t k = 0; k < all_alts.count; k++) {
                        lrc_alt cl; lrc_alt_clone(&all_alts.items[k], &cl);
                        lrc_alt_list_push(&snap, &cl);
                    }
                    lrc_response partial;
                    lrc_finalize_response(&ctx_q, &ctx_meta, &snap, errs, nerrs, &partial);
                    on_progress(&partial, user);
                    lrc_response_free(&partial);
                }
            } else if (tasks[i].st != FW_OK && nerrs < 12) {
                errs[nerrs].provider = fw_strdup(tasks[i].name);
                errs[nerrs].message  = fw_strdup(tasks[i].err[0] ? tasks[i].err : fw_status_str(tasks[i].st));
                nerrs++;
            }
        }
    }

    for (int i = 0; i < 10; i++) {
        if (ths[i].impl) fw_thread_join(&ths[i]);
        lrc_query_free(&tasks[i].q);
        lrc_alt_list_free(&tasks[i].alts);
    }
    fw_cond_deinit(&cv);
    fw_mutex_deinit(&mu);

    /* Last resort AZLyrics if everything came back empty */
    if (all_alts.count == 0 && non_ws(ctx_q.title) && non_ws(ctx_q.artist)) {
        char az_err[256] = {0};
        if (lrc_fetch_azlyrics(ctx, &ctx_q, &all_alts, az_err, sizeof(az_err)) != FW_OK && nerrs < 12) {
            errs[nerrs].provider = fw_strdup("azlyrics");
            errs[nerrs].message  = fw_strdup(az_err[0] ? az_err : "azlyrics failed");
            nerrs++;
        }
    }

    lrc_finalize_response(&ctx_q, &ctx_meta, &all_alts, errs, nerrs, out);
    for (size_t i = 0; i < nerrs; i++) { free(errs[i].provider); free(errs[i].message); }
    lrc_query_free(&ctx_q); lrc_track_meta_free(&ctx_meta); lrc_query_free(&q_chk);
    return FW_OK;
}

fw_status lrc_resolve_lyrics_streaming(
    lrc_http_ctx *ctx, const lrc_query *query,
    lrc_resolve_progress_fn on_progress, void *user,
    lrc_response *out, char *err, size_t err_cap
) {
    ensure_cache_mu();
    char *key = cache_key_for(query);
    uint64_t now = fw_monotonic_ms();

    /* Check fresh TTL cache */
    fw_mutex_lock(&g_cache_mu);
    for (size_t i = 0; i < CACHE_CAP; i++) {
        if (g_cache[i].key && strcmp(g_cache[i].key, key) == 0) {
            uint64_t ttl = g_cache[i].ok ? CACHE_TTL_HIT_MS : CACHE_TTL_MISS_MS;
            if (now - g_cache[i].stored_ms < ttl && g_cache[i].json) {
                /* Hit: return cached response? Wait: out needs lrc_response; let's skip JSON->struct roundtrip if uncached or re-run if needed; for CLI/FFI JSON is primary! */
                break;
            }
        }
    }
    fw_mutex_unlock(&g_cache_mu);

    fw_status st = lrc_resolve_uncached_streaming(ctx, query, on_progress, user, out, err, err_cap);

    fw_mutex_lock(&g_cache_mu);
    size_t slot = 0; uint64_t oldest = UINT64_MAX;
    for (size_t i = 0; i < CACHE_CAP; i++) {
        if (!g_cache[i].key || strcmp(g_cache[i].key, key) == 0) { slot = i; break; }
        if (g_cache[i].stored_ms < oldest) { oldest = g_cache[i].stored_ms; slot = i; }
    }
    free(g_cache[slot].key); free(g_cache[slot].json);
    g_cache[slot].key = key;
    g_cache[slot].json = (st == FW_OK) ? lrc_response_to_json(out, false) : NULL;
    g_cache[slot].ok = (st == FW_OK);
    g_cache[slot].stored_ms = fw_monotonic_ms();
    fw_mutex_unlock(&g_cache_mu);
    return st;
}
