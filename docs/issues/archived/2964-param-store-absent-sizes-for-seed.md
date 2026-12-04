---
id: 2964
title: "An image observed to declare no parameters keeps the default 32-parameter store, about 62 KB of executor backing"
status: resolved
resolved: 2026-12-04
resolved_in: "an image watched whole that declares nothing sizes its store for the seeded parameter (`from_model_observed`); measured on the Pico server and action-server with no contract"
type: bug
severity: high
area: [cli, params, sizing]
related: [issue-2772, issue-2768, rfc-0100]
found: 2026-11-25
---

## What happens

An image that serves the stock parameter services, and whose code declares
no parameters, gets the crate-default parameter store: 32 parameters,
64-byte names, 256-byte strings, 8 store slots. The store is carved from the
executor backing, and on the Raspberry Pi Pico W (264 KiB) that is the
difference between fitting and overflowing.

Measured by nros 118 on 2026-11-25 (issue 2772), Rust templates on
`rpi-pico-w-zephyr`:

| Template | Default store | `max_parameters = 1` stated | Executor backing |
| --- | --- | --- | --- |
| listener | RAM over by 16,344 B | 224,632 B (83.1 %) | 102,296 to 40,248 B |
| server | over by 18,216 B | 226,504 B (83.8 %) | 104,344 to 42,296 B |
| action-server | over by 33,152 B | 241,440 B (89.3 %) | 110,232 to 48,184 B |

The talker fitted (196,120 B, 72.6 %) only because `nros new` wrote it a
contract with `params: {}`. PR #4843 makes every template write one, which
fixes the templates. This issue is the class: any image with no `params:`
in its contract, whose code the build watched declare nothing.

## Why

`ParamDeclarations::from_model_with` (`nros-cli-core`
`entity_inventory.rs`) returns `Absent` when the contract states no
`params:` and every recorded declaration list is empty:

```rust
if model.contracts.node_params.is_empty() && declared.values().all(|ps| ps.is_empty()) {
    return ParamDeclarations::Absent;
}
```

`Absent` keeps every store bound on its default, by design: it means
"unknown", and a node may declare parameters the build never saw. But the
condition folds two different facts into it: no record at all
(`recorded = None`), and a record that observed every launched node and
found nothing (`recorded = Some`, all lists empty). The second is a
declaration of zero. `for_shared_runtime` already treats it as one for a
multi-entry configure; the single-image roads do not.

## Ruling (user, 2026-11-25)

Derive the parameter store for every image. An image that serves the
stock parameter services but has no declared parameters sizes its store
for what the runtime seeds (`use_sim_time`, one parameter), not the crate
default. Precondition: on each road, the build must OBSERVE a node's
runtime declarations before reading "none" as zero. Where it does not, the
road keeps the default or refuses, and says why.

## Does each road observe the code's declarations?

The metadata probe records every `declare_parameter`, in all three
languages, into the sidecar's `parameters` list
(`orchestration/source_metadata.rs`). Rust records through
`census_hooks::on_param_declare` and the `nros-node` declare observer, C
through `nros-c` `parameter.rs` `declare()` (which `rclc_add_parameter`
uses), C++ through `nros-cpp` `params_shim.rs`. A read is recorded as a read
and not counted. A fresh sidecar with `parameters: []` is a positive zero.
Its freshness key covers the package source, the CLI planning stamp and the
`probe-source-dirs.txt` closure. On the workspace roads a missing sidecar
makes the image's record `None` and a stale one is an error, so neither can
read as zero.

| Road | Observes the code's declarations | Status source today | "None declared" may read as zero |
| --- | --- | --- | --- |
| workspace cargo image (`nros build`) | yes | `contract_inventory`, then `from_model_with(recorded)` | yes, when the record is `Some` |
| cmake workspace (model road) | yes | `nros dev image entity-inventory --model`, then `from_model_with`; `NROS_PARAM_DECLARATION_STATUS` in the fragment | yes, when the record is `Some` |
| Zephyr west entry (C/C++) | yes | `nros build`'s composed inventory, then `from_model_with` | yes, when the record is `Some` |
| multi-entry shared runtime, cmake fragment | yes | `for_shared_runtime`, then `union_over_images` | yes, when the record is `Some` and watched whole (it read any silent record as zero before) |
| `--from-model` sizing descriptor | yes | `from_model_with(recorded)` | yes, when the record is `Some` |
| cargo single-package leaf | yes, but unguarded | `from_model_with(model, recorded_params_for_leaf)` | **no, until its reader checks freshness**: `recorded_params_for_leaf` parses every `metadata/*.json` with no provenance check, so a stale `[]` reads as zero |
| standalone cmake leaf (`--from-leaf`) | no | always `Absent` | no: keeps the default |
| unwired image (store only) | no | `Absent` (`from_model`, contract only) | no: keeps the default |
| multi-entry shared runtime, unwired descriptor | no | `union_over_images` over contract-only inventories | no: keeps the default |

