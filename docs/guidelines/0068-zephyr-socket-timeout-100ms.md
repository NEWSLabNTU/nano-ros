---
guideline: 68
title: Keep the Zephyr zenoh socket timeout at 100 ms
category: B
status: active
source: []
gate: convention
nets: []
incidents: []
since: 2026-12
---

# GL-0068 — Keep the Zephyr zenoh socket timeout at 100 ms

## Rule

On Zephyr, `Z_CONFIG_SOCKET_TIMEOUT` stays 100 ms, and an image whose
publisher and subscriber share it sets `Z_FEATURE_LOCAL_SUBSCRIBER=1`.

## Why

Zephyr's zsock serializes send and receive per descriptor: a 5 s timeout
starves transmit until the lease dies. Without local subscribers an in-image
publisher never reaches its own subscriber.
