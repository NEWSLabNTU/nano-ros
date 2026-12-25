/**
 * @file call_site.h
 * @brief Record where the C code creates each entity.
 *
 * Rust entities record the line that created them; these macros give C the
 * same, for timers first. A timer's init call is where its callback and
 * period are given, so it is the line a census names, as a Rust
 * `create_timer` is. Each macro wraps the creating function of the same name:
 * it stages the caller's `__FILE__` and `__LINE__` with
 * rclc_set_call_site() and then calls the function, which takes the pair
 * at its entry. The census files it as the timer callback's `source`, as it
 * does a Rust callback's.
 *
 * A macro that names its own function does not expand again inside its own
 * expansion, so the function is still called, and its address is still
 * taken, by the plain name.
 *
 * Define `RCLC_NO_CALL_SITE_MACROS` before including `<rclc/rclc.h>` to leave
 * the functions unwrapped.
 *
 * Included last by `<rclc/rclc.h>`, after every declaration and inline
 * function of the C API, so none of those bodies is wrapped.
 */

#ifndef RCLC_DETAIL_CALL_SITE_H
#define RCLC_DETAIL_CALL_SITE_H

/* On where a census is taken: a host Linux build, the only place the
 * recorder exists (`metadata-mode` is posix + native only). Elsewhere the
 * macros are off, so firmware carries no `__FILE__` strings and no host
 * paths; the timer's two fields stay NULL and 0. `RCLC_RECORD_CALL_SITES`
 * turns them on anywhere. */
#if !defined(RCLC_NO_CALL_SITE_MACROS) &&                                                          \
    (defined(RCLC_RECORD_CALL_SITES) || (defined(__linux__) && !defined(__ZEPHYR__)))

#define rclc_timer_init_default(...)                                                               \
    (rclc_set_call_site(__FILE__, __LINE__), rclc_timer_init_default(__VA_ARGS__))
#define rclc_timer_init_default2(...)                                                              \
    (rclc_set_call_site(__FILE__, __LINE__), rclc_timer_init_default2(__VA_ARGS__))
#define rclc_timer_init_with_info(...)                                                             \
    (rclc_set_call_site(__FILE__, __LINE__), rclc_timer_init_with_info(__VA_ARGS__))
#define rcl_timer_init(...) (rclc_set_call_site(__FILE__, __LINE__), rcl_timer_init(__VA_ARGS__))
#define rcl_timer_init2(...) (rclc_set_call_site(__FILE__, __LINE__), rcl_timer_init2(__VA_ARGS__))

#endif /* call-site macros on */

#endif /* RCLC_DETAIL_CALL_SITE_H */
