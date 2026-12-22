/**
 * @file logging_macros.h
 * @brief `<rcutils/logging_macros.h>` at upstream's include path.
 *
 * The rcutils level macros (`RCUTILS_LOG_WARN`, `RCUTILS_LOG_WARN_NAMED`,
 * `RCUTILS_LOG_WARN_ONCE`, ...), mapped onto nano-ros logging: see
 * `<rclc/detail/rcutils_compat.h>` for what is here, how it maps and its
 * envelope. Every rcutils path reaches that one header, so one declaration
 * never has two spellings.
 *
 * Deliberately NOT upstream's include guard: the compat header refuses to
 * compile beside the real rcutils by testing that guard.
 */

#ifndef NROS_UPSTREAM_PATH_RCUTILS_LOGGING_MACROS_H
#define NROS_UPSTREAM_PATH_RCUTILS_LOGGING_MACROS_H

#include "rclc/detail/rcutils_compat.h"

#endif /* NROS_UPSTREAM_PATH_RCUTILS_LOGGING_MACROS_H */
