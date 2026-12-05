---
id: 2926
title: "Adding a QoS contract to a C or C++ image grows its executor arena by ~28 KB for two action endpoints the arena already held"
status: resolved
resolved: 2026-12-05
resolved_in: "the model road's merge folds a declared action's probe-seen parts into the action"
type: bug
area: [sizing, cmake, memory, book]
severity: medium
related: [2927, 2768, 2425, 1522]
found: 2026-11-24
---

## What happens

The tutorial's "tell the build what you need" chapter adds a
`system.contract.yaml` to the sensor workspace (two `depth: 1` rows) and says
static RAM falls. On the C and C++ tracks it RISES by ~36 KB of `bss`. Most of
that is the executor arena.

Measured on `main` at `cdb14ab4ab`. The C track of the book replayed to the
end of that chapter (installed track, qemu variant, `mps2-an385-freertos`,
release images). `nros-mem-report.py --baseline`, before vs after the
contract:

| | before | after | delta |
| --- | --- | --- | --- |
| `bss` | 1,221,512 | 1,257,312 | +35,800 |
| `__nros_executor_storage` | 83,680 | 111,952 | +28,272 |
| `SMALL_PAYLOADS` | 12,288 | 16,384 | +4,096 |
| `static_subscriber_storage::SLOTS` | 3,072 | 4,096 | +1,024 |
| `SERVICE_BUFFERS` | 14,256 | 15,228 | +972 |
| `g_sessions` | 89,448 | 90,112 | +664 |

The C++ track has the same shape (+36,032 `bss`, from the book's own probe run of all three tracks). The Rust track does
not: +2,336 `bss`, of which +3,072 is issue 2927.

The configure lines say where the arena term comes from:

```text
before: entity inventory DERIVED from 6 components -- 18 entities, 15 executor callback slots -> NROS_EXECUTOR_MAX_CBS, 0 of them action-sized -> NROS_EXECUTOR_ACTION_CLIENTS
after:  entity inventory DERIVED from 6 components -- 20 entities, 17 executor callback slots -> NROS_EXECUTOR_MAX_CBS, 2 of them action-sized -> NROS_EXECUTOR_ACTION_CLIENTS
```

The sizing descriptor agrees:
- **Before** (`basis = "probe"`): the action server and client appear only as
  their constituent topics (`/fibonacci/_action/status`, `/feedback`, …), and
  `action_*_entities = 0`.
- **After** (`basis = "contract"`): it lists `action_server` and
  `action_client` rows, and `action_client_slots = 2`.

## Why it is wrong, measured

Both images were booted in QEMU against a router. The workspace runs one
action server and one action client:

| | arena capacity | claimed at first spin | action round trip |
| --- | --- | --- | --- |
| before | 40,200 | 18,392 | goal accepted, `result last=55` |
| after | 68,048 | 18,216 | goal accepted, `result last=55` |

The C image without the contract already registers and runs both action
endpoints in an arena of 40,200 bytes, claiming 18,392. The contract adds
27,848 bytes of capacity and the image claims no more of it. So the two
action-sized slots the contract road derives are not bytes a C or C++ action
client takes from this arena. At least on this road, it is an over-size, not
a correction of an under-size.

## Not yet established

- **Which half is off.** Either the action-sized slot price (the Rust
  `ActionClient`, which does live in the arena) is applied to C/C++ action
  entities whose storage is elsewhere, or the census road under-reports
  actions and the arena merely had headroom. The equal claim on both boots
  points at the first.
- **The other +6 KB.** One more subscriber slot (`SMALL_PAYLOADS`) and the
  queryable and liveliness counts (`service_server_queryables` 4 → 7,
  `entity_liveliness_tokens` 14 → 23) move with the action rows too. Each
  needs the same check against what the image registers. `SLOTS` +1,024 may
  instead be issue 2927: the `/sensor/reading` subscription was
  `typed_bound` before the contract and is refused after.

## What would close it

A C or C++ image's arena is sized for the action endpoints it registers, the
same with and without a contract. The tutorial's C/C++ "after" image is then
no larger than its "before" for the endpoints the contract does not mention.
Acceptance is a boot of both images reading the same claim, and the
chapter's numbers re-measured.

## Found with

The tutorial chapter's claim (`book/src/tutorial/tell-the-build.md`: 219,360 B
saved) broke in all three tracks. The Rust half is mostly not a defect: issue
2768 sizes the parameter store from declarations without a contract, so that
saving now lands in the "before" image. Issue 2927 is the rest of the Rust
half.

