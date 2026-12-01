/**
 * @file log.h
 * @ingroup grp_log
 * @brief ROS 2 style leveled logging surface for the C API.
 *
 * Mirrors the Rust [`nros_log`] facade. Each `rcl_node_t` exposes a
 * `&'static nros_log::Logger` via `rclc_node_get_logger(node)`; the
 * `NROS_LOG_*` macros render the message, attach severity + line
 * info, and dispatch through the same per-platform sink chain as
 * Rust call sites.
 *
 * Usage:
 * @code
 * rclc_logger_t logger = rclc_node_get_logger(&node);
 * RCLC_LOG_INFO(logger, "started; domain=%u", domain_id);
 * RCLC_LOG_WARN(logger, "queue depth %u exceeds soft limit", depth);
 * @endcode
 *
 * Per-platform delivery (POSIX stderr / Zephyr LOG / ESP-IDF
 * esp_log_write / NuttX syslog / FreeRTOS+ThreadX+bare-metal board
 * fn-ptr) is invisible at the C API layer — the dispatcher routes
 * through `nros_platform_log_write` (declared in
 * `<nros/platform.h>`).
 */

#ifndef NROS_LOG_H
#define NROS_LOG_H

#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* NROS_LOG_COMPACT: the image's log format, which picks the macros below.
 * The per-build config header states it; the library's own implementation
 * file, which uses none of the macros, states it first. */
#ifndef NROS_LOG_COMPACT
#include "rclc/detail/nros_config_generated.h"
#endif

