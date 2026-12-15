/// @file LoggingSmoke.c
/// @brief One C log record at every severity, most with arguments, from an
/// image built in the compact log format.
///
/// In that format a `RCLC_LOG_*` call sends an index and its raw arguments;
/// the host finds the format string in the image's ELF. The host test decodes
/// the console against this image and expects the finished text. The fatal
/// record comes last: the test stops reading at it.

#include <stdint.h>

#include <rclc/log.h>
#include <rclc/rclc.h>

typedef struct {
    int unused;
} logging_smoke_t;

static rcl_ret_t logging_smoke_configure(rcl_node_t* node, rclc_executor_t* executor,
                                         logging_smoke_t* self) {
    (void)node;
    (void)executor;
    (void)self;
    rclc_logger_t logger = rclc_log_get_logger("smoke_c");
    rclc_logger_set_level(logger, RCLC_LOG_SEVERITY_TRACE);

    RCLC_LOG_TRACE(logger, "trace payload");
    RCLC_LOG_DEBUG(logger, "debug payload %d", -7);
    RCLC_LOG_INFO(logger, "info payload %s", "text argument");
    RCLC_LOG_WARN(logger, "warn payload %u of %lu", 3u, (unsigned long)40000u);
    RCLC_LOG_ERROR(logger, "error payload 0x%08lx", (unsigned long)0xBEEFu);
    RCLC_LOG_FATAL(logger, "fatal payload %c%%", 'z');
    return RCL_RET_OK;
}

RCLC_C_COMPONENT(logging_smoke_t, logging_smoke_configure)
