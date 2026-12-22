/* nros_osqp_arena.h -- the fixed memory OSQP uses on a board image.
 *
 * On an RTOS or bare-metal image nano-ros builds OSQP with its memory hooks
 * (`c_malloc`, `c_calloc`, `c_realloc`, `c_free`) pointed at one fixed block,
 * reserved at build time in `.bss`, `NROS_OSQP_ARENA_BYTES` long. Nothing comes
 * from the heap: `osqp_setup` takes the solver's workspace from the block,
 * `osqp_cleanup` gives it back, and a polished solve takes its scratch from the
 * same block and returns it before `osqp_solve` returns.
 *
 * When the block is too small, the call that asked fails cleanly: `osqp_setup`
 * returns `OSQP_MEM_ALLOC_ERROR`, and a polished `osqp_solve` returns the
 * unpolished result (`status_polish` is -1) within any time limit set; nothing
 * is left taken. The arena logs an error naming its size and the
 * least it would need to go on. OSQP stops at the first failed allocation, so
 * that figure is a lower bound: raise the size and set up again, or measure the
 * peak of the same problem on a host build of the board configuration
 * (`nros_osqp_arena_peak`).
 */
#ifndef NROS_OSQP_ARENA_H
#define NROS_OSQP_ARENA_H

#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/** The arena's size in bytes: NROS_OSQP_ARENA_BYTES. */
size_t nros_osqp_arena_capacity(void);

/** Bytes taken now, block headers included. */
size_t nros_osqp_arena_in_use(void);

/** The end of the highest block ever taken: the least size this arena could
 *  have had for everything asked of it so far (first fit makes the same choices
 *  in any arena at least this large). A measured NROS_OSQP_ARENA_BYTES is this
 *  figure after a setup and a polished solve of the image's own problem. */
size_t nros_osqp_arena_peak(void);

/** How many allocations have failed because the arena was full. */
size_t nros_osqp_arena_failures(void);

/** How many allocations have been asked of the arena, failed ones included. */
size_t nros_osqp_arena_allocations(void);

/** Makes the k-th allocation from now fail as if the arena were full (k = 1 is
 *  the next one; 0 cancels). For testing how a caller copes with a failure at a
 *  given point. */
void nros_osqp_arena_inject_failure(size_t k);

/** The arena's memory hooks, which OSQP's `c_malloc` family names on a board
 *  image. Each behaves as its C library namesake. */
void* nros_osqp_malloc(size_t size);
void* nros_osqp_calloc(size_t count, size_t size);
void* nros_osqp_realloc(void* ptr, size_t size);
void nros_osqp_free(void* ptr);

#ifdef __cplusplus
}
#endif

#endif /* NROS_OSQP_ARENA_H */