#ifdef __cplusplus
extern "C" {
#endif

/**
 * Severity levels, on **rcutils's number line**. Lower value = more verbose.
 *
 * Ledger row `c:log_severity_t`. rcutils — which
 * `rcl_log_severity_t` mirrors — numbers `UNSET=0, DEBUG=10, INFO=20, WARN=30,
 * ERROR=40, FATAL=50`, and these values cross ABIs as plain integers: read from
 * a configuration file, read from the environment, or written by a ported file
 * as an `RCUTILS_LOG_SEVERITY_*` constant. These were a dense `0..=5` until
 * stage 3, so `0` collided with rcutils's `UNSET` and a ported `UNSET` silently
 * selected the most verbose level.
 *
 * **The gaps are load-bearing** — they are how a caller writes a threshold
 * BETWEEN two named levels. A value in a gap resolves to the named level at or
 * below it, and a value outside the range resolves rather than being rejected,
 * so any `int` a C caller can produce here is defined.
 *
 * `RCLC_LOG_SEVERITY_TRACE` is ours; rcutils has no trace level. It takes `5`,
 * inside rcutils's own `UNSET`..`DEBUG` gap, which is what that gap is for.
 *
 * **`UNSET` MEANS INHERIT, NOT "THE FLOOR"** (it used to mean the floor,
 * and that was ledger row `c:log_severity_t`'s whole debt).
 * `rclc_logger_set_level(logger, RCLC_LOG_SEVERITY_UNSET)` takes away that
 * logger's own level, after which it filters on its nearest ancestor's level
 * (below), else the PROCESS DEFAULT — `rclc_log_get_default_level()`,
 * `RCLC_LOG_SEVERITY_INFO` until
 * `rclc_log_set_default_level()` moves it, which is the value and the starting
 * point `RCUTILS_DEFAULT_LOGGER_DEFAULT_LEVEL` has upstream. A logger you
 * never set a level on is already in that state.
 *
 * **ENVELOPE — dotted ancestry resolves through loggers that exist.** As
 * upstream, an unset logger takes the level of its nearest dotted ancestor
 * (`x.y.z` → `x.y` → `x`) and only then the process default.
 * Setting `nav`'s level moves `nav.costmap`'s too, unless `nav.costmap` has its
 * own. The bound: upstream keys a level by NAME in an allocator-backed map, so
 * an ancestor can carry a level without being a logger; here a level lives in
 * a logger, so an ancestor carries one by EXISTING — and setting a level by
 * name (`rclc_log_get_logger("nav")` then `rclc_logger_set_level`) creates it,
 * which is the case that matters. The links are made when a logger is created,
 * in either order, so the log path never parses a name. Names are capped at 48
 * bytes and the runtime-logger arena is bounded; see `rclc_logger_get_child`.
 * (The envelope is part of the API, not a footnote.)
 *
 * `UNSET` is only special where a LEVEL IS STORED. Passed as a record's
 * severity (`rclc_log_emit`) or as a threshold question
 * (`rclc_logger_is_enabled`) it resolves by band like any other integer, which
 * puts it at `TRACE`: "no level set" is not a level to emit at, upstream has
 * no answer for that call either, and refusing it would make one of these
 * entry points reject a value the other needs.
 */
typedef enum rcl_log_severity_t {
    RCLC_LOG_SEVERITY_UNSET = 0,
    RCLC_LOG_SEVERITY_TRACE = 5,
    RCLC_LOG_SEVERITY_DEBUG = 10,
    RCLC_LOG_SEVERITY_INFO = 20,
    RCLC_LOG_SEVERITY_WARN = 30,
    RCLC_LOG_SEVERITY_ERROR = 40,
    RCLC_LOG_SEVERITY_FATAL = 50,
    /* NOT a level — a WIDTH PIN. Every ARM EABI compiler defaults
     * to `-fshort-enums` (it is the AAPCS default, not a flag this tree picks),
     * so an enum whose largest value is 50 is packed to ONE byte there. That
     * contradicts both the Rust mirror (`repr(transparent)` over `c_int`) and
     * this enum's own promise above that any `int` a C caller can produce is
     * representable — and it turned the `_Static_assert` below into a hard
     * build error for every cross C/C++ image the day the guard landed.
     * `-fno-short-enums` is not the fix: it would have to reach every consumer
     * in and out of tree, and a TU that forgot would disagree about the width
     * of a type in a shared header, silently. The pin belongs in the header.
     *
     * Trailing underscore: reserved, never emitted, never switched on.
     * `to_facade` is TOTAL, so a caller that somehow passed it resolves to
     * FATAL like any other out-of-range `int` rather than being rejected. */
    RCLC_LOG_SEVERITY_FORCE_INT_WIDTH_ = 0x7fffffff,
} rcl_log_severity_t;

/* ── Width guard ──────────────────────────────────────────────────────────────
 * This `enum` is HAND-MIRRORED in Rust (`packages/api/nros-c/src/log.rs`), which
 * is the class `check-ffi-struct-mirrors` polices one layer over. The mirror is
 * `#[repr(transparent)]` over `c_int`; it used to be `#[repr(u8)]`,
 * so one side passed a byte where the other passed four and the values
 * survived only by how the ABIs in play happen to pass small integers. Nothing
 * asserted the width anywhere in `include/` or `src/`. It does now. */
#if defined(__cplusplus) && __cplusplus >= 201103L
static_assert(sizeof(rcl_log_severity_t) == sizeof(int),
              "rcl_log_severity_t must be int-sized: the Rust mirror is repr(transparent) "
              "over c_int");
static_assert(RCLC_LOG_SEVERITY_INFO == 20, "rcl_log_severity_t must stay on rcutils's numbering");
static_assert(RCLC_LOG_SEVERITY_FATAL == 50, "rcl_log_severity_t must stay on rcutils's numbering");
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(rcl_log_severity_t) == sizeof(int),
               "rcl_log_severity_t must be int-sized: the Rust mirror is repr(transparent) "
               "over c_int");
_Static_assert(RCLC_LOG_SEVERITY_INFO == 20, "rcl_log_severity_t must stay on rcutils's numbering");
_Static_assert(RCLC_LOG_SEVERITY_FATAL == 50,
               "rcl_log_severity_t must stay on rcutils's numbering");
#endif /* static_assert */

/**
 * Opaque handle to a `&'static nros_log::Logger`. Obtain via
 * `rclc_node_get_logger(...)`. NEVER free.
 */
typedef const void* rclc_logger_t;

/**
 * Low-level emit. Renders `message` (already-formatted UTF-8 text;
 * NOT null-terminated by contract — pass an explicit length) at
 * `severity` through the dispatcher.
 *
 * Most users should use the `NROS_LOG_*` printf-style macros below
 * rather than calling this directly.
 *
 * @param logger    Logger handle from `rclc_node_get_logger`. NULL =
 *                  silently drops (kept total to simplify call sites).
 * @param severity  One of `rcl_log_severity_t`.
 * @param message   UTF-8 text; not required to be null-terminated.
 * @param message_len  Length of `message` in bytes.
 */
void rclc_log_emit(rclc_logger_t logger, rcl_log_severity_t severity, const char* message,
                   size_t message_len);

