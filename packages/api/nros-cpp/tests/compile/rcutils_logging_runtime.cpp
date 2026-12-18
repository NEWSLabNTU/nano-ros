// GitHub #7080 -- what nano-ros's `rcutils/logging.h` and `rcutils/allocator.h`
// answer, for the calls Autoware makes (autoware_utils_logging's
// LoggerLevelConfigure and the MPC controller's log writer). A RUN: exits
// non-zero counting wrong answers. `just check cpp-runtime` runs it.
//
// Parity: compiled with NROS_RCUTILS_UPSTREAM and linked against ROS Humble's
// own librcutils, this file passes there too (measured, g++ 11), so each check
// is a statement about upstream's behaviour. Negative controls, measured on
// `rclc/detail/rcutils_compat.h`: a case-sensitive name match fails the "info"
// and "Warn" cases; ignoring the empty logger name fails both default-level
// checks; dropping the location's line fails "emitted line".

#include <rcutils/allocator.h>
#include <rcutils/logging.h>

#include <stdio.h>
#include <string.h>

#ifndef NROS_RCUTILS_UPSTREAM
extern "C" {
#include "stub_rmw_backend.h"
}
// The archive's backend hook; nothing here creates an entity.
extern "C" void nros_app_register_backends(void);
extern "C" void nros_app_register_backends(void) {
    (void)nros_stub_rmw_register();
}
#endif

namespace {

int failures = 0;

void expect_int(const char* what, long got, long want) {
    if (got != want) {
        ++failures;
        fprintf(stderr, "FAIL %s: got %ld, want %ld\n", what, got, want);
    }
}

void expect_true(const char* what, bool got, bool want) {
    expect_int(what, got ? 1 : 0, want ? 1 : 0);
}

// One captured record, from whichever output path this build has.
struct Captured {
    int count = 0;
    int severity = -1;
    char name[64] = {};
    char message[128] = {};
    long line = -1;
} captured;

void capture(int severity, const char* name, long line, const char* message) {
    ++captured.count;
    captured.severity = severity;
    snprintf(captured.name, sizeof captured.name, "%s", name ? name : "");
    snprintf(captured.message, sizeof captured.message, "%s", message ? message : "");
    captured.line = line;
}

#ifdef NROS_RCUTILS_UPSTREAM
#include <stdarg.h>
void upstream_handler(const rcutils_log_location_t* location, int severity, const char* name,
                      rcutils_time_point_value_t, const char* format, va_list* args) {
    char buf[128];
    vsnprintf(buf, sizeof buf, format, *args);
    capture(severity, name, location ? static_cast<long>(location->line_number) : -1, buf);
}
void install_capture() {
    rcutils_logging_set_output_handler(upstream_handler);
}
#else
void nros_sink(void*, rcl_log_severity_t severity, const char* name, size_t name_len,
               const char* message, size_t message_len, const char*, size_t, uint32_t line,
               uint64_t) {
    // Length-delimited strings: copy them out NUL-terminated.
    char n[64];
    char m[128];
    snprintf(n, sizeof n, "%.*s", static_cast<int>(name_len), name);
    snprintf(m, sizeof m, "%.*s", static_cast<int>(message_len), message);
    capture(static_cast<int>(severity), n, static_cast<long>(line), m);
}
void install_capture() {
    rclc_log_add_sink(nros_sink, nullptr);
}
#endif

} // namespace

