/**
 * @file assert.h
 * @brief `<rcutils/assert.h>` at upstream's include path.
 *
 * rcutils' assertion macros, as a ported package uses them:
 * `RCUTILS_ASSERT(cond)` and `RCUTILS_ASSERT_MSG(cond, ...)` check `cond` as
 * the C library's `assert` does (nothing under `NDEBUG`), and `RCUTILS_BREAK()`
 * does nothing. A target with no `<assert.h>` (a freestanding build) gets no-op
 * assertions.
 *
 * Deliberately NOT upstream's include guard, and it refuses to compile beside
 * the real rcutils `<rcutils/assert.h>`.
 */

#ifndef NROS_UPSTREAM_PATH_RCUTILS_ASSERT_H
#define NROS_UPSTREAM_PATH_RCUTILS_ASSERT_H

#if defined(RCUTILS__ASSERT_H_)
#error "nano-ros's <rcutils/assert.h> collides with the real rcutils header: both define \
the rcutils assertion names. Include one. If you are building against a real ROS 2 \
rcutils, drop nano-ros's include directory from this target."
#else

#if defined(__has_include)
#if __has_include(<assert.h>)
#define NROS_RCUTILS_HAVE_ASSERT_H 1
#endif
#endif

#if defined(NROS_RCUTILS_HAVE_ASSERT_H)
#include <assert.h>
#define RCUTILS_ASSERT(cond) assert(cond)
#define RCUTILS_ASSERT_MSG(cond, ...) assert(cond)
#else
#define RCUTILS_ASSERT(cond) ((void)0)
#define RCUTILS_ASSERT_MSG(cond, ...) ((void)0)
#endif
#define RCUTILS_BREAK() ((void)0)

#endif /* collision guard */
#endif /* NROS_UPSTREAM_PATH_RCUTILS_ASSERT_H */