/**
 * Internal helper used by the macros. Formats `fmt + args` into a
 * stack buffer, then calls `rclc_log_emit`. Buffer size = 256 bytes;
 * overflow is truncated + appended `...`.
 */
void rclc_log_emit_fmt(rclc_logger_t logger, rcl_log_severity_t severity, const char* fmt, ...)
    __attribute__((format(printf, 3, 4)));

/**
 * Emit WITH the call site.
 *
 * `rclc_log_emit` above hardcoded `file = "<nros-c>"`, `line = 0` and
 * `timestamp_ns = 0` into every record, contradicting this file's own header
 * comment ("attach severity + line info"). Every C and C++ record in the tree
 * therefore reached the sinks stripped of the two fields the sinks render.
 *
 * @param file  Must have STATIC storage duration — `__FILE__`. Borrowed for the
 *              life of the program, never copied. NULL = unknown.
 * @param line  `__LINE__`.
 *
 * The timestamp is NOT a parameter: it comes from `nros_log`'s own clock, so a
 * C record is stamped by the same clock at the same resolution as a Rust one.
 * See `rclc_log_timestamp_available()`.
 */
void rclc_log_emit_at(rclc_logger_t logger, rcl_log_severity_t severity, const char* message,
                      size_t message_len, const char* file, uint32_t line);

/** Stack buffer the located printf-style entry point below renders into.
 *
 * NOT the `NROS_LOG_BUFFER_BYTES` knob: `c-stubs/log_fmt.c`
 * renders into this from a header with no per-build value to read, so its
 * frame stays 256. The knob sizes nros-log's Rust formatter and
 * the slots that store records, so a C record is bounded by the smaller of
 * the two. */
#define NROS_LOG_FMT_BUFFER_SIZE 256

/**
 * printf-style emit carrying `__FILE__` / `__LINE__`.
 *
 * Defined beside `rclc_log_emit_fmt` in `c-stubs/log_fmt.c` (the variadic
 * entry point cannot be written in Rust: `c_variadic` is unstable), and
 * rendered there into a @ref NROS_LOG_FMT_BUFFER_SIZE stack buffer. It was a
 * `static inline` here once, which made this header include
 * `<stdio.h>` for `vsnprintf`; the C API's public headers are freestanding
 * now, so formatting happens in the library, where a libc is linked anyway.
 */
void rclc_log_emit_fmt_at(rclc_logger_t logger, rcl_log_severity_t severity, const char* file,
                          uint32_t line, const char* fmt, ...)
    __attribute__((format(printf, 5, 6)));

/**
 * The compact form of a log call site, used by every `RCLC_LOG_*` macro when
 * the image's log format is compact (`NROS_LOG_COMPACT`).
 *
 * It does not format. It walks `fmt`'s `%` conversions over the arguments and
 * sends each one as a value, with `entry` (the call site's record in the
 * image's `.nros_log` section, of which only the address is used) standing in
 * for the format string; the host formats the line from the image's ELF.
 * `line` and `fmt_len` (`fmt`'s length) let the host tell a different build.
 *
 * Conversions: `d i u x X o c s p f F e E g G a A` with the `hh h l ll j z t L`
 * lengths, flags, and `*` widths and precisions. `%n` is not supported: its
 * argument is skipped and nothing is written through it.
 */
void rclc_log_emit_compact_at(rclc_logger_t logger, rcl_log_severity_t severity, const void* entry,
                              const char* file, uint32_t line, uint32_t fmt_len, const char* fmt,
                              ...) __attribute__((format(printf, 7, 8)));

/* The first of the macro arguments: the format, which must be a literal. */
#define RCLC_LOG_FMT_(...) RCLC_LOG_FMT_I_(__VA_ARGS__, 0)
#define RCLC_LOG_FMT_I_(fmt, ...) fmt
/* A byte of a little-endian field, for the entry header below. */
#define RCLC_LOG_LE_(v, n) ((unsigned char)(((uint32_t)(v) >> (8 * (n))) & 0xffu))

/* One call site. Text: format here and emit the string. Compact: place the
 * call site's `.nros_log` entry (the layout `nros-log-wire` reads: kind,
 * severity, line, format length, file length, then both strings, each ending
 * in its NUL) and emit an index and the arguments.
 *
 * The compact form is a statement expression (GCC and Clang, C and C++), so a
 * level macro stays an expression in both forms. Its format must be a string
 * literal: a run-time format string does not compile here (call
 * `rclc_log_emit` with a string you formatted instead). */
