---
guideline: 77
title: A file under `cmake/toolchain/` is never renamed away or deleted
category: A
status: active
source: []
gate:
- toolchain-paths-persist
nets: []
incidents: []
since: 2026-12
---

# GL-0077 — A file under `cmake/toolchain/` is never renamed away or deleted

## Rule

A file under `cmake/toolchain/` is never renamed away or deleted. A rename
keeps the old name as a one-line forward listed in
`.config/cmake-toolchain-paths.txt`.

## Why

A build directory re-includes the toolchain path recorded in its
`CMakeSystem.cmake` on every reconfigure, whatever `-DCMAKE_TOOLCHAIN_FILE`
says (PR #3500 stranded every NuttX build directory).
