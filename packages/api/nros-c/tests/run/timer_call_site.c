/* GitHub #7731 -- a C timer remembers the line that created it.
 *
 * Rust records where each entity was created; `<rclc/detail/call_site.h>`
 * gives C the same by wrapping the init verbs in macros that stage the
 * caller's `__FILE__` and `__LINE__`. The timer keeps them, and a census files
 * them as the timer's `source`.
 *
 * Compile-AND-RUN: the defect this pins is a value, not a signature. A macro
 * that staged nothing, or an init that forgot to keep the stage, compiles and
 * links all the same. So each init verb is called through its macro and the
 * timer is read back. A call that names the function without the macro (a
 * parenthesised name) must keep NO location, and must not inherit a stale
 * one. No executor or backend: init alone fills the handle.
 */

#include <rclc/rclc.h>

#include <stdio.h>
#include <string.h>

static int failures;

/* The archive's support init names this hook; nothing here opens a session. */
void nros_app_register_backends(void);
void nros_app_register_backends(void) {}

static void cb(rcl_timer_t* timer, int64_t last_call_time) {
    (void)timer;
    (void)last_call_time;
}

static void expect_site(const char* what, const rcl_timer_t* t, unsigned line) {
    const char* file = t->source_file;
    size_t n = file ? strlen(file) : 0;
    const char* tail = "timer_call_site.c";
    size_t m = strlen(tail);
    if (!file || n < m || strcmp(file + n - m, tail) != 0 || t->source_line != line) {
        fprintf(stderr, "FAIL %s: source %s:%u, want ...%s:%u\n", what, file ? file : "(null)",
                t->source_line, tail, line);
        failures++;
    }
}

int main(void) {
    rcl_timer_t a = rcl_get_zero_initialized_timer();
    unsigned line_a = __LINE__ + 1;
    rcl_ret_t ret = rclc_timer_init_default(&a, NULL, 1000000, cb);
    if (ret != RCL_RET_OK) {
        fprintf(stderr, "FAIL init_default: %d\n", (int)ret);
        return 1;
    }
    expect_site("rclc_timer_init_default", &a, line_a);

    rcl_timer_t b = rcl_get_zero_initialized_timer();
    unsigned line_b = __LINE__ + 1;
    ret = rclc_timer_init_default2(&b, NULL, 1000000, cb, false);
    if (ret != RCL_RET_OK) {
        fprintf(stderr, "FAIL init_default2: %d\n", (int)ret);
        return 1;
    }
    expect_site("rclc_timer_init_default2", &b, line_b);

    /* A parenthesised name is the function, not the macro: no stage. */
    rcl_timer_t c = rcl_get_zero_initialized_timer();
    ret = (rclc_timer_init_default)(&c, NULL, 1000000, cb);
    if (ret != RCL_RET_OK) {
        fprintf(stderr, "FAIL plain init: %d\n", (int)ret);
        return 1;
    }
    if (c.source_file != NULL || c.source_line != 0) {
        fprintf(stderr, "FAIL plain init kept a location: %s:%u\n", c.source_file, c.source_line);
        failures++;
    }

    /* A refused init consumes its stage, so the next plain call gets none. */
    rcl_timer_t d = rcl_get_zero_initialized_timer();
    (void)rclc_timer_init_default(&d, NULL, 0, cb); /* period 0: refused */
    rcl_timer_t e = rcl_get_zero_initialized_timer();
    (void)(rclc_timer_init_default)(&e, NULL, 1000000, cb);
    if (e.source_file != NULL) {
        fprintf(stderr, "FAIL a refused init's stage reached the next call: %s:%u\n", e.source_file,
                e.source_line);
        failures++;
    }

    if (failures) {
        return 1;
    }
    printf("timer_call_site: OK\n");
    return 0;
}