#if NROS_LOG_COMPACT
#define RCLC_LOG_AT_(logger, severity, ...)                                                        \
    __extension__({                                                                                \
        static const struct {                                                                      \
            unsigned char head[10];                                                                \
            char fmt[sizeof(RCLC_LOG_FMT_(__VA_ARGS__))];                                          \
            char file[sizeof(__FILE__)];                                                           \
        } _nros_log_entry __attribute__((section(".nros_log"), used)) = {                          \
            {1u, 0xffu, RCLC_LOG_LE_(__LINE__, 0), RCLC_LOG_LE_(__LINE__, 1),                      \
             RCLC_LOG_LE_(__LINE__, 2), RCLC_LOG_LE_(__LINE__, 3),                                 \
             RCLC_LOG_LE_(sizeof(RCLC_LOG_FMT_(__VA_ARGS__)), 0),                                  \
             RCLC_LOG_LE_(sizeof(RCLC_LOG_FMT_(__VA_ARGS__)), 1),                                  \
             RCLC_LOG_LE_(sizeof(__FILE__), 0), RCLC_LOG_LE_(sizeof(__FILE__), 1)},                \
            RCLC_LOG_FMT_(__VA_ARGS__),                                                            \
            __FILE__};                                                                             \
        rclc_log_emit_compact_at(                                                                  \
            (logger), (severity), &_nros_log_entry, __FILE__, (uint32_t)__LINE__,                  \
            (uint32_t)(sizeof(RCLC_LOG_FMT_(__VA_ARGS__)) - 1u), __VA_ARGS__);                     \
    })
#else
#define RCLC_LOG_AT_(logger, severity, ...)                                                        \
    rclc_log_emit_fmt_at((logger), (severity), __FILE__, (uint32_t)__LINE__, __VA_ARGS__)
#endif

/* ---- Convenience macros ---- */
/* The macros stage the printf args into a stack buffer inside
 * `rclc_log_emit_fmt_at`, which attaches `__FILE__` / `__LINE__`.
 * Filtering happens on the Rust side: the image's compile-time CEILING
 * (`NROS_LOG_MAX_LEVEL`, `trace` unless stated) and then the
 * per-logger threshold (`rclc_logger_set_level`), both inside the same check
 * `rclc_logger_is_enabled` answers. The call site still evaluates its
 * arguments; to keep a level's arguments out of the image, set the
 * compile-time floor `RCLC_LOG_MIN_SEVERITY` below, or guard the call with
 * `rclc_logger_is_enabled`. */

/* ---- Compile-time floor ----
 *
 * `RCLC_LOG_MIN_SEVERITY` is the C twin of upstream's `RCUTILS_LOG_MIN_SEVERITY`
 * (and of `RCLCPP_LOG_MIN_SEVERITY`, `<rclcpp/logging.hpp>`): define it, with
 * `-D` or before the first include, to one of the seven values below and every
 * level macro BELOW it -- `RCLC_LOG_<LEVEL>` and `RCLC_LOG_<LEVEL>_THROTTLE` --
 * expands to nothing. Its arguments, the logger included, are then not
 * evaluated at all, which is the difference from the run-time filters (the
 * `log.max_level` ceiling and `rclc_logger_set_level`): those refuse a record
 * after the call site has computed every argument.
 *
 * The numbers are `log.max_level`'s (`NROS_LOG_MAX_LEVEL`, 0 trace .. 6 off),
 * so a Zephyr build can pass the image's ceiling straight through:
 * `-DRCLC_LOG_MIN_SEVERITY=CONFIG_NROS_LOG_MAX_LEVEL`. Unset, the floor is
 * TRACE: nothing is compiled out. `RCLC_LOG_THROTTLE_AT` takes its severity
 * at run time and is not gated. */
#define RCLC_LOG_MIN_SEVERITY_TRACE 0
#define RCLC_LOG_MIN_SEVERITY_DEBUG 1
#define RCLC_LOG_MIN_SEVERITY_INFO 2
#define RCLC_LOG_MIN_SEVERITY_WARN 3
#define RCLC_LOG_MIN_SEVERITY_ERROR 4
#define RCLC_LOG_MIN_SEVERITY_FATAL 5
#define RCLC_LOG_MIN_SEVERITY_NONE 6
#ifndef RCLC_LOG_MIN_SEVERITY
#define RCLC_LOG_MIN_SEVERITY RCLC_LOG_MIN_SEVERITY_TRACE
#endif
#if RCLC_LOG_MIN_SEVERITY < RCLC_LOG_MIN_SEVERITY_TRACE ||                                         \
    RCLC_LOG_MIN_SEVERITY > RCLC_LOG_MIN_SEVERITY_NONE
