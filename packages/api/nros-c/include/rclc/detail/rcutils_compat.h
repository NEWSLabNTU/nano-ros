/**
 * @file rcutils_compat.h
 * @brief rcutils' logging and allocator spellings, mapped onto nano-ros logging.
 *
 * Reached through `<rcutils/logging.h>`, `<rcutils/logging_macros.h>` and
 * `<rcutils/allocator.h>`, so a ported file's rcutils calls compile unchanged. What is here is the
 * part of rcutils a ported package calls to filter and emit by logger NAME; the rest of rcutils
 * (strings, filesystem, environment, time, the error-state machinery, output handlers) is not.
 *
 * Every function is `static inline` over the nano-ros C logging API
 * (`<rclc/log.h>`), so this header adds no symbol to the link. Values follow
 * rcutils: `RCUTILS_LOG_SEVERITY_*` are the numbers `rcl_log_severity_t`
 * already uses, and `rcutils_ret_t` codes are rcutils' own (they are new here,
 * so no stored value changes meaning).
 *
 * ## Mapping
 *
 * - A level set by name is the named logger's level; `""` names the process
 *   default (`rclc_log_set_default_level`), as upstream's empty name does.
 *   `RCUTILS_LOG_SEVERITY_UNSET` takes a logger's level away again, so it
 *   follows its nearest dotted ancestor, then the default.
 * - `rcutils_log` emits through `rclc_log_emit_fmt_at` with the location's file
 *   and line; nano-ros records carry no function name, so `function_name` is
 *   accepted and not used. A record below the logger's level is dropped there.
 * - `RCUTILS_LOGGING_AUTOINIT` is `rclc_log_init()`, which is idempotent.
 * - The level macros (`RCUTILS_LOG_WARN(...)`, `RCUTILS_LOG_WARN_NAMED(name,
 *   ...)`, `RCUTILS_LOG_WARN_ONCE(...)`, `RCUTILS_LOG_WARN_ONCE_NAMED(name,
 *   ...)`, at DEBUG, INFO, WARN, ERROR and FATAL) emit as `rcutils_log` does,
 *   with the call site's file and line. The unnamed forms use the default
 *   logger. A `_ONCE` form emits at most once per call site; its state is a
 *   function-local `static`. Upstream's conditional, skip-first and throttled
 *   variants (on an expression, a function, the first call or a period) are not
 *   here.
 *
 * ## Envelope
 *
 * nano-ros keeps a level IN a logger, and loggers live in a bounded arena with
 * names of at most 48 bytes (`<rclc/log.h>`, `rclc_log_get_logger`). A name the
 * arena cannot hold would answer the shared catch-all logger, so
 * `rcutils_logging_set_logger_level` refuses it with `RCUTILS_RET_ERROR` rather
 * than move every unnamed logger's threshold. `rcutils_log` and
 * `rcutils_logging_logger_is_enabled_for` with such a name use the catch-all,
 * which warns once.
 *
 * Freestanding C: no libc beyond what `<rclc/rclc.h>` already uses.
 */

#ifndef NROS_RCUTILS_COMPAT_H
#define NROS_RCUTILS_COMPAT_H

/* The real rcutils defines the same names; refuse a translation unit that
 * holds both instead of taking whichever won the include race. One-way only:
 * C cannot detect the real header included AFTER this one. */
#if defined(RCUTILS__LOGGING_H_) || defined(RCUTILS__ALLOCATOR_H_) ||                              \
    defined(RCUTILS__TYPES__RCUTILS_RET_H_) || defined(RCUTILS__LOGGING_MACROS_H_)
#error "nano-ros's <rcutils/...> collides with the real rcutils headers: both define \
the rcutils logging and allocator names. Include one. If you are building against \
a real ROS 2 rcutils, drop nano-ros's include directory from this target."
#else

#include <stdbool.h>
#include <stddef.h>

#include "rclc/rclc.h"
#include "rclc/log.h"

