// GitHub #7472 -- OSQP reached the way autoware_osqp_interface reaches it:
// `#include "osqp/osqp.h"`, `c_int` / `c_float`, `osqp_setup`, `osqp_solve`,
// `osqp_update_lin_cost`, `osqp_update_bounds`, `osqp_update_P`,
// `osqp_update_A` and `osqp_cleanup`. Solves OSQP's own demo QP against its known answer, and holds the
// stated allocation behaviour: setup allocates, solve and the updates do not
// while polishing is off, and polishing allocates on every solve.
//
// Built by `just check osqp` (packages/api/nros-cpp/tests/compile/osqp-find/).
// Every allocation is counted through the linker's --wrap.

#include <cmath>
#include <cstdio>
#include <cstdlib>

#include "osqp/osqp.h"

extern "C" {
void *__real_malloc(size_t);
void *__real_calloc(size_t, size_t);
void *__real_realloc(void *, size_t);
void __real_free(void *);
static long g_allocs;
void *__wrap_malloc(size_t s) {
    ++g_allocs;
    return __real_malloc(s);
}
void *__wrap_calloc(size_t a, size_t b) {
    ++g_allocs;
    return __real_calloc(a, b);
}
void *__wrap_realloc(void *p, size_t s) {
    ++g_allocs;
    return __real_realloc(p, s);
}
void __wrap_free(void *p) { __real_free(p); }
}

// osqp_port_setup.cpp.
OSQPWorkspace *nros_osqp_port_setup(int polish);

namespace {
int g_failures = 0;

void expect(bool ok, const char *what) {
    if (!ok) {
        std::fprintf(stderr, "FAIL: %s\n", what);
        ++g_failures;
    }
}

bool near(c_float a, c_float b) { return std::fabs(a - b) < 1e-3; }

// OSQP's demo: minimize 1/2 x'Px + q'x subject to l <= Ax <= u, with
// P = [[4,1],[1,2]], q = [1,1], A = [[1,1],[1,0],[0,1]], l = [1,0,0],
// u = [1,0.7,0.7]. Known solution x = (0.3, 0.7).
void solve_demo(int polish) {
    long before = g_allocs;
    OSQPWorkspace *work = nros_osqp_port_setup(polish);
    expect(work != nullptr, "osqp_setup returned a workspace");
    if (work == nullptr) {
        return;
    }
    expect(g_allocs > before, "osqp_setup allocates its workspace on the heap");

    before = g_allocs;
    expect(osqp_solve(work) == 0, "osqp_solve returns 0");
    const long solve_allocs = g_allocs - before;
    expect(work->info->status_val == OSQP_SOLVED, "the demo QP is solved");
    expect(near(work->solution->x[0], 0.3) && near(work->solution->x[1], 0.7),
           "x = (0.3, 0.7)");

    // An MPC cycle: new cost and bounds, the same matrices with new values.
    c_float q[2] = {2.0, 1.0};
    c_float l[3] = {1.0, 0.0, 0.0};
    c_float u[3] = {1.0, 0.7, 0.7};
    c_float px[3] = {4.0, 1.0, 2.0};
    c_float ax[4] = {1.0, 1.0, 1.0, 1.0};
    before = g_allocs;
    for (int cycle = 0; cycle < 10; ++cycle) {
        osqp_update_lin_cost(work, q);
        osqp_update_bounds(work, l, u);
        osqp_update_P(work, px, OSQP_NULL, 3);
        osqp_update_A(work, ax, OSQP_NULL, 4);
        osqp_solve(work);
    }
    const long cycle_allocs = g_allocs - before;
    // q = (2, 1) makes x0 dearer: x0 + x1 = 1 with x1 <= 0.7 keeps
    // x = (0.3, 0.7), now pressed against the bound.
    expect(work->info->status_val == OSQP_SOLVED, "the updated QP is solved");
    expect(near(work->solution->x[0], 0.3) && near(work->solution->x[1], 0.7),
           "the updated QP's x = (0.3, 0.7)");

    if (polish == 0) {
        expect(solve_allocs == 0, "osqp_solve allocates nothing with polishing off");
        expect(cycle_allocs == 0,
               "osqp_update_* and osqp_solve allocate nothing with polishing off");
    } else {
        expect(solve_allocs > 0, "osqp_solve allocates with polishing on (as documented)");
    }
    std::printf("polish=%d: setup ok, first solve %ld allocations, 10 cycles %ld allocations\n",
                polish, solve_allocs, cycle_allocs);
    osqp_cleanup(work);
}
} // namespace

int main() {
    // Humble's build: 64-bit indices and doubles.
    expect(sizeof(c_int) == 8, "c_int is 64-bit, as Humble's osqp_vendor builds it");
    expect(sizeof(c_float) == 8, "c_float is double");
    solve_demo(0);
    solve_demo(1);
    if (g_failures != 0) {
        std::fprintf(stderr, "%d check(s) failed\n", g_failures);
        return 1;
    }
    std::printf("osqp: every check passes\n");
    return 0;
}
