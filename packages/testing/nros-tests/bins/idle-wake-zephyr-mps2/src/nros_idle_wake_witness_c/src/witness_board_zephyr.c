/// @file witness_board_zephyr.c
/// @brief The idle-wake witness's measurement on Zephyr (mps2/an385).
///
/// Counted from Zephyr's user tracing hooks (`CONFIG_TRACING_USER`): every
/// switch-in of the executor's thread, and of those the wakes, a switch-in
/// whose preceding switch-out left the thread blocked, and of those the rx
/// wakes, a wake with a LAN9118 receive interrupt since the thread's last wake.
/// The last receive interrupt (IPSR naming its IRQ) is stamped on the 25 MHz
/// cycle counter. Built only inside a Zephyr build (see CMakeLists.txt).

#include <zephyr/devicetree.h>
#include <zephyr/kernel.h>
#include <zephyr/kernel_structs.h>
#include <cmsis_core.h>

#include "witness_board.h"

/* The LAN9118's IRQ line; the exception number is 16 above it. */
#define ETH_IRQ DT_IRQN(DT_NODELABEL(eth0))

/* The executor's thread, learned when the window opens, and the switch-in
 * count of that thread while the window is open. Written from the
 * scheduler's switch-in hook, so plain volatiles: the hook runs with
 * interrupts locked on a single-core Cortex-M3. */
static struct k_thread* volatile exec_thread;
static volatile uint32_t switch_ins;
static volatile uint32_t wakes;
/* The wakes with a receive interrupt since the last wake: a frame arrived, so
 * the wake may have a cause on the link. Since the last WAKE, not since the
 * block: Zephyr's network RX thread hands a frame to the socket after its
 * interrupt, so a frame whose interrupt lands while the executor still runs
 * can signal it after it blocks (measured: a wake with no interrupt while
 * blocked, and one in the run before). Each interrupt explains one wake at
 * most, so a thread that re-wakes on one frame still counts as stray. */
static volatile uint32_t rx_wakes;
/* The receive interrupts while the window is open, blocked or not: the
 * link's own rate, which bounds `rx_wakes` from above. */
static volatile uint32_t rx_irqs;
static volatile bool window_open;
/* Whether the executor thread's last switch-out left it blocked, and whether
 * a receive interrupt has come since its last wake. */
static volatile bool exec_blocked;
static volatile bool rx_since_wake;

#ifdef _THREAD_SLEEPING
#define WITNESS_BLOCKED_STATES (_THREAD_PENDING | _THREAD_SUSPENDED | _THREAD_SLEEPING)
#else
#define WITNESS_BLOCKED_STATES (_THREAD_PENDING | _THREAD_SUSPENDED)
#endif

void sys_trace_thread_switched_out_user(void) {
    if (window_open && k_current_get() == exec_thread) {
        exec_blocked = (k_current_get()->base.thread_state & WITNESS_BLOCKED_STATES) != 0;
    }
}

void sys_trace_thread_switched_in_user(void) {
    if (window_open && k_current_get() == exec_thread) {
        switch_ins++;
        if (exec_blocked) {
            wakes++;
            if (rx_since_wake) {
                rx_wakes++;
            }
            exec_blocked = false;
            rx_since_wake = false;
        }
    }
}

/* The cycle count at the last LAN9118 receive interrupt. */
static volatile uint32_t last_eth_cyc;
static volatile bool eth_seen;

void sys_trace_isr_enter_user(void) {
    if ((__get_IPSR() & 0x1FFu) == 16u + (uint32_t)ETH_IRQ) {
        last_eth_cyc = k_cycle_get_32();
        eth_seen = true;
        if (window_open) {
            rx_irqs++;
            rx_since_wake = true;
        }
    }
}

int64_t witness_board_now_us(void) {
    return (int64_t)k_ticks_to_us_floor64(k_uptime_ticks());
}

void witness_board_open_window(void) {
    exec_thread = k_current_get();
    switch_ins = 0;
    wakes = 0;
    rx_wakes = 0;
    rx_irqs = 0;
    exec_blocked = false;
    rx_since_wake = false;
    window_open = true;
}

uint32_t witness_board_close_window(void) {
    window_open = false;
    return switch_ins;
}

uint32_t witness_board_wakes(void) {
    return wakes;
}

uint32_t witness_board_rx_wakes(void) {
    return rx_wakes;
}

uint32_t witness_board_rx_irqs(void) {
    return rx_irqs;
}

bool witness_board_arrival_us(uint32_t* us) {
    uint32_t now = k_cycle_get_32();
    if (!eth_seen) {
        return false;
    }
    *us = k_cyc_to_us_floor32(now - last_eth_cyc);
    return true;
}