#ifdef __cplusplus
extern "C" {
#endif

/* ── Return codes (rcutils' values) ─────────────────────────────────────── */

typedef int rcutils_ret_t;

#define RCUTILS_RET_OK 0
#define RCUTILS_RET_WARN 1
#define RCUTILS_RET_ERROR 2
#define RCUTILS_RET_BAD_ALLOC 10
#define RCUTILS_RET_INVALID_ARGUMENT 11
#define RCUTILS_RET_NOT_ENOUGH_SPACE 12
#define RCUTILS_RET_NOT_INITIALIZED 13
#define RCUTILS_RET_NOT_FOUND 14
#define RCUTILS_RET_LOGGING_SEVERITY_MAP_INVALID 40
#define RCUTILS_RET_LOGGING_SEVERITY_STRING_INVALID 41

/* ── Allocator ──────────────────────────────────────────────────────────── */

/** rcl's allocator IS rcutils' upstream (`typedef rcutils_allocator_t
 * rcl_allocator_t`); here the alias runs the other way. Accepted where rcutils
 * takes one; nothing on this surface allocates through it. */
typedef rcl_allocator_t rcutils_allocator_t;

static inline rcutils_allocator_t rcutils_get_default_allocator(void) {
    return rcl_get_default_allocator();
}

/* ── Severities and locations ───────────────────────────────────────────── */

enum RCUTILS_LOG_SEVERITY {
    RCUTILS_LOG_SEVERITY_UNSET = 0,
    RCUTILS_LOG_SEVERITY_DEBUG = 10,
    RCUTILS_LOG_SEVERITY_INFO = 20,
    RCUTILS_LOG_SEVERITY_WARN = 30,
    RCUTILS_LOG_SEVERITY_ERROR = 40,
    RCUTILS_LOG_SEVERITY_FATAL = 50
};

#define RCUTILS_DEFAULT_LOGGER_DEFAULT_LEVEL RCUTILS_LOG_SEVERITY_INFO

/** Where a log call is. `function_name` is accepted and not recorded. */
typedef struct rcutils_log_location_s {
    const char* function_name;
    const char* file_name;
    size_t line_number;
} rcutils_log_location_t;

/** The longest logger name the nano-ros arena holds, in bytes. */
#define RCLC_RCUTILS_LOGGER_NAME_MAX 48

/* ── Implementation helpers (not rcutils API) ───────────────────────────── */

static inline char rclc_rcutils_upper_(char c) {
    return (c >= 'a' && c <= 'z') ? (char)(c - 'a' + 'A') : c;
}

/** Case-insensitive equality of a NUL-terminated string with an upper-case one. */
static inline bool rclc_rcutils_name_is_(const char* s, const char* upper) {
    while (*s != '\0' && *upper != '\0') {
        if (rclc_rcutils_upper_(*s) != *upper) {
            return false;
        }
        ++s;
        ++upper;
    }
    return *s == '\0' && *upper == '\0';
}

static inline bool rclc_rcutils_is_empty_(const char* name) {
    return name == NULL || name[0] == '\0';
}

static inline rclc_logger_t rclc_rcutils_logger_(const char* name) {
    return rclc_rcutils_is_empty_(name) ? rclc_log_default_logger() : rclc_log_get_logger(name);
}

static inline const char* rclc_rcutils_file_(const rcutils_log_location_t* location) {
    return (location != NULL && location->file_name != NULL) ? location->file_name : "";
}

static inline uint32_t rclc_rcutils_line_(const rcutils_log_location_t* location) {
    return location != NULL ? (uint32_t)location->line_number : 0u;
}

/* ── Logging ────────────────────────────────────────────────────────────── */

#define RCUTILS_LOGGING_AUTOINIT                                                                   \
    do {                                                                                           \
        rclc_log_init();                                                                           \
    } while (0)

/** A severity from its name: UNSET, DEBUG, INFO, WARN, ERROR or FATAL, in any
 * case. `allocator` is accepted and not used. */
static inline rcutils_ret_t
rcutils_logging_severity_level_from_string(const char* severity_string,
                                           rcutils_allocator_t allocator, int* severity) {
    static const struct {
        const char* name;
        int value;
    } names[] = {{"UNSET", RCUTILS_LOG_SEVERITY_UNSET}, {"DEBUG", RCUTILS_LOG_SEVERITY_DEBUG},
                 {"INFO", RCUTILS_LOG_SEVERITY_INFO},   {"WARN", RCUTILS_LOG_SEVERITY_WARN},
                 {"ERROR", RCUTILS_LOG_SEVERITY_ERROR}, {"FATAL", RCUTILS_LOG_SEVERITY_FATAL}};
    size_t i;
    (void)allocator;
    if (severity_string == NULL || severity == NULL) {
        return RCUTILS_RET_INVALID_ARGUMENT;
    }
    for (i = 0; i < sizeof(names) / sizeof(names[0]); ++i) {
        if (rclc_rcutils_name_is_(severity_string, names[i].name)) {
            *severity = names[i].value;
            return RCUTILS_RET_OK;
        }
    }
    return RCUTILS_RET_LOGGING_SEVERITY_STRING_INVALID;
}

/** Set a logger's level by name; `""` sets the process default. Refuses a name
 * the logger arena cannot hold (see the file comment). */
static inline rcutils_ret_t rcutils_logging_set_logger_level(const char* name, int level) {
    char stored[RCLC_RCUTILS_LOGGER_NAME_MAX + 1];
    size_t len = 0;
    size_t i;
    rclc_logger_t logger;
    if (name == NULL) {
        return RCUTILS_RET_INVALID_ARGUMENT;
    }
    if (name[0] == '\0') {
        rclc_log_set_default_level((rcl_log_severity_t)level);
        return RCUTILS_RET_OK;
    }
    while (name[len] != '\0') {
        if (++len > RCLC_RCUTILS_LOGGER_NAME_MAX) {
            return RCUTILS_RET_ERROR;
        }
    }
    logger = rclc_log_get_logger(name);
    /* An exhausted arena answers the catch-all: check the handle is THIS name. */
    if (rclc_logger_get_name(logger, stored, sizeof stored) != len) {
        return RCUTILS_RET_ERROR;
    }
    for (i = 0; i < len; ++i) {
        if (stored[i] != name[i]) {
            return RCUTILS_RET_ERROR;
        }
    }
    return rclc_logger_set_level(logger, (rcl_log_severity_t)level) ? RCUTILS_RET_OK
                                                                    : RCUTILS_RET_ERROR;
}

/** Whether a record at `severity` from logger `name` would be emitted. A NULL
 * or empty name asks about the process default. */
static inline bool rcutils_logging_logger_is_enabled_for(const char* name, int severity) {
    if (rclc_rcutils_is_empty_(name)) {
        return severity >= (int)rclc_log_get_default_level();
    }
    return rclc_logger_is_enabled(rclc_log_get_logger(name), (rcl_log_severity_t)severity);
}

/** `rcutils_log(location, severity, name, format, ...)`: a macro, because the
 * nano-ros emit is variadic with no `va_list` form; called exactly as
 * upstream's function. A NULL or empty name uses the default logger. */
#define rcutils_log(location, severity, name, ...)                                                 \
    rclc_log_emit_fmt_at(rclc_rcutils_logger_(name), (rcl_log_severity_t)(severity),               \
                         rclc_rcutils_file_(location), rclc_rcutils_line_(location), __VA_ARGS__)

/* The level macros of `<rcutils/logging_macros.h>`. */
#define RCLC_RCUTILS_LOG_NAMED_(severity, name, ...)                                               \
    rclc_log_emit_fmt_at(rclc_rcutils_logger_(name), (rcl_log_severity_t)(severity), __FILE__,     \
                         (uint32_t)__LINE__, __VA_ARGS__)
#define RCLC_RCUTILS_LOG_ONCE_NAMED_(severity, name, ...)                                          \
    do {                                                                                           \
        static bool rclc_rcutils_once_ = false;                                                    \
        if (!rclc_rcutils_once_) {                                                                 \
            rclc_rcutils_once_ = true;                                                             \
            RCLC_RCUTILS_LOG_NAMED_((severity), (name), __VA_ARGS__);                              \
        }                                                                                          \
    } while (0)

#define RCUTILS_LOG_DEBUG(...)                                                                     \
    RCLC_RCUTILS_LOG_NAMED_(RCUTILS_LOG_SEVERITY_DEBUG, NULL, __VA_ARGS__)
#define RCUTILS_LOG_INFO(...) RCLC_RCUTILS_LOG_NAMED_(RCUTILS_LOG_SEVERITY_INFO, NULL, __VA_ARGS__)
#define RCUTILS_LOG_WARN(...) RCLC_RCUTILS_LOG_NAMED_(RCUTILS_LOG_SEVERITY_WARN, NULL, __VA_ARGS__)
#define RCUTILS_LOG_ERROR(...)                                                                     \
    RCLC_RCUTILS_LOG_NAMED_(RCUTILS_LOG_SEVERITY_ERROR, NULL, __VA_ARGS__)
#define RCUTILS_LOG_FATAL(...)                                                                     \
    RCLC_RCUTILS_LOG_NAMED_(RCUTILS_LOG_SEVERITY_FATAL, NULL, __VA_ARGS__)
#define RCUTILS_LOG_DEBUG_NAMED(name, ...)                                                         \
    RCLC_RCUTILS_LOG_NAMED_(RCUTILS_LOG_SEVERITY_DEBUG, (name), __VA_ARGS__)
#define RCUTILS_LOG_INFO_NAMED(name, ...)                                                          \
    RCLC_RCUTILS_LOG_NAMED_(RCUTILS_LOG_SEVERITY_INFO, (name), __VA_ARGS__)
#define RCUTILS_LOG_WARN_NAMED(name, ...)                                                          \
    RCLC_RCUTILS_LOG_NAMED_(RCUTILS_LOG_SEVERITY_WARN, (name), __VA_ARGS__)
#define RCUTILS_LOG_ERROR_NAMED(name, ...)                                                         \
    RCLC_RCUTILS_LOG_NAMED_(RCUTILS_LOG_SEVERITY_ERROR, (name), __VA_ARGS__)
#define RCUTILS_LOG_FATAL_NAMED(name, ...)                                                         \
    RCLC_RCUTILS_LOG_NAMED_(RCUTILS_LOG_SEVERITY_FATAL, (name), __VA_ARGS__)
#define RCUTILS_LOG_DEBUG_ONCE(...)                                                                \
    RCLC_RCUTILS_LOG_ONCE_NAMED_(RCUTILS_LOG_SEVERITY_DEBUG, NULL, __VA_ARGS__)
#define RCUTILS_LOG_INFO_ONCE(...)                                                                 \
    RCLC_RCUTILS_LOG_ONCE_NAMED_(RCUTILS_LOG_SEVERITY_INFO, NULL, __VA_ARGS__)
#define RCUTILS_LOG_WARN_ONCE(...)                                                                 \
    RCLC_RCUTILS_LOG_ONCE_NAMED_(RCUTILS_LOG_SEVERITY_WARN, NULL, __VA_ARGS__)
#define RCUTILS_LOG_ERROR_ONCE(...)                                                                \
    RCLC_RCUTILS_LOG_ONCE_NAMED_(RCUTILS_LOG_SEVERITY_ERROR, NULL, __VA_ARGS__)
#define RCUTILS_LOG_FATAL_ONCE(...)                                                                \
    RCLC_RCUTILS_LOG_ONCE_NAMED_(RCUTILS_LOG_SEVERITY_FATAL, NULL, __VA_ARGS__)
#define RCUTILS_LOG_DEBUG_ONCE_NAMED(name, ...)                                                    \
    RCLC_RCUTILS_LOG_ONCE_NAMED_(RCUTILS_LOG_SEVERITY_DEBUG, (name), __VA_ARGS__)
#define RCUTILS_LOG_INFO_ONCE_NAMED(name, ...)                                                     \
    RCLC_RCUTILS_LOG_ONCE_NAMED_(RCUTILS_LOG_SEVERITY_INFO, (name), __VA_ARGS__)
#define RCUTILS_LOG_WARN_ONCE_NAMED(name, ...)                                                     \
    RCLC_RCUTILS_LOG_ONCE_NAMED_(RCUTILS_LOG_SEVERITY_WARN, (name), __VA_ARGS__)
#define RCUTILS_LOG_ERROR_ONCE_NAMED(name, ...)                                                    \
    RCLC_RCUTILS_LOG_ONCE_NAMED_(RCUTILS_LOG_SEVERITY_ERROR, (name), __VA_ARGS__)
#define RCUTILS_LOG_FATAL_ONCE_NAMED(name, ...)                                                    \
    RCLC_RCUTILS_LOG_ONCE_NAMED_(RCUTILS_LOG_SEVERITY_FATAL, (name), __VA_ARGS__)

#ifdef __cplusplus
}
#endif

#endif /* collision guard */
#endif /* NROS_RCUTILS_COMPAT_H */
