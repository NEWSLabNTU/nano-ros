// GitHub #7472 -- OSQP's board configuration on the host. One argument picks
// the case `just check osqp` runs it for:
//
//   bound     the arena is the size derived from the stated dimensions: an
//             MPC-shaped problem (n inputs, m = 2n bounds and rate bounds, P
//             dense upper triangle -- Autoware's lateral MPC is this shape) sets
//             up and solves with polishing, twenty times after cost and bound
//             updates, with no heap call; c_int is 32 bits; the timer reads the
//             platform clock and `time_limit` stops a solve; and thirty random
//             sparsity patterns of the same dimensions each set up and solve in
//             the same arena (the bound holds for any pattern).
//   measured  the arena is an override at the measured peak: the MPC problem
//             still sets up and solves with polishing and no heap call.
//   undersize the arena is too small: osqp_setup fails, nothing reaches the
//             heap, and the error names the arena's size and what it needs.
//   sweep     every allocation of a setup and a polished solve made to fail in
//             turn (built with AddressSanitizer and UBSan): a failed setup
//             returns OSQP_MEM_ALLOC_ERROR with no workspace, a failed polish
//             returns the solved, unpolished result, and neither leaves anything
//             taken or touches the heap.
//   budget    a failed polish inside a time limit: with a clock that advances a
//             fixed step per read, the solve (failed polish plus the unpolished
//             finish) ends within a few steps of the limit, not a second limit.
//
// Prints the arena's peak for the MPC problem, which is how a measured size is
// found.
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

#include "nros_osqp_arena.h"
#include "osqp.h"
#include "rclc/log.h"

extern "C" {
void* __real_malloc(size_t);
void* __real_calloc(size_t, size_t);
void* __real_realloc(void*, size_t);
void __real_free(void*);
uint64_t __real_nros_platform_clock_ns(void);

static bool g_watch;
static long g_heap;
static long g_clock;

void* __wrap_malloc(size_t s) {
    if (g_watch) g_heap++;
    return __real_malloc(s);
}
void* __wrap_calloc(size_t a, size_t b) {
    if (g_watch) g_heap++;
    return __real_calloc(a, b);
}
void* __wrap_realloc(void* p, size_t s) {
    if (g_watch) g_heap++;
    return __real_realloc(p, s);
}
void __wrap_free(void* p) {
    if (g_watch && p) g_heap++;
    __real_free(p);
}
// With g_step set, a fake clock that advances g_step ns per read.
static uint64_t g_step;
static uint64_t g_fake;
uint64_t __wrap_nros_platform_clock_ns(void) {
    g_clock++;
    if (g_step) {
        g_fake += g_step;
        return g_fake;
    }
    return __real_nros_platform_clock_ns();
}

// Nothing registers an RMW backend here; the runtime asks for this hook.
void nros_app_register_backends(void) {}
}

static int g_fail;
#define CHECK(cond, ...)                                                                           \
    do {                                                                                           \
        if (!(cond)) {                                                                             \
            std::printf("FAIL: " __VA_ARGS__);                                                     \
            std::printf("\n");                                                                     \
            g_fail = 1;                                                                            \
        }                                                                                          \
    } while (0)

static std::string g_errors;
static void sink(void*, rcl_log_severity_t sev, const char*, size_t, const char* msg,
                 size_t msg_len, const char*, size_t, uint32_t, uint64_t) {
    if (sev >= RCLC_LOG_SEVERITY_ERROR) {
        g_errors.append(msg, msg_len);
        g_errors += "\n";
    }
}

struct Problem {
    c_int n, m;
    std::vector<c_float> Px, Ax, q, l, u;
    std::vector<c_int> Pi, Pp, Ai, Ap;
    csc P{}, A{};
    OSQPData d{};
    void wire() {
        P = csc{(c_int)Px.size(), n, n, Pp.data(), Pi.data(), Px.data(), -1};
        A = csc{(c_int)Ax.size(), m, n, Ap.data(), Ai.data(), Ax.data(), -1};
        d = OSQPData{n, m, &P, &A, q.data(), l.data(), u.data()};
    }
};

