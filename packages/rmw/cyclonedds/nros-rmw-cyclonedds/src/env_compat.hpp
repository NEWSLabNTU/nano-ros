// env_compat.hpp — this backend's environment reads, through <nros/env.h>.
//
// phase-370 W4 gave the backend's reads one spelling, ~~`env_lookup`~~, because
// `std::getenv` does not compile on the arm-none-eabi cross (`-ffreestanding`,
// so `__STDC_HOSTED__` is 0 and newlib's `<stdlib.h>` declares no `getenv`).
// RFC-0140 D11 (phase-581 W15) replaced that spelling with the one reader:
// every variable this backend reads (`CYCLONEDDS_URI`,
// `NROS_CYCLONEDDS_SKIP_PREFIX`, `NROS_CYCLONEDDS_MATCH_TIMEOUT_MS`,
// `NROS_GRAPH_DUMP` and the retired spellings) goes through `nros_env_get`,
// and the warnings about them through `nros_env_warn_once` on logger
// `nros.env`. `<nros/env.h>` answers NULL inline where the target has no
// environment (freestanding, Zephyr, anything but a Linux or NuttX process),
// so the call sites need no guard of their own and nothing is referenced at
// link time there.
//
// Still its own header, NOT `internal.hpp`: it is included by
// `topic_prefix.hpp`, which test TUs use with no CycloneDDS headers on their
// include path. `<nros/env.h>` pulls in `<stddef.h>` and `<stdint.h>` only.

#ifndef NROS_RMW_CYCLONEDDS_ENV_COMPAT_HPP
#define NROS_RMW_CYCLONEDDS_ENV_COMPAT_HPP

#include <nros/env.h>

#include "cyclonedds_env.h"  // this package's rows (RFC-0140 D5)

#endif  // NROS_RMW_CYCLONEDDS_ENV_COMPAT_HPP
