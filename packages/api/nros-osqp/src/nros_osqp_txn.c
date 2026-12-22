/* nros_osqp_txn.c -- osqp_setup and osqp_solve on a board image.
 *
 * OSQP's own two functions are compiled as nros_osqp_upstream_setup and
 * nros_osqp_upstream_solve (Findosqp renames them in osqp.c alone), and these
 * take their place, so a caller's code is unchanged. Each runs OSQP's inside an
 * arena transaction (nros_osqp_txn.h): OSQP 0.6.2 dereferences the NULL a failed
 * allocation returns at about a third of its allocation points, so here a
 * failure unwinds to the wrapper instead, which gives back every block the call
 * took and reports the failure:
 *
 * - osqp_setup returns OSQP_MEM_ALLOC_ERROR, with *workp set to OSQP_NULL.
 * - osqp_solve allocates only to polish. A failed polish is finished unpolished:
 *   OSQP's solve runs again with polishing off, which allocates nothing,
 *   starting from where the iterations stopped, and status_polish is -1. When
 *   settings->time_limit is set, that run gets only the time the call has left,
 *   so a failed polish cannot stretch a control cycle; if none is left it stops
 *   after one iteration, and the status says the time limit was reached.
 *
 * The arena also logs each failure, naming its sizes.
 */
#include <setjmp.h>
#include <stdint.h>

#include "nros_osqp_txn.h"
#include "osqp.h"

uint64_t nros_platform_clock_ns(void);

c_int nros_osqp_upstream_setup(OSQPWorkspace** workp, const OSQPData* data,
                               const OSQPSettings* settings);
c_int nros_osqp_upstream_solve(OSQPWorkspace* work);

/* The least positive limit: OSQP reads 0 as "no limit". */
#define NROS_OSQP_NO_TIME_LEFT 1e-12

c_int osqp_setup(OSQPWorkspace** workp, const OSQPData* data, const OSQPSettings* settings) {
    jmp_buf env;
    c_int rc;
    if (setjmp(env) != 0) {
        nros_osqp_txn_rollback();
        if (workp) {
            *workp = OSQP_NULL;
        }
        return OSQP_MEM_ALLOC_ERROR;
    }
    nros_osqp_txn_begin(&env);
    rc = nros_osqp_upstream_setup(workp, data, settings);
    nros_osqp_txn_end();
    return rc;
}

c_int osqp_solve(OSQPWorkspace* work) {
    jmp_buf env;
    uint64_t start = 0;
    c_int rc;
    if (work && work->settings && work->settings->time_limit > 0) {
        start = nros_platform_clock_ns();
    }
    if (setjmp(env) != 0) {
        c_int polish = work->settings->polish;
        c_float limit = work->settings->time_limit;
        nros_osqp_txn_rollback();
        if (limit > 0) {
            c_float left = limit - (c_float)(nros_platform_clock_ns() - start) / 1e9;
            work->settings->time_limit = left > 0 ? left : NROS_OSQP_NO_TIME_LEFT;
        }
        work->settings->polish = 0;
        rc = nros_osqp_upstream_solve(work);
        work->settings->polish = polish;
        work->settings->time_limit = limit;
        work->info->status_polish = -1;
        return rc;
    }
    nros_osqp_txn_begin(&env);
    rc = nros_osqp_upstream_solve(work);
    nros_osqp_txn_end();
    return rc;
}
