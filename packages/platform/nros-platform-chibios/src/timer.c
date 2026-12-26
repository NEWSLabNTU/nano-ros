/*
 * GitHub #7725 -- ChibiOS RT implementation of the canonical timer ABI
 * declared in `<nros/platform_timer.h>`.
 *
 * Backed by virtual timers: `chVTSet` for a one-shot, `chVTSetContinuous`
 * for a periodic, `chVTReset` to stop. A virtual timer's callback runs in
 * interrupt context with the kernel locked, so the nano-ros callback may call
 * only I-class services; `nros_platform_wake_signal_from_isr` (and the plain
 * signal, which detects the held lock) is the one it needs.
 *
 * Because the callback runs under the kernel lock and the port is
 * single-core, a `chVTReset` that has returned has also drained the callback:
 * none can be running, and none can start. That is the drain `destroy` owes
 * its caller before `user_data` may be freed.
 */

#include <nros/platform_timer.h>

#include <ch.h>

#include <stddef.h>
#include <stdint.h>

typedef struct {
    virtual_timer_t vt;
    nros_platform_timer_callback_t callback;
    void* user_data;
    /** Set by the first expiry; read under the kernel lock. */
    volatile uint8_t fired;
} nros_chibios_timer_t;

static void nros_chibios_timer_trampoline(virtual_timer_t* vtp, void* p) {
    (void)vtp;
    nros_chibios_timer_t* t = (nros_chibios_timer_t*)p;
    t->fired = 1u;
    t->callback(t->user_data);
}

/* Microseconds to an interval, rounded up, at least one tick, and at most
 * TIME_MAX_INTERVAL: a 32-bit microsecond count at 1 MHz reaches 0xFFFFFFFF,
 * which as an interval is TIME_INFINITE. */
static sysinterval_t nros_chibios_us_to_interval(uint32_t us) {
    uint64_t ticks = ((uint64_t)us * (uint64_t)CH_CFG_ST_FREQUENCY + 999999u) / 1000000u;
    if (ticks > (uint64_t)TIME_MAX_INTERVAL) {
        ticks = (uint64_t)TIME_MAX_INTERVAL;
    }
    if (ticks == 0u) {
        ticks = 1u;
    }
    return (sysinterval_t)ticks;
}

static void* nros_chibios_timer_create(uint32_t value_us, int periodic,
                                       nros_platform_timer_callback_t callback, void* user_data) {
    if (callback == NULL || value_us == 0u) {
        return NULL;
    }
    nros_chibios_timer_t* t = (nros_chibios_timer_t*)nros_platform_alloc(sizeof(*t));
    if (t == NULL) {
        return NULL;
    }
    t->callback = callback;
    t->user_data = user_data;
    t->fired = 0u;
    chVTObjectInit(&t->vt);
    const sysinterval_t delay = nros_chibios_us_to_interval(value_us);
    if (periodic) {
        chVTSetContinuous(&t->vt, delay, nros_chibios_timer_trampoline, t);
    } else {
        chVTSet(&t->vt, delay, nros_chibios_timer_trampoline, t);
    }
    return t;
}

void* nros_platform_timer_create_periodic(uint32_t period_us,
                                          nros_platform_timer_callback_t callback,
                                          void* user_data) {
    return nros_chibios_timer_create(period_us, 1, callback, user_data);
}

void* nros_platform_timer_create_oneshot(uint32_t timeout_us,
                                         nros_platform_timer_callback_t callback, void* user_data) {
    return nros_chibios_timer_create(timeout_us, 0, callback, user_data);
}

void nros_platform_timer_destroy(void* handle) {
    if (handle == NULL) {
        return;
    }
    nros_chibios_timer_t* t = (nros_chibios_timer_t*)handle;
    /* Resets only an armed timer, so a fired one-shot or a cancelled timer is
     * fine here. */
    chVTReset(&t->vt);
    nros_platform_dealloc(t);
}

/* 1 when the timer was armed and had never fired, so the cancel prevented its
 * callback; 0 when it had already fired or was not armed (a fired one-shot,
 * a second cancel). */
int8_t nros_platform_timer_cancel(void* handle) {
    if (handle == NULL) {
        return -1;
    }
    nros_chibios_timer_t* t = (nros_chibios_timer_t*)handle;
    chSysLock();
    const bool armed = chVTIsArmedI(&t->vt);
    if (armed) {
        chVTDoResetI(&t->vt);
    }
    const uint8_t fired = t->fired;
    chSysUnlock();
    return (armed && fired == 0u) ? 1 : 0;
}