## Declarations a record cannot rule out

Reading a record as zero is safe only where none of these applies:

1. **Undeclared-parameter modes.** A remote `set_parameters` can create
   store entries at runtime. The modes are Rust `Node::use_undeclared_parameters`
   and `allow_undeclared_parameters`, and C
   `rclc_parameter_options.allow_undeclared_parameters`. C++ refuses both
   at compile time. The sidecar does not record that a node opted in.
2. **Launch seeds** (`parameters=`, `params_files`) take store slots at
   boot. `from_model_with` already counts them when the record is `Some`,
   so a zero read stays a zero plus seeds.
3. **Declarations on a branch the probe's registration pass does not
   reach**: in a callback, after spin, or behind a condition that is false
   in metadata mode.
4. **A probe built without `param-store`**: the Rust imperative routes'
   declare observer is behind that feature, so such a probe reports
   nothing for them.
5. **A full recorder** drops a row. That is fatal only inside a census run.

## Plan

1. A fourth state, or a split of `Absent`: **observed none**. It means the
   record is `Some`, every launched node is covered, every list is empty,
   and the contract is silent. It sizes the store for the seeded parameter
   plus launch seeds, the bound `params: {}` already produces.
2. Item 1 of the list above becomes part of the record: the sidecar states
   whether a node opted into undeclared parameters, and such a node keeps
   the default.
3. Items 3 to 5 are probe properties. Item 4 needs its own answer: a
   record from a probe without `param-store` is no evidence of zero, so it
   must not reach "observed none". Items 3 and 5 are a residual risk,
   bounded by how a declaration past the store fails at runtime, which is
   named in every language (checked 2026-11-25):
   - the runtime logs the node, the parameter, the store's capacity and the
     knob that sizes it (`Executor::report_parameter_refused`, nros-node);
   - Rust's declare returns `NodeError::ParameterRejected`, whose text names
     `max_parameters` and the contract's `params:`;
   - C returns `RCLC_RET_FULL` (`nros-c` `parameter.rs`);
   - C++ returns `NROS_CPP_RET_FULL` and the node's error becomes
     `PARAM_STORE_FULL_WHAT` (`params_shim.rs`, `rclcpp.hpp`).
   Tests: nros-node's store-full cases (`store_full_probe_4018`) and the
   C++ `param_store_full_runtime.cpp` fixture. So a smaller store turns an
   unobserved declaration into a named, logged refusal at boot, not a
   silent one. The code adds a case for the derived seed-only store: a
   second declaration is refused with the same report.
4. The cargo leaf reader checks sidecar freshness the way the workspace
   reader does. Until it does, that road keeps the default.
5. The roads that observe nothing keep `Absent`, and `--explain-sizing`
   names it: "the parameter store keeps its default bounds because nothing
   observed this image's declarations; state `params:` in its contract".

Acceptance: the Pico listener, server and action-server templates with
NO contract (or with a contract that omits `params:`) fit the board, at the
same backing as with `params: {}`; a node that sets
`allow_undeclared_parameters` keeps the default; a stale cargo-leaf
sidecar keeps the default.

## Progress (2026-11-25): the fix, on PR #4849

- **The record says when it is whole.** The probe sidecar (schema 7) gains
  `parameter_declarations_watched`. `metadata_mode` arms it when it installs
  its parameter-declaration listeners (a build with `param-store`). It writes
  `false` when a row is refused, a declaration names no node, or a node
  opts into undeclared parameters: nros-node now reports
  `allow_undeclared_parameters(true)` and `use_undeclared_parameters()` to
  the probe through the registration observer. An absent key, from an older
  sidecar or a producer that does not watch, is no evidence. This answers
  items 1, 4 and 5 above.
