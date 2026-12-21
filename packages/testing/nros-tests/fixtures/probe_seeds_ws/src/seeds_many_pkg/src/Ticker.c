/*
 * GitHub #7402 -- a C component holding 40 timer callbacks.
 *
 * Each timer holds one executor callback slot. One instance fits the 64-slot
 * floor the metadata probe and the census host build start from; the launch
 * file starts two, so the image needs more than 64 and its entity inventory
 * derives that. The census host build must take the derived count: at the
 * 64 floor the second instance's timers find the callback table full
 * (`ExecutorFull`) and no census is taken.
 */
#include <stdint.h>

#include <rclc/rclc.h>

#define SEEDS_MANY_TIMERS 40

typedef struct {
    rcl_timer_t timers[SEEDS_MANY_TIMERS];
} ticker_t;

static void on_tick(rcl_timer_t* timer, int64_t last_call_time) {
    (void)timer;
    (void)last_call_time;
}

static rcl_ret_t ticker_configure(rcl_node_t* node, rclc_executor_t* executor, ticker_t* self) {
    (void)node;
    for (int i = 0; i < SEEDS_MANY_TIMERS; i++) {
        self->timers[i] = rcl_get_zero_initialized_timer();
        rcl_ret_t rc = rclc_timer_init_default(&self->timers[i], NULL, 20ULL * 1000000ULL, on_tick);
        if (rc != RCL_RET_OK) {
            return rc;
        }
        rc = rclc_executor_add_timer(executor, &self->timers[i]);
        if (rc != RCL_RET_OK) {
            return rc;
        }
    }
    return RCL_RET_OK;
}

RCLC_C_COMPONENT(ticker_t, ticker_configure)
