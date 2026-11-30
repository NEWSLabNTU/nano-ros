---
id: 3051
title: "No board or image route adds a Zephyr module (such as hal_nxp) that the workspace manifest omits"
status: resolved
type: bug
severity: medium
area: [cli, boards, zephyr]
related: [phase-578]
found: 2026-11-30
resolved: 2026-11-30
resolved_in: "fix/out-of-tree-board-zephyr"
---

## What happens

A Zephyr board whose HAL is not in nano-ros's west allowlist (`hal_nxp` left
it) cannot state the module it needs. Measured by NXP 175, main 79cc597954,
mr_canhubk3/s32k344 on Zephyr 3.7.2. Without the module:

```text
fatal error: nxp/s32/S32K344-172MQFP-pinctrl.h: No such file or directory
```

The obvious spelling is refused:

```text
Error: --cmake-args: -DZEPHYR_EXTRA_MODULES=... is refused: nros build passes ZEPHYR_EXTRA_MODULES itself (the nano-ros Zephyr module)
```

The only working route is `-DEXTRA_ZEPHYR_MODULES=<nano-ros checkout>;<ws>/modules/hal/nxp`
in the image's `cmake_args`, which restates the nano-ros module by hand
(Zephyr's `zephyr_get` reads `EXTRA_ZEPHYR_MODULES` first), and hard-codes
the checkout path.

## Direction

The board descriptor (`[board.zephyr]`) or the image states extra modules,
and `nros build` appends them to the `ZEPHYR_EXTRA_MODULES` it already
passes. The modules are located like any source (the west workspace's
`modules/…`, or a named path), never as a literal in `cmake_args`.

## Acceptance

The mr_canhubk3 image builds with its HAL stated in the descriptor or the
image, and no `cmake_args`.

## Fix

`[board.zephyr] modules = ["modules/hal/nxp"]`, each relative to the west
workspace, joins the `ZEPHYR_EXTRA_MODULES` that `nros build` passes, on the
generated and the owned road alike. A stated module the workspace lacks is
refused, naming the directory and the remedy (measured on host 241, which
has no `hal_nxp`). The `cmake_args` refusal now points at the key, and the
Zephyr platform guide documents it.
