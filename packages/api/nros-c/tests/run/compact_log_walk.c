/* The C call site in the compact log format: what it places and what it sends.
 *
 * A compact C call site formats nothing. It places a `.nros_log` entry (the
 * format and the file, which the host reads from the ELF) and sends a frame:
 * the entry's address as its index, the line and format length, and each
 * argument as a value, found by walking the format's `%` conversions over the
 * va_list. Every part of that compiles whether or not it is right -- a walker
 * that reads one `long` as an `int` still links -- so this is a run.
 *
 * Asserted, against what printf would have consumed:
 *
 *   1. the record is one `\x1bNL1:` line, and its frame's head carries the
 *      call site's line and format length (without the NUL);
 *   2. the frame's index is the address of an entry whose header, format and
 *      file are what the host will read (built -no-pie, so the address fits
 *      the frame's 32 bits and the loaded section can be read back here);
 *   3. every conversion sends one argument of the right tag and value:
 *      lengths (hh, l, ll, z), `*` width and precision, a precision-bounded
 *      `%s` of an unterminated array, NULL `%s`, `%c`, `%p`, `%f`, `%%` and
 *      `%n` (neither sends one);
 *   4. a level filtered out sends nothing.
 *
 * The image's format is stated before <rclc/log.h>, which then takes it
 * instead of the per-build header's: this host build is a text image, and
 * the walker is what is under test.
 */

#define NROS_LOG_COMPACT 1
#include <rclc/log.h>

#include <stdio.h>
#include <string.h>

#include "stub_rmw_backend.h"

/* The registration seam the archive names; nothing here reaches a backend. */
void nros_app_register_backends(void);
void nros_app_register_backends(void) {
    (void)nros_stub_rmw_register();
}

static int g_failures;

#define CHECK(cond, ...)                                                                           \
    do {                                                                                           \
        if (!(cond)) {                                                                             \
            ++g_failures;                                                                          \
            printf("compact_log_walk: FAIL (line %d): ", __LINE__);                                \
            printf(__VA_ARGS__);                                                                   \
            printf("\n");                                                                          \
        }                                                                                          \
    } while (0)

/* ---- the capture sink -------------------------------------------------- */

static char g_message[512];
static size_t g_message_len;
static uint32_t g_line;
static int g_records;

static void capture_sink(void* user_data, rcl_log_severity_t severity, const char* logger_name,
                         size_t logger_name_len, const char* message, size_t message_len,
                         const char* file, size_t file_len, uint32_t line, uint64_t timestamp_ns) {
    (void)user_data;
    (void)severity;
    (void)logger_name;
    (void)logger_name_len;
    (void)file;
    (void)file_len;
    (void)timestamp_ns;
    ++g_records;
    g_message_len = message_len < sizeof(g_message) ? message_len : sizeof(g_message);
    memcpy(g_message, message, g_message_len);
    g_line = line;
}

/* ---- the frame, read back ---------------------------------------------- */

static int b64(char c) {
    if (c >= 'A' && c <= 'Z') {
        return c - 'A';
    }
    if (c >= 'a' && c <= 'z') {
        return c - 'a' + 26;
    }
    if (c >= '0' && c <= '9') {
        return c - '0' + 52;
    }
    if (c == '+') {
        return 62;
    }
    if (c == '/') {
        return 63;
    }
    return -1;
}

/* Decode the record's line into `out`; returns the frame length, or 0. */
static size_t frame_of(const char* msg, size_t len, unsigned char* out, size_t cap) {
    static const char marker[] = "\x1bNL1:";
    if (len < sizeof(marker) - 1 || memcmp(msg, marker, sizeof(marker) - 1) != 0) {
        return 0;
    }
    size_t n = 0;
    uint32_t acc = 0;
    int bits = 0;
    for (size_t i = sizeof(marker) - 1; i < len; ++i) {
        int v = b64(msg[i]);
        if (v < 0) {
            break; /* `=` padding or the end of the line */
        }
        acc = (acc << 6) | (uint32_t)v;
        bits += 6;
        if (bits >= 8) {
            bits -= 8;
            if (n == cap) {
                return 0;
            }
            out[n++] = (unsigned char)(acc >> bits);
        }
    }
    return n;
}

struct reader {
    const unsigned char* p;
    size_t len;
    size_t at;
    int bad;
};

static uint64_t leb(struct reader* r) {
    uint64_t v = 0;
    int shift = 0;
    while (r->at < r->len && shift < 64) {
        unsigned char b = r->p[r->at++];
        v |= (uint64_t)(b & 0x7f) << shift;
        if ((b & 0x80) == 0) {
            return v;
        }
        shift += 7;
    }
    r->bad = 1;
    return 0;
}

static unsigned char byte(struct reader* r) {
    if (r->at >= r->len) {
        r->bad = 1;
        return 0;
    }
    return r->p[r->at++];
}

enum { TAG_U = 1, TAG_I = 2, TAG_F64 = 4, TAG_STR = 7 };

static void expect_u(struct reader* r, uint64_t want, const char* what) {
    unsigned char tag = byte(r);
    uint64_t got = leb(r);
    CHECK(tag == TAG_U && got == want, "%s: tag %u value %llu, want U %llu", what, tag,
          (unsigned long long)got, (unsigned long long)want);
}

static void expect_i(struct reader* r, int64_t want, const char* what) {
    unsigned char tag = byte(r);
    uint64_t z = leb(r);
    int64_t got = (int64_t)(z >> 1) ^ -(int64_t)(z & 1);
    CHECK(tag == TAG_I && got == want, "%s: tag %u value %lld, want I %lld", what, tag,
          (long long)got, (long long)want);
}

