/**
 * @file allocator.h
 * @brief `<rcutils/allocator.h>` at upstream's include path.
 *
 * The rcutils logging and allocator calls a ported package makes, mapped onto
 * nano-ros logging: see `<rclc/detail/rcutils_compat.h>` for what is here, how
 * it maps and its envelope. Both rcutils paths reach that one header, so one
 * declaration never has two spellings.
 *
 * Deliberately NOT upstream's include guard: the compat header refuses to
 * compile beside the real rcutils by testing that guard.
 */

#ifndef NROS_UPSTREAM_PATH_RCUTILS_ALLOCATOR_H
#define NROS_UPSTREAM_PATH_RCUTILS_ALLOCATOR_H

#include "rclc/detail/rcutils_compat.h"

#endif /* NROS_UPSTREAM_PATH_RCUTILS_ALLOCATOR_H */
