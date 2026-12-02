# Phase 263 — Complete the workspace examples (feature demos + tests)

Status: **COMPLETE — archived** (2026-07-16 audit) · Informs RFC-0024 (multi-node layout),
RFC-0026 (examples), RFC-0027 (ROS 2 user workflow) · Book: `getting-started/workspace-*.md`.

> Close-out (2026-07-16 audit — the doc's running log stops at 2026-06-29, before
> the last waves landed):
> - **Track A** — A1 services, A4 actions, A5 logging: rust + c/cpp/mixed DONE
>   (in-doc). A2 parameters + A3 lifecycle: rust DONE (in-doc); the c/cpp
>   projections were unblocked and DELIVERED by **phase-269** (#116/#117 —
>   `ws-params-{c,cpp}`, `ws-lifecycle-{c,cpp}`).
> - **Track B** — all advanced workspaces exist for rust + c/cpp (safety/tiers via
>   phase-269 #118/#119: `ws-safety-{c,cpp}`, `ws-realtime-{c,cpp}`; qos +
>   custom-msg incl. mixed variants; bridge/launch lang-agnostic).
> - **Track C** — C1 multihost + C2 embedded entries COMPLETE (in-doc, 11 green).
> - **Track D** — a runtime e2e exists per feature × language; re-verified
>   2026-07-16 on fresh fixtures: `cpp_c_param_live_read` (2),
>   `cpp_c_lifecycle_autostart` (2), `cpp_c_safety_integrity` (2),
>   `realtime_tiers_{c,cpp}` (2) — 8/8 PASS.
> - **Residuals** (tracked, not phase-blocking): **#203** (filed by this audit) —
>   the mixed-workspace cpp interface over-generation that blocks cross-LANGUAGE
>   service pairs and, with it, cpp-pkg mixed variants of the phase-269 feature
>   demos; the mixed A2/A3 demo variants are deferred to #203's orbit (the
>   feature mechanism itself is lang-uniform per entry, proven by the c/cpp e2e).

> **Goal.** Turn the four product-shaped workspaces (`examples/workspaces/{rust,c,
> cpp,mixed}`) from pub/sub-only connectivity baselines into (a) polished **starters**
> that demonstrate the everyday ROS feature set in all four languages, and (b) a set of
> separate **advanced** workspaces that each demonstrate one nano-ros differentiator —
> with runtime tests asserting every feature actually works.

## Why (the 2026-06-19 review)

Grounded review of `examples/workspaces/*` + the `multi_pkg_workspace_*` fixtures:

- **All four workspaces demonstrate only pub/sub + timer + multi-node.** Rust is the
  flagship (9 entry pkgs across native/freertos/nuttx/esp32/threadx/zephyr, a
  `multihost.launch.xml`, 5 deploy targets, 2 e2e tests). **C / C++ / mixed are
  native-only, single-entry, single-launch, and have NO runtime test** (fixture-built
  but never asserted).
- **Every advanced feature is absent from every workspace** — services, actions,
  parameters (+ param services), QoS overrides, lifecycle, scheduling tiers, E2E
  safety/CRC, cross-RMW bridges, logging, custom `.msg`, composable nodes, advanced
  launch (conditionals / includes / remaps / params / env). Each exists ONLY in a
  single-node `examples/native/*` app or a stub test fixture. A user wanting to see a
  feature *in a real multi-package system* has no example.
- The `multi_pkg_workspace_*` test fixtures (esp_idf / zephyr / nuttx / platformio /
  px4) are mostly **stubs** (codegen-shape checks; px4 `#[ignore]`d; pre-§212.L shape)
  — a different role (toolchain-integration smoke), not feature demos. Out of scope here.
- Housekeeping: the `build*/` `target*/` dirs are **already gitignored + untracked** —
  no cleanup needed.

## Decisions (locked 2026-06-19)

1. **Feature scope: ALL** — the ROS quartet (services, actions, parameters, lifecycle),
   the nano-ros differentiators (scheduling tiers, E2E safety, cross-RMW bridge, QoS),
   advanced launch, and logging + an in-workspace custom-msg package.
2. **Structure: starters + separate advanced workspaces.** Extend the existing four
   workspaces into **good starters** carrying the everyday ROS feature set, kept
   approachable (a minimal default launch + a `showcase` launch). The **differentiators
   and advanced features go to new, separate, single-purpose workspaces** so the starter
   stays a clean onboarding path.
3. **Language parity: all four.** `rust`, `c`, `cpp`, `mixed` reach the same starter
   feature set + tests (not native-only).

## Coverage target (feature → where it lands)

| Feature | Starter (rust/c/cpp/mixed) | Advanced workspace |
| --- | --- | --- |
| pub/sub, timer | ✓ (have) | — |
| services (server + client) | ✓ add | — |
| actions (server + client) | ✓ add | — |
| parameters (declare/get/set + param services) | ✓ add | — |
| lifecycle (managed node) | ✓ add | — |
| logging | ✓ add | — |
| scheduling tiers (RFC-0015) | — | `ws-realtime-<lang>` |
| E2E safety / CRC | — | `ws-safety-<lang>` |
| cross-RMW bridge | — | `ws-bridge` |
| QoS overrides | — | `ws-qos-<lang>` |
| advanced launch (cond/include/remap/env) | minimal in showcase | `ws-launch` (full) |
| custom `.msg`/`.srv` in-workspace | — | `ws-custom-msg-<lang>` |
| multi-platform entries + multihost | ✓ (rust has; add to c/cpp/mixed) | — |

## Tracks & waves

### Projection status + plan (2026-06-29)

The Rust reference is DONE for every Track-A feature and every Track-B advanced workspace; the
open work is **projecting Rust → C / C++ / mixed**, each with a runtime test. Done so far:

- **C2 embedded entries — COMPLETE** (11 GREEN: threadx/freertos/zephyr C·C++·mixed + nuttx C).
- **A1 services — C / C++ / mixed DONE** (`{c,cpp,mixed}_service_roundtrip_xprocess_e2e`). Found +
  fixed the umbrella clean-build header-mirror infra bug; documented the cpp-in-mixed `action_msgs`
  codegen gap (mixed uses C+C).
- **A5 logging — C / C++ / mixed DONE** (`{c,cpp,mixed}_logging_workspace_e2e`). Found:
  `NROS_LOG_INFO(NULL,…)` drops the record → use `nros_log_default_logger()`.

Remaining projection waves (each ≈ or larger than A1), in order:

1. **A2 parameters** → new single-purpose `ws-params-{c,cpp,mixed}` (mirrors `ws-params-rust`, NOT a
   starter extension). RISK: the Rust live read is `ctx.parameter::<T>(name)` on the component ctx;
   verify a C / C++ **component** param-read equivalent exists (the C API has a node-local
   `nros_param_server_t` in `parameter.h`, but the live-read-on-component-tick surface may be a gap
   — scope before building, file an issue if missing).
2. **A4 actions** → `action_server_pkg` + `action_client_pkg` per lang (poll-model client, like
   services but with goal/feedback/result). The C/C++ component action seams exist
   (`nros_cpp_action_server_*` / `bind_action_server_raw`, `create_action_client_raw`).
3. **A3 lifecycle** → managed-node demo + ROS 2-interop test (`ros2 lifecycle get` → `active`).
   Historically gated on the macro wiring `[lifecycle]`; verify the C/C++ entry path supports it.
4. **Track B advanced** → `ws-{safety,realtime,qos,custom-msg}` projected to C / cpp (lang-agnostic
   `ws-bridge` / `ws-launch` already shared). Largest remaining bucket.

Recurring patterns established by A1/A5 (reuse): poll-model component clients (a callback must never
block); raw-CDR in C dodges the multi-interface cpp codegen gap; cross-process service/round-trip
topology per issue 0096; new fixtures in `examples/fixtures.toml` + resolvers in
`binaries/mod.rs` + a `nros-tests` consumer; **editing a source file AFTER its fixture build
invalidates the inputsig — rebuild before running the test**.

### Track A — Starter workspaces (extend the existing four)
Per language, add the everyday-ROS feature node-pkgs and a `showcase` launch that
composes them; keep `system.launch.xml` (talker+listener) as the untouched minimal
default. Sequence so each wave is shippable on its own.