#error                                                                                             \
    "RCLC_LOG_MIN_SEVERITY must be one of RCLC_LOG_MIN_SEVERITY_{TRACE,DEBUG,INFO,WARN,ERROR,FATAL,NONE} (0..6)"
#endif

/* A compiled-out level: an expression, as the emitting form is. */
#define RCLC_LOG_COMPILED_OUT_(...) ((void)0)

#if RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_TRACE
#define RCLC_LOG_TRACE(logger, ...) RCLC_LOG_AT_((logger), RCLC_LOG_SEVERITY_TRACE, __VA_ARGS__)
#else
#define RCLC_LOG_TRACE(logger, ...) RCLC_LOG_COMPILED_OUT_()
#endif
#if RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_DEBUG
#define RCLC_LOG_DEBUG(logger, ...) RCLC_LOG_AT_((logger), RCLC_LOG_SEVERITY_DEBUG, __VA_ARGS__)
#else
#define RCLC_LOG_DEBUG(logger, ...) RCLC_LOG_COMPILED_OUT_()
#endif
#if RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_INFO
#define RCLC_LOG_INFO(logger, ...) RCLC_LOG_AT_((logger), RCLC_LOG_SEVERITY_INFO, __VA_ARGS__)
#else
#define RCLC_LOG_INFO(logger, ...) RCLC_LOG_COMPILED_OUT_()
#endif
#if RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_WARN
#define RCLC_LOG_WARN(logger, ...) RCLC_LOG_AT_((logger), RCLC_LOG_SEVERITY_WARN, __VA_ARGS__)
#else
#define RCLC_LOG_WARN(logger, ...) RCLC_LOG_COMPILED_OUT_()
#endif
#if RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_ERROR
#define RCLC_LOG_ERROR(logger, ...) RCLC_LOG_AT_((logger), RCLC_LOG_SEVERITY_ERROR, __VA_ARGS__)
#else
#define RCLC_LOG_ERROR(logger, ...) RCLC_LOG_COMPILED_OUT_()
#endif
#if RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_FATAL
#define RCLC_LOG_FATAL(logger, ...) RCLC_LOG_AT_((logger), RCLC_LOG_SEVERITY_FATAL, __VA_ARGS__)
#else
#define RCLC_LOG_FATAL(logger, ...) RCLC_LOG_COMPILED_OUT_()
#endif

/**
 * Explicit installation of the default sink list.
 *
 * Cross-language `no_std` builds (FreeRTOS / NuttX / ThreadX C and
 * C++ examples) must call this once after the board crate's
 * platform-log writer is registered (typically right after
 * `rclc_node_init_default` returns). Pins `nros_log::init` as a linker root
 * so `--gc-sections` keeps it; without this, the lazy guard inside
 * `rclc_log_emit` can be unreachable and every record silently
 * drops.
 *
 * Idempotent. Hosted POSIX consumers can skip this — the
 * `.init_array` ctors already wire the dispatcher.
 */
void rclc_log_init(void);

/**
 * Opaque handle to the catch-all `nros` logger.
 *
 * Lets C callers emit through `NROS_LOG_*` without standing up a
 * full `rcl_node_t` (useful for boot diagnostics, panic hooks,
 * smoke fixtures). The returned handle is `'static`. Never free.
 *
 * @return `rclc_logger_t` for the default ("nros") logger.
 */
rclc_logger_t rclc_log_default_logger(void);

/* -------------------------------------------------------------------------
 * Named loggers, per-logger levels, sinks, throttle.
 *
 * Every entry point below is a thin forwarder onto `nros_log` (the
 * Rust API is the implementation, C delegates). No level table, no throttle
 * arithmetic and no sink list lives on this side.
 * ------------------------------------------------------------------------- */