// P dense upper triangle; A = [I; D]: input bounds, then rate bounds.
static Problem mpc(c_int n) {
    Problem p;
    p.n = n;
    p.m = 2 * n;
    for (c_int j = 0; j < n; j++) {
        p.Pp.push_back((c_int)p.Px.size());
        for (c_int i = 0; i <= j; i++) {
            p.Pi.push_back(i);
            p.Px.push_back(i == j ? 4.0 + j : 1.0 / (1 + j - i));
        }
    }
    p.Pp.push_back((c_int)p.Px.size());
    for (c_int j = 0; j < n; j++) {
        p.Ap.push_back((c_int)p.Ax.size());
        p.Ai.push_back(j);
        p.Ax.push_back(1.0);
        p.Ai.push_back(n + j);
        p.Ax.push_back(1.0);
        if (j + 1 < n) {
            p.Ai.push_back(n + j + 1);
            p.Ax.push_back(-1.0);
        }
    }
    p.Ap.push_back((c_int)p.Ax.size());
    p.q.assign(n, -1.0);
    for (c_int i = 0; i < n; i++) {
        p.l.push_back(-0.6);
        p.u.push_back(0.6);
    }
    for (c_int i = 0; i < n; i++) {
        p.l.push_back(-0.1);
        p.u.push_back(0.1);
    }
    p.wire();
    return p;
}

// The MPC problem's P, and an A of the same size whose nonzeros sit at random.
static Problem random_pattern(c_int n, c_int m, size_t anz, uint32_t seed) {
    Problem p = mpc(n);
    std::vector<char> used((size_t)n * (size_t)m, 0);
    uint32_t s = seed * 2654435761u + 1u;
    size_t placed = 0;
    while (placed < anz) {
        s = s * 1664525u + 1013904223u;
        size_t cell = (s >> 8) % used.size();
        if (!used[cell]) {
            used[cell] = 1;
            placed++;
        }
    }
    p.Ai.clear();
    p.Ax.clear();
    p.Ap.clear();
    for (c_int j = 0; j < n; j++) {
        p.Ap.push_back((c_int)p.Ax.size());
        for (c_int i = 0; i < m; i++) {
            if (used[(size_t)j * (size_t)m + (size_t)i]) {
                p.Ai.push_back(i);
                s = s * 1664525u + 1013904223u;
                p.Ax.push_back(0.5 + (double)((s >> 8) % 1000) / 1000.0);
            }
        }
    }
    p.Ap.push_back((c_int)p.Ax.size());
    p.wire();
    return p;
}

static OSQPSettings settings() {
    OSQPSettings st;
    osqp_set_default_settings(&st);
    st.verbose = 0;
    st.polish = 1; // autoware_osqp_interface's default
    st.warm_start = 1;
    return st;
}

