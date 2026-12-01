/*
 * Phase 88.12 — C shim for `rclc_log_emit_fmt`.
 *
 * Rust's `c_variadic` feature is still unstable on stable, so the
 * printf-style entry point is implemented in C: it `vsnprintf`s into
 * a 256-byte stack buffer and forwards to the Rust-side
 * `rclc_log_emit` (defined in `src/log.rs`).
 *
 * Compiled by nros-c's `build.rs` via cc-rs; linked into the
 * nros-c staticlib alongside the Rust object files.
 */

/* This file defines the entry points the macros call and uses none of the
 * macros, so it needs no per-build config header: it is compiled before that
 * header exists. Stating the format here keeps <rclc/log.h> from asking. */
#define NROS_LOG_COMPACT 0
#include <rclc/log.h>

#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

/* Render `fmt` into `buf`, marking truncation with "..." in place, and
 * return the length to emit (0 = nothing to emit). Shared by both entry
 * points below so they truncate identically. */
static size_t render(char* buf, size_t cap, const char* fmt, va_list args) {
    int written = vsnprintf(buf, cap, fmt, args);
    if (written <= 0) {
        return 0;
    }
    size_t n = (size_t)written;
    if (n >= cap) {
        /* `vsnprintf` returns the would-have-written length on overflow but
         * writes at most `cap - 1` bytes. Append "..." inside the buffer. */
        n = cap - 1;
        if (n >= 3) {
            buf[n - 3] = '.';
            buf[n - 2] = '.';
            buf[n - 1] = '.';
        }
    }
    return n;
}

/* phase-417 W4.d — the located entry point every `RCLC_LOG_*` macro expands
 * to. It was `static inline` in <rclc/log.h> until phase-492 moved it here so
 * that header needs no `<stdio.h>`. */
void rclc_log_emit_fmt_at(rclc_logger_t logger, rcl_log_severity_t severity, const char* file,
                          uint32_t line, const char* fmt, ...) {
    if (logger == NULL || fmt == NULL) {
        return;
    }
    char buf[NROS_LOG_FMT_BUFFER_SIZE];
    va_list args;
    va_start(args, fmt);
    size_t n = render(buf, sizeof(buf), fmt, args);
    va_end(args);
    if (n > 0) {
        rclc_log_emit_at(logger, severity, buf, n, file, line);
    }
}

void rclc_log_emit_fmt(rclc_logger_t logger, rcl_log_severity_t severity, const char* fmt, ...) {
    if (logger == NULL || fmt == NULL) {
        return;
    }
    /* 256 bytes, the builtin of nros-log's `NROS_LOG_BUFFER_BYTES` knob.
     * Overflow truncates + appends "..." in-place. */
    char buf[256];
    va_list args;
    va_start(args, fmt);
    size_t n = render(buf, sizeof(buf), fmt, args);
    va_end(args);
    if (n == 0) {
        return;
    }
    rclc_log_emit(logger, severity, buf, n);
}

/* ---- The compact form (log.format = compact) ----------------------------
 *
 * RFC-0145 D4. `RCLC_LOG_AT_` reaches `rclc_log_emit_compact_at` instead of
 * the text entry points above. Nothing here formats: `walk` reads `fmt`'s `%`
 * conversions only to learn each argument's type, takes it off the va_list
 * and hands it to the Rust frame writer (src/log.rs), which owns the frame,
 * its encoding and the console line. The host formats with the same
 * conversion grammar (nros-log-wire's `format_printf`), so the two must agree
 * on how many arguments each conversion takes: `*` widths and precisions take
 * one each, `%%` and `%n` none. */

void nros_log_compact_emit(rclc_logger_t logger, rcl_log_severity_t severity, const void* entry,
                           uint32_t line, uint32_t fmt_len, const char* file,
                           void (*walk)(void* ctx, void* writer), void* ctx);
void nros_log_compact_push_unsigned(void* writer, uint64_t v);
void nros_log_compact_push_signed(void* writer, int64_t v);
void nros_log_compact_push_double(void* writer, double v);
void nros_log_compact_push_bytes(void* writer, const char* s, size_t len);

struct compact_walk {
    const char* fmt;
    va_list* args;
};

enum compact_length { LEN_NONE, LEN_HH, LEN_H, LEN_L, LEN_LL, LEN_J, LEN_Z, LEN_T, LEN_BIG_L };

static int is_digit(char c) {
    return c >= '0' && c <= '9';
}

/* A `*` or a digit run; returns the `*` value (or -1 when absent/digits). */
static long take_count(const char** p, va_list* ap, void* w) {
    if (**p == '*') {
        ++*p;
        int v = va_arg(*ap, int);
        nros_log_compact_push_signed(w, v);
        return v;
    }
    long n = -1;
    while (is_digit(**p)) {
        n = (n < 0 ? 0 : n * 10) + (**p - '0');
        ++*p;
    }
    return n;
}