/**
 * Look up a logger by name, CREATING one if the name is new.
 *
 * `rclcpp::get_logger("x")`'s shape. The C surface used to have only
 * `rclc_log_default_logger()`, so every C node in an image shared one logger
 * and therefore one threshold.
 *
 * Total — always returns a usable handle, `'static`, never freed. A NULL or
 * empty name, a name longer than 48 bytes, or an exhausted logger arena answers
 * the CATCH-ALL logger and says so at WARN through that logger. Check the log
 * before calling `rclc_logger_set_level` on a handle you did not verify: the
 * catch-all's threshold is shared with every other unnamed logger.
 *
 * Arena size is the `NROS_LOG_DYNAMIC_LOGGERS` knob (default 16; Linux host
 * boards 32).
 *
 * @param name  NUL-terminated UTF-8. Copied; need not outlive the call.
 */
rclc_logger_t rclc_log_get_logger(const char* name);

/**
 * Copy `logger`'s name into `buf` as a NUL-terminated string.
 *
 * @return The name length in bytes EXCLUDING the NUL, whether or not it fit —
 *         `snprintf`'s convention, so one call can size a buffer. 0 for a NULL
 *         logger. Writes nothing when `buf` is NULL or `buf_len` is 0.
 *
 * A copy rather than a borrowed pointer because the Rust side holds a
 * length-delimited `&str`: its pointer is not NUL-terminated, and handing it
 * out would hand out a string every C function reads past the end of.
 */
size_t rclc_logger_get_name(rclc_logger_t logger, char* buf, size_t buf_len);

/**
 * Set `logger`'s runtime severity threshold. Records below it are dropped
 * before any sink sees them.
 *
 * `RCLC_LOG_SEVERITY_UNSET` takes the level away again rather than setting one:
 * the logger goes back to filtering on `rclc_log_get_default_level()`. See the
 * `rcl_log_severity_t` comment for what that inheritance is and is not.
 *
 * @return false for a NULL handle, true otherwise.
 */
bool rclc_logger_set_level(rclc_logger_t logger, rcl_log_severity_t severity);

/**
 * A logger that is a descendant of `logger` — `rclcpp::Logger::get_child`'s C
 * half. Named `<parent>.<suffix>`; the catch-all's
 * (`rclc_log_default_logger()`) children are top-level names (`suffix`).
 *
 * A child with no level of its own filters at its nearest ancestor's, so
 * `rclc_logger_set_level(parent, RCLC_LOG_SEVERITY_DEBUG)` reaches it. The same
 * name answers the same handle, `'static`, never freed.
 *
 * @return the child, or NULL — warned once per process — when the full name is
 *         over 48 bytes or empty, or the runtime-logger arena is full. NULL,
 *         not the parent: the substitute is the caller's choice, and handing
 *         back the parent would make `rclc_logger_set_level(child, ..)` move
 *         the parent's threshold. `rclcpp::Logger::get_child` emits through the
 *         parent and refuses `set_level` in that case.
 *
 * @param suffix  NUL-terminated UTF-8. Copied; need not outlive the call.
 */
rclc_logger_t rclc_logger_get_child(rclc_logger_t logger, const char* suffix);

/**
 * `logger`'s EFFECTIVE runtime severity threshold — its own level if it has
 * one, the process default if it does not.
 *
 * `rcutils_logging_get_logger_effective_level`'s answer rather than
 * `rcutils_logging_get_logger_level`'s: this is the number that decides
 * whether a record is emitted, so it is never `RCLC_LOG_SEVERITY_UNSET`.
 *
 * A NULL handle answers `RCLC_LOG_SEVERITY_FATAL` — the quiet end — so a
 * dropped handle cannot read as "trace everything".
 */
rcl_log_severity_t rclc_logger_get_level(rclc_logger_t logger);

/**
 * Move the threshold that every logger WITHOUT a level of its own filters on.
 *
 * Retroactive: a logger interned long before this call follows it,
 * because "no level of its own" is a stored state and not a value copied in at
 * construction. A logger that states its own level is NOT overridden.
 *
 * `RCLC_LOG_SEVERITY_UNSET` here restores `RCLC_LOG_SEVERITY_INFO`, which is
 * `rcutils_logging_set_default_logger_level`'s documented behaviour for the
 * same argument. Every other value resolves by band, as everywhere else on
 * this surface.
 *
 * Not `rclc_logger_set_level(rclc_log_default_logger(), ...)`: that moves the
 * threshold of the one logger NAMED `"nros"`, which is a different logger from
 * "every logger that has not been given a level".
 */
void rclc_log_set_default_level(rcl_log_severity_t severity);

/**
 * The threshold every logger without a level of its own filters on.
 *
 * `RCLC_LOG_SEVERITY_INFO` until `rclc_log_set_default_level` moves it.
 */