## Resolution (2026-12-05)

**Which half was off: neither. The action was counted twice.**

- **The probe:** a C or C++ action registration reaches the metadata probe as
  its parts. A server shows as its `send_goal`, `cancel_goal` and
  `get_result` services and its `status` and `feedback` publishers; a client
  as the three service clients and its `feedback` subscription.
- **The contract:** states the action itself.
- **The merge:** the model road combines the two with
  `EntityInventory::merged_per_kind_max`, which takes the larger count per
  KIND. The parts and the action are different kinds, so both survived.
- **The result:** every pool counted the action twice. The arena priced the
  parts as services, clients and a subscription, and then the whole action
  on top. The publishers, queryables, liveliness tokens and subscriber slots
  doubled with it (the "other +6 KB" above).

Measured with the in-tree C++ workspace's action images
(`examples/workspaces/cpp`, `action_bringup:freertos_action_server` and
`freertos_action_client`, `mps2-an385-freertos`, QEMU, one router). The
issue's single image was split into a server image and a client image. The
arena figures are the executor's own boot line, capacity / claimed at first
spin:

| image | no contract | contract, before the fix | contract, fixed |
| --- | --- | --- | --- |
| action server | 15,424 / 6,888 | 24,384 / 6,888 | 15,168 / 6,888 |
| action client | 24,492 / 6,056 | 40,528 / 6,056 | 22,244 / 6,056 |

- **The double count's size:** the before-fix growth is exactly build.rs's
  `action_server_entry` (+8,960) and `action_client_entry` (+16,036).
- **The round trip:** passed on every boot (`Result received: [0, 1, 1, 2,
  3, 5, 8, 13, 21, 34, 55]`).
- **The other pools:** with the fix, they equal the no-contract image's.

| pool | server: none / before / fixed | client: none / before / fixed |
| --- | --- | --- |
| `publisher_count` | 2 / 4 / 2 | 0 / 0 / 0 |
| `service_server_queryables` | 3 / 6 / 3 | 0 / 0 / 0 |
| `entity_liveliness_tokens` | 5 / 10 / 5 | 4 / 8 / 4 |
| `subscriber_count` | 1 / 1 / 1 | 2 / 3 / 2 |

**The fix.** In the merge, once either side declares an action, its parts are
dropped from both sides: an endpoint under `<action>/_action/` of the role's
kinds (`declared_actions`, `is_part_of_declared_action`). The action then
prices them once.

- **What stays:** an endpoint of another kind under that prefix is kept.
- **Without a contract nothing changes:** the probe's view stands. A
  contract-less image may under-price an action (it pays for its parts, not
  its entry), and this fix does not touch that road.
- **Test:** `entity_inventory::a_declared_action_subsumes_the_parts_the_probe_saw`.

**Not changed: a raw entry's own price.** The arena's per-action term still
carries the Rust-only allowance (the typed-goal allowance and the client's
feedback stream region), which a raw C or C++ registration does not occupy.
Narrowing it needs one fact saying how the image registers its actions. The
model road has no such fact today: the descriptor's `registration_path` is
refused on a cmake entry, and the road states no entry language, because it
composes several packages. Deriving one here would be a second derivation, so
the term stays the conservative one. The fact it needs is the per-row registration
path of [issue 1522](1522-registration-path-unobserved-on-roads-whose-probe-does-not-register.md),
which now records this second consumer.

**Not re-measured: the tutorial chapter's numbers** (`book/src/tutorial/tell-the-build.md`).
They come from the book's probe replay of the sensor workspace on all three
tracks. Its C and C++ "after" image now prices the two actions once. The Rust
half is issue 2927's.