- **The inventory reads it.** `recorded_for_launch` keeps the record WHOLE
  only when every launched node's sidecar says `true`, and
  `ParamDeclarations::from_model_observed` reads a whole, silent record as
  `Declared` with no parameters. That is the bound `params: {}` gives. The
  workspace cargo image, the cmake model road, the Zephyr west entry and
  `--from-model` take it.
- **Unchanged, so they keep the default:**
  - the cargo single-package leaf, whose reader still checks no freshness;
  - `--from-leaf`;
  - the unwired roads;
  - the Rust source-metadata harness, which records into its own recorder
    and does not arm the watch yet, so a Rust component's sidecar states no
    watch.
  The multi-entry fragment's `for_shared_runtime` now asks the same
  question through the same check: it read any silent record as zero, which
  is the unsafe case for a node that allows undeclared parameters. A shared
  runtime with such an image beside a declaring one refuses the union, so
  the store keeps its default.
- **Say why.** `--explain-sizing` (and the one-line summary) now names a
  built store whose parameter count nothing stated, with the reason and the
  `params: {}` remedy.

Tests:
- `an_image_watched_whole_that_declares_nothing_declares_zero` and
  `a_declaration_or_a_contract_answers_as_before_when_watched_whole`
  (nros-cli-core);
- the recorder's three watch states (nros `node_metadata`);
- `imperative_param_census`: every route reported gives `true`, and
  `allow_undeclared_parameters(true)` turns it `false`;
- `a_built_store_with_no_stated_count_is_named` (nros-sizing-descriptor);
- `a_shared_runtime_image_whose_watch_broke_keeps_the_default`
  (nros-cli-core).

### Measured: a Pico listener with no contract (2026-11-25, nros 118)

The build: this branch at a6e7f4a672, on rpi-pico-w-zephyr (Zephyr v3.7.2,
SDK 0.16.9), zenoh. Applied uncommitted on top:
- PR #4847's portable-atomic fix, without which no Rust image compiles for
  this board;
- PR #4843's board change (no queryable cap).

At this head, `nros new --template listener` writes no
`system.contract.yaml`, so both images are the "no contract" case this issue
is about. RAM is of 270,336 B.

| Lang | Result | Parameter store |
| --- | --- | --- |
| C | 182,880 B (67.65 %), `__nros_executor_storage` 21,424, `BUILTIN_INBOX` 624 | derived from the observed record: `MAX_PARAMETERS=1` (the seeded `use_sim_time`), `MAX_NAME_BYTES=12`, `MAX_STRING_VALUE_BYTES=0` |
| Rust | RAM overflowed by 16,344 B | default bounds; `--explain-sizing` names why |