rcl_log_severity_t rclc_log_get_default_level(void);

/**
 * Whether a record at `severity` would pass `logger`'s threshold.
 *
 * The `NROS_LOG_*_THROTTLE` macros call this so the severity test runs BEFORE
 * the throttle window: a record the level filters must not consume the window.
 * NULL handle answers false.
 */
bool rclc_logger_is_enabled(rclc_logger_t logger, rcl_log_severity_t severity);

/**
 * A C log sink — see `rclc_log_add_sink`.
 *
 * Flat arguments rather than a `const nros_log_record_t *` on purpose: a struct
 * crossing this FFI would be hand-mirrored (cbindgen skips the logging module),
 * and a mirror that misses an appended field passes a SHORTER struct than the
 * reader reads — the hand-mirror class, which has bitten three times. With flat
 * arguments an appended field changes this TYPE, so every sink fails to compile
 * instead of reading stack garbage.
 *
 * `logger_name`, `message` and `file` are pointer + length and are NOT
 * NUL-terminated. They are valid only for the duration of the call.
 *
 * `timestamp_ns` is 0 when no monotonic clock is linked — see
 * `rclc_log_timestamp_available()`.
 */
typedef void (*rclc_log_sink_fn)(void* user_data, rcl_log_severity_t severity,
                                 const char* logger_name, size_t logger_name_len,
                                 const char* message, size_t message_len, const char* file,
                                 size_t file_len, uint32_t line, uint64_t timestamp_ns);

/**
 * Install a C callback as a log sink.
 *
 * The C surface used to be unable to install a sink at all: `rclc_log_init`
 * takes no arguments and hardcodes the platform default. This APPENDS, so a
 * consumer teeing records to its own transport does not discard whatever the
 * board installed.
 *
 * Records raised before any sink existed are replayed into the first one
 * installed, so a sink registered at boot still sees the boot story.
 *
 * @param sink       The callback. NULL installs nothing and returns false.
 * @param user_data  Passed back untouched, never dereferenced here. Must
 *                   outlive the program: a sink cannot be removed (the read
 *                   path is lock-free).
 * @return false when `sink` is NULL, the registry is full, or the image logs
 *         in the compact format (`[knobs.log] format = "compact"`), where no
 *         record carries finished text for a callback to read; that refusal
 *         is also logged, naming `format = "text"` as the way back. CHECK IT —
 *         a sink that was silently not installed is indistinguishable from one
 *         that never fires.
 */
bool rclc_log_add_sink(rclc_log_sink_fn sink, void* user_data);

/**
 * Whether records carry a real `timestamp_ns` rather than a constant 0.
 *
 * False means `nros-log` was built without the platform clock — neither the
 * platform's `[capabilities] clock` nor its `platform-clock` feature (issue
 * 1037) — so
 * nothing derived from the timestamp — the throttle windows above all — has a
 * time base. See `rclc_log_throttle_admit`.
 */
bool rclc_log_timestamp_available(void);

/**
 * Decide whether a throttled call site may emit now, and arm its window.
 *
 * The `NROS_LOG_*_THROTTLE` macros call this; a hand-written call site can too.
 *
 * @param last_ns      Caller-owned storage — a function-scope
 *                     `static uint64_t x = 0;`, one per call site. Caller-owned
 *                     rather than a handle into a pool because a pool needs a
 *                     bound, and a throttled call site is not a resource anyone
 *                     should have to budget. OPAQUE: `0` means "never emitted"
 *                     and every other value is written by this function — read
 *                     it as a timestamp and you will read it wrong (bit 0 is a
 *                     flag; the timestamp sits above it, mod 2^63).
 * @param interval_ms  Minimum gap between emitted records at this site.
 * @return true when the record should be emitted. The FIRST record at a site
 *         always is (as in `rclcpp`). NULL `last_ns` returns true: a broken
 *         caller gets every record, never silence.
 *
 * The rule itself is `nros_log::throttle_decide` — the same function the Rust
 * `nros_*_throttle!` macros use. Only the storage differs. A clock that wraps
 * still measures real elapsed time across the wrap; a clock that is STUCK (at
 * any value, 0 included) admits once and then never.
 *
 * Without a monotonic clock every timestamp is 0, the window can never elapse,
 * and each site emits its first record and nothing after it; the first such
 * call reports that at WARN rather than degrading quietly.
 */
bool rclc_log_throttle_admit(uint64_t* last_ns, uint64_t interval_ms);

