/*
 * GitHub #7725 -- a host stand-in for ChibiOS RT's `<ch.h>`, for the helper
 * test `tests/c_port_chibios_helpers.rs` alone.
 *
 * `nros-platform-chibios/src/chibios_context.h` needs exactly the names below
 * and nothing that runs. The values are ChibiOS RT 7.0.x's (`chschd.h` in the
 * 21.11 stable line, the one ArduPilot tracks); `tprio_t` is the 32-bit type
 * that line selects on a 32-bit core. Nothing else of the kernel is declared,
 * so a helper that reaches for more fails to compile here instead of passing
 * against a guess.
 */
#ifndef NROS_CHIBIOS_HOST_CH_H
#define NROS_CHIBIOS_HOST_CH_H

#include <stdint.h>

typedef uint32_t tprio_t;

#define LOWPRIO ((tprio_t)2)
#define NORMALPRIO ((tprio_t)128)
#define HIGHPRIO ((tprio_t)255)

#endif /* NROS_CHIBIOS_HOST_CH_H */
