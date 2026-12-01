---
guideline: 146
title: A configure-time emitter puts its tool in `CMAKE_CONFIGURE_DEPENDS`
category: A
status: active
source: []
gate:
- codegen-tool-reconfigure
nets: []
incidents:
- 1018
- 1360
since: 2026-12
---

# GL-0146 — A configure-time emitter puts its tool in `CMAKE_CONFIGURE_DEPENDS`

## Rule

A file emitted at configure time (`execute_process`) registers its tool
through `nros_codegen_tool_reconfigure()`, and the emitted version
(`codegen_version.rs`) is a freshness input too.

## Why

`execute_process` has already run by the time ninja decides anything, so
without the edge a CLI rebuild left museum generated code (issue 1018), and a
persistent store workspace outlived the checkout that configured it (issue
1360).