/**
 * `rclc_log_throttle_admit` on a clock reading the caller supplies.
 *
 * The same rule and the same `last_ns` storage contract; only the time source
 * differs. For a call site whose window must be measured on a clock other than
 * `nros_log`'s — the C++ `RCLCPP_*_THROTTLE` macros pass their `clock`
 * argument's reading here, as upstream measures the window on that clock.
 *
 * @param now_ns  The current reading of the caller's clock, in nanoseconds.
 */
bool rclc_log_throttle_admit_at(uint64_t* last_ns, uint64_t interval_ms, uint64_t now_ns);

/* ---- Throttled convenience macros ---- */
/* One `static uint64_t` per call site, which is what makes the window
 * per-SITE and not per-logger — the same shape as `rclcpp`'s
 * `RCLCPP_INFO_THROTTLE`. Statements, not expressions (they declare storage),
 * so they need their own `;` and cannot be used inside a comma expression.
 *
 * Severity is tested BEFORE the window: a record the logger's level already
 * filters must not consume the window, or a raised-then-lowered log level
 * loses its first record for a whole interval. */

#define RCLC_LOG_THROTTLE_AT(logger, severity, interval_ms, ...)                                   \
    do {                                                                                           \
        static uint64_t _nros_log_throttle_last = 0;                                               \
        if (rclc_logger_is_enabled((logger), (severity)) &&                                        \
            rclc_log_throttle_admit(&_nros_log_throttle_last, (uint64_t)(interval_ms))) {          \
            RCLC_LOG_AT_((logger), (severity), __VA_ARGS__);                                       \
        }                                                                                          \
    } while (0)

#if RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_TRACE
#define RCLC_LOG_TRACE_THROTTLE(logger, interval_ms, ...)                                          \
    RCLC_LOG_THROTTLE_AT((logger), RCLC_LOG_SEVERITY_TRACE, (interval_ms), __VA_ARGS__)
#else
#define RCLC_LOG_TRACE_THROTTLE(logger, interval_ms, ...)                                          \
    do {                                                                                           \
    } while (0)
#endif
#if RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_DEBUG
#define RCLC_LOG_DEBUG_THROTTLE(logger, interval_ms, ...)                                          \
    RCLC_LOG_THROTTLE_AT((logger), RCLC_LOG_SEVERITY_DEBUG, (interval_ms), __VA_ARGS__)
#else
#define RCLC_LOG_DEBUG_THROTTLE(logger, interval_ms, ...)                                          \
    do {                                                                                           \
    } while (0)
#endif
#if RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_INFO
#define RCLC_LOG_INFO_THROTTLE(logger, interval_ms, ...)                                           \
    RCLC_LOG_THROTTLE_AT((logger), RCLC_LOG_SEVERITY_INFO, (interval_ms), __VA_ARGS__)
#else
#define RCLC_LOG_INFO_THROTTLE(logger, interval_ms, ...)                                           \
    do {                                                                                           \
    } while (0)
#endif
#if RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_WARN
#define RCLC_LOG_WARN_THROTTLE(logger, interval_ms, ...)                                           \
    RCLC_LOG_THROTTLE_AT((logger), RCLC_LOG_SEVERITY_WARN, (interval_ms), __VA_ARGS__)
#else
#define RCLC_LOG_WARN_THROTTLE(logger, interval_ms, ...)                                           \
    do {                                                                                           \
    } while (0)
#endif
#if RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_ERROR
#define RCLC_LOG_ERROR_THROTTLE(logger, interval_ms, ...)                                          \
    RCLC_LOG_THROTTLE_AT((logger), RCLC_LOG_SEVERITY_ERROR, (interval_ms), __VA_ARGS__)
#else
#define RCLC_LOG_ERROR_THROTTLE(logger, interval_ms, ...)                                          \
    do {                                                                                           \
    } while (0)
#endif
#if RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_FATAL
#define RCLC_LOG_FATAL_THROTTLE(logger, interval_ms, ...)                                          \
    RCLC_LOG_THROTTLE_AT((logger), RCLC_LOG_SEVERITY_FATAL, (interval_ms), __VA_ARGS__)
#else
#define RCLC_LOG_FATAL_THROTTLE(logger, interval_ms, ...)                                          \
    do {                                                                                           \
    } while (0)
#endif

#ifdef __cplusplus
} /* extern "C" */
#endif

#endif /* NROS_LOG_H */
