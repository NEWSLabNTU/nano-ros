---
guideline: 66
title: On an RTOS, register backends by an explicit call
category: B
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0066 — On an RTOS, register backends by an explicit call

## Rule

On Zephyr, native_sim and the RTOS targets, backend registration is an
explicit call, never a POSIX-style constructor section. A pure-Rust image
depends on the real backend crate and references it directly.

## Why

Constructor sections do not run there. Without a direct reference,
rustc's staticlib dead-code elimination drops the dependency's `#[no_mangle]`
export: the symbol is in the rlib and absent from the `.a`.