- **C: the fix works on this road.** The record was watched whole, so the
  store is the seeded one, at the same size as with a `params: {}` contract
  (PR #4843's C listener: 182,888 B).
  - Without this branch, the same C listener with the cap dropped overflowed
    by 4,832 B: nros 241's sweep at 61476d0bb2, on Zephyr v3.7.0.
- **Rust: the known gap above.** The Rust source-metadata harness does not
  arm the watch, so the record is no evidence and the store keeps its
  default.
  - The overflow matches the no-contract Rust listener before this branch
    (16,344 B), as it should.
  - The new explain line names the cause: "nothing stated this image's
    parameters ... so the parameter store keeps its default bounds".
  - With a contract (PR #4843), the same Rust listener links at 194,392 B
    (71.91 %).
- **Arming the Rust harness's watch** would close the Rust row by
  observation too. The place to do it is
  `record_node_metadata_seeded_watching_prose`, which the harness calls once
  phase-566 W4 lands (PR #4861).

## Progress (2026-11-27): the Rust harness arms the watch

`record_node_metadata_seeded_watching_prose` now arms the parameter watch
(`probe-param-watch`) and breaks it on what its rows cannot hold: a node
opting into undeclared parameters, an imperative declaration, a refused row.
With `metadata-mode` also compiled in, it reads that module's watch and count
too. A launch seed is not a declaration: `seed_launch_text_on` writes the
store and fires no declare observer, so a seeded image still reads as whole.
Measured on the no-contract Pico listener (nros 118):

- as scaffolded: watched, 194,392 B;
- with `allow_undeclared_parameters(true)`: not watched, overflows by
  16,344 B (the negative control).

Still owed for acceptance: the same measurement on the Rust server and
action-server templates.

## The second gap: the zenoh builtin inbox (same cause)

The Pico measurement showed the zenoh shim's `BUILTIN_INBOX` at 6,264 B in
every non-talker image against 624 B in the talker. Read from source, it is
this issue again, one consumer over:

- The builtin family's request slot (`nros-rmw-zenoh` `build.rs`, rule in
  `build_param_slot.rs` `builtin_slot`) is priced from the descriptor's
  `[params] service_shape`. With no shape it is `Unpriced` and takes the
  floor, `max(user-service slot, 1,024 B)`.
- `service_shape` is written only for `ParamDeclarations::Declared`
  (`nros-cli-core` `sizing_descriptor.rs`). Each node's shape includes the
  seeded `use_sim_time`, so an empty `Declared` still gets a small,
  derived slot.
- So `Absent` gives six 1,024-byte slots, one per parameter service on the
  one node: 6 x 1,044 B with the ring header is 6,264 B. `params: {}` gives
  the talker's 624 B.

No new issue: the fix above also fixes this one. An image read as
"observed none", or one with a `params: {}` contract (PR #4843's
templates), gets a `Declared` with no parameters, and so a priced slot. The
explain line for it already existed: "the parameter services' inbox keeps
its builtin slot".

### Measured: the inbox half (2026-12-03, nros 175)

Built off the Pico, on `mps2-an385-zephyr` (zenoh), with main at 276cb711a6
plus a change to `nros image check` that leaves sizing alone. The template
`nros new --template listener --lang rust`, in three forms:

| Contract | `BUILTIN_INBOX` | `EXECUTOR_BACKING` | RAM |
| --- | --- | --- | --- |
| as scaffolded (`params: {}`) | 624 B | 15,648 B | 483,109 B |
| none (`system.contract.yaml` deleted) | 624 B | 15,648 B | 483,109 B |
| present, `params:` removed | 624 B | 15,648 B | 483,109 B |

- With no contract the configure prints
  `NROS_PARAMS_MAX_PARAMETERS=1 DERIVED from this image's entity inventory`
  and `NROS_PARAMS_MAX_NAME_BYTES=12`: the record was watched whole and read
  as the seeded `use_sim_time`, so the builtin slot is priced, not floored
  (6 x 1,044 = 6,264 B before).
- So on this road the inbox half is closed by the fix above, as predicted.
- The negative control (a node that opts into undeclared parameters) is not
  reachable from this template: the component API's `Node` has no
  `allow_undeclared_parameters`, so `ctx.create_node` cannot opt in. The
  watch-break case stays covered by `imperative_param_census` and nros 118's
  executor-API measurement above.
- Still owed for acceptance, on the board: the Rust server and
  action-server templates on `rpi-pico-w-zephyr`.

## Resolved (2026-12-04): the Pico server and action-server, measured

The last acceptance rows, on `rpi-pico-w-zephyr` (Zephyr v3.7, zenoh), built
on main plus issue 2962's re-landed fix (without it no Rust image compiles
for this board). Each template was built as `nros new` writes it
(`params: {}`), then again with its `system.contract.yaml` deleted. RAM is
of 270,336 B.

| Template | Contract | `NROS_PARAMS_MAX_PARAMETERS` | `EXECUTOR_BACKING` | `BUILTIN_INBOX` | RAM |
| --- | --- | --- | ---: | ---: | --- |
| server | `params: {}` | 1, derived | 17,696 B | 624 B | 228,048 B (84.36 %) |
| server | none | 1, derived | 17,696 B | 624 B | 228,048 B (84.36 %) |
| action-server | `params: {}` | 1, derived | 23,584 B | 624 B | 242,232 B (89.60 %) |
| action-server | none | 1, derived | 23,584 B | 624 B | 242,232 B (89.60 %) |

With no contract, both fit at the same backing as with `params: {}`, which
is the acceptance. The listener's row is above (nros 118, 194,392 B as
scaffolded). The watch-break negative control is the executor-API
measurement above (`allow_undeclared_parameters(true)` keeps the default and
overflows by 16,344 B), and the stale cargo-leaf case keeps the default
because that reader still checks no freshness, as the road table says.

These are link-time numbers. Every Pico Rust image's stack-floor walk is
refused and reports its stack as not checked: the board has no emulator, so
it has no measured stack row (issue 2400, phase-557). That is outside this
issue, which is about the parameter store.
