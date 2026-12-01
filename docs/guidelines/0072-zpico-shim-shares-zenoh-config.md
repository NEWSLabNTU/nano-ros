---
guideline: 72
title: The zpico shim and zenoh-pico build from one generated config
category: B
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0072 — The zpico shim and zenoh-pico build from one generated config

## Rule

The zpico C shim and the zenoh-pico library are compiled against the same
generated zenoh config. After a zpico config change, rebuild the fixtures that
embed the shim.

## Why

Feature-gated struct fields (`Z_FEATURE_LOCAL_QUERYABLE` …) make two units
built with different configs a silent ABI break. `build_c_shim` injects
`ZENOH_GENERIC` and the OUT_DIR config for this.