- **A1 — services. RUST DONE (2026-06-19).** Added `service_server_pkg`
  (`AddServer` — declarative `create_service_server_for_name::<AddTwoInts>` +
  `ctx.message`/`ctx.reply` in `on_callback`) + `service_client_pkg` (`AddClient` —
  `create_service_client_for_name` + a 1 Hz timer that arms a flag in `on_callback`,
  with the blocking `ctx.call_for_name` + `/sum` publish in the per-spin `tick(TickCtx)`
  hook). Added `showcase.launch.xml` (talker+listener+add_server+add_client) +
  `native_showcase_entry` (boots it); the minimal `system.launch.xml`/`native_entry`
  stay the quickstart. system.toml gains the two components; root `Cargo.toml` the
  members. **First workspace example to exercise the declarative service server AND
  client** — `cargo build -p native_showcase_entry` links clean (the macro emits all
  four `register` calls from the showcase launch). **Finding:** the client path needs
  the `tick(TickCtx)` surface (calls/publish), distinct from `on_callback(CallbackCtx)`
  — undocumented + unexercised before this; worth a book note (tracked for A-docs).
  **Runtime e2e DONE (2026-06-23, Track D)** — but cross-process, not in the combined
  `native_showcase_entry`. Running the never-before-run showcase surfaced two bugs:
  (1) the 4-node topology declares 5 callback entries, over the default
  `NROS_EXECUTOR_MAX_CBS = 4`, and the overflow registers as an **opaque**
  `NodeRegister("service_client_pkg")` (**issue 0095**); (2) more fundamentally, an
  **in-process (same-executor) service server+client do not talk** — `add_server` never
  receives `add_client`'s locally-issued query (bisected: `/chatter`✓, direct `/sum`
  publish✓, `/srvhit` server-receipt✗) (**issue 0096**). So the service round-trip e2e
  runs the server + client as **two processes** (the supported topology, mirroring the
  imperative `native_api.rs::test_native_service_communication`): new
  `native_service_server_entry` + `native_service_client_entry` (one-node
  `service_server.launch.xml` / `service_client.launch.xml`), fixtures
  `workspace-rust-native-service-{server,client}`, and
  `tests/service_roundtrip_xprocess_e2e.rs` asserts a `/sum` subscriber sees the
  server-computed sums `1,2,3` (PASS). The native listener gained an `NROS_SUB_TOPIC`
  env override (default `/chatter`) so it can subscribe `/sum`. The combined
  `native_showcase_entry` is left as-is (its in-process service nodes are non-functional
  per 0096; documented, no fixture/test).
  **C DONE (2026-06-28)** — `tests/c_service_roundtrip_xprocess_e2e.rs` GREEN. New
  `c_add_server_pkg` (`AddServer` — `nros_cpp_service_server_register` on `/add_two_ints`; the
  callback lifts the proven `examples/native/c/service-server` deserialize→compute→serialize
  using the generated `example_interfaces` C srv bindings) + `c_add_client_pkg` (`AddClient` —
  the C component service client is **POLL-model**: `nros_cpp_service_client_send_request` in one
  tick, `try_recv_reply` the next, NOT Rust's blocking `call_for_name`, since a component
  callback must never block the executor; a wait-counter resends pre-discovery drops). Two
  single-node entries (`native_service_{server,client}_entry` + `service_{server,client}.launch
  .xml`) for the 2-process topology (0096), fixtures `workspace-c-native-service-{server,client}`,
  catalog entries in `system.toml`. The test asserts the CLIENT's stdout shows the
  server-computed sums `1,2,3` (a=0,1,2 + b=1) — the reply crossing from the separate server
  process IS the round-trip proof (no 3rd subscriber needed).
  **C++ DONE (2026-06-28)** — `tests/cpp_service_roundtrip_xprocess_e2e.rs` GREEN. New
  `cpp_add_server_pkg` (`AddServer` — the TYPED `::nros::bind_service<Svc, C, &method>`, 0089
  gap 4: the trampoline ffi_deserializes the request + ffi_serializes the `Svc::Response`, no
  hand-rolled CDR) + `cpp_add_client_pkg` (`AddClient` — poll-model via `create_service_client_raw`
  + the raw send/try-recv FFI). **C-API gap found:** the cpp client is print-only (does NOT
  republish `/sum` like the C client), because one C++ node linking TWO generated typed-interface
  archives (std_msgs + example_interfaces) double-defines the shared `builtin_interfaces` FFI glue
  at link — a codegen-dedup gap (the C path hand-rolls raw CDR so it dodges it). Print-only keeps
  the demo to one interface pkg; the round-trip is still proven by the printed server-computed
  sums. Two single-node entries + `service_{server,client}.launch.xml`, fixtures
  `workspace-cpp-native-service-{server,client}`.
  **MIXED DONE (2026-06-28)** — `tests/mixed_service_roundtrip_xprocess_e2e.rs` GREEN. The mixed
  workspace runs a **C server + a C client** (`c_add_server_pkg` + `c_add_client_pkg`, reused from
  the C workspace). **Cross-language note:** a cpp service pkg in the MIXED (umbrella) workspace
  is BLOCKED on a codegen gap — `nros_find_interfaces(LANGUAGE CPP)` over-generates the full
  interface set incl. `action_msgs`, whose per-pkg cpp FFI crate references `builtin_interfaces`
  types not in scope (`cannot find type builtin_interfaces_msg_time_t`); it compiles in the
  single-language cpp workspace but not under the mixed multi-pkg generation. So the cross-LANGUAGE
  service pair (e.g. C server + cpp client) is deferred to that codegen fix; the demo is C+C, with
  cross-language preserved at the workspace level (C talker + C++ listener + Rust heartbeat).
  **Infra fix landed en route:** the mixed (umbrella) workspace did NOT clean-build at all — the
  per-build nros-c / nros-cpp sizes headers (`*_OPAQUE_U64S` / `NROS_GUARD_CONDITION_SIZE`) were
  never mirrored, because the umbrella archive swap left `nros_{c,cpp}-static` unlinked so their
  mirror custom targets (`nros_{c,cpp}_config_header`) were never pulled into the build graph (the
  C/C++ components then read the source-tree `#error` stub). Latent (the committed fixtures are
  inputsig-cached + never fully rebuild); a `rm -rf` exposed it. Fix: `NanoRosRuntimeCrate.cmake`
  keeps both mirror custom targets as ordered prereqs of the umbrella crate (the prior code kept
  only `cargo-build_nros_cpp`, whose POST_BUILD has no real Ninja edge → raced). Now the mixed
  workspace clean-builds (both passes green). **A1 services: C / C++ / mixed all DONE.**
  Port from `examples/native/{rust,c,cpp}/service-*`.
- **A2 — parameters. RUST DONE (2026-06-20/24, via phase-264 W4).** Was BLOCKED (no
  runtime parameter-VALUE read on `CallbackCtx`); phase-264 W4 added
  `CallbackCtx::parameter::<T>(name)` / `TickCtx::parameter` (the live read, gated on
  `param-services`) + the launch-baked initial via `ctx.param`. The param demo landed
  as the single-purpose workspace **`examples/workspaces/ws-params-rust`** (same
  separate-`ws-<cap>` shape as A3 lifecycle / B1 safety — keeps the minimal starter
  free of system-wide `[param_services]`): `param_talker_pkg` declares
  `publish_period_ms` via the launch `<param>`, reads the LIVE value each tick with
  `ctx.parameter::<i64>`, and publishes it; `system.toml` declares `[param_services]`,
  the `native_entry` enables `nros/param-services`. **Tests:**
  `tests/param_live_read_e2e.rs` (nros↔nros — a subscriber observes the baked initial
  `250` on the wire, proving the W4c live-read chain) + `tests/params.rs` (the `ros2
  param set` reconfig round-trip). Verified: the params entry builds clean (declare +
  live-read node compiles + links); `param_live_read_e2e` compiles + is fixture-wired
  (runtime green is CI-side, via the prebuilt+stamped workspace fixture).
  **C / C++ / mixed BLOCKED (2026-06-29) — issue 0116.** The C/C++ component shape has no
  launch-parameter readback: the component-install seam (`configure(node, executor, self)`) carries
  no param context, `emit_c.rs`/`emit_cpp.rs` don't bake `<param>` or wire `[param_services]`, and
  there's no `ctx.parameter`-equivalent accessor on the C/C++ component. Faithful projection needs
  core API work (extend the seam + entry codegen + a component param accessor), not a projection —
  so A2-C/C++/mixed is parked behind 0116. Projection continues with A4 actions.
