/* nros_osqp_memory.h -- OSQP's OSQP_CUSTOM_MEMORY header on a board image.
 *
 * OSQP's configured header includes this file when it is built with custom
 * memory, and its glob_opts.h then uses whatever `c_malloc`, `c_calloc`,
 * `c_realloc` and `c_free` name. They name the fixed arena of
 * nros_osqp_arena.h.
 */
#ifndef NROS_OSQP_MEMORY_H
#define NROS_OSQP_MEMORY_H

#include "nros_osqp_arena.h"

#define c_malloc nros_osqp_malloc
#define c_calloc nros_osqp_calloc
#define c_realloc nros_osqp_realloc
#define c_free nros_osqp_free

#endif /* NROS_OSQP_MEMORY_H */
