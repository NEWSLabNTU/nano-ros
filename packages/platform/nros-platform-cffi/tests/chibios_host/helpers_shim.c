/*
 * GitHub #7725 -- linkable names for the ChibiOS port's `static inline`
 * helpers, so `tests/c_port_chibios_helpers.rs` can call them. Each wrapper
 * forwards unchanged: the code under test is the header's.
 */
#include "chibios_context.h"

uint64_t nros_chibios_test_extend_ticks(uint32_t now, uint32_t* last, uint64_t* high);
uint32_t nros_chibios_test_map_priority(int32_t nros_prio, uint32_t host_ceiling);
uint32_t nros_chibios_test_lowprio(void);
uint32_t nros_chibios_test_normalprio(void);

uint64_t nros_chibios_test_extend_ticks(uint32_t now, uint32_t* last, uint64_t* high) {
    return nros_chibios_extend_ticks(now, last, high);
}

uint32_t nros_chibios_test_map_priority(int32_t nros_prio, uint32_t host_ceiling) {
    return (uint32_t)nros_chibios_map_priority(nros_prio, (tprio_t)host_ceiling);
}

uint32_t nros_chibios_test_lowprio(void) {
    return (uint32_t)LOWPRIO;
}

uint32_t nros_chibios_test_normalprio(void) {
    return (uint32_t)NORMALPRIO;
}
