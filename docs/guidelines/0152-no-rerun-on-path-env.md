---
guideline: 152
title: Never `rerun-if-env-changed` on a path variable; watch the content
category: B
status: active
source: []
gate:
- path-env-fingerprints
nets: []
incidents:
- 491
- 1708
since: 2026-12
---

# GL-0152 — Never `rerun-if-env-changed` on a path variable; watch the content

## Rule

A build script never declares `cargo:rerun-if-env-changed` on a
path-valued variable; it resolves the path through
`nros_build_paths::{env_or_repo_path,env_path,watch_path}` and watches the
content.

## Why

cargo compares an env value as text, and one directory has three spellings
here, so siblings sharing a fingerprint namespace rebuilt the board chain forever
(issue 0491). The rule has two producers: Rust literals and the
`rerun_if_env_changed` lists in `config/*/nros-platform.toml` (issue 1708).