static void expect_f64(struct reader* r, double want, const char* what) {
    unsigned char tag = byte(r);
    unsigned char raw[8];
    for (int i = 0; i < 8; ++i) {
        raw[i] = byte(r);
    }
    uint64_t bits = 0;
    for (int i = 7; i >= 0; --i) {
        bits = (bits << 8) | raw[i];
    }
    double got;
    memcpy(&got, &bits, sizeof(got));
    CHECK(tag == TAG_F64 && got == want, "%s: tag %u value %g, want F64 %g", what, tag, got, want);
}

static void expect_str(struct reader* r, const char* want, const char* what) {
    unsigned char tag = byte(r);
    uint64_t n = leb(r);
    int same = tag == TAG_STR && n == strlen(want) && r->at + n <= r->len &&
               memcmp(r->p + r->at, want, (size_t)n) == 0;
    CHECK(same, "%s: tag %u, %llu bytes, want Str \"%s\"", what, tag, (unsigned long long)n, want);
    r->at += (size_t)n;
}

static void read_entry(uint32_t index, uint32_t line, const char* fmt) {
    const unsigned char* e = (const unsigned char*)(uintptr_t)index;
    uint32_t e_line =
        (uint32_t)e[2] | (uint32_t)e[3] << 8 | (uint32_t)e[4] << 16 | (uint32_t)e[5] << 24;
    size_t fmt_len = (size_t)e[6] | (size_t)e[7] << 8;
    size_t file_len = (size_t)e[8] | (size_t)e[9] << 8;
    const char* e_fmt = (const char*)e + 10;
    const char* e_file = e_fmt + fmt_len;
    CHECK(e[0] == 1, "entry kind %u, want 1 (printf)", e[0]);
    CHECK(e_line == line, "entry line %u, want %u", e_line, line);
    CHECK(fmt_len == strlen(fmt) + 1 && memcmp(e_fmt, fmt, fmt_len) == 0,
          "entry format (%zu bytes) is not the call site's, NUL included", fmt_len);
    CHECK(file_len == strlen(__FILE__) + 1 && memcmp(e_file, __FILE__, file_len) == 0,
          "entry file (%zu bytes) is not __FILE__, NUL included", file_len);
}

#define FMT                                                                                        \
    "hh=%hhd h=%hu l=%ld ll=%llu z=%zu w=%*d p=%.*s s=%.3s null=%s c=%c ptr=%p f=%.2f pct=%% n=%n" \
    "end=%x"

int main(void) {
    unsigned char frame[512];
    rclc_logger_t log = rclc_log_get_logger("compact");
    const char unterminated[3] = {'a', 'b', 'c'};
    int written = 0;
    /* volatile: a literal NULL here is a compile-time warning, not a test. */
    const char* volatile no_string = NULL;

    rclc_log_init();
    CHECK(rclc_log_add_sink(capture_sink, NULL), "the capture sink must install");

    /* 1-3: one record, every conversion. */
    uint32_t line = __LINE__ + 1;
    RCLC_LOG_INFO(log, FMT, (signed char)-3, (unsigned short)65535, -5000000000L, 1ULL << 40,
                  (size_t)9, -6, 4, 2, "hello", unterminated, no_string, 'x', (void*)&written, 1.5,
                  &written, 0xbeefu);
    CHECK(g_records == 1, "%d records, want 1", g_records);

    size_t n = frame_of(g_message, g_message_len, frame, sizeof(frame));
    CHECK(n > 0, "the record is not a compact line: \"%.*s\"", (int)g_message_len, g_message);
    struct reader r = {frame, n, 0, 0};
    CHECK(byte(&r) == 1, "frame version");
    r.at += 4; /* the build-id prefix: zeros on a host build */
    uint32_t index = (uint32_t)leb(&r);
    CHECK(leb(&r) == line, "frame line, want %u", line);
    CHECK(leb(&r) == strlen(FMT), "frame format length, want %zu", strlen(FMT));
    unsigned char flags = byte(&r);
    CHECK((flags & 0x02) == 0, "the frame is marked truncated");
    if (flags & 0x01) {
        (void)leb(&r);
    }
    CHECK(g_line == line, "record line %u, want %u", g_line, line);
    read_entry(index, line, FMT);

    expect_i(&r, -3, "%hhd");
    expect_u(&r, 65535, "%hu");
    expect_i(&r, -5000000000L, "%ld (past 32 bits)");
    expect_u(&r, 1ULL << 40, "%llu");
    expect_u(&r, 9, "%zu");
    expect_i(&r, -6, "%*d width");
    expect_i(&r, 4, "%*d value");
    expect_i(&r, 2, "%.*s precision");
    expect_str(&r, "he", "%.*s value");
    expect_str(&r, "abc", "%.3s of an unterminated array");
    expect_str(&r, "(null)", "%s of NULL");
    expect_u(&r, 'x', "%c");
    expect_u(&r, (uint64_t)(uintptr_t)&written, "%p");
    expect_f64(&r, 1.5, "%.2f");
    expect_u(&r, 0xbeef, "%x after %% and %n");
    CHECK(!r.bad && r.at == r.len, "frame: %zu of %zu bytes read%s", r.at, r.len,
          r.bad ? ", ran off the end" : "");
    CHECK(written == 0, "%%n wrote through its argument");

    /* 4: a level the logger filters sends nothing. */
    rclc_logger_set_level(log, RCLC_LOG_SEVERITY_ERROR);
    RCLC_LOG_INFO(log, "filtered %d", 1);
    CHECK(g_records == 1, "a filtered record reached the sink (%d records)", g_records);

    if (g_failures != 0) {
        printf("compact_log_walk: %d failure(s)\n", g_failures);
        return 1;
    }
    printf("compact_log_walk: ok\n");
    return 0;
}