static int64_t take_signed(va_list* ap, enum compact_length len) {
    switch (len) {
    case LEN_HH:
        return (signed char)va_arg(*ap, int);
    case LEN_H:
        return (short)va_arg(*ap, int);
    case LEN_L:
        return va_arg(*ap, long);
    case LEN_LL:
        return va_arg(*ap, long long);
    case LEN_J:
        return va_arg(*ap, intmax_t);
    case LEN_Z:
        return (int64_t)(intptr_t)va_arg(*ap, size_t);
    case LEN_T:
        return va_arg(*ap, ptrdiff_t);
    default:
        return va_arg(*ap, int);
    }
}

static uint64_t take_unsigned(va_list* ap, enum compact_length len) {
    switch (len) {
    case LEN_HH:
        return (unsigned char)va_arg(*ap, unsigned int);
    case LEN_H:
        return (unsigned short)va_arg(*ap, unsigned int);
    case LEN_L:
        return va_arg(*ap, unsigned long);
    case LEN_LL:
        return va_arg(*ap, unsigned long long);
    case LEN_J:
        return va_arg(*ap, uintmax_t);
    case LEN_Z:
        return va_arg(*ap, size_t);
    case LEN_T:
        return (uint64_t)va_arg(*ap, ptrdiff_t);
    default:
        return va_arg(*ap, unsigned int);
    }
}

static void walk(void* ctx, void* w) {
    struct compact_walk* c = (struct compact_walk*)ctx;
    va_list* ap = c->args;
    const char* p = c->fmt;
    while (*p != '\0') {
        if (*p++ != '%') {
            continue;
        }
        if (*p == '%') {
            ++p;
            continue;
        }
        while (*p == '-' || *p == '+' || *p == ' ' || *p == '#' || *p == '0') {
            ++p;
        }
        (void)take_count(&p, ap, w);
        long precision = -1;
        if (*p == '.') {
            ++p;
            int star = (*p == '*');
            precision = take_count(&p, ap, w);
            if (precision < 0 && !star) {
                precision = 0; /* "%.s": a bare `.` is precision zero */
            }
            /* A negative `*` precision is no precision, as printf takes it. */
        }
        enum compact_length len = LEN_NONE;
        switch (*p) {
        case 'h':
            len = (p[1] == 'h') ? LEN_HH : LEN_H;
            p += (len == LEN_HH) ? 2 : 1;
            break;
        case 'l':
            len = (p[1] == 'l') ? LEN_LL : LEN_L;
            p += (len == LEN_LL) ? 2 : 1;
            break;
        case 'j':
            len = LEN_J;
            ++p;
            break;
        case 'z':
            len = LEN_Z;
            ++p;
            break;
        case 't':
            len = LEN_T;
            ++p;
            break;
        case 'L':
            len = LEN_BIG_L;
            ++p;
            break;
        default:
            break;
        }
        char conv = *p;
        if (conv == '\0') {
            return;
        }
        ++p;
        switch (conv) {
        case 'd':
        case 'i':
            nros_log_compact_push_signed(w, take_signed(ap, len));
            break;
        case 'u':
        case 'x':
        case 'X':
        case 'o':
            nros_log_compact_push_unsigned(w, take_unsigned(ap, len));
            break;
        case 'c':
            nros_log_compact_push_unsigned(w, (len == LEN_L) ? (uint64_t)va_arg(*ap, unsigned int)
                                                             : (unsigned char)va_arg(*ap, int));
            break;
        case 'p':
            nros_log_compact_push_unsigned(w, (uint64_t)(uintptr_t)va_arg(*ap, void*));
            break;
        case 'f':
        case 'F':
        case 'e':
        case 'E':
        case 'g':
        case 'G':
        case 'a':
        case 'A':
            nros_log_compact_push_double(w, (len == LEN_BIG_L) ? (double)va_arg(*ap, long double)
                                                               : va_arg(*ap, double));
            break;
        case 's': {
            if (len == LEN_L) {
                /* A wide string: not sent; the host prints the marker. */
                (void)va_arg(*ap, void*);
                nros_log_compact_push_bytes(w, "(wide string)", 13);
                break;
            }
            const char* s = va_arg(*ap, const char*);
            size_t n = 0;
            /* A precision bounds the read: the array need not be terminated. */
            if (s != NULL) {
                while ((precision < 0 || n < (size_t)precision) && s[n] != '\0') {
                    ++n;
                }
            }
            nros_log_compact_push_bytes(w, s, n);
            break;
        }
        case 'n':
            (void)va_arg(*ap, void*);
            break;
        default:
            /* A conversion this walker does not know: its argument's type is
             * unknown, so nothing after it can be read. The host prints the
             * rest as missing. */
            return;
        }
    }
}

void rclc_log_emit_compact_at(rclc_logger_t logger, rcl_log_severity_t severity, const void* entry,
                              const char* file, uint32_t line, uint32_t fmt_len, const char* fmt,
                              ...) {
    if (logger == NULL || fmt == NULL) {
        return;
    }
    va_list args;
    va_start(args, fmt);
    struct compact_walk c = {fmt, &args};
    nros_log_compact_emit(logger, severity, entry, line, fmt_len, file, walk, &c);
    va_end(args);
}
