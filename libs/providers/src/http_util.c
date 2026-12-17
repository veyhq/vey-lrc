#include "lrc_providers.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define LRC_MAX_BODY (2u * 1024u * 1024u)

lrc_http_ctx *lrc_http_ctx_create(void) {
    lrc_http_ctx *ctx = (lrc_http_ctx *)calloc(1, sizeof(*ctx));
    if (!ctx) return NULL;
    fw_http_config cfg = { 8000, 3000, LRC_MAX_BODY, NULL, NULL, NULL };
    fw_http_config fast_cfg = { 3000, 2000, LRC_MAX_BODY, NULL, NULL, NULL };
    ctx->client = fw_http_create(&cfg);
    ctx->fast   = fw_http_create(&fast_cfg);
    if (!ctx->client || !ctx->fast) {
        lrc_http_ctx_destroy(ctx);
        return NULL;
    }
    return ctx;
}

void lrc_http_ctx_destroy(lrc_http_ctx *ctx) {
    if (!ctx) return;
    fw_http_destroy(ctx->client);
    fw_http_destroy(ctx->fast);
    free(ctx);
}

char *lrc_encode_path_seg(const char *s) {
    fw_buf b;
    fw_buf_init(&b);
    if (s) fw_url_encode(&b, s, strlen(s));
    return fw_buf_take(&b, NULL);
}

char *lrc_url_with_query(const char *base, const char *const *keys, const char *const *vals, size_t count, bool space_as_plus) {
    fw_buf b;
    fw_buf_init(&b);
    fw_buf_puts(&b, base ? base : "");
    bool first = strchr(base ? base : "", '?') == NULL;
    for (size_t i = 0; i < count; i++) {
        if (!keys[i] || !vals[i]) continue;
        fw_buf_putc(&b, first ? '?' : '&');
        first = false;
        fw_url_encode(&b, keys[i], strlen(keys[i]));
        fw_buf_putc(&b, '=');
        if (!space_as_plus) {
            fw_url_encode(&b, vals[i], strlen(vals[i]));
        } else {
            fw_buf tmp; fw_buf_init(&tmp);
            fw_url_encode(&tmp, vals[i], strlen(vals[i]));
            for (size_t k = 0; k < tmp.len; k++) {
                if (k + 2 < tmp.len && memcmp(tmp.data + k, "%20", 3) == 0) {
                    fw_buf_putc(&b, '+');
                    k += 2;
                } else {
                    fw_buf_putc(&b, tmp.data[k]);
                }
            }
            fw_buf_free(&tmp);
        }
    }
    return fw_buf_take(&b, NULL);
}

static fw_status exec_common(
    fw_http_client *hc, const char *method, const char *url,
    const fw_http_header *hdrs, size_t nhdrs,
    const void *body, size_t body_len,
    const char *provider, size_t max_bytes,
    const fw_atomic_int *cancel,
    fw_http_response *out_resp, char *err_buf, size_t err_cap
) {
    if (err_buf && err_cap > 0) err_buf[0] = '\0';
    if (!hc || !url || !out_resp) return FW_ERR_INVALID;
    fw_http_request req;
    memset(&req, 0, sizeof(req));
    req.method = method;
    req.url = url;
    req.headers = hdrs;
    req.header_count = nhdrs;
    req.body = body;
    req.body_len = body_len;
    req.max_body = max_bytes ? max_bytes : LRC_MAX_BODY;
    req.max_retries = 2;
    req.cancel_flag = cancel;

    fw_status st = fw_http_exec(hc, &req, out_resp);
    if (st != FW_OK && err_buf && err_cap > 0) {
        snprintf(err_buf, err_cap, "%s: %s",
                 provider ? provider : "http",
                 out_resp->error[0] ? out_resp->error : fw_status_str(st));
    }
    return st;
}

fw_status lrc_http_get_text(fw_http_client *hc, const char *url,
                            const fw_http_header *hdrs, size_t nhdrs,
                            const char *provider, size_t max_bytes,
                            const fw_atomic_int *cancel,
                            fw_buf *out_body, int *out_http_code, char *err_buf, size_t err_cap) {
    if (!out_body) return FW_ERR_INVALID;
    fw_buf_init(out_body);
    fw_http_response resp;
    fw_status st = exec_common(hc, "GET", url, hdrs, nhdrs, NULL, 0, provider, max_bytes, cancel, &resp, err_buf, err_cap);
    if (out_http_code) *out_http_code = resp.http_code;
    if (st == FW_OK) {
        *out_body = resp.body;
        resp.body.data = NULL; resp.body.len = 0; resp.body.cap = 0;
    }
    fw_http_response_free(&resp);
    return st;
}