// Set up, solve with polishing, then twenty updates and solves; heap watched.
static void solve_mpc(const char* what) {
    Problem p = mpc(NROS_TEST_OSQP_N);
    OSQPSettings st = settings();
    OSQPWorkspace* w = nullptr;
    g_heap = 0;
    g_watch = true;
    c_int rc = osqp_setup(&w, &p.d, &st);
    CHECK(rc == 0, "%s: osqp_setup returned %d", what, (int)rc);
    if (rc != 0) {
        g_watch = false;
        return;
    }
    osqp_solve(w);
    CHECK(w->info->status_val == OSQP_SOLVED, "%s: status %s", what, w->info->status);
    CHECK(w->info->status_polish == 1, "%s: polishing did not succeed (%d)", what,
          (int)w->info->status_polish);
    for (int r = 0; r < 20; r++) {
        p.q[0] = -1.0 - 0.01 * r;
        osqp_update_lin_cost(w, p.q.data());
        osqp_update_bounds(w, p.l.data(), p.u.data());
        osqp_solve(w);
    }
    CHECK(w->info->status_val == OSQP_SOLVED, "%s: status after updates %s", what, w->info->status);
    osqp_cleanup(w);
    g_watch = false;
    CHECK(g_heap == 0, "%s: OSQP made %ld heap calls", what, g_heap);
    CHECK(nros_osqp_arena_in_use() == 0, "%s: %lu bytes still taken after osqp_cleanup", what,
          (unsigned long)nros_osqp_arena_in_use());
    std::printf("%s: n=%d m=%d, arena peak %lu of %lu bytes, no heap call\n", what, (int)p.n,
                (int)p.m, (unsigned long)nros_osqp_arena_peak(),
                (unsigned long)nros_osqp_arena_capacity());
}

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "bound";
    rclc_log_add_sink(sink, nullptr);
    CHECK(sizeof(c_int) == 4, "c_int is %d bytes; the board configuration's is 4",
          (int)sizeof(c_int));

    if (std::strcmp(mode, "undersize") == 0) {
        Problem p = mpc(NROS_TEST_OSQP_N);
        OSQPSettings st = settings();
        OSQPWorkspace* w = nullptr;
        g_heap = 0;
        g_watch = true;
        c_int rc = osqp_setup(&w, &p.d, &st);
        g_watch = false;
        CHECK(rc != 0, "osqp_setup succeeded in an arena of %lu bytes",
              (unsigned long)nros_osqp_arena_capacity());
        CHECK(nros_osqp_arena_failures() > 0, "no allocation failed");
        CHECK(g_heap == 0, "a failed setup made %ld heap calls", g_heap);
        std::string cap = std::to_string(nros_osqp_arena_capacity());
        for (const char* want : {"OSQP's arena of", "is too small", "needs at least",
                                 "for any problem of the stated dimensions",
                                 "Raise NROS_OSQP_ARENA_BYTES or unset it"}) {
            CHECK(g_errors.find(want) != std::string::npos, "the error lacks '%s':\n%s", want,
                  g_errors.c_str());
        }
        CHECK(g_errors.find(cap + " bytes") != std::string::npos,
              "the error does not name the arena's size (%s bytes):\n%s", cap.c_str(),
              g_errors.c_str());
        std::printf("undersize: osqp_setup refused in %s bytes: %s", cap.c_str(), g_errors.c_str());
        return g_fail;
    }

    if (std::strcmp(mode, "sweep") == 0) {
        // Count the allocation points: a setup and one polished solve.
        size_t before = nros_osqp_arena_allocations();
        size_t setup_n = 0;
        {
            Problem p = mpc(NROS_TEST_OSQP_N);
            OSQPSettings st = settings();
            OSQPWorkspace* w = nullptr;
            CHECK(osqp_setup(&w, &p.d, &st) == 0, "sweep: the unfailed setup failed");
            setup_n = nros_osqp_arena_allocations() - before;
            osqp_solve(w);
            osqp_cleanup(w);
        }
        size_t total = nros_osqp_arena_allocations() - before;
        int setup_ok = 0, solve_ok = 0;
        for (size_t k = 1; k <= total; k++) {
            Problem p = mpc(NROS_TEST_OSQP_N);
            OSQPSettings st = settings();
            OSQPWorkspace* w = reinterpret_cast<OSQPWorkspace*>(&p); // must be cleared
            size_t failures = nros_osqp_arena_failures();
            g_heap = 0;
            g_watch = true;
            nros_osqp_arena_inject_failure(k);
            c_int rc = osqp_setup(&w, &p.d, &st);
            if (k <= setup_n) {
                CHECK(rc == OSQP_MEM_ALLOC_ERROR, "sweep k=%zu (setup): rc %d", k, (int)rc);
                CHECK(w == OSQP_NULL, "sweep k=%zu (setup): the workspace was not cleared", k);
                if (rc == OSQP_MEM_ALLOC_ERROR && w == OSQP_NULL) setup_ok++;
            } else {
                CHECK(rc == 0, "sweep k=%zu (solve): setup rc %d", k, (int)rc);
                if (rc == 0) {
                    osqp_solve(w);
                    bool ok = w->info->status_val == OSQP_SOLVED && w->info->status_polish == -1;
                    CHECK(ok, "sweep k=%zu (solve): status %s, polish %d", k, w->info->status,
                          (int)w->info->status_polish);
                    if (ok) solve_ok++;
                }
            }
            if (w && rc == 0) osqp_cleanup(w);
            g_watch = false;
            nros_osqp_arena_inject_failure(0);
            CHECK(nros_osqp_arena_failures() == failures + 1, "sweep k=%zu: %zu failures, not 1", k,
                  nros_osqp_arena_failures() - failures);
            CHECK(nros_osqp_arena_in_use() == 0, "sweep k=%zu: %zu bytes left taken", k,
                  nros_osqp_arena_in_use());
            CHECK(g_heap == 0, "sweep k=%zu: %ld heap calls", k, g_heap);
        }
        std::printf("sweep: %zu allocation points (%zu in setup): %d setups failed cleanly, "
                    "%d solves finished unpolished\n",
                    total, setup_n, setup_ok, solve_ok);
        std::printf(g_fail ? "osqp board configuration: FAILED\n"
                           : "osqp board configuration: OK\n");
        return g_fail;
    }

    if (std::strcmp(mode, "budget") == 0) {
        const uint64_t step = 1000000; // 1 ms a read
        g_step = step;
        // What an unpolished solve under a generous limit reads.
        long unpolished;
        {
            Problem p = mpc(NROS_TEST_OSQP_N);
            OSQPSettings st = settings();
            st.polish = 0;
            st.time_limit = 1000.0;
            OSQPWorkspace* w = nullptr;
            CHECK(osqp_setup(&w, &p.d, &st) == 0, "budget: setup failed");
            g_clock = 0;
            osqp_solve(w);
            unpolished = g_clock;
            osqp_cleanup(w);
        }
        // The same solve with polishing, a limit of just that much time, and the
        // polish's first allocation failing.
        Problem p = mpc(NROS_TEST_OSQP_N);
        OSQPSettings st = settings();
        double limit = (double)(unpolished + 2) * (double)step / 1e9;
        st.time_limit = limit;
        OSQPWorkspace* w = nullptr;
        CHECK(osqp_setup(&w, &p.d, &st) == 0, "budget: setup failed");
        if (w) {
            uint64_t t0 = g_fake;
            nros_osqp_arena_inject_failure(1);
            osqp_solve(w);
            nros_osqp_arena_inject_failure(0);
            double spent = (double)(g_fake - t0) / 1e9;
            double slack = 8.0 * (double)step / 1e9;
            CHECK(w->info->status_polish == -1, "budget: polish %d, not -1",
                  (int)w->info->status_polish);
            CHECK(w->info->status_val == OSQP_TIME_LIMIT_REACHED ||
                      w->info->status_val == OSQP_SOLVED,
                  "budget: status %s", w->info->status);
            CHECK(spent <= limit + slack, "budget: the solve took %.3f s against a %.3f s limit",
                  spent, limit);
            CHECK(st.time_limit == limit && w->settings->time_limit == limit,
                  "budget: the time limit was not restored");
            std::printf("budget: limit %.3f s, the failed polish and its unpolished finish took "
                        "%.3f s; status %s, polish %d\n",
                        limit, spent, w->info->status, (int)w->info->status_polish);
            osqp_cleanup(w);
        }
        g_step = 0;
        std::printf(g_fail ? "osqp board configuration: FAILED\n"
                           : "osqp board configuration: OK\n");
        return g_fail;
    }

    solve_mpc(mode);
    if (std::strcmp(mode, "bound") == 0) {
        // The timer: a solve reads the platform clock, and a limit stops it.
        Problem p = mpc(NROS_TEST_OSQP_N);
        OSQPSettings st = settings();
        st.time_limit = 1e-9;
        st.max_iter = 100000000;
        st.eps_abs = 1e-14;
        st.eps_rel = 1e-14;
        st.polish = 0;
        OSQPWorkspace* w = nullptr;
        c_int rc = osqp_setup(&w, &p.d, &st);
        CHECK(rc == 0, "time limit: osqp_setup returned %d", (int)rc);
        if (rc == 0) {
            g_clock = 0;
            osqp_solve(w);
            CHECK(g_clock > 0, "a solve did not read the platform clock");
            CHECK(w->info->status_val == OSQP_TIME_LIMIT_REACHED,
                  "time limit: status %s after %d iterations", w->info->status, (int)w->info->iter);
            std::printf("time limit: %s after %d iterations, %ld clock reads\n", w->info->status,
                        (int)w->info->iter, g_clock);
            osqp_cleanup(w);
        }
        // Any sparsity pattern of the stated dimensions fits the derived arena.
        size_t anz = mpc(NROS_TEST_OSQP_N).Ax.size();
        size_t worst = 0;
        int ok = 0;
        for (uint32_t t = 1; t <= 30; t++) {
            Problem r = random_pattern(NROS_TEST_OSQP_N, NROS_TEST_OSQP_M, anz, t);
            OSQPSettings rs = settings();
            OSQPWorkspace* rw = nullptr;
            g_watch = true;
            g_heap = 0;
            size_t before = nros_osqp_arena_peak();
            (void)before;
            c_int rrc = osqp_setup(&rw, &r.d, &rs);
            if (rrc == 0) {
                osqp_solve(rw);
                osqp_cleanup(rw);
                ok++;
            }
            g_watch = false;
            CHECK(rrc == 0, "random pattern %u: osqp_setup returned %d", (unsigned)t, (int)rrc);
            CHECK(g_heap == 0, "random pattern %u: %ld heap calls", (unsigned)t, g_heap);
            if (nros_osqp_arena_peak() > worst) worst = nros_osqp_arena_peak();
        }
        CHECK(nros_osqp_arena_failures() == 0, "%lu allocations failed in the derived arena",
              (unsigned long)nros_osqp_arena_failures());
        std::printf("random patterns: %d of 30 set up and solved, arena peak %lu of %lu bytes\n",
                    ok, (unsigned long)worst, (unsigned long)nros_osqp_arena_capacity());
    }
    std::printf(g_fail ? "osqp board configuration: FAILED\n" : "osqp board configuration: OK\n");
    return g_fail;
}