int main() {
    RCUTILS_LOGGING_AUTOINIT;
    install_capture();

    // The allocator LoggerLevelConfigure passes along.
    const rcutils_allocator_t alloc = rcutils_get_default_allocator();

    // Severity names, case-insensitive.
    struct {
        const char* text;
        int want;
    } names[] = {{"UNSET", RCUTILS_LOG_SEVERITY_UNSET}, {"DEBUG", RCUTILS_LOG_SEVERITY_DEBUG},
                 {"info", RCUTILS_LOG_SEVERITY_INFO},   {"Warn", RCUTILS_LOG_SEVERITY_WARN},
                 {"error", RCUTILS_LOG_SEVERITY_ERROR}, {"FATAL", RCUTILS_LOG_SEVERITY_FATAL}};
    for (const auto& n : names) {
        int severity = -1;
        expect_int(n.text, rcutils_logging_severity_level_from_string(n.text, alloc, &severity),
                   RCUTILS_RET_OK);
        expect_int(n.text, severity, n.want);
    }
    int severity = 123;
    expect_int("from_string(bogus)",
               rcutils_logging_severity_level_from_string("bogus", alloc, &severity),
               RCUTILS_RET_LOGGING_SEVERITY_STRING_INVALID);
    expect_int("from_string(WARNING)",
               rcutils_logging_severity_level_from_string("WARNING", alloc, &severity),
               RCUTILS_RET_LOGGING_SEVERITY_STRING_INVALID);
    expect_int("from_string(empty)",
               rcutils_logging_severity_level_from_string("", alloc, &severity),
               RCUTILS_RET_LOGGING_SEVERITY_STRING_INVALID);
    expect_int("from_string(NULL)",
               rcutils_logging_severity_level_from_string(nullptr, alloc, &severity),
               RCUTILS_RET_INVALID_ARGUMENT);
    expect_int("from_string(out NULL)",
               rcutils_logging_severity_level_from_string("INFO", alloc, nullptr),
               RCUTILS_RET_INVALID_ARGUMENT);

    // Levels by name, and inheritance through dotted names.
    expect_true("unset logger, DEBUG",
                rcutils_logging_logger_is_enabled_for("planner", RCUTILS_LOG_SEVERITY_DEBUG),
                false);
    expect_true("unset logger, INFO",
                rcutils_logging_logger_is_enabled_for("planner", RCUTILS_LOG_SEVERITY_INFO), true);
    expect_int("set planner DEBUG",
               rcutils_logging_set_logger_level("planner", RCUTILS_LOG_SEVERITY_DEBUG),
               RCUTILS_RET_OK);
    expect_true("planner, DEBUG",
                rcutils_logging_logger_is_enabled_for("planner", RCUTILS_LOG_SEVERITY_DEBUG), true);
    expect_true("planner.mpc inherits, DEBUG",
                rcutils_logging_logger_is_enabled_for("planner.mpc", RCUTILS_LOG_SEVERITY_DEBUG),
                true);
    expect_int("set planner.mpc ERROR",
               rcutils_logging_set_logger_level("planner.mpc", RCUTILS_LOG_SEVERITY_ERROR),
               RCUTILS_RET_OK);
    expect_true("planner.mpc own level, WARN",
                rcutils_logging_logger_is_enabled_for("planner.mpc", RCUTILS_LOG_SEVERITY_WARN),
                false);
    expect_true("planner unaffected, DEBUG",
                rcutils_logging_logger_is_enabled_for("planner", RCUTILS_LOG_SEVERITY_DEBUG), true);
    expect_int("unset planner.mpc",
               rcutils_logging_set_logger_level("planner.mpc", RCUTILS_LOG_SEVERITY_UNSET),
               RCUTILS_RET_OK);
    expect_true("planner.mpc inherits again, DEBUG",
                rcutils_logging_logger_is_enabled_for("planner.mpc", RCUTILS_LOG_SEVERITY_DEBUG),
                true);

    // The empty name is the default level every unset logger follows.
    expect_int("set default WARN", rcutils_logging_set_logger_level("", RCUTILS_LOG_SEVERITY_WARN),
               RCUTILS_RET_OK);
    expect_true("other logger under default WARN, INFO",
                rcutils_logging_logger_is_enabled_for("control", RCUTILS_LOG_SEVERITY_INFO), false);
    expect_true("other logger under default WARN, WARN",
                rcutils_logging_logger_is_enabled_for("control", RCUTILS_LOG_SEVERITY_WARN), true);
    expect_true("NULL name follows the default, INFO",
                rcutils_logging_logger_is_enabled_for(nullptr, RCUTILS_LOG_SEVERITY_INFO), false);
    expect_true("planner keeps its own level, DEBUG",
                rcutils_logging_logger_is_enabled_for("planner", RCUTILS_LOG_SEVERITY_DEBUG), true);
    expect_int("restore default INFO",
               rcutils_logging_set_logger_level("", RCUTILS_LOG_SEVERITY_INFO), RCUTILS_RET_OK);
    expect_int("set_logger_level(NULL)",
               rcutils_logging_set_logger_level(nullptr, RCUTILS_LOG_SEVERITY_INFO),
               RCUTILS_RET_INVALID_ARGUMENT);

    // rcutils_log: a record the logger's level filters never reaches output,
    // and one it passes arrives with its name, line and formatted text.
    const rcutils_log_location_t location{"main", __FILE__, 4242};
    rcutils_log(&location, RCUTILS_LOG_SEVERITY_DEBUG, "control", "filtered %d", 1);
    expect_int("filtered record", captured.count, 0);
    const char text[] = "steer 0.25 rad, extra";
    rcutils_log(&location, RCUTILS_LOG_SEVERITY_WARN, "control", "%.*s", 15, text);
    expect_int("emitted record", captured.count, 1);
    expect_int("emitted severity", captured.severity, RCUTILS_LOG_SEVERITY_WARN);
    expect_int("emitted line", captured.line, 4242);
    expect_true("emitted name", strcmp(captured.name, "control") == 0, true);
    expect_true("emitted text", strcmp(captured.message, "steer 0.25 rad,") == 0, true);
    if (strcmp(captured.message, "steer 0.25 rad,") != 0) {
        fprintf(stderr, "  text was [%s]\n", captured.message);
    }

    if (failures != 0) {
        fprintf(stderr, "rcutils logging: %d check(s) failed\n", failures);
        return 1;
    }
    printf("rcutils logging: every answer matches\n");
    return 0;
}
