/*
 * nros-board-nucleo-h753zi-chibios -- the board's C side.
 *
 * ChibiOS's startup (crt0_v7m.S) calls the image's `main`; the image calls
 * `nros_chibios_board_init` first, which starts the HAL and the kernel and
 * makes `main` the kernel's main thread. The platform port never does this
 * itself (it runs inside a host that owns `main`), so a board does.
 *
 * Console: USART3, the Nucleo-144's ST-LINK virtual COM port (PD8/PD9, set up
 * by ChibiOS's ST_NUCLEO144_H743ZI board file), 115200 8N1 by the serial
 * driver's default. The Renode twin puts the same UART in a file.
 *
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

#include <stddef.h>
#include <stdint.h>

#include "ch.h"
#include "hal.h"

/*
 * The kernel options a host firmware runs this port on (GitHub #7694): the
 * board's chconf.h mirrors them, and these guards keep it from drifting to a
 * default config, which would test something no host runs.
 */
#if CH_CFG_USE_CONDVARS != FALSE
#error "chconf.h: CH_CFG_USE_CONDVARS must be FALSE (the host kernel has no condvars)"
#endif
#if CH_CFG_ST_RESOLUTION != 32
#error "chconf.h: CH_CFG_ST_RESOLUTION must be 32 (the host kernel's systime wraps)"
#endif
#if CH_CFG_ST_FREQUENCY != 1000000
#error "chconf.h: CH_CFG_ST_FREQUENCY must be 1000000 (1 MHz, as the host kernel)"
#endif
#if CH_CFG_USE_TIMESTAMP != TRUE
#error "chconf.h: CH_CFG_USE_TIMESTAMP must be TRUE (the 64-bit clock reads it)"
#endif
#if CH_CFG_USE_MUTEXES_RECURSIVE != TRUE
#error "chconf.h: CH_CFG_USE_MUTEXES_RECURSIVE must be TRUE"
#endif

/*
 * Start the HAL and the kernel with the system time at `start` ticks. The
 * system time IS the system timer's counter (TIM2, tickless), and the kernel
 * reads it first in chSysInit, so writing the counter between the two starts
 * the whole kernel -- virtual timers and the 64-bit timestamp alike -- there.
 * A conformance image starts it a few seconds before 2^32 to cross a wrap.
 */
void nros_chibios_board_init_at(uint32_t start) {
    halInit();
    STM32_ST_TIM->CNT = start;
    chSysInit();
    sdStart(&SD3, NULL);
}

void nros_chibios_board_init(void) {
    halInit();
    chSysInit();
    sdStart(&SD3, NULL);
}

/* The kernel's 32-bit system time, in ticks (1 MHz). */
uint32_t nros_chibios_raw_ticks(void) {
    return (uint32_t)chVTGetSystemTimeX();
}

void nros_chibios_console_write(const uint8_t *buf, size_t len) {
    if (len != 0) {
        (void)sdWrite(&SD3, buf, len);
    }
}

/* Park the main thread for good once the image has said what it had to. */
void nros_chibios_park(void) {
    for (;;) {
        chThdSleepMilliseconds(1000);
    }
}
