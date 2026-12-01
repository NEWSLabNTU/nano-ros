---
guideline: 135
title: On a host-sim RTOS, a host library's threads never enter a kernel service
category: B
status: active
source: []
gate: convention
nets: []
incidents:
- 1750
- 1237
- 1769
since: 2026-12
---

# GL-0135 — On a host-sim RTOS, a host library's threads never enter a kernel service

## Rule

On a host-simulated RTOS board (threadx-linux, freertos-posix), a host
library's own threads (Cyclone's) never call a kernel service; the platform seam
routes or refuses them.

## Why

They are not kernel threads: on threadx-linux one call leaks the port's
mutex and the kernel wedges in about 2 s (issues 1750, 1237, 1769).