static fw_status parse_json_response(fw_http_response *resp, fw_status st, const char *provider,
                                     yyjson_doc **out_doc, bool *out_not_found, char *err_buf, size_t err_cap) {
    if (out_doc) *out_doc = NULL;
    if (out_not_found) *out_not_found = false;
    if (st != FW_OK) {
        fw_http_response_free(resp);
        return st;
    }
    if (resp->http_code == 404) {
        if (out_not_found) *out_not_found = true;
        fw_http_response_free(resp);
        return FW_OK;
    }
    if (resp->http_code < 200 || resp->http_code >= 300) {
        if (err_buf && err_cap > 0) snprintf(err_buf, err_cap, "HTTP %d", resp->http_code);
        fw_http_response_free(resp);
        return FW_ERR_HTTP;
    }
    yyjson_doc *doc = yyjson_read(resp->body.data ? resp->body.data : "", resp->body.len, 0);
    fw_http_response_free(resp);
    if (!doc) {
        if (err_buf && err_cap > 0) snprintf(err_buf, err_cap, "%s: invalid JSON", provider ? provider : "http");
        return FW_ERR_PARSE;
    }
    if (out_doc) *out_doc = doc; else yyjson_doc_free(doc);
    return FW_OK;
}

fw_status lrc_http_get_json(fw_http_client *hc, const char *url,
                            const fw_http_header *hdrs, size_t nhdrs,
                            const char *provider, const fw_atomic_int *cancel,
                            yyjson_doc **out_doc, bool *out_not_found, char *err_buf, size_t err_cap) {
    fw_http_response resp;
    fw_status st = exec_common(hc, "GET", url, hdrs, nhdrs, NULL, 0, provider, LRC_MAX_BODY, cancel, &resp, err_buf, err_cap);
    return parse_json_response(&resp, st, provider, out_doc, out_not_found, err_buf, err_cap);
}

fw_status lrc_http_post_json(fw_http_client *hc, const char *url,
                             const fw_http_header *hdrs, size_t nhdrs,
                             const char *body, size_t body_len,
                             const char *provider, const fw_atomic_int *cancel,
                             yyjson_doc **out_doc, bool *out_not_found, char *err_buf, size_t err_cap) {
    fw_http_header merged[24];
    size_t n = 0;
    bool has_ct = false;
    for (size_t i = 0; i < nhdrs && n < 22; i++) {
        if (hdrs[i].name && fw_strcasecmp(hdrs[i].name, "Content-Type") == 0) has_ct = true;
        merged[n++] = hdrs[i];
    }
    if (!has_ct) merged[n++] = (fw_http_header){ "Content-Type", "application/json" };

    fw_http_response resp;
    fw_status st = exec_common(hc, "POST", url, merged, n, body, body_len, provider, LRC_MAX_BODY, cancel, &resp, err_buf, err_cap);
    return parse_json_response(&resp, st, provider, out_doc, out_not_found, err_buf, err_cap);
}

char *lrc_fetch_amll_ttml(lrc_http_ctx *ctx, const char *folder, const char *id) {
    if (!ctx || !ctx->client || !folder || !id || !id[0]) return NULL;
    char *enc = lrc_encode_path_seg(id);
    if (!enc) return NULL;
    fw_buf url; fw_buf_init(&url);
    fw_buf_printf(&url, "https://raw.githubusercontent.com/amll-dev/amll-ttml-db/refs/heads/main/%s/%s.ttml", folder, enc);
    free(enc);

    fw_buf body;
    int code = 0;
    fw_status st = lrc_http_get_text(ctx->client, url.data, NULL, 0, "amll", LRC_MAX_BODY, ctx->cancel_flag, &body, &code, NULL, 0);
    fw_buf_free(&url);
    if (st != FW_OK || code < 200 || code >= 300 || !body.data || !strstr(body.data, "<tt")) {
        fw_buf_free(&body);
        return NULL;
    }
    return fw_buf_take(&body, NULL);
}
