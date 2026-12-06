---
guideline: 67
title: Never pin a ROS domain id to a literal in a conf
category: C
status: active
source: []
gate:
- cyclone-domain-not-pinned
- literal-domain-id
nets: []
incidents: []
since: 2026-12
---

# GL-0067 — Never pin a ROS domain id to a literal in a conf

## Rule

`CONFIG_NROS_CYCLONEDDS_DOMAIN_ID` follows `NROS_DOMAIN_ID`; a conf never
pins it to a literal. The domain is compile-time on embedded (Kconfig, the
example's `config.toml`) and a runtime environment value on native.

## Why

The phase-180 split-brain silently ran every Cyclone image on domain 0.

## How to apply

Cyclone fixture pairs bake distinct domains (50–58) so their discovery can
run in parallel (GL-0032).
