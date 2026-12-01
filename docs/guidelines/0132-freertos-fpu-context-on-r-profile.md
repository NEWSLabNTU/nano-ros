---
guideline: 132
title: FreeRTOS on an A/R-profile port saves the FPU context per task
category: B
status: active
source: []
gate:
- freertos-fpu-context
nets: []
incidents:
- 997
since: 2026-12
---

# GL-0132 — FreeRTOS on an A/R-profile port saves the FPU context per task

## Rule

FreeRTOS on an A/R-profile port (the Cortex-R52 boards) sets
`configUSE_TASK_FPU_SUPPORT 2`, and `configFPU_D32` goes on `freertos_config`,
never in the header.

## Why

Without it hard-float tasks clobber each other's d-registers, which does not
look like an FPU bug (Cyclone stamped `tsched = 0` and went silent). `portASM.S`
cannot see a header define (issue 0997).
