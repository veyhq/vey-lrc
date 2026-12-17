#include "lrc_ttml.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHK(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond); \
        return 1; \
    } \
} while (0)

int main(void) {
    uint64_t ms = 0;
    CHK(lrc_ttml_parse_clock("1.5h", 4, &ms) && ms == 5400000);
    CHK(lrc_ttml_parse_clock("61s", 3, &ms) && ms == 61000);
    CHK(lrc_ttml_parse_clock("500ms", 5, &ms) && ms == 500);
    CHK(lrc_ttml_parse_clock("1:02.345", 8, &ms) && ms == 62345);
    CHK(!lrc_ttml_parse_clock("NaNs", 4, &ms));

    const char *sample =
        "<tt xmlns=\"http://www.w3.org/ns/ttml\" xmlns:ttm=\"http://www.w3.org/ns/ttml#metadata\">"
        "<head><metadata>"
        "<ttm:title>T</ttm:title>"
        "<ttm:agent xml:id=\"v1\"><ttm:name>Alice</ttm:name></ttm:agent>"
        "</metadata></head>"
        "<body><div>"
        "<p begin=\"0:01.000\" end=\"0:04.000\" ttm:agent=\"v1\">"
        "<span begin=\"0:01.000\" end=\"0:02.000\">Hi</span> "
        "<span ttm:role=\"x-bg\" begin=\"0:02.100\" end=\"0:03.000\">(oh)</span>"
        "<span ttm:role=\"x-translation\">Привіт</span>"
        "</p></div></body></tt>";

    lrc_ttml_doc_info info;
    CHK(lrc_ttml_parse(sample, strlen(sample), &info) == FW_OK);
    CHK(strcmp(info.sync_type, "richsync") == 0);
    CHK(info.parsed.line_count == 1);
    CHK(strcmp(info.parsed.lines[0].speaker, "Alice") == 0);
    CHK(strcmp(info.parsed.lines[0].text, "Hi (oh)") == 0);
    CHK(strcmp(info.parsed.lines[0].translation, "Привіт") == 0);
    CHK(info.parsed.lines[0].word_count == 2);
    CHK(!info.parsed.lines[0].words[0].is_background);
    CHK(info.parsed.lines[0].words[1].is_background);

    char *xml = NULL;
    CHK(lrc_ttml_to_xml(&info.parsed, info.sync_type, "ttml", &xml, NULL) == FW_OK);
    CHK(strstr(xml, "<ttm:agent xml:id=\"v1\"><ttm:name>Alice</ttm:name></ttm:agent>") != NULL);
    CHK(strstr(xml, "ttm:role=\"x-bg\">(oh)</span>") != NULL);
    free(xml);
    lrc_ttml_doc_info_free(&info);

    /* Apple iTunes repeated keys + songwriters + numeric entities */
    const char *apple =
        "<tt xml:lang=\"ja\"><head><metadata>"
        "<iTunesMetadata><songwriters><songwriter>A, B</songwriter></songwriters></iTunesMetadata>"
        "<translations><translation xml:lang=\"en\"><text for=\"l1\">Hello</text></translation></translations>"
        "<transliterations><transliteration><text for=\"l1\"><span begin=\"1s\" end=\"2s\">konnichiwa</span></text></transliteration></transliterations>"
        "</metadata></head><body><div>"
        "<p begin=\"1s\" end=\"2s\" itunes:key=\"l1\" ttm:agent=\"v1\">It&#39;s caf&#233;</p>"
        "<p begin=\"3s\" end=\"4s\" itunes:key=\"l1\">second</p>"
        "</div></body></tt>";
    CHK(lrc_ttml_parse(apple, strlen(apple), &info) == FW_OK);
    CHK(info.parsed.line_count == 2);
    CHK(strcmp(info.parsed.language, "ja") == 0);
    CHK(info.parsed.songwriter_count == 1 && strcmp(info.parsed.songwriters[0], "A, B") == 0);
    CHK(strcmp(info.parsed.lines[0].translation, "Hello") == 0);
    CHK(strcmp(info.parsed.lines[1].translation, "Hello") == 0);
    CHK(strcmp(info.parsed.lines[0].romanization, "konnichiwa") == 0);
    CHK(strcmp(info.parsed.lines[0].text, "It's café") == 0);
    lrc_ttml_doc_info_free(&info);

    /* Malformed TTML rejected cleanly */
    CHK(lrc_ttml_parse("<tt><body><p begin='1s'>broken", 28, &info) != FW_OK);

    printf("test_lrc_ttml: ALL PASSED\n");
    return 0;
}