- **A3 — lifecycle. RUST DONE (2026-06-20, via phase-264 W2).** Was gated (the macro
  didn't wire `[lifecycle]`); phase-264 W2 fixed that, so the new
  `examples/workspaces/ws-lifecycle-rust` (a managed system: `[lifecycle] autostart =
  "active"` + `nros/lifecycle-services`) builds via plain-cargo `nros::main!` — the
  macro emits `apply_lifecycle` → the runtime registers the 5 REP-2002 services + drives
  Configure→Activate. `cargo build -p native_entry` links clean. (Transition-callback
  hooks on the declarative node are still a separate gap; this is the managed-node demo.)
  **Runtime e2e DONE (2026-06-24, Track D).** Fixture `workspace-rust-native-lifecycle`
  + `tests/lifecycle_workspace_e2e.rs` (ROS 2 interop lane): boots the entry, discovers
  the managed node via `ros2 lifecycle nodes`, and asserts `ros2 lifecycle get` reports
  **`active`** — proving autostart drove Configure→Activate at boot with **no manual
  transition** (the workspace's distinguishing behaviour vs the standalone
  `ros2_lifecycle_interop` test). **Verified locally** (the `build/rmw_zenoh_ws` overlay
  is present); skips (per the ROS 2 contract) where `rmw_zenoh_cpp` is absent.
  **C / C++ / mixed BLOCKED (2026-06-29) — issue 0117.** The C/C++ lifecycle FFI primitives exist
  (`nros_executor_register_lifecycle_services` / `_change_state`, gated on `lifecycle-services`),
  but NOTHING threads `[lifecycle]` autostart into a C/C++ entry: the entry `Plan`
  (`codegen/entry/mod.rs`) has no `lifecycle` field (so the planner's `plan.lifecycle` is dropped),
  `emit_c.rs`/`emit_cpp.rs` emit no lifecycle wiring, and `nros_board_native_run_components_named`
  has no autostart drive — that lives only in the Rust `nros::main!` → `RuntimeCtx::apply_lifecycle`
  path. Same class as A2/0116. Faithful projection needs core codegen+runtime work (thread
  `plan.lifecycle` → emit `register_lifecycle_services` + autostart Configure→Activate + the
  `lifecycle-services` link feature), not a projection — so A3-C/C++/mixed is parked behind 0117.
  Projection continues with Track B advanced workspaces.
- **A4 — actions. RUST DONE (2026-06-24).** Added `action_server_pkg` (declarative
  `FibonacciServer`: `create_action_server_for_name_with_callbacks::<Fibonacci>`, goal/cancel
  decisions in `on_callback`, feedback + `complete_goal` driven from `tick` via
  `for_each_active_goal_for_name`) + `action_client_pkg` (declarative `FibonacciClient`:
  `create_action_client_with_callbacks_for_name::<Fibonacci>`, one-shot `send_goal_for_name`
  gated by a `sent` flag in `tick`, result/feedback in `on_callback`). Both ported from the
  declarative `examples/qemu-arm-baremetal/rust/action_server_rtic_pkg` + `examples/zephyr/
  rust/action-client` references. Wired into the showcase (workspace members, `system.toml`
  components, `showcase.launch.xml` nodes, `native_showcase_entry` deps). Result is
  republished on `/fib_result` (Int32) so it is observable on the wire — the workspace shape
  inits no log sink yet (A5). `cargo build -p native_showcase_entry` links all six pkgs clean
  (13.6s); both new pkgs clippy-clean. Known limitation (shared with the rtic reference): the
  app-node shape does not surface the goal payload at tick time, so the server emits a
  fixed-`ORDER = 10` sequence matching the client's goal rather than the per-goal requested
  order. **Runtime e2e DONE (2026-06-24, Track D) — cross-process.** The combined showcase
  boots the pair in one entry, but in-process node-to-node delivery does not happen (issue
  0096), so the round-trip runs as two processes: new `native_action_server_entry` +
  `native_action_client_entry` (one-node `action_server.launch.xml` /
  `action_client.launch.xml`), fixtures `workspace-rust-native-action-{server,client}`, and
  `tests/action_roundtrip_xprocess_e2e.rs` asserts a `/fib_result` subscriber sees the
  result's last element `55` (PASS).
  **C DONE (2026-06-29)** — `tests/c_action_roundtrip_xprocess_e2e.rs` GREEN (cross-process
  Fibonacci, order=10 → `last=55`). New `c_fib_server_pkg` (`FibServer` — the component action
  seams `nros_cpp_action_server_create/register/set_callbacks`; the goal callback parses
  `{int32 order}`, accepts + stashes goal_id/order, a 500 ms timer computes the sequence + calls
  `nros_cpp_action_server_complete_goal`) + `c_fib_client_pkg` (`FibClient` — POLL-model:
  `send_goal_async` → poll goal-response → `get_result_async` → poll result, prints the sequence;
  a state machine idle→sent→await→done with resend guards). Two single-node entries
  (`native_action_{server,client}_entry` + `action_{server,client}.launch.xml`), catalog entries,
  fixtures `workspace-c-native-action-{server,client}`. **Two latent infra bugs fixed en route:**
  (1) `component.h` `NROS_C_ACTION_{SERVER,CLIENT}_STORAGE_SIZE` were stale nuttx-era (80/48) — the
  real native action-server struct is 120 → `nros_cpp_action_server_register` overran the buffer +
  clobbered the stashed executor → `complete_goal` returned INVALID_ARGUMENT. Now derived from the
  generated `NROS_CPP_*_STORAGE_SIZE` (mirrored header) with bumped 128/64 fallbacks. (2)
  `NanoRosGenerateInterfaces.cmake` idempotency gap — a pkg depending ONLY on an interface an
  earlier sibling already generated got an empty auto-link property (`example_interfaces.h: No such
  file`); the fib pkgs (example_interfaces-only) were the first to hit it (A1's client masked it by
  also generating std_msgs). Fixed: append the existing interface target on the early-return.
  **C++ DONE (2026-06-29)** — `tests/cpp_action_roundtrip_xprocess_e2e.rs` GREEN (order=10 →
  `last=55`). `cpp_fib_server_pkg` (`FibServer` — the typed component seam
  `::nros::bind_action_server_raw<C, &on_goal, &on_cancel>`; goal accepted in callback, sequence
  computed + `nros_cpp_action_server_complete_goal` from a 500 ms timer) + `cpp_fib_client_pkg`
  (`FibClient` — poll-model `create_action_client_raw` + the raw send-goal/get-result FFI;
  print-only). **The pure-cpp `example_interfaces::action::Fibonacci` types generated cleanly out
  of the box — NO `action_msgs` codegen gap on the pure-cpp path** (the gap is specific to the
  cross-language mixed cpp-client variant; the fib client links only example_interfaces). No core
  changes needed (the C++ class wraps the same FFI seams; the component.h storage-size fix is
  C-only).
  **MIXED DONE (2026-06-29)** — `tests/mixed_action_roundtrip_xprocess_e2e.rs` GREEN (order=10 →
  `last=55`). C server + C client (`c_fib_server_pkg` / `c_fib_client_pkg` reused verbatim from the
  C workspace), dodging the cross-language cpp `action_msgs` codegen gap; cross-language stays at
  the workspace level. Entries + launch + catalog + fixtures
  `workspace-mixed-native-action-{server,client}` mirror the A1 mixed set; built first-pass on the
  umbrella (the header-mirror fix held). **A4 actions: C / C++ / mixed all DONE.**
- **A5 — logging. RUST DONE (2026-06-24, Track D).** Was gated on the board not
  initing a sink; **phase-264 W3 fixed that** (`nros-board-posix` calls
  `nros_log::init(sinks::default())` at boot). So the ws-rust `talker_pkg` now logs
  `"talker publishing chatter seq=<n>"` each tick via `nros_log::nros_info!(
  &DEFAULT_LOGGER, …)` (added an `nros-log` dep), and booting the `native_entry`
  shows the line on the entry's own stdout (`[INFO] nros: talker publishing …`) —
  the chain board boot-time `init` → global sink → `DEFAULT_LOGGER.dispatch` → host
  stdout. `tests/logging_workspace_e2e.rs` asserts ≥3 log lines on the entry stdout
  (PASS). Logging is process-local (no subscriber, unlike pub/sub delivery — issue
  0096).
  **C / C++ / mixed DONE (2026-06-29)** — `tests/{c,cpp,mixed}_logging_workspace_e2e.rs` GREEN. Each
  workspace's existing `talker` now logs `"<lang>_talker logging seq=<n>"` each tick via the C/C++
  facade `NROS_LOG_INFO(nros_log_default_logger(), …)`; booting the existing `native_entry` shows
  `[INFO] nros: <lang>_talker logging seq=N` and the test asserts ≥3. **KEY C/C++ finding:**
  `NROS_LOG_INFO(NULL, …)` silently **DROPS** the record (`nros_log_emit` returns early on a NULL
  logger) — a real logger handle is required; `nros_log_default_logger()` is the built-in
  `DEFAULT_LOGGER` (level Info). No core change needed: the first emit lazy-installs the default
  sink (`ensure_default_sinks`), and nros-c/nros-cpp share one `nros_log` (same crate-hash symbol,
  deduped at link), so the C-side emit reaches the strong posix platform writer. (An initial
  attempt to init the sink in the C++ native board was reverted — redundant with the lazy install.)

### Track B — Advanced workspaces (new, single-purpose, separate dirs)
Each is a minimal product-shaped workspace demonstrating ONE differentiator end-to-end.

- **B1 — `ws-safety-<lang>`. RUST DONE (2026-06-20).** New `examples/workspaces/
  ws-safety-rust`: `talker_pkg` (publishes /chatter — CRC attached by the backend) +
  `safe_listener_pkg` (declares `create_subscription_for_callback_name_with_safety`,
  reads `CallbackCtx::integrity()` under `#[cfg(feature = "safety-e2e")]`). `system.toml`
  declares `features = ["safety"]`; the plain-cargo `native_entry` wires the
  `safety-e2e` features explicitly (`nros-board-native/safety-e2e` → backend CRC;
  `safe_listener_pkg/safety-e2e` → `nros/safety-e2e`, cargo-unified). `cargo build -p
  native_entry` links clean (38.7s). **First WORKSPACE demo of the E2E-safety
  differentiator.** **Runtime e2e DONE (2026-06-23, Track D)** — but cross-process: the
  combined `native_entry` (talker + safe_listener in one process) can't deliver in-process
  (issue 0096 — a same-session subscriber never receives the same-process publisher), so
  the demo splits into `native_safety_talker_entry` + `native_safety_listener_entry`
  (one-node `safety_talker.launch.xml` / `safety_listener.launch.xml`, both baking
  `safety-e2e`). `safe_listener` republishes the running count of CRC-**valid** messages
  on `/safe_ok`; fixtures `workspace-rust-native-safety-{talker,listener}` +
  `tests/safety_workspace_e2e.rs` assert a `/safe_ok` subscriber sees the count climb —
  proving the E2E CRC attach→validate→`integrity().is_valid()`→republish path (PASS).
  **C / C++ BLOCKED (2026-06-29) — issue 0118.** Publisher CRC-attach is feasible (automatic via
  the backend `safety-e2e` feature; the `[system].features=["safety"]` → `NANO_ROS_SAFETY_E2E` knob
  reaches a workspace), but the VALIDATE side can't be a workspace component: the C/C++ integrity
  readback exists ONLY on the imperative poll path (`nros_subscription_try_recv_validated` /
  `nros_cpp_subscription_try_recv_validated`, a standalone `nros_app_main` binary), while the
  executor-component callback is fixed at `(data,len,ctx)` — no integrity arg, no `_validated`
  variant. Same class as 0116/0117: a Rust executor-component surface (`CallbackCtx::integrity()`)
  with no C/C++ component projection. Parked behind 0118.
  Note: a bake build derives the `safety-e2e` features from `system.toml` automatically
  (phase-261 W3); the hand-cargo entries set them explicitly.
- **B2 — `ws-realtime-<lang>`. RUST DONE (2026-06-20).** New `examples/workspaces/
  ws-realtime-rust`: a 10 ms control node on tier `high` + a 100 ms telemetry node on
  tier `low`. Each Node pkg declares `callback_groups = [{ id, tier }]` in Cargo
  metadata + `node.callback_group(id)` at runtime; `system.toml [tiers.high|low.posix]`
  gives the priorities. **`nros::main!` reads both, resolves the 2-tier table, and emits
  the multi-tier `run_tiers` entry** (RFC-0032 §5) — confirmed by `cargo build -p
  native_entry` (14.5s). Unlike lifecycle, the macro DOES wire tiers
  (`main_macro.rs` imports `resolve_tiers`). First WORKSPACE demo of deployment-time
  real-time scheduling. **Runtime e2e DONE (2026-06-23, Track D).** The two nodes were
  pure timers ticking into a no-op `declarative_component!` default — nothing observable.
  Extended each to PUBLISH a monotonic counter (control → `/ctrl` @10 ms, telem →
  `/telem` @100 ms; added `std_msgs` `<depend>` + a real `ExecutableNode`, dropping the
  empty `declarative_component!`). Fixture `workspace-rust-native-realtime` +
  `tests/realtime_tiers_e2e.rs`: two `/ctrl`+`/telem` subscribers, anchor on the slow
  tier (telem≥5), assert the high tier published ≥3× the low tier — proving `run_tiers`
  scheduled **both** tiers at their declared cadences (PASS). (Tier *priority* preemption
  is advisory on native; the rate assertion proves both tiers run.)
  **C / C++ BLOCKED (2026-06-29) — issue 0119.** Tier resolution + the `run_tiers` emission live
  ENTIRELY in the Rust `nros::main!` proc-macro (`main_macro.rs` `read_system_tier_config` /
  `resolve_tiers` / emit `<Board>::run_tiers`); the shared entry IR (`Plan`/`PlanNode`,
  `codegen/entry/mod.rs`) has no tiers field, `emit_c.rs`/`emit_cpp.rs` emit no tier wiring (only
  single-tier `run_components`), and `nano_ros_node_register` has no callback-group/tier surface.
  Same class as 0116/0117/0118 — a Rust macro/runtime surface with no C/C++ projection. Parked
  behind 0119. (Separately: project to an RTOS deploy where priorities are real tasks.)
- **B3 — `ws-bridge-rust`. DONE (2026-06-28) via
  [phase-267](phase-267-declarative-bridge-bake-flow.md).** A cross-RMW gateway
  **zenoh ↔ cyclonedds** declared via `[[bridge]]` in system.toml — **forwards
  end-to-end** (a stock `rmw_cyclonedds_cpp` subscriber receives `std_msgs/Int32`
  published over zenoh). The cascade landed as phase-267: planner transform +
  synthetic node metadata resolve the bridge (issue 0099), `nros::main!` emits
  `run_from_config_str` + backend `register()` (#106), and `run_from_config` stages
  the Cyclone descriptor from the config field schema (#107) on the correct domain
  (#109). Only a *gated automated* test remains (deferred). The historical gap
  analysis below is retained for context. The engine foundations (W0) landed here. **Landed this session:** (Step 1) the planner transform
  (`system.{bridges,domains}` → `build.transports` + `plan.bridges`, issue 0099
  step 0) — `nros plan` on `ws-bridge-rust` emits a correct bridge plan; (cyclone
  codegen) native Rust entries now link + register `nros-rmw-cyclonedds-sys`
  (board-gated, no C/cpp regression, test
  `cyclone_backend_dep_gated_on_native_board`); (workspace skeleton) `talker_pkg`
  + bridge `system.toml` authored (talker builds). **Remaining (issue 0099
  cascade) — B3 is phase-sized:** (1) `cmd/codegen_system.rs::render_plan_json` is
  a SECOND, thin plan emitter that doesn't carry the transform; (2) topic
  resolution needs component metadata (a launch-only plan leaves `interfaces=[]`
  → `topics=[]`); (3) no existing lane builds a pure-cargo BAKED Rust entry (Rust
  workspaces build the `nros::main!` macro entry, which emits no bridge relay); (4)
  per-type cyclone descriptor staging for non-baked types (`std_msgs/Int32` is
  baked, so the demo type needs none). Each is its own gap; see issue 0099. A
  3-explorer deep-dive (bake codegen + imperative ref/runtime + build infra)
  reframed B3: the build is **not** the blocker (plain `cargo build` links both
  backends; vendored C++ CycloneDDS is ~90s first build, sccache'd after; no
  runtime agent vs xrce's Micro-XRCE Agent), and the declarative path is
  ~90% wired (schema `SystemBridgeEntry`, `PlanBridge`/`PlanTransport` IR,
  `validate_bridges` + `render_register_bridges_fn` relay codegen, `nros-bridge`
  echo codec, `open_multi` runtime — all code-complete + unit-tested per
  RFC-0009). **The one real gap is in the planner** (issue **0099**): it emits
  only `bridged_rmws` (the RMW name union) and leaves `plan.build.transports`
  empty + `plan.bridges = []`, so `is_bridge()` is false and the relay codegen
  (gated on `!plan.bridges.is_empty()`) never fires. **Decisions (locked):** close
  the planner gap (make the declarative bridge real, not a build-only stub) +
  zenoh↔cyclonedds (no-agent runtime, clean stock-ROS2 interop).
  - **Step 1 (engine, issue 0099):** planner transform `system.{bridges,domains}`
    → consistent `plan.build.transports` (one `PlanTransport{rmw,domain,locator}`
    per endpoint, so `is_bridge()` + `SESSION_SPECS`/`open_multi` light up) +
    `plan.bridges` (one `PlanBridge{name,connect:[from,to],topics}`, endpoints
    byte-matching the transports for `bridge_endpoint_session_idx`; `topics` =
    all declared interface topics, RFC-0009 resolve-from-interfaces) + planner
    unit tests. Honor #53 (egress domain threaded) + #67 (multi-RMW uses raw +
    `register_type_descriptor`, no `nros/rmw-cyclonedds` marker).
  - **Step 2 (workspace):** `examples/workspaces/ws-bridge-rust` — a nano-ros
    talker publishes `/chatter` on the zenoh session; `[[bridge]] gw
    from="zenoh:…" to="cyclonedds:…"` forwards it; a stock `rmw_cyclonedds_cpp`
    peer (`ros2 topic echo /chatter`) receives → proves cross-RMW forward + ROS2
    interop. **Bake-shaped Entry** (`nros codegen system` → `nros generate-rust`),
    NOT `nros::main!` — the one structural difference from the macro-shaped
    Track-B siblings. Deps: `nros-rmw-zenoh` + `nros-rmw-cyclonedds-sys` +
    `nros/bridge` + `platform-posix`.
  - **Step 3 (runtime e2e, GATED):** zenohd + the bake'd entry + a live cyclone /
    ROS2 subscriber; assert receipt. Gated on a live DDS peer — same gate as the
    existing `bridge-zenoh-to-cyclonedds-fwd` fixture.
  Working imperative reference: `examples/bridges/tt-zenoh-to-{xrce,cyclonedds}`.
- **B4 — `ws-qos-rust`. RUST DONE (2026-06-25).** New `examples/workspaces/
  ws-qos-rust`: `reliable_talker_pkg` publishes `std_msgs/Int32` on `/qos_chatter`
  via `create_publisher_for_topic_with_qos` with an explicit profile
  (`reliable() + transient_local() + depth(10)`); `qos_listener_pkg` subscribes
  via `create_subscription_for_topic_with_qos` with the SAME profile (re-uses
  `reliable_talker_pkg::qos_profile()`) and republishes the receive count on
  `/qos_ok`. QoS is a per-entity code-level contract via the declarative
  `*_with_qos` API — no system.toml QoS section (the planner's baked
  `qos_overrides` `apply_overrides` table is a separate, more advanced path).
  `cargo build -p native_entry` links both pkgs clean; both clippy-clean.
  **C DONE (2026-06-29)** — new `examples/workspaces/ws-qos-c` +
  `tests/c_qos_workspace_e2e.rs` GREEN: a C talker + C listener that both build a non-default
  `nros_cpp_qos_t` `{reliability=RELIABLE, durability=TRANSIENT_LOCAL, history=KEEP_LAST, depth=10}`
  (matching the Rust `reliable().transient_local().depth(10)` profile) and pass it by value to
  `nros_cpp_publisher_create` / `nros_cpp_subscription_register`. **Tractable — QoS is a per-entity
  contract set in code, NOT a launch override** (the `qos_overrides` launch path is C++-only,
  `emit_c.rs` hard-codes an empty table — but the demo doesn't use it). The test asserts
  QoS-matched reliable cross-process delivery with the non-default profile (a QoS mismatch → zero
  receives); it does NOT assert transient_local late-join history replay (zenoh-pico/zenohd don't
  provide durable replay out of the box — not faked). Fixtures + resolvers + the test.
  **C++ + mixed DONE (2026-06-29)** — `ws-qos-cpp` (`tests/cpp_qos_workspace_e2e.rs`) uses the
  `nros::QoS` builder (`QoS::default_profile().reliable().transient_local().keep_last(10)`) on the
  typed `Publisher<Int32>` / raw subscription; `ws-qos-mixed` (`tests/mixed_qos_workspace_e2e.rs`)
  reuses the C qos pkgs + a C++ TYPED entry. Both GREEN. **B4 qos: C / C++ / mixed DONE.** Status
  events (deadline-missed / liveliness) remain off the declarative `CallbackCtx`.
- **B5 — `ws-launch-rust`. RUST DONE (2026-06-25).** New `examples/workspaces/
  ws-launch-rust`: the topology lives in launch XML. `system.launch.xml`
  exercises the launch v1 surface — `<arg>` defaults, `$(var …)` substitution,
  `<group ns=…>`, a `<node>` with child `<param>` + `<remap>`, and `<include>` of
  `sensors.launch.xml` with `<arg value=>` pass-through. `nros::main!` resolves
  the whole tree at build time and emits one register per resolved node; `cargo
  build -p native_entry` links both (talker_pkg + listener_pkg, relative topic
  names so ns/remap apply); both clippy-clean. `nros plan` writes record.json +
  nros-plan.json (the launch record resolves `robot_ns=alpha` + the remap +
  param). Scope: `if=`/`unless=` conditionals + `$(env …)` intentionally unused
  (v1 has no conditionals; unset `$(env)` is a compile-time error). Lowering
  `<group ns=…>` into the per-node namespace of the orchestration IR is not yet
  wired (IR normalizes namespace to `/`) — a planner-maturity item; the workspace
  demonstrates advanced-launch parse+resolve+build. Remaining: runtime e2e
  (Track D); project to C/C++/mixed.
- **B6 — `ws-custom-msg-rust`. RUST DONE (2026-06-25).** New `examples/workspaces/
  ws-custom-msg-rust`: an in-workspace interface package `src/custom_msgs/`
  (`package.xml` + CMakeLists + `msg/Reading.msg`: float64 temperature/humidity +
  int32 sequence; no Cargo.toml). `nros ws sync` walks its `package.xml`, runs the
  nano-ros codegen pipeline, and emits `generated/custom_msgs`. `reading_talker_pkg`
  publishes `custom_msgs/Reading` on `/reading` via the typed
  `create_publisher_for_topic::<Reading>` path; `reading_listener_pkg` decodes it
  and echoes the sequence on `/reading_seq`. The generated `Reading` implements
  `RosMessage`, so it flows through the ordinary typed path — only the schema is
  yours. `cargo build -p native_entry` links both pkgs + the generated crate
  clean; both clippy-clean. Mirrors `examples/templates/local-msg-package`'s
  in-workspace interface shape.
  **C DONE (2026-06-29)** — new `examples/workspaces/ws-custom-msg-c` +
  `tests/c_custom_msg_workspace_e2e.rs` GREEN: a workspace-local `custom_msgs/Reading`
  (`float64 temperature` / `float64 humidity` / `int32 sequence`, matching the Rust ref) published
  by a C talker component + received by a C listener component cross-process (issue 0096), the
  listener decoding both `sequence` + `temperature` (seq=1..6, temp=20.5..). **Scope finding:**
  `nros ws sync` codegens a workspace-LOCAL custom interface pkg fine in a C workspace; the C
  component model uses the raw-CDR + type-name-string idiom (like `c_talker_pkg` for std_msgs/Int32),
  so the demo hand-encodes the `Reading` CDR — faithful (real workspace-local schema + real
  cross-process delivery), pure codegen path, NO component-model gap. Fixtures
  `workspace-c-native-custom-msg-{talker,listener}` + resolvers + the test.
  **C++ + mixed DONE (2026-06-29)** — `ws-custom-msg-cpp` (`tests/cpp_custom_msg_workspace_e2e.rs`)
  uses a C++ component + raw-CDR `Reading` (a minimal type tag + `publish_raw` / raw subscription on
  the type-name string — no `nros_find_interfaces`, dodging the cpp builtin_interfaces double-glue
  edge); `ws-custom-msg-mixed` (`tests/mixed_custom_msg_workspace_e2e.rs`) reuses the C custom_msgs
  + reading pkgs + a C++ TYPED entry. Both GREEN. **B6 custom-msg: C / C++ / mixed DONE.**

### Track C — Platform parity (C / C++ / mixed)
Give the starter C/C++/mixed workspaces the embedded entries Rust already has
(freertos / nuttx / zephyr / esp32 / threadx) + a `multihost.launch.xml` + robot1/2
deploy targets. Reuses the Rust workspace's per-platform Entry pattern.

- **C1 — multihost (the cheap, native-verifiable half). C / C++ / mixed DONE (2026-06-25).**
  **Finding:** the C/C++ CMake path had **no host-partition support** — `nano_ros_entry`
  (and `NROS_MAIN_C`) took no host arg, so a C entry baked the *whole* launch, never a
  per-host subset. But `nros codegen entry --host <id>` already exists and is
  **lang-agnostic** (filters `<node machine="…">`, emits C/C++/Rust identically), so the
  gap was only a CMake passthrough. Added a `HOST` keyword to `nano_ros_entry` →
  `_nros_entry_invoke_codegen` → `nros codegen entry --host` (`cmake/NanoRosEntry.cmake`).
  Then authored the C workspace's `multihost.launch.xml` (talker `machine="robot1"`,
  listener `machine="robot2"`) + `native_entry_robot1` (`HOST robot1`) +
  `native_entry_robot2` (`HOST robot2`) + `[deploy.robot1/2]`. Verified the partition
  (robot1 TU registers talker only, robot2 listener only) and runtime: fixtures
  `workspace-c-native-robot{1,2}` + `tests/c_multihost_e2e.rs` boot both as two processes
  and assert robot2 (listener-only host entry) receives robot1's `/chatter` (PASS). Also
  line-buffered the C listener's stdout (`setvbuf _IOLBF`) so piped output is observable
  live. **C++ + mixed followed the same passthrough:** `cpp_multihost_e2e.rs` (talker
  robot1 → listener robot2) and `mixed_multihost_e2e.rs` (C talker + Rust heartbeat on
  robot1, C++ listener on robot2 — a genuinely mixed-language two-host topology; partition
  verified: robot1 TU = c_talker + rust_heartbeat, robot2 = cpp_listener) both PASS, with
  fixtures `workspace-{cpp,mixed}-native-robot{1,2}`. So all three CMake workspaces now
  reach Rust's multihost parity from the single `HOST` passthrough.
- **C2 — embedded entries (freertos / nuttx / zephyr / threadx; esp32 skipped). DESIGN
  LOCKED (2026-06-25). DONE + runtime-verified (2026-06-25): C2-pre, C2a (threadx-linux C),
  C2b-freertos (QEMU C), C2c-cpp (threadx-linux + freertos C++), C2c-mixed (threadx-linux
  C+C++/Rust), C2d-zephyr C (native_sim, west lane), C2c-zephyr C++ (native_sim), C2c-mixed-freertos
  (C+C++ + no_std Rust, thumbv7m), C2c-mixed-zephyr (C+C++/Rust, native_sim west lane),
  C2b-nuttx C (QEMU arm-virt, multi-node into the kernel) — **11 GREEN e2e tests, C2 COMPLETE**.
  C2b-nuttx was the last: the BUILD blocker was resolved 2026-06-26 (per-`NROS_PKG_NAME` wall —
  per-source cc-rs); the "runtime console issue" was a MISDIAGNOSIS (2026-06-27, the runtime WORKS);
  and the entry RUNTIME landed 2026-06-28 (`tests/c_nuttx_entry_e2e.rs` GREEN — talker+listener in
  one NuttX kernel deliver `/chatter` cross-process) once the locator-bake ORDERING was fixed (the
  NuttX board ferries COMPILE_DEFINITIONS at CONFIGURE time, so `NROS_ENTRY_LOCATOR` must be set
  BEFORE the link pass) and the workspace build targets `<entry>_build` (the cargo kernel ELF) to
  skip the EXCLUDE_FROM_ALL host `add_executable` link. See below.**
  Two-agent framework
  exploration found the
  embedded build is **far smaller than it looked** — not a single-platform-model rewrite,
  just two gaps + wiring:
  - **The embedded carrier mechanism already exists** in `nano_ros_node_register`
    (`cmake/NanoRosNodeRegister.cmake` ThreadX 471–552 / FreeRTOS 572–640 / NuttX 374–458):
    synthesize a carrier `add_executable`, link `NanoRos::NanoRosCpp`, then call
    `nros_platform_link_app(target)` — which pulls the board's startup source, app_define,
    linker script, kernel+netstack umbrella, and RMW stub. Platform/board overlays
    (`cmake/{platform,board}/*.cmake`) + toolchain files (`cmake/toolchain/*`) all exist.
  - **Gap 1 (the core change): `nano_ros_entry` has NO embedded link path.** Its
    LAUNCH-codegen executable only calls `nros_platform_link_app` when
    `NANO_ROS_PLATFORM == posix` (`NanoRosEntry.cmake:201–206`); embedded falls through
    unlinked. Fix: call `nros_platform_link_app(${target})` for embedded platforms when a
    board is loaded, mirroring `node_register`. ~10 lines.
  - **Gap 2: the workspace root hardcodes `PLATFORM posix`.** Fix: accept
    `-DNANO_ROS_PLATFORM` / `-DNANO_ROS_BOARD` cache overrides (default posix). The model
    stays **one platform per configure** (a build dir per board) — exactly how the
    standalone examples and the Rust per-fixture-row approach already work. **No
    `nano_ros_use_board` (it's a phantom — referenced only in comments, never defined),
    no per-entry multi-platform.**
  - The rest is wiring (no R&D): embedded fixture rows (`platform` + `build_subdir` +
    `cmake_defs` with toolchain + `NANO_ROS_PLATFORM`/`NANO_ROS_BOARD`; the cmake lane
    already forwards `cmake_defs`), codegen `--board zephyr` (the unified embedded adapter,
    RFC-0032 §8a), and `just/<platform>.just` hookup.
  - **C2a SPIKE (2026-06-25) — found a THIRD gap; the build works but the runtime needs
    codegen.** Implemented gaps 1+2 and threadx-linux C end-to-end: the entry **built and
    linked** (the embedded link pass pulled in ThreadX startup + board TU + kernel/netstack;
    the `_NRC_DEPLOY` node gate kept the workspace nodes component-only). Gap-2 turned out to
    be a real bug vs the **documented contract** (`NanoRosNodeRegister.cmake:142–148` says the
    embedded carrier branches gate on `<rtos> IN_LIST _NRC_DEPLOY` — but the threadx + freertos
    branches were missing that gate; only nuttx had it). BUT the entry **segfaults at runtime**:
    - **Gap 3 (the true blocker): `nros codegen entry` for C/C++ is native-only.** Its
      `--help` says "Defaults to `native` — the only Entry-pkg target the C/C++ surface
      supports today (Phase 212.L.2)". Even with `--board zephyr`, the generated TU emits
      `int main()` → `nros_board_native_run_components` (the **native** runner), which clashes
      with ThreadX's `startup.c` main + `tx_kernel_enter` / `app_main` contract → SIGSEGV. The
      single-node `node_register` carrier emits the board-correct shape via a per-platform
      TEMPLATE (`cmake/templates/threadx_entry_main_c_typed.cpp.in`), but the multi-node LAUNCH
      codegen has **no embedded board runners** — it always emits the native runner.
    - **Conclusion: C2 is gated on a CODEGEN feature** — teach the C/C++ `nros codegen entry`
      emitter to produce per-board embedded runners (the app_main / board-run shape) for the
      LAUNCH (multi-node) case, mirroring the node_register templates. This is Rust-CLI work,
      not cmake. The two cmake fixes (entry embedded link + the node_register DEPLOY gate) are
      correct and ready to reapply once the codegen lands. Filed as **issue 0097**.
    - **Revised plan + work items (mapped 2026-06-25 — emitter is inline string builders, no
      template files; the N-node setup body, board run-classes, app_main macro, and the
      single-node templates all already exist, so the fix is the OUTER wrapper only):**

      **C2-pre — codegen + cmake (issue 0097). W1–W4 DONE + runtime-verified (2026-06-25).**
      The ws-c ThreadX entry BUILDS + LINKS + BOOTS the kernel, dispatches to the generated
      `app_main` → `ThreadxBoard::run_components`, brings the nros runtime online over a baked
      loopback locator, AND **delivers** `/chatter` cross-process to a native listener — the C2a
      runtime e2e (`tests/c_threadx_entry_e2e.rs`) is GREEN on a single host with **no veth
      bridge / no root**. Both prior "follow-ups" turned out to be two MORE pieces of carrier
      wiring the LAUNCH path was missing (the LAUNCH path builds the exe itself, so the
      `nano_ros_node_register` carrier's wiring never ran for it), now fixed in `nano_ros_entry`:
      (1) **locator bake** — define `NROS_ENTRY_LOCATOR` on the embedded entry target
      (`-DNROS_ENTRY_LOCATOR` cache > `LOCATOR` arg > per-board default; threadx-linux → loopback,
      QEMU → slirp `10.0.2.2`); the locator-less `run_components` overload reads it, so `nros::init`
      reaches a router (the nsos-netx POSIX-`connect()` shim dials loopback with no bridge). (2)
      **sizes-header ordering** — the same `add_dependencies` + file-level `OBJECT_DEPENDS` on the
      Corrosion mirror header the carrier uses, so a fresh embedded build dir compiles clean (no
      manual copy). Fixture `workspace-c-threadx-linux` (own `build-subdir`, baked
      `tcp/127.0.0.1:17553`) + the `just threadx-linux build-examples` C lane wire it in.
      - **W1 — C++ emitter embedded shape. DONE.** `emit_cpp.rs` (~383) already board-aware
        (`board_cpp_path()` → `ThreadxBoard`/…) but emits `int main(){ <Board>::run_components(
        &setup); }` for ALL boards → **double-mains** with the RTOS `startup.c`. For non-native:
        emit `#include <nros/app_main.h>` + `extern "C" int nros_app_main(...){ return
        <Board>::run_components(&__nros_entry_setup); }` + `NROS_APP_MAIN_REGISTER_VOID();` (the
        locator-less overload reads the `NROS_ENTRY_LOCATOR` macro — no codegen-side locator).
        Native keeps `int main`.
      - **W2 — C emitter embedded shape.** `emit_c.rs` (~128) is native-only (hardcodes
        `nros_board_native_run_components`, ignores `plan.board`). The board runners are C++ only,
        so for non-native emit a **`.cpp`** TU with the W1 shape, invoking each node via its
        existing `extern "C" __nros_c_component_<pkg>_create/configure` seam (exactly what
        `cmake/templates/threadx_entry_main_c_typed.cpp.in` does). Native keeps pure-`.c`.
      - **W3 — cmake reapply + board key.** `nano_ros_entry`: pass the **real** board key to
        `--board` (not the `zephyr` auto-derive — boards differ in spin/init); add the embedded
        `nros_platform_link_app` link pass; link `NanoRosCpp` for an embedded C entry (its TU is
        C++). `node_register`: add the documented `AND _NRC_DEPLOY` gate to the threadx + freertos
        carrier branches (real bug — only nuttx had it). Workspace root: accept
        `-DNANO_ROS_PLATFORM`/`-DNANO_ROS_BOARD` overrides (one board per configure).
      - **W4 — verify on threadx-linux C. DONE.** `native_threadx_entry` builds + links + boots +
        **delivers**: `tests/c_threadx_entry_e2e.rs` asserts cross-process `/chatter` from the
        embedded entry's talker to a separate native listener (≥3 received) — the first
        runtime-verified C embedded workspace entry. Backed by the locator-bake + header-ordering
        wiring in `nano_ros_entry` (the two ex-follow-ups) + the `workspace-c-threadx-linux`
        fixture row.

      **C2a — threadx-linux** C (host sim, run-verifiable) **DONE 2026-06-25** —
      `tests/c_threadx_entry_e2e.rs` GREEN; C++/mixed on threadx-linux follow the same path
      (reuse the locator-bake + header-ordering wiring). **C2b — freertos** C (QEMU build + run)
      **DONE 2026-06-25** — `tests/c_freertos_entry_e2e.rs` GREEN: the first QEMU-cross embedded
      workspace entry boots FreeRTOS on MPS2-AN385 + lwIP and delivers `/chatter` cross-process to
      a native listener. Three new pieces beyond the C2a wiring: (i) `board_cpp_path` gained a
      FreeRTOS arm (it fell through to `NativeBoard` → the codegen emitted the native runner, not
      `FreertosBoard::run_components`); (ii) the FreeRTOS `NROS_APP_CONFIG` TU (startup.c's
      network/scheduling) is generated in `nano_ros_entry` — ThreadX's `nros_platform_link_app`
      bakes its own, FreeRTOS's does not (the carrier did it, the LAUNCH path now mirrors that);
      (iii) the ws-c root maps the board → arm-none-eabi toolchain BEFORE `project()` (cross
      boards need `CMAKE_TOOLCHAIN_FILE` at the first compiler probe). The firmware's static
      `192.0.3.x` lwIP config drives a board-matching QEMU slirp net (`host=192.0.3.1`, a new
      `QemuProcess::start_mps2_an385_freertos_slirp`) + a `tcp/192.0.3.1:<port>` baked locator — no
      TAP/bridge/root. **C2b — nuttx: BUILD BLOCKER RESOLVED (2026-06-26, the per-`NROS_PKG_NAME`
      wall) — runtime QEMU-console pending.** The earlier "block": the NuttX image links the entry
      INTO the kernel via the cargo `nros-nuttx-ffi` build, which compiled `APP_EXTRA_SOURCES` in
      ONE `cc-rs` invocation with a SINGLE `APP_COMPILE_DEFS`; `NROS_C_COMPONENT` names each seam
      `__nros_c_component_<NROS_PKG_NAME>_*` via `-DNROS_PKG_NAME=<pkg>`, so a multi-node entry
      needs Talker.c with `=c_talker_pkg` AND Listener.c with `=c_listener_pkg` — two defines in one
      compile. **Solution (Option A — chosen over cross-building the libs): per-source `cc::Build`.**
      cc-rs supports many `cc::Build` instances with different defines (the code already made two,
      one C + one C++); now each mapped component source compiles in its OWN `cc::Build` with its
      pkg's `NROS_PKG_NAME` → its own archive. Three layers: (0) annotate the component lib with an
      `NROS_COMPONENT_PKG_SYM` property; (1) `nuttx_ffi_build.rs` parses `APP_EXTRA_SOURCE_PKGS`
      (`<abs-src>=<pkg>`) and compiles each solo — CRUCIALLY ordered AFTER the shared `app_cpp`
      entry archive so the entry's seam references pull the component objects (static-link order);
      (2) the board cmake extracts each component lib's SOURCES + pkg + includes from
      `LINK_INTERFACES` and hands them to the cc-rs build instead of linking the wrong-arch host
      `.a`. Plus the en-route fixes (NUTTX_DIR/APPS_DIR CACHE-promotion for the sibling subdir
      scope). **Verified: the multi-node ws-c NuttX entry now BUILDS a bootable `armv7a-nuttx-eabihf`
      ELF with BOTH `__nros_c_component_c_{talker,listener}_pkg_*` seams resolved** (`nm` confirms;
      the original blocker symptom is gone). This is the NuttX analog of how Zephyr (C2d) compiles
      each component as a separate static lib. Back-compat: empty `APP_EXTRA_SOURCE_PKGS` → the
      original single-archive behavior (the single-node carrier compiles its node as a direct
      source, no component lib in `LINK_LIBRARIES`, so the new extraction never fires).
      **RUNTIME — the earlier "HOST-WIDE nuttx-qemu console issue" was a MISDIAGNOSIS (DISPROVEN
      2026-06-27). The NuttX runtime WORKS.** Direct evidence on patched qemu 11.0.0
      (`-M virt -cpu cortex-a7 -nographic`): the generic `$NUTTX_DIR/nuttx` NSH image boots + prints
      `NuttShell (NSH) / nsh>` and accepts (delayed) piped stdin; the prebuilt rust talker
      (`examples/qemu-arm-nuttx/rust/talker/.../release/nuttx-rs-talker`) AUTO-RUNS, prints
      `nros NuttX platform starting (IP: 10.0.2.30, zenoh: tcp/10.0.2.2:7452)`, and — with a host
      zenohd up (`build/zenohd/zenohd --listen tcp/0.0.0.0:7452 --no-multicast-scouting`; 10.0.2.2 =
      the slirp gateway → host) — connects, declares the `/chatter` publisher, and **PUBLISHES
      0,1,2,3**. The prior "silence" was simply booting with NO router: the app fails fast with
      `Application error: Transport(ConnectionFailed)` (it DID print — the kernel/console were never
      the problem). So console + app auto-run + virtio-net + zenoh publish all work; the multi-node
      ENTRY is just not built/tested locally. **ENTRY RUNTIME DONE (2026-06-28,
      `tests/c_nuttx_entry_e2e.rs` GREEN — the C talker + listener in ONE NuttX kernel deliver
      `/chatter` 0..18 cross-process to a native observer over the slirp gateway; port 17861).** Two
      gaps closed: (1) **locator-bake ORDERING.** The LAUNCH path DID bake `NROS_ENTRY_LOCATOR` (via
      `target_compile_definitions`), but the NuttX board overlay's `nros_platform_link_app` ferries
      the entry target's `COMPILE_DEFINITIONS` into the cargo cc-rs kernel build AT CONFIGURE TIME,
      and that ferry ran BEFORE the locator block — so the entry baked the `<nros/main.hpp>` default
      (`tcp/127.0.0.1:7447`) and never reached the router (FreeRTOS/ThreadX link at BUILD time, so
      their order never mattered — masking the bug). Fix: set the `NROS_ENTRY_LOCATOR` def BEFORE the
      embedded link pass in `NanoRosEntry.cmake` (back-compat verified — freertos/threadx C entries
      still bake their locators + their e2e still pass). (2) **build target.** The workspace fixture
      build forced `cmake --build --target <entry>`, which on NuttX triggers the host `add_executable`
      link (`nros_board_link_app` marks it EXCLUDE_FROM_ALL, but an explicit `--target` still links
      it → undefined `main`/`nros_cpp_*` on the host toolchain). Fix: target `<entry>_build` (the
      cargo kernel-ELF custom target) on NuttX, mirroring the standalone `all`-build. New
      `workspace-c-nuttx` fixture row + `build_nuttx_workspace_c_entry()` resolver + the `just nuttx
      build-examples` C lane. **C2c — C++ DONE (2026-06-25)** — `tests/cpp_threadx_entry_e2e.rs` +
      `tests/cpp_freertos_entry_e2e.rs` GREEN: the C++ workspace's threadx-linux + FreeRTOS-QEMU
      entries deliver `/chatter` cross-process, reusing the C2a/C2b wiring VERBATIM through the C++
      emitter (only the cpp workspace root needed the same toolchain-map + conditional-subdir
      restructure the C root got). **mixed (C+C++/Rust) on threadx-linux DONE (2026-06-25)** —
      `tests/mixed_threadx_entry_e2e.rs` GREEN: the Rust heartbeat node links via the
      `nros_ws_runtime` umbrella, which on threadx-linux targets the host x86_64 triple (ThreadX
      sim = pthreads), so the Rust node compiles host-side like the native mixed entry — bootable
      C+C++/Rust image, cross-process `/chatter` delivery. **mixed on FreeRTOS: DONE +
      runtime-verified (2026-06-26).** `tests/mixed_freertos_entry_e2e.rs` GREEN — a C talker, a
      C++ listener, AND a no_std Rust heartbeat node in ONE bootable thumbv7m FreeRTOS image,
      delivering `/chatter` cross-process. The "blocker" (std Rust node vs no_std target) was real
      but smaller than thought — FOUR fixes: (1) `rust_heartbeat_pkg` made `#![no_std]` + dropped
      the nros `std` feature (alloc-only; the body was already std-free — nros API + a u32
      counter); (2) its `crate-type` reduced to `rlib`-only (a workspace node is always BUNDLED
      into the umbrella, never a standalone staticlib — the staticlib variant on a no_std cross
      target failed "no global allocator / #[panic_handler] required"; host std silently supplied
      them); (3) the `nros_ws_runtime` umbrella's platform-features gated on `CMAKE_CROSSCOMPILING`
      → `alloc;panic-halt;platform-<x>` (matching the board's plain nros-cpp tier; the std tier
      made nros-serdes/nros-params pull `extern crate std`) + the umbrella crate itself `#![no_std]`
      on cross; (4) the FreeRTOS app-task stack 256→512 KB (the 3-node + Rust + bigger-runtime
      image overflowed; the 2 MB heap absorbs it). **CRUCIAL FINDING: the umbrella is NOT host-only
      — Corrosion ALREADY cross-compiles it for the board triple** (the "Hosted workspaces only"
      comment was conservative). Back-compat verified: the host umbrella keeps `std` (CMAKE_
      CROSSCOMPILING false), so the threadx-linux mixed entry + the non-mixed freertos C/C++ e2e
      all still pass. The same no_std-node + umbrella-cross path is the foundation for any embedded
      Rust-mixed workspace — and the SAME crate-writer now drives the Zephyr/west lane
      (C2c-mixed-zephyr DONE, below). **C2d — zephyr C: build + native_sim
      runtime delivery PROVEN (2026-06-26), approach A.** The Zephyr build model is
      fundamentally different (west lane, `find_package(Zephyr)` → monolithic `app` target, not
      add_executable + nros_platform_link_app), so `nano_ros_entry` gained a zephyr branch — the
      C/C++ analog of zephyr-lang-rust's `rust_cargo_application()`: it puts the generated entry
      TU (an `int main(void)` driving `ZephyrBoard::run_components` — a THIRD codegen shape, since
      Zephyr's kernel calls `main` directly, NOT the startup.c `nros_app_main` shape) into `app`
      (whole-archived → strong `main`), and links the node component libs in via a placeholder
      static lib the sidecar targets. The locator threads in via `CONFIG_NROS_ZENOH_LOCATOR`
      Kconfig (no bake). The entry CMakeLists is itself a Zephyr app (`find_package(Zephyr)` +
      `nano_ros_entry(BOARD zephyr …)`); it includes NanoRosEntry (NOT NanoRosWorkspace) to avoid
      the corrosion nros build clashing with the Zephyr module. **Crucially the per-`NROS_PKG_NAME`
      wall that blocked NuttX does NOT apply** — Zephyr compiles each node component as a separate
      cmake static lib (its own define), then links them. Verified on native_sim/native/64: the
      C workspace entry (talker + listener) boots `zephyr.exe` and delivers `/chatter`
      cross-process to a native listener over NSOS host sockets (5 sent / 5 received in 20s, no
      bridge/root). The automated test landed: `tests/zephyr_entry_e2e.rs` (GREEN, 12.9s — the
      first Zephyr *workspace-entry* runtime test; the Rust one was build-coverage only) +
      `build_zephyr_workspace_c_entry()` resolver + a C workspace-entry record in
      `zephyr-fixture-leaves.sh` under `--include-workspace-entry` (built by `just zephyr
      build-fixtures`, distinct port 17831). **C2d-zephyr C: DONE.**

      **C2c-zephyr C++: DONE (2026-06-26)** — `tests/cpp_zephyr_entry_e2e.rs` GREEN: the C++
      workspace's native_sim entry (talker + listener, TYPED `std_msgs::msg::Int32`) delivers
      `/chatter` cross-process. Reuses the C2d entry-as-app wiring; the typed-interface path
      needed SIX fixes (the raw-pub C nodes hit none): (1) the Zephyr interface generator made
      idempotent across node pkgs that share a msg pkg (talker + listener both generate std_msgs
      → duplicate `std_msgs_cpp_ffi_build` target); (2) `::setvbuf` not `std::setvbuf` in the cpp
      Talker/Listener (Zephyr picolibc <cstdio> lacks the std:: name — a portability fix, good on
      every platform); (3) `nano_ros_entry` propagates each component's class-header include dirs
      onto `app` (the entry TU `#include`s `<pkg>/<Class>.hpp` but is compiled INTO app, which the
      sidecar's PRIVATE component link doesn't reach); (4) a HARD file-level `OBJECT_DEPENDS` on
      the per-build sizes headers for the SEPARATE cpp component libs (they pull the full nros-cpp
      action/client surface → `*_OPAQUE_U64S`; on a pristine multi-node build they raced the cargo
      header emit — a C node / single-node carrier compiles into `app` and dodges it); (5) skip
      the `NROS_GENERATED_INTERFACE_LIBS` link on Zephyr (the generated interface is whole-archived
      into `app`, not a linkable `<pkg>__nano_ros_cpp`); (6) the node-pkg's explicit
      `target_link_libraries(<comp> PUBLIC std_msgs__nano_ros_cpp)` guarded with `if(TARGET)` —
      the real culprit (an unresolved `-lstd_msgs__nano_ros_cpp` on Zephyr). All back-compat (the
      cmake-lane cpp threadx/freertos e2e still pass).

      **C2c-zephyr mixed: DONE (2026-06-27)** — `tests/mixed_zephyr_entry_e2e.rs` GREEN (13.7s):
      a C talker + C++ listener + Rust heartbeat in ONE native_sim `zephyr.exe`, delivering
      `/chatter` cross-process (port 17843). The earlier "double wall" verdict was BOTH points
      wrong:
      (1) **native_sim Rust = `x86_64-unknown-linux-gnu` (the HOST STD triple)**, not
      `x86_64-unknown-none` — `nros_detect_rust_target()` in `zephyr/cmake/nros_cargo_build.cmake`
      maps `CONFIG_BOARD_NATIVE_SIM` to the linux-gnu triple (the `modules/lang/rust` no_std note
      was about a real board, not native_sim). So the no_std node fix from mixed-FreeRTOS *also*
      isn't even needed on native_sim — the node compiles std, exactly like the mixed-native and
      threadx-linux entries.
      (2) **No entry-point conflict.** The Zephyr ENTRY path does NOT use `rust_cargo_application()`
      — `nano_ros_entry(BOARD zephyr)` (C2d) already puts the generated `int main` into `app`. The
      only real gap: the west lane built plain `nros-cpp` and never BUNDLED the workspace Rust node.
      Fix (low blast radius, opt-in): the `nros_ws_runtime` umbrella crate synthesis was factored
      out of `NanoRosRuntimeCrate.cmake` into `nros_write_runtime_umbrella_crate` (NO_STD +
      CPP_FEATURES now explicit args, so native_sim picks std while a real board picks no_std), and
      the zephyr `nros_cargo_build` gained a `MANIFEST_PATH` option. `zephyr/CMakeLists.txt`, gated
      on `NROS_WS_RUST_NODE_DIRS` (set by the mixed entry BEFORE `find_package(Zephyr)`), synthesises
      + builds the umbrella (nros-cpp + the node, one staticlib) and links THAT in place of plain
      nros-cpp/nros-c — the west-lane analog of the cmake-lane archive swap. nros-c/nros-cpp stay
      BUILT (their build.rs writes the per-build headers) but unlinked; `NanoRos::NanoRosCpp` isn't
      a target on Zephyr, so the node libs resolve their nros refs from the single umbrella at `app`
      link (no REGISTRY split). The mixed cpp_listener_pkg needed the same two C2c-cpp portability
      fixes that were latent until it first built on Zephyr: `::setvbuf` and the `if(TARGET
      std_msgs__nano_ros_cpp)` guard. **All C2 embedded entries that have a host/sim path now
      deliver runtime; the SAME umbrella crate-writer serves both the Corrosion and the west lanes.**
      Back-compat: the cmake-lane refactor is a pure extraction (cmake-lane keeps NO_STD ==
      CMAKE_CROSSCOMPILING); c/cpp zephyr entries take the non-umbrella else-branch unchanged.
      Toolchains present locally: freertos (arm-none-eabi + qemu), nuttx (arm-none-eabi/riscv),
      threadx-linux (host), zephyr (west); esp32 (idf.py) absent → skipped.

### Track D — Tests (close the C/C++/mixed gap)
A runtime e2e test per workspace + per feature, asserting behaviour (not just a build):
- starter: service call returns, action goal completes, param get/set round-trips,
  lifecycle transitions, log line appears.
- advanced: CRC catches a corrupted frame, tiers schedule by priority, bridge forwards
  across RMWs, QoS deadline-missed fires.
- Each as a build-stage fixture (`examples/fixtures.toml`) + a `nros-tests` consumer
  (no compile-in-test — prebuilt fixture, per AGENTS.md). C/C++/mixed currently have
  zero runtime tests; this is the biggest correctness win.

## RE-SEQUENCE (2026-06-19) — declarative-API gaps found during A1/A2

Implementing A1 (services) + starting A2 (parameters) surfaced that the **declarative
Node-pkg API does not yet support several features** the plan assumed (issue **0089**):

- **A2 (parameters): ~~BLOCKED~~ RESOLVED (phase-264 W4).** The missing runtime
  parameter-value read on `CallbackCtx`/`TickCtx` landed as `ctx.parameter::<T>(name)`
  (live, gated on `param-services`); the Rust param demo (`ws-params-rust`) + e2e are
  done — see A2 above.
- **A1 for C/C++/mixed: degraded.** C/C++ service-in-component is raw-CDR only (no
  typed `bind_service<C,&C::method>`); a faithful demo needs an API add.
- **A1 service CLIENT (Rust): shipped but via the undocumented `tick(TickCtx)` surface**
  (calls can't run in `on_callback`). A1 is the first to exercise it — needs a book note.

These are real API-maturity gaps, not example bugs. Per the plan's guardrail ("don't
fake the demo"), **re-sequence to the features the declarative API FULLY supports**,
and gate the rest behind issue 0089:

- **Do next (fully supported in the declarative shape):** **B1 safety — DONE** (no
  new node-API needed; `ws-safety-rust` ships). Then **B2 tiers** (system.toml
  `[tiers]` + `callback_groups`, no runtime API) and **A5 logging** (the `nros-log`
  facade). **A3 lifecycle is also GATED** (0089 #3 — the macro doesn't wire
  `[lifecycle]` for the cargo shape).
- **Gated on 0089 (mature the API first):** A2 parameters; A1 C/C++/mixed (typed
  service bind); A4 actions client side (same `tick` surface as services-client).
- **A1 Rust services: DONE** (server + client both build; see A1 above).

## Sequencing (original)

A1 → A2 → A3 → A4 → A5 (starter, rust first as the reference, then c/cpp/mixed per
wave), interleaving Track D tests as each feature lands. Track B advanced workspaces
are independent — pick up after the starter quartet (B1 safety first; it's already
wired by phase-261). Track C parity last (most build-infra, least feature-novel).

Each wave: implement for Rust (reference), then project to c/cpp/mixed; add the fixture
+ runtime test; update the book `getting-started/workspace-*.md` + the workspace README
coverage matrix; `just ci`.

## Acceptance

- Each starter workspace boots its `showcase.launch.xml` with services + actions +
  parameters + lifecycle + logging working, in all four languages, with a runtime test
  per feature.
- Each advanced workspace demonstrates its one differentiator end-to-end with a test.
- The README in `examples/workspaces/` carries a feature × language × workspace matrix
  so a user can find "feature X in a real workspace" in one place.
- No feature remains demonstrated ONLY in a single-node example or a stub fixture.

## Risks / notes

- **Scale.** This is large (≈6 starter feature-pkgs × 4 languages + 6 advanced
  workspaces + tests). Waves are sized to ship independently; the starter quartet (A1–A4
  for Rust) is the highest-value first slice.
- **C/C++ feature maturity.** Some features are richer in Rust today (lifecycle,
  actions). Where the C/C++ API lags, the wave surfaces the gap as a tracked issue
  rather than faking the demo (tests must fail-loud on an unimplemented path).
- **Don't bloat the starter.** The minimal `system.launch.xml` stays talker+listener;
  features live behind `showcase.launch.xml` so the onboarding path is still small.
- **Reuse, don't duplicate.** Port node logic from the existing `examples/native/*`
  single-node apps into reusable node-pkgs; the workspace is the composition, not new
  node code.
