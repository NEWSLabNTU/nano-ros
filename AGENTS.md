# Repository Guidelines

## Project Structure & Module Organization

nano-ros is a Rust workspace for a `no_std` ROS 2 client stack with C/C++ integration. Core crates live under `packages/core/`; RMW backends under `packages/rmw/zenoh/`, `packages/rmw/xrce/`, and `packages/rmw/cyclonedds/`; board/platform support under `packages/boards/` and `config/`; drivers under `packages/drivers/`; and reusable integration tests under `packages/testing/nros-tests/`. Shell and smoke fixtures live in `tests/`. Examples are standalone copy-out projects under `examples/`, with the canonical shape `examples/<platform>/<language>/<example>/`; the RMW is selected at build time.

**Supported hosts: Linux (primary) and *BSD (POSIX path). macOS is NOT supported** (dropped 2026-06-18, phase-260): no macOS CI runner means macOS-specific link/section paths ship un-run, so the project does not carry them. Do not add `APPLE`/`target_os = "macos"`/`env::consts::OS == "macos"`/`*-apple-darwin` branches to nano-ros source, CMake, or CI (issue 0916 — the `"macos"` string spelling survived phase-260's sweep because its acceptance named only `apple`/`darwin`/`APPLE`); embedded RTOS targets + the Linux host are the supported surface.

Reference and contributor docs live in `docs/`; user-facing mdBook docs (the nano-ros Book: users and porters) live in `book/src/`, and contributor docs (nano-ros Internals) in `book-internals/src/` (RFC-0123); build orchestration lives in `justfile` and `just/*.just`.

## Design Documents (RFCs)

`docs/design/` is the design source of truth: numbered, living RFCs (`NNNN-slug.md`) with a
`status` of `Draft` / `Stable` / `Superseded`. [docs/design/ARCHITECTURE.md](docs/design/ARCHITECTURE.md)
is the finalized whole-system view; [docs/design/README.md](docs/design/README.md) is the index.
New RFC: copy `docs/design/0000-template.md`.

Two rules:

- **Design rationale goes in an RFC, never only in a phase doc.** Phase docs in `docs/roadmap/`
  are work breakdowns; they name the RFC they implement in an `Implements: RFC-NNNN` header.
- **Every work item states its status on one line** (user ruling 2026-11-12: phase docs
  maintain progress and acceptance status). Under each `### W<n>` heading:
  `- **Status:** OPEN`, `DONE (<when, PR>)`, `BLOCKED (<what>)` or `DROPPED (<why>)`. Mark
  DONE only what is done. A phase is archived only when no item is OPEN or BLOCKED. Gate:
  `just check phase-item-status` (unmarked items from before the rule are a per-doc baseline:
  a doc may not rise above it, and a new phase marks every item. Marking items never requires
  touching the baseline file; it is lowered in a periodic `--update` PR).
- **Drift rule:** flipping an RFC to `status: Stable` requires updating the matching section of
  `ARCHITECTURE.md` in the same commit.

## Build, Test, and Development Commands

**Start with bare `just`** — phase-399 made it print the ~8 verbs you actually
type, grouped by when you need them, instead of the 215-line `--list` wall it
used to be.

The gates (`just check list --counts` says how many) live in `just/check.just`,
brought in with **`mod check`**, so the
verb is `just check <name>` and the recipes are named for what they check —
`just check fast`, `just check leaf-lockfiles` — with no `check-` prefix on the
recipe itself. The old flat `check-<name>` spelling is GONE; there are no
forwarders, so a stale call site fails loudly rather than resolving to something
else.

Four entry points live in the module beside the gates: `default` (the full tier,
and it must stay FIRST — `just check` runs a module's first recipe, not the one
named `default`), `fast`, `fast-serial` and `build`.

**Adding a fast gate is writing its recipe. There is no list to append to**
(issue 1072). `fast-serial:` used to carry all 218 names as a sorted
dependency list, and that list was the single busiest merge target in the tree
— 15 of the 31 pull requests open on 2026-09-05 touched `just/check.just`, and
two authors adding ALPHABETICALLY ADJACENT gate names insert at the same base
line, which git cannot merge. No `.gitattributes` driver can fix it either,
because GitHub rebases queue entries server-side (issue 0884), so the shared
line was deleted rather than reformatted.

Membership is DERIVED from the recipe's own attributes: a recipe in
`just/check.just` is a fast gate unless it carries `[metadata("tier",
"build")]`, `[metadata("tier", "compile")]`, one of the four laneless tiers
with its reason (`post-build`, `live`, `manual`, `verb`), or declares
parameters (a gate runs as `just check <name>`, with nothing after
the name). There is no gate list anywhere, so two pull requests adding gates
never touch the same line. `scripts/check/check-gate-lists.py --list <lane>` is
the one place that derivation lives; the gate harness and
`check-gate-visibility.py` both ask it rather than parsing the justfile, and it
exits non-zero rather than emitting a short list.

**Gates run as nextest tests** (phase-543): `packages/testing/nros-gates` is a
`harness = false` binary whose tests are the gates, `just check lane <lane>`
runs one lane of `.config/gate-lanes.toml`, and `fast`/`build` are that lane
restricted to a tier (`NROS_GATE_SCOPE`, default `dev`). A gate in scope that
skips is RED; a gate that needs something a lane does not claim declares it,
`[group('needs:<cap>')]`, and is listed as not run, by name.

Give a gate the build tier only when it CANNOT run without something built
— **not** as a default, because since phase-396 W1 that tier runs on
`schedule`/`workflow_dispatch` only (since phase-559 W7, in `host-tests.yml`'s
daily `check-build` job, no longer `gate.yml`) and therefore gates nothing a
merge passes through.

- `just --list`: show every recipe (215 of them; the answer is usually bare `just`).
- `scripts/bootstrap.sh`: first-time entrypoint; installs/checks `just`, then prints setup choices.
- `scripts/bootstrap.sh base`: first-time native/ROS/zenoh quick-start setup.
- `scripts/bootstrap.sh all`: contributor/full-matrix setup; pulls and installs every supported SDK tier.
- `scripts/bootstrap.sh platform <platform>`: first-time focused setup for one platform.
**One verb, one scope, one position (phase-411 W3).** `setup`, `doctor`, `build`
and `test` all take the same word in their first argument: a PLATFORM (`native
zephyr freertos nuttx threadx_linux threadx_riscv64 esp32 esp_idf qemu px4 xrce
cyclonedds`) or a PRESET, which today is exactly the fixture lanes (`all linux
tier1 tier2 tier2-nightly`). `just setup zephyr` was already this shape; the
other three now follow it. The vocabulary is `scripts/build/scope.sh`, one
namespace, gated by `check-scope-namespace` — a preset may share a platform's
name only while it denotes the same scope, which is why `linux` is legal as
both. `NROS_SCOPE_EXPLAIN=1 just build tier2` prints the command a scope
resolves to without running it.

Naming a scope IS the specification of what you asked to be covered; a bare
`just test` is best effort over what is provisioned, and prints the probed set
rather than reading a recorded one. `just <platform> <verb>` still works and
still is the implementation — it prints a deprecation for one release.

- `just setup`: print setup choices; does not fetch/install.
- `just setup base`: install the base quick-start SDK/tooling tier.
- `just setup all` or `just setup tier=all`: install the full contributor/test-all tier.
- `just setup <scope>`: install a focused platform SDK/tooling tier.
- `just doctor`: host tooling, then a PROBE of every platform (the derived default scope).
- `just doctor <scope>` / `just doctor tier=all`: one scope's readiness, or the pre-407 tier walk.
- `just build <scope>`: that scope's test fixtures — a lane routes through
  `build-test-fixtures lane=<lane>` (which stamps coverage), a platform through
  `just <platform> build-fixtures` (which does not).
- `just test <scope>`: that scope's tests. Verbosity is a FLAG now (`verbose` /
  `-v` / `--verbose`, anywhere in the arguments) — `just test 1` no longer means
  verbose, which is the incompatibility phase-411 accepts.
- `just build`: build the workspace plus generated bindings and transport artifacts.
- `just build-examples`: build the workspace and example matrix.
- `just build-test-fixtures`: prebuild binaries required by the full test matrix.
- `just build-all`: run the broad build tier; it auto-routes through the GNU make jobserver path when the pinned make/ninja tools are available.
- `just <platform> build`, `just <platform> build-examples`, `just <platform> build-fixtures`, `just <platform> build-all`: run platform-scoped tiers first when a platform-specific failure appears.
- `just test-unit`: fast workspace unit tests.
- `just test`: standard dev tier; skips heavy platform/ROS 2 groups.
- `just test-all`: full matrix, doctests, Miri, and C codegen tests. Run `just build-test-fixtures` first.
- `just check`: formatting and clippy checks across Rust, C, C++, and Python surfaces.
- `just ci quick`: the verb to run before a pull request goes ready
  ([GL-0058](docs/guidelines/0058-run-the-tier-the-diff-earns.md)). The diff
  picks the tier ([GL-0159](docs/guidelines/0159-the-diff-picks-the-tier.md)): `check fast` alone for documentation, `check fast` plus clippy
  and the nextest `rdeps()` of the changed packages for a diff inside packages,
  and `just ci gate` for anything else. `python3 scripts/ci/quick-scope.py
  --explain` previews the tier and the packages whose tests run, building
  nothing.
- `just ci gate` (`just ci l1` forwards): `check` plus `test-unit`, and it builds
  **no fixtures**: only `test`/`test-all` require them. The merge queue's batch
  run is the full verdict; run this locally to reproduce a queue red.
- `just ci`: `check` plus `test-all`. Requires a fixture build; run it when you
  need fixture-backed coverage.

Treat `<platform>` as target families such as `qemu`, `zephyr`, `freertos`, `nuttx`, `threadx_linux`, `threadx_riscv64`, `esp32`, or board groups. Support services such as `zenohd`, `cyclonedds`, and `xrce` are not platform scopes.

Codex sandbox notes:

- `just` may fail before running a recipe if the default runtime
  directory is read-only, with an error about creating a temporary
  directory under `/run/user/.../just`. In that environment, rerun with
  `XDG_RUNTIME_DIR=/tmp`.
- Cargo commands inside `just` may need to update the user's registry
  cache under `$HOME/.cargo`. If a recipe fails with read-only
  filesystem errors in `.cargo/registry`, rerun the same command with
  sandbox escalation rather than treating it as a project failure.
- A failed pre-nextest Cargo setup can leave an old
  `target/nextest/default/junit.xml` in place. If a recipe prints
  slow-test output after such a setup failure, verify whether nextest
  actually ran before trusting the timing report.

## Coding Style & Naming Conventions

Rust uses edition 2024 and `rustfmt.toml` with nightly-only formatting options. Use `cargo +nightly fmt` or `rustup run nightly cargo fmt`; stable rustfmt produces different output. C and C++ follow `.clang-format` based on LLVM, 4-space indentation, and a 100-column limit. **clang-format output drifts across major versions** (e.g. v17 vs v22 reformat `reinterpret_cast<T(*)[N]>` differently → spurious `just format`/`check-{c,cpp}-fmt` diffs), so the version is **pinned in `.clang-format-version`** and provisioned by `just setup-clang-format` as a PROJECT-LOCAL binary at `build/clang-format/bin/clang-format` (the standalone binary extracted from the exact-version PyPI `clang-format` wheel — no venv, no `pip install`, nothing user-wide; like `build/qemu`). Run as part of `just setup`. The `format-*`/`check-*-fmt` recipes resolve that pinned binary via `scripts/dev/clang-format.sh` (`nros_clang_format`), falling back to a PATH `clang-format` with a loud version-skew warning. `just doctor` reports the pin status. Keep crate names and package paths in the existing `nros-*`, `zpico-*`, backend-specific, and platform-specific patterns.

Project naming:

- `nano-ros`: prose and docs.
- `nros`: crates, Rust/C identifiers, and `CONFIG_NROS_*`.
- `nano_ros`: C header dir, CMake targets, and CMake helpers such as `nros_generate_interfaces()`.

## Testing Guidelines

Prefer the narrowest tier that covers the change. Reusable Rust integration tests belong in `packages/testing/nros-tests/tests/`; shell tests belong in `tests/`; temporary tests can start as Bash and should be promoted when reused. Tests must fail on unmet preconditions with `assert!`, `bail!`, or the project skip helper; do not silently `eprintln!` and return from a test.

**New runtime tests join a matrix, not a new file.** A (platform × language × RMW × workload) coordinate belongs as a cell in `matrix::CELLS` (self-contained/baked) or `interop::CELLS` (live ROS 2 peer + direction), consumed by the existing rstest consumers — phase-331 W4 put workspace RMW cells there too. Hand-coordinated per-cell test files are the pre-RFC-0051 shape the tree keeps having to re-consolidate (phase-295, phase-329); the taxonomy and the fold-in plan are in [phase-329](docs/roadmap/archived/phase-329-test-taxonomy-completion.md). Fixture builds are **lane-scoped** (#393): `just build-test-fixtures lane=<all|linux|tier1|tier2|tier2-nightly>` builds exactly the lane's coordinates and stamps the scope; build the lane you will test rather than the whole matrix. **But a lane's coordinates are what it keeps FRESH, not what its run needs to EXIST** (#482) — the two are separate questions, mapped by `nros_lane_build_lane` (declared by `CiLane::run_scope`), and `_require-fixtures` refuses a mismatch instead of letting the run discover it 231 failures later. Every lane narrows its run by fixture COORDINATE (`NROS_TEST_COORDS`; tier 2 and the nightly lane since phase-340 W3, tier 1 since phase-395 W19), so each is its own build lane — `just build-test-fixtures lane=tier2 && just ci matrix`. The tier-1 NAME filter (`NROS_TEST_SCOPE=linux`) is retired (issue 1900): nothing had set it since W19, and a test asks the lane before it probes the host, which `scripts/test/check-out-of-lane-deselected.py` proves on the `ci gate` lane. Name filtering could never express tier 2: it is 1-wise over platform, so every platform is in the lane and a platform-token filter excludes nothing, while the saving is in lang x rmw *within* a platform (#357). The coordinate narrowing therefore happens in the fixture RESOLVER (`nros_tests::fixtures::lane`), which attributes a resolved artifact back to its `examples/fixtures.toml` row through `row_artifact_root()` — the sibling of `row_coord()`, so the BUILD's `--coords-from` filter and the RUN's skip are one predicate over one coordinate file. Out-of-lane fixtures report `[SKIPPED:lane] out of lane`; an IN-lane fixture that is absent or stale still fails hard, and a path no manifest row claims (zephyr west leaves, the compile-check lane, the shared `build/cargo-fixtures` dirs — all built module-level) is never skipped.

**No compilation inside tests.** A test must not invoke `cargo build`, `cmake --build`, `idf.py build`, `west build`, `nros generate` + compile, or any other compiler/build at run time. Compilation belongs in the **build stage** — `just build-test-fixtures` and the per-platform `build-fixtures` lanes (driven by `examples/fixtures.toml`). A test consumes a **prebuilt fixture artifact** and exercises its behavior. Reasons: in-test builds make the test wall-clock dominated by compile time (so they blow the per-test timeout under any load and report as spurious `timed out` failures), serialize on the cargo/cmake build locks, and conflate "does it build" with "does it behave". If a test's *intent* is to verify that something compiles (a macro form, a codegen output, an API shape), make it a **fixture in the build step** — add a row to `examples/fixtures.toml` (or a build-lane target) so the artifact is built once during `build-test-fixtures`, and have the test assert the fixture exists / inspect the built artifact, the same way the native C/XRCE tests consume their prebuilt CMake fixtures. The build either succeeds (fixture present → test checks it) or fails loudly in the build stage where it belongs. **A LINT verdict is a compile intent too** — if what the test wants is "this code is warning-free / clippy-clean", the row's builder is `cargo-clippy` (issue 1230), which stages the tree exactly like `cargo-check` and runs clippy instead; put the `deny` attributes in the staged crate so the verdict is the build's, not a substring search over someone's stderr. **A compile that MUST FAIL is a compile intent too** (issue 1620) — it is no longer an exception: a `cargo-check-verdict` / `cmake-configure-verdict` row runs it in the build stage, records the exit status and stderr (`.verdict`, `verdict.stderr`) and succeeds whatever the compiler said, and the test asserts the recorded diagnostic via `nros_tests::fixtures::require_compile_verdict`. And if the code under check does not exist until something GENERATES it, that is not a reason to keep the compile in the test: give the template crate a `build.rs` that path-depends on the generator (`fixtures/generated_message_crate` does), which also buys the staleness edge for free — cargo's dep-info names every generator source and `compile-check-signature.sh` folds it into the row's `.inputsig`.

**Test names describe behavior, not phase numbers.** Name a test for what it verifies, e.g. `zephyr_xrce_service_request_reply_e2e`, `rust_talker_to_cpp_listener_delivers`, `main_macro_accepts_no_arg_form`. Do **not** encode roadmap phase numbers in test names or test-file names (`phase212_n9_main_macro_forms`, `phase217_c_fvp_runtime`); phases are planning artifacts that go stale, and a phase-numbered name tells a future reader nothing about what broke. Cross-reference a phase in a doc-comment if useful, not in the identifier.

**Fixture prerequisites are provisioned by `nros setup`.** The build-stage test fixtures (`build-test-fixtures` + `scripts/build/compile-check-fixtures.sh`) need the cross toolchains, `corrosion`, `cmake`, etc. (plus `nros-launch-resolve`, built by `just setup-launch-resolve`). These are installed by `nros setup` / `just setup all` (RFC-0014), NOT built ad-hoc. Before a fixture build or a `test-all` run, ensure they are present with `just doctor tier=all` (it lists every tier's prereqs as `[OK]` / `[MISSING]`); run `nros setup <board>` / `just setup all` to fill gaps. A fixture that can't build because a toolchain is absent is an environment gap to fix via setup — not a per-test workaround. (If you find a prereq a fixture needs that `nros setup` does not provision, add it to the SDK index / setup flow rather than hand-installing it.)

For platform failures, rerun the closest platform recipe first, for example `just zephyr build-all`, `just freertos build-fixtures`, or `just qemu build`, before spending time on root `just build-all`.

Native C/XRCE tests are runtime-only and consume prebuilt CMake fixtures under `examples/linux/c/{talker,listener}/build-xrce/`. If `c_xrce_api` fails with `Test fixture binary not prebuilt`, run `just linux build-fixtures` or `just build-test-fixtures` before debugging runtime behavior. A focused verification of phase 177.9.C passed with `just linux test-c-xrce verbose` after fixture prebuild.

**Multi-edition ROS interop (RFC-0058 / phase-309).** A host installs exactly one ROS 2 edition (humble→22.04, jazzy→24.04 — apt trees don't coexist), so codegen + interop against OTHER editions run in per-edition docker images through the `nros_tests::ros_env::RosEnv` provider (test-only; never in the product/CLI/user build). `HostRosEnv` sources the host `/opt/ros/<distro>` (the DEFAULT edition, today's `ros2.rs` path, unchanged); `DockerRosEnv` runs commands in a locally-built `nano-ros-ros:<distro>` image (`--network host`), spawns peers + `domain_bridge` (RAII: killing `docker run` does NOT stop the container, so `RosPeer` `docker kill`s a named container on drop), and runs `nros generate-rust` in-container (host `nros` bind-mounted — glibc is backward-compatible). These lanes are **opt-in**: excluded from `just ci`; run them with `just ros_editions ci <distro>` (builds the image on demand, then the smoke/codegen/bridge tests). To add an edition, run the recipe with a new distro arg — W2–W5 are distro-parametric. Adding a live nano-ros publisher (built against an edition's generated code) to the bridge lane is the remaining product-interop step; the cyclone wire path is already edition-compatible (proven by issue 0267 against live jazzy). **Rich E2E (phase-310):** `ros_editions_e2e_{pubsub,service,action}.rs` cover pub/sub, service, and action in BOTH directions (nano-ros ↔ live edition peer, direct same-domain cyclone), driving the six native example nodes built per-edition by `just ros_editions build-e2e-fixtures <distro>` against a container-side `ros2` CLI + rclpy servers. Nano-ros nodes are wrapped `bash -c 'exec … 2>&1'` so `env_logger`'s STDERR markers reach the captured stdout. All lanes fold into `just ros_editions ci <distro>` (jazzy + iron). **RMW axis (phase-311):** the harness crosses the edition axis with `Rmw` {Cyclone, Zenoh, Xrce}. Fixtures build per-(edition, rmw) into `target-ros-edition-<distro>-<rmw>/` (`build-e2e-fixtures <distro> <rmw>`; cyclone lanes now use the same `-cyclone` suffix). Delivered matrix: **{jazzy, iron} × {cyclone, xrce}**, both directions, pub/sub + service + action, green. The **XRCE lane** (`ros_editions_xrce.rs`) runs the relocatable micro-XRCE Agent from the nros SDK store ON THE HOST (`spawn_xrce_agent`; the launcher resolves its bundled Fast-DDS libs) bridging a nano-ros `rmw-xrce` node ↔ a `rmw_fastrtps_cpp` container peer (`Middleware::FastRtps`, `--network host`, same domain). **Zenoh lane deferred on issue #0291** (zpico then pinned zenoh 1.7.2, now 1.8.0; a stock jazzy `rmw_zenoh_cpp` is 1.11.2 — needs a zpico bump). **`NROS_RMW` footgun:** `just ros_editions ci` exports `NROS_RMW=<token>` as a lane selector, and that env LEAKS into the spawned nano-ros node, where `Executor::open` resolves the backend by matching the value against the backend's REGISTERED name. Cyclone registers as **`cyclonedds`**, NOT the short harness token `cyclone` — an ambient `NROS_RMW=cyclone` mis-resolves → `Transport(ConnectionFailed)` (a silent, discovery-looking red). So `nano_node_cmd`/`nano_node_cmd_rmw` set `NROS_RMW` EXPLICITLY to `Rmw::nros_rmw_name()` (the canonical `cyclonedds`/`zenoh`/`xrce`), never inheriting the ambient value. **Zenoh lane (`ros_editions_zenoh.rs`, jazzy):** zpico node ↔ a host-net `rmw_zenohd` (`spawn_zenoh_router`, readiness-polled) ↔ a `rmw_zenoh_cpp` peer. Only jazzy ships `rmw_zenoh_cpp` (iron/humble skip loudly). 5/6 green — ROS→nano action SERVER is #0292 (`#[ignore]`). **The ROS edition is selected on the standalone examples like the RMW** — a `ros-humble`(default)/`ros-iron`/`ros-jazzy` passthrough feature forwarding to `nros` + `nros-rmw-zenoh?` (NOT a hardcoded `ros-humble` on the `nros` dep); `build-e2e-fixtures <d> <rmw>` regenerates msgs per edition (real RIHS01) + builds `--features "rmw-<x> ros-<d>"`. This is what puts the real RIHS01 type-hash tail in the zenoh keyexpr (compile-time cfg-gated on `ros-iron`/`ros-jazzy` in `nros-rmw-zenoh`). **#0291 lesson:** zenoh's wire is proto `0x09`-stable across 1.x, so zpico 1.7.2 (now 1.8.0) interops with jazzy's 1.11.2 — a version bump was NEVER the fix; the keyexpr type-hash was. **zpico domain gotcha:** the native zpico zenoh node uses a COMPILE-TIME domain (0) — it ignores `ROS_DOMAIN_ID`/`NROS_DOMAIN_ID` at runtime (unlike cyclone), and the domain is the first keyexpr segment, so a zenoh peer must run on domain 0 to match.

## SDK Environment Defaults

Keep repo-local SDK defaults centralized in `just/sdk-env.just`. This includes paths such as `FREERTOS_DIR`, `NUTTX_DIR`, `THREADX_DIR`, `NETX_DIR`, and `PX4_AUTOPILOT_DIR`. Local overrides belong in `.env` or the caller environment. (`NROS_ESP_IDF_WORKSPACE`, `NROS_ESP_IDF_ENV_SHIM` and `IDF_PATH` were on this list until phase-468 W2 retired the ESP-IDF port; nothing exports them now.)

Do not duplicate those defaults in package code, tests, examples, CMake, or scripts. Packages and examples must remain position-independent: they may read explicit environment variables and should skip or fail with a clear setup hint when a required SDK variable is absent, but they must not assume the checkout lives at a particular repo-relative path.

Shells that need the same defaults should source `scripts/sdk-env.sh`, which evaluates `just/sdk-env.just` and exports only missing variables. `.envrc`, `setup.bash`, and `setup.fish` all use that adapter. When a direct `cargo test` or `cargo nextest` run needs these defaults, either source `scripts/sdk-env.sh` first or run it through a `just` recipe so `just/sdk-env.just` is imported and exported to the child process. Prefer adding a focused `just` test helper over adding repo-path fallbacks inside `packages/`.

## Build-Cache Root (RFC-0070)

`NROS_BUILD_ROOT` names the ONE directory every build cache lives under; it
defaults to `<repo>/build`, so an unset environment behaves exactly as before.
Set it to move the whole cache tree to a faster or larger volume — the
generalisation of what `NROS_ZEPHYR_BUILD_ROOT` already does for one family.
This matters more than it sounds: the native fixture lane alone holds ~115 GiB
of target dirs, and phase-340 measured the checkout's volume at 96 % full.
A root this checkout does not own is CHECKOUT-SCOPED to
`<root>/checkouts/<name>-<hash>` (issue 1921), so two checkouts naming one root
share nothing under it; read it through the helpers below, never as the raw
variable (`build_root_derivation.sh` refuses a direct read).

Scripts must derive cache paths through `scripts/build/build-root.sh`
(`nros_build_root`, `nros_build_dir <kind> [<coordinate>...]`) rather than
spelling a literal. A cache directory is `<root>/<kind>/<coordinate>` where the
coordinate uses the fixture-manifest vocabulary (platform, lang, rmw,
feature-sig); a new ad-hoc suffix is a bug, not a naming choice.

The build, the staleness gate and the test resolver must call the SAME
derivation — the #393 rule applied to paths. `check-build-root` (in
`check-fast`) asserts the derivation's output, and the migration is deliberately
ordered derivation → callers → paths → gate, because there are still 236
hardcoded cache-path literals across 17 files. Do not move a directory before
its readers agree on where to look. → RFC-0070, phase-334 W2.

## Toolchain & SDK Provisioning

Design rationale → RFC-0014 (`docs/design/0014-nros-setup-toolchain-management.md`). Operational
contract:

Host toolchains/tools (`qemu`, cross-GCC, `openocd`) are provisioned by `nros setup`,
not built ad-hoc. `nros-sdk-index.toml` (repo root) is the SSOT: each `[tool.*]` has a per-host
sha256-pinned prebuilt `dist` **and** a `[tool.*.source]` recipe; `[source.*]` build with the app;
`[gated.*]` (NVIDIA SPE, ARM FVP) are never fetched, only instructed. Prebuilt assets live on the
separate `NEWSLabNTU/nano-ros-sdk` repo's Releases (referenced by URL, not a submodule).

- `nros setup <board>` / `nros setup --tool <name> [--prefix <dir>]` installs to
  `$NROS_HOME/sdk/<tool>/<version>/` (`.nros-provenance` + `nros-sdk.lock` record it).
- **`nros` is the single SDK resolver:** platform builds lazy-install a board's index tools on
  first use (`setup::ensure_tools`; opt out via `NROS_NO_AUTO_SETUP`) and prepend the locked store
  `bin/` to the child PATH. (The former `nros build`/`deploy` verbs were retired in Phase 222 —
  `nros doctor` lints for leftovers.) **Non-`nros` scripts, the test harness, and
  CMake do NOT resolve SDK paths — they assume the SDK is given and only check + warn**
  (`nros doctor` / `just <plat> doctor`). Do not re-add store-path probing to test code.
- `just qemu setup-qemu` / `just zenohd setup` are **thin `nros setup --tool` callers** (install
  into `build/<tool>` where the harness looks). Do not reintroduce the in-tree configure/make or
  the `third-party/qemu` submodule build. `just <tool> build` still source-builds for devs.
- ESP32 = **ESP32-C3 (RISC-V)** (`riscv32imc-unknown-none-elf` via rustup + build-std, espflash,
  Espressif `qemu-system-riscv32` fork). Needs no index host-tool.
- CI gate: the `sdk-index` job in `.github/workflows/gate.yml` sha256-verifies any index `dist` change. Bump a
  tool's `-nros<N>` suffix when rebuilding the same upstream version with different config.

## C/C++ Integration Shape

C and C++ consumers use source-tree CMake integration, not an installed package. The expected pattern is:

```cmake
set(NROS_PLATFORM <platform>)
set(NROS_RMW <zenoh|xrce|cyclonedds>)
add_subdirectory(<repo-root> nano_ros)
target_link_libraries(<app> PRIVATE NanoRos::NanoRos)
nros_platform_link_app(<app>)
```

Use `NanoRos::NanoRosCpp` for the C++ API where needed. There is no supported `find_package(NanoRos)` path and no `just install-local` flow. Per-platform CMake glue lives under `cmake/platform/`; RTOS-native integration shells live under `integrations/<rtos>/`.

Never hard-code project-relative paths in example CMake, package CMake, build scripts, or in-tree tooling. The outer build driver should pass SDK paths and selection via cache variables or environment variables such as `NROS_PLATFORM`, `NROS_RMW`, `CMAKE_TOOLCHAIN_FILE`, `<SDK>_DIR`, or board-specific config paths.

## Examples and Generated Content

Each `examples/` directory is a standalone copy-out template. Do not rely on workspace walk-up behavior from an example. Non-example test, benchmark, and smoke binaries belong under `packages/testing/{nros-tests/bins,nros-bench,nros-smoke}/`, not under `examples/`.

**Workspace examples (RFC-0066 / phase-331, migration in flight).** The target is ~12 workspaces: the four large language workspaces (`workspaces/{rust,c,cpp,mixed}`, read side-by-side — keep their `src/` listings parallel), the native-only `features/` capability-demo workspace, `safety/`, `ws-managed-cpp`, and a reduced realtime set. The rules:

- **A feature is a node package, not a workspace.** New capability demos (params, lifecycle, QoS, custom messages, remapping) go into `workspaces/features/` as node pkgs registered in its `demo_bringup`. Do not create or extend a themed `ws-<feature>-<lang>` workspace — the remaining ones are scheduled for deletion (W3), and tests that name them will be re-pointed at the consolidated workspaces.
- **A configuration is a fixture axis, not a directory.** RMW and feature-set variants of a workspace are `[[workspace_fixture]]` rows (`(workspace) × (rmw) × (feature set)`) declared as cells in `matrix::CELLS` (phase-331 W4), never a copied directory.
- **Naming**: no language prefixes inside single-language workspaces; role-based pkg names (`service_server_pkg`, not `add_server_pkg`); one platform vocabulary for entries (`zephyr_entry`, `nuttx_entry`, …). Node names/executables are ROS wire identity and are NOT normalised. Full table + known coverage gaps: `docs/development/example-workspace-layout.md`.
- **Capabilities are IMAGE-level**: `param_services`/`lifecycle` are alloc-gated; `features/` stays native-only so embedded entries in the language workspaces never inherit them implicitly. Declare capabilities in the SYSTEM (`system.toml` — `[param_services]`, `[system].features`), which the resolver projects into `execution.features`.
- **West-built Zephyr entry leaves** (staticlib apps, `west` not cargo) must be `exclude`d from their nested workspace AND listed in the repo-root `Cargo.toml` exclude block, carry NO own `[workspace]` table, and name their generated selection dep exactly `<entry>_nros_selection` (the generated package name). Missing any of these breaks `just zephyr build-fixtures` for every workspace entry after it.

**System models are resolver output (phase-330).** Scheduling/placement dims, capabilities, and deploy config are authored in `system.toml`; `nros configure` resolves them into `<ws>/build/nros/models/<bringup>/`, a build artifact that is never committed (`check-no-tracked-models`). Never hand-edit dims into a model yaml: four separate regenerations have silently deleted hand-authored model content (issue 0380). If a dim can't be expressed in `system.toml`, that is a schema gap to fix in the resolver, not a reason to hand-edit the model.

**Message dependencies are path deps (RFC-0067 / phase-333).** A leaf declares `std_msgs = { path = "generated/std_msgs", version = "0.0.0" }`-style deps; never a bare registry name (issue 0378: a bare `std_msgs = "*"` resolved against the PUBLIC crates.io). Generated message crates are version `0.0.0` (ament version lives in metadata). A lock is tracked only for a root in the index's `[rust] locked_roots`, and `check-cargo-registry-pins` holds each one to the pin set `locks/cargo-registry.lock`; every other leaf's lock is seeded by `nros build` and never committed (RFC-0104 D3). Move a lock with `nros update --crate <name>`, in the same change that bumps versions.

Do not modify vendored or generated content under `third-party/`, `packages/interfaces/*/generated/`, or build output directories unless the task explicitly requires regeneration. Generated message code should come from the nano-ros codegen tools, not hand-written edits.

## RMW and Platform Notes

Active RMW choices are `zenoh`, `xrce`, and `cyclonedds`; the legacy dust-DDS backend was retired. Platform choices include POSIX, Zephyr, bare-metal, FreeRTOS, NuttX, and ThreadX. RMW backend registration must be explicit on targets such as Zephyr/native_sim; do not assume POSIX-style Rust constructors or linker sections run there.

For Zephyr XRCE C++ service/action work, keep `nros_cpp_spin_once` routed through `executor.spin_once`. Do not reintroduce a `drive_io(0) + msleep` shortcut; that path starves reliable XRCE streams and skips arena dispatch.

CycloneDDS work is active. Native C++ action result/feedback paths have recent fixes, but stock ROS 2 interop and some embedded Cyclone paths remain ongoing work. Pure-Cargo Rust Cyclone examples are not the supported path; use the CMake/Corrosion route for Cyclone.

## Git and Worktree Rules

Preserve existing user changes in the worktree. Do not revert unrelated changes. Use linear history when integrating remote changes: `git pull --rebase` or `git fetch` plus `git rebase`; create merge commits only when explicitly requested.

When pulling or rebasing the superproject, inspect submodule changes. If a pull advances a submodule pointer and local work exists in that submodule, enter the submodule, fetch its remote, rebase local work onto the updated upstream commit, check out the commit expected by the superproject, and record the resulting submodule commit in the parent commit.

After rebasing over a remote submodule-pointer change, run `git submodule status --recursive <path>` and update the checkout to the commit recorded by `HEAD` before pushing. Recent pulls advanced `third-party/dds/cyclonedds`; leaving the worktree at the old detached commit made the superproject appear dirty even though the parent commit was correct.

## Release branches (RFC-0148, phase-595 W4/W5; phase-567 for nros12 and older)

A stable release is monthly, on an announced day (RFC-0148 D2). It is cut once and never re-cut:

- **Cut.** On the announced day, `python3 scripts/release/cut-branch.py --version <ver> --branch release/<name> --sha <main-sha>` prints the plan; add `--push` to act. One atomic push creates `release/<name>` at that main commit AND the annotated tag `cut/<ver>`, which records the cut. It refuses a sha that is not on `origin/main`, and a branch, `cut/<ver>` or `nros-<ver>` that already exists. The tag sits outside `nros-*` on purpose: that namespace is the published releases', which `changelog-audit.py` describes against.
- **Stabilise by cherry-pick only.** A fix lands on `main` first, then reaches the branch as `git cherry-pick -x <main-sha>`. The `(cherry picked from commit …)` line is what the check reads.
- **Dispatch.** `gh workflow run release-nros.yml --ref release/<name> -f version=<ver>`. Its first job, `lanes`, refuses two things on every run, dry runs included:
  - **Anything but a frozen branch** (`scripts/release/release-branch-frozen.py`, gate: rule `release-branch-frozen` of `just check tool-tests`). With `cut/<ver>` present it refuses:
    - a re-cut, published or not: the branch's merge base with main has moved past the recorded cut;
    - a rewind past the cut or past a published `nros-<ver>`;
    - a `cut/` tag that is not a main commit (a mistyped sha);
    - any commit after the cut that is not a `-x` cherry-pick of a main commit.
    
    A branch with no `cut/` tag, which means nros12 and older, keeps phase-567 W2's rule: it may be re-cut from main while `nros-<ver>` does not exist, and once that tag exists the name is burned.
  - **A commit the release lanes did not pass** (`scripts/release/release-lanes-green.py`, gate: rule `release-lanes-green` of `just check tool-tests`). The lanes are `LANES` in that script: the nightly, tier 1, tier 2, `host-tests` and `live-peer`. They are measured on the branch, at its head (`--branch release/<name> --head <sha>`). A dispatched run counts only at the exact commit and with every job green. Every scheduled workflow is a lane or sits in `NOT_LANES` with a reason; the self-test refuses one that is neither, so a new nightly cannot fall outside the rule.
- **Blocker criteria are written before the cut** (RFC-0148 D4), in the release's own phase doc, before its cut day. A reproducible red blocks. **A flaky red does not force a re-cut:** it gets an issue and a fix on `main`, and reaches the branch only as a clean cherry-pick. This amends the earlier rule that a flaky red is a blocker to fix before release; it applies from nros13 on. nros12 finishes under phase-590's rules.
- **Patch releases** `nrosN.1`, `nrosN.2`, … (RFC-0148 D3) are cut from `release/nrosN` for exactly three causes:
  - a security fix;
  - a data-loss fix;
  - a regression that blocks a consumer.
  
  A patch holds cherry-picks of commits already on `main` and nothing else. Any other fix waits for the next monthly release, or a consumer takes it from nightly.
- **Server side.** A script cannot stop a force-push, so two repository rulesets do, both active since 2026-12-04 with no bypass actors:
  - `release-branches-never-rewritten` on `refs/heads/release/*`: no deletion, no non-fast-forward push. A `cherry-pick -x` on top is a fast-forward and is allowed.
  - `release-cut-tags-immutable` on `refs/tags/cut/*`: no deletion, no update, no non-fast-forward. `cut-branch.py` only ever creates a `cut/` tag.
  Read them with `gh api repos/nano-ros-project/nano-ros/rulesets`.

The nightly prerelease is the other channel (RFC-0148 D1): `release-nightly.yml` publishes `nros-nightly-<date>` (`.N` for a later one the same UTC date) from `main` on a night when the merge queue's gate and the installed probe passed one commit. It is not measured by the release lanes.

## Branch policy for `main` (GitHub ruleset `main-rules`)

`main` is protected by a **ruleset**, not classic branch protection. The two are
separate systems that do not read each other, so "is the branch protected?" has
to be asked of the right one: `gh api repos/nano-ros-project/nano-ros/rulesets`, not
`.../branches/main/protection` (which returns `Branch not protected` and means
nothing here).

### In force now

| rule | effect |
| --- | --- |
| `required_linear_history` | a **merge commit cannot be pushed to `main`** |
| `non_fast_forward` | no force-push to `main` |
| `deletion` | `main` cannot be deleted |

Scope is `refs/heads/main` only, and **`bypass_actors` is empty** — nobody,
including admins, is exempt. A rule everyone can bypass is not a rule.

### Issues and work items live on GitHub (RFC-0149 D3)

Issues, phase tracking and work items are GitHub issues. `docs/issues/` holds the
files from before the migration, frozen: never write a new one.

- **A bug, limitation or tech-debt item** is a GitHub issue: `gh issue create`
  with its `A-` area, `C-` kind and `P-` priority labels. GitHub numbers it
  ([GL-0084](docs/guidelines/0084-reserve-numbers-with-new-recipes.md)).
- **Never a second copy** (user ruling, 2026-12-07). Before filing, look for
  the issue that already exists (`just issues <words>`), and reuse it. Three
  shapes already name one, and each is reused, never filed again:
  - an item's `- **Issue:** #N`, or a phase header's `**Tracking:** #N`;
  - an issue file whose frontmatter has `github: N` (a bare integer line): it
    is GitHub issue #N already, and the migration appends its body there;
  - an item whose Issue line names an issue FILE by old id, in the linked form
    `- **Issue:** [issue 2428](../issues/2428-slug.md)` (always four digits),
    or a checklist item's `(issue 2428)`. An item naming exactly ONE file IS
    that issue: one GitHub issue, under the item's title, with the file's
    body. An item naming several files gets its own issue, and each file
    becomes its sub-issue.

  The creation run enforces the same rule: two issues carrying one migration
  marker stop it before anything is written, naming both numbers, until all
  but one are closed.
- **A design's work is a GitHub tracking issue** (user ruling, 2026-12-11).
  The design itself stays an RFC in `docs/design/`. Its implementation is ONE
  `C-tracking` issue, titled by the RFC (for example `RFC-0151 — the
  real-time compiler`), whose sub-issues are the work items. The RFC's
  frontmatter names it: `tracked-by: ["#N"]`. There are no new phase
  documents and no new phase numbers
  ([GL-0084](docs/guidelines/0084-reserve-numbers-with-new-recipes.md)).
- **A work item** is a sub-issue of that tracking issue, labelled
  `C-work-item`, titled by what it delivers (no `phase-NNN Wn` prefix), and
  carrying its own acceptance in its body. A large item may have sub-issues of
  its own.
- **Existing phase documents are frozen history.** `docs/roadmap/phase-*.md`
  and `archived/` stay, and so do the phase links in older RFCs; nobody adds
  a phase doc (`check-rfc-phase-tracking` refuses a new one). Work still open
  under an old phase continues as the sub-issues of its existing tracking
  issue. `just phase-new` is retired.
- **Take work** with a `/claim <session name>` comment on the issue, for
  example `/claim nros 118`. It assigns the issue and sets the board's Owner.
  It refuses held, parked, assigned or in-PR work, and names the reason.
  `/release` gives the work back.
- **Close it** from the PR that does the work: the body says `closes #N`, and
  the merge closes the issue and ticks its parent's progress bar
  ([GL-0085](docs/guidelines/0085-resolved-issue-digest-in-archive.md)).
- **The board** ("nano-ros work", Projects v2) holds every tracking issue and
  work item, with four fields:
  - **Status** follows those steps: Todo, then In progress on `/claim`, In
    review once a closing PR is open, and Done on close. It reads Held while
    a `held` label is set (`S-held`, `S-parked`, `S-deferred`,
    `S-needs-ruling` or `S-blocked`; `scripts/lib/issue_roles.py`). A
    10-minute sweep recomputes it from the issue's state, so set the state,
    never the field;
  - **Phase**, the phase number, kept for the work filed under a phase
    document; new work leaves it empty and is found through its tracking
    issue;
  - **Release**, from the issue's `R-nrosN` label (the highest, if several);
  - **Owner**, the session name `/claim <session name>` wrote; `/release`
    clears it.

  Board Status moves only through the automation, which needs no project
  scope: `/claim` sets In progress, a PR whose body says `Closes #N` sets In
  review within one 10-minute sweep, and the merge sets Done. A hand-set
  Status is overwritten by the next sweep.

  The board is created once, by a maintainer, with
  `scripts/issues/board-create.py --apply --create`. It prints the board's
  number at once: set it as the repository variable `NROS_BOARD_NUMBER`, and
  every later run (`--apply`, `--verify`) reads the board by that number.
  Without `--create`, `--apply` refuses to create a board, so a title search
  that has not caught up can never make a second one.
- **Read it offline** from the issues mirror:

  ```
  just issues zenoh router              # free text
  just issues --status "In review"      # by board Status
  just issues --phase 596               # every item of an old phase (history)
  just issues --remaining 596           # an old phase's items not yet Done
  ```

### DIRECT PUSH TO `main` NO LONGER WORKS (live since 2026-08-28)

`git push origin main` is REJECTED:

```
remote: - Changes must be made through a pull request.
remote: - Changes must be made through the merge queue
! [remote rejected] main -> main (push declined due to repository rule violations)
```

That is not a misconfiguration and there is no override — `bypass_actors` is
empty, admins included. **The flow is now:**

```
/claim nros <N>                        # a comment on issue #NNNN, so two agents do not do one job
git switch -c fix/NNNN-<slug>
# ... work ...
just ci quick                          # the tier the diff earns (GL-0058)
git push -u origin fix/NNNN-<slug>
gh pr create --base main --fill        # body says `closes #NNNN`; ready once hosted CI is green
gh pr merge --auto --rebase            # fire and forget; the queue lands it
```

The merge closes the issue; `/release` is only for work you give up.

`gh pr merge` prints *"The merge strategy for main is set by the merge queue"* —
that is INFORMATIONAL and the PR is queued. A FORCE-PUSH cancels auto-merge, so
re-run `gh pr merge --auto --rebase` after any amend.

**Enable auto-merge when you OPEN the pull request, not when it looks ready**
(phase-396 W2). This is the line that makes the queue a queue. While each author
arms their own PR by hand, only one entry is ever in flight, `max_entries_to_build`
never engages, and the expensive tier is paid per pull request instead of per
batch — which is the whole reason the queue exists. Measured: every merge group
this repository ran before 2026-08-29 contained exactly ONE pull request.

**To take a PR back OUT of the queue, `--disable-auto` is not enough.** It
reports *"already queued to merge"* and leaves the entry in place. Use the
**Remove from queue** button on the PR, or:

```
nid=$(gh api graphql -f query='{repository(owner:"nano-ros-project",name:"nano-ros"){pullRequest(number:NN){id}}}' --jq '.data.repository.pullRequest.id')
gh api graphql -f query="mutation { dequeuePullRequest(input:{pullRequestId:\"$nid\"}) { mergeQueueEntry { position } } }"
```

You need this more often than it sounds. A queue entry that cannot pass holds
everything behind it (see below), and the entry is frequently one you already
superseded by stacking.

### The one required check is `CI`

One aggregator job (`ci-ok`, context **`CI`**) gates everything. It `needs:`
every job, runs `if: always()`, and inspects `needs.*.result`. Individual jobs
may be skipped, path-filtered or renamed freely — only `CI` is required.
The gate's own work runs as parallel `check-*` sibling jobs (phase-489 W1); `CI` excuses a sibling's skip only on an event its `if:` excludes, and `check-default-gates-run-somewhere` R3 holds both lists equal.

**So do not add a job name to the required set, ever** ([GL-0094](docs/guidelines/0094-required-check-is-ci-only.md)). The reason is a defect
that froze this repo four ways in one day: a required check that produces no
VERDICT blocks forever, because GitHub cannot tell "not applicable" from "not
yet". Path-filter a required workflow and a pull request touching other paths
can NEVER merge — two PRs deadlocked on each other that way (#6 and #16).
`scripts/ci/enable-merge-queue.sh` refuses to make a path-filtered context
required, and will tell you so.

### You WILL be told if the queue ejects you

GitHub records an ejection only in the PR timeline — no comment, no
notification, nothing that reaches an agent who has moved on. `queue-notify`
closes that: when a merge-group run fails it comments on the ejected pull
request with the run log and the triage command.

It is a SEPARATE workflow on `workflow_run`, not a step inside the failing run,
because a failing run cannot reliably report on itself — the failure may be the
runner, the container, or a cancellation, and a notifier that shares a fate with
the thing it reports is not a notifier.

So: an `OPEN` PR with no ejection comment is still queued. One WITH a comment is
waiting on you, and the comment says what to do.

### If everything is blocked and the blocker is CI itself

That is a real state, not a mistake you made — the fix for CI can be blocked by
CI. It happened on 2026-08-28. The break-glass, in order:

1. **Confirm it is not just you**: `just queue-triage`. The same check failing
   for several DIFFERENT pull requests is infrastructure, not your change.
2. **Say so** on the issue or PR thread before anyone else burns an hour on it.
3. **Drop only the required-checks RULE**, never the ruleset and never
   enforcement — the other guardrails (no force-push, no merge commit, PR
   required) must stay on. Read the ruleset, remove that one rule, PUT it back:
   `gh api repos/<owner>/<repo>/rulesets/<id>` -> edit -> `-X PUT --input`.
4. Land the unblocking PR, then **restore immediately** with
   `scripts/ci/enable-merge-queue.sh --apply --with-queue`.

Keep the window minutes, not hours, and say when you open and close it. Note
that even with the check dropped you STILL cannot push to `main` — the PR and
queue rules are independent, which is the point.

### What the ruleset does NOT touch, verified

Branch rulesets target `refs/heads/**`, so the custom refs the coordination
primitives depend on are unaffected — **verified by pushing and deleting
`refs/issue-ids/9999` under the active ruleset**, both rc 0. So the reservation
refs the reservation recipes push keep working, and a `deletion` rule on
`main` does not stop a reservation being released.

Agent branches are also untouched: the ruleset targets `refs/heads/main`, NOT
`~ALL`. Force-pushing your own `fix/<id>` branch while rebasing is still fine,
which is the reason `~ALL` was rejected — it would have broken every agent and
every outside contributor on day one.

### Head-of-line blocking IS real, and it is not the same as a failing PR

GitHub's queue ejects a pull request whose own merge group fails and re-tests
the rest without it. That is the change-specific case, and it works. What it
does NOT do is skip past an entry that is simply *taking forever*:

```
pos=1  AWAITING_CHECKS  #21     <- grinding through a check that cannot pass
pos=2  MERGEABLE        #22     <- green, and waiting
```

A `MERGEABLE` entry behind an `AWAITING_CHECKS` one waits for it — up to
`check_response_timeout_minutes` (60). Observed 2026-08-29: #22 was green for 30
minutes and merged only once #21 was removed by hand.

So when your PR is green and not merging, **read the queue before assuming your
PR is the problem**:

```
gh api graphql -f query='{repository(owner:"nano-ros-project",name:"nano-ros"){mergeQueue(branch:"main"){entries(first:10){nodes{position state pullRequest{number}}}}}}'
```

If something ahead of you is stuck, dequeue it (above) rather than waiting out
the timeout — especially when it is a PR your own stack already contains, which
is the common case.

## Where each tier runs, and what your local run is for

The merge queue batches up to **five** pull requests so a tier is paid once per
batch instead of once per pull request. The one required status context does
DIFFERENT WORK depending on the event:

**The expensive tier is NOT on the merge group** (phase-396 W1). It was, and it
could never pass there: `check-build` ends with `linux::check`, which requires
generated message bindings, and includes `check-source-gates`, which requires
prebuilt `.compile-ok` stamps — and that CI job builds neither. A required check
red for every input looks exactly like fourteen broken pull requests, and froze
merging for a day. The heavy tier runs post-merge in `post-submit.yml` instead,
which is the standard split: required = cheap and deterministic, heavy =
post-merge with a revert path. `check-lane-contracts` now enforces it — a CI job
may resolve an artifact only if that JOB builds it.

| stage | runs | measured | gates? |
| --- | --- | --- | --- |
| local, before ready | `just ci quick` (the diff picks the tier) | seconds (docs) to a full `ci gate` | you |
| pull request | `check-fast`, `compile-smoke`, `cli-tests`, `workspace-all`, `test-lane-contracts` (phase-489 W9) | ~16-22 min, `cli-tests` the critical path | **required** |
| merge group | + `test-unit`, `template-copy-out` (issue 1453) | ~9 min; template-copy-out is a parallel job, ~8 min (issue 1453) | **required** |

**`just ci gate` is NOT what CI runs, and that is deliberate** (phase-399 W3).
CI's required context is `check-fast` + `test-unit`; `ci gate` additionally runs
`check-build`, so as a debugging tool it reproduces a superset of the queue's
checks. (`check-api-parity` was on that "additionally" list until issue 1066: it
is an ordinary fast-lane gate now, so `check-fast` runs it and the required
context includes it.) The step before ready is in
[GL-0058](docs/guidelines/0058-run-the-tier-the-diff-earns.md).

**Exactly one CI job builds a fixture:** `post-submit`'s `build-test-fixtures
lane=tier2`, after merge. Everything pre-merge is fixture-free by construction,
which is why `ci gate`'s "NO FIXTURES" claim has to hold and why
`check-lane-contracts` enforces it — a CI job may resolve an artifact only if
that job builds it.
| schedule (03:00) | `host-tests` (L2) — schedule-only since 2026-10-03: on push, 26 of 29 runs were cancelled | ~15 min | no |
| schedule | `nightly` (L3/L4 matrix) | hours | no |

Measured on the hosted runner: of an 878 s gate, `check-fast` is 131 s and
`check-build` is 587 s. Moving that 587 s off the per-PR path is most of the
latency, and it costs nothing in coverage because the merge group still runs it
before anything lands.

**No stage in the merge path builds fixtures.** `check-lane-contracts` enforces
that: a lane in an affordability tier may resolve a compile-stage stamp only if
it builds it (~13 s), and may never reach a runtime fixture. Fixture-bearing
lanes are post-merge.

### The merge queue's run is the verdict; the local full gate is for debugging

The PR gate no longer compiles, so a compile error in your branch is caught by
the merge queue, not by your PR, and there it ejects the pull requests batched
with it. What keeps that rare is the step before ready,
[GL-0058](docs/guidelines/0058-run-the-tier-the-diff-earns.md). Its quick tier
([GL-0159](docs/guidelines/0159-the-diff-picks-the-tier.md)) compiles, lints
and unit-tests exactly the packages a diff can reach, and escalates to the full
lane only for a diff it cannot scope. GL-0159 also says
what the local full gate is for: reproducing a queue red on the merged state
(below).

## Stacking: when PR B builds on PR A

**Base B on `fix/a`, never on `main`.** The merge queue is FIFO by entry time and
understands nothing about branch relationships, so ordering is something you
arrange or do not get.

If B's base is **`main`** while its branch contains A's commits, B's diff is
`A + B`. That mostly works — and fails in the one case that matters: **if A is
rejected, its commits are still in B's branch, so they land anyway when B
merges.** The queue did its job and the change shipped regardless. Nothing in
the tooling catches this; the diff is legitimate and the queue has no way to
know those commits were someone else's rejected work.

If B's base is **`fix/a`**, ordering is structural. The ruleset targets
`refs/heads/main` only, so a pull request into `fix/a` has no required checks and
no queue — it merges into A freely, and A then carries both into the queue as one
unit. When A lands and `fix/a` is deleted, GitHub retargets B to `main`
automatically, and B queues with only its own changes.

**Simplest of all: do not stack.** Land A, rebase B onto the new `main`, then
open B. It costs one queue cycle and has no failure mode. Stack only when B is
genuinely blocked on A's code, which is rarer than it feels — `/claim` exists
so two agents do not need the same work in flight.

### What stacking costs, measured 2026-09-07

Three things the choice above does not price. None of them changes the
rejected-work argument — that is still the reason stacking exists — but an agent
weighing "I do not want to block on A" should know what the alternative buys.

**A stacked PR CANNOT arm auto-merge.** Auto-merge is a property of the BASE
branch, not of the pull request: GitHub only enables it where the base has
something to wait on. `main` has the ruleset and the queue; `fix/a` has neither,
so the request is refused outright —

    $ gh pr merge 704 --auto
    --merge, --rebase, or --squash required when not running interactively
    $ gh pr merge 704 --auto --rebase
    GraphQL: Pull request Protected branch rules not configured for this branch
             (enablePullRequestAutoMerge)

Note the second command still exits **0** — the error is on stderr. `gh pr merge
--auto` returning success is not evidence that anything armed; only
`autoMergeRequest` is. Reading the exit code is how a sweep reports armed PRs
that are not.

So B needs a human at both ends: one merge into `fix/a`, then A shepherded
through the queue. It also never enters the queue itself, so it gets none of the
`max_entries_to_build: 5` speculative parallelism — stacking SERIALISES
throughput, which is the opposite of the reason it usually gets reached for.

**Rebasing A strands B.** The queue is not the only thing that moves `fix/a`;
so does every rebase of A onto a newer `main`. B's base then stops being an
ancestor and B cannot be restacked mechanically, because its copies of A's
commits conflict with their own rebased twins. Measured on #704 after #629 was
rebased twice: common ancestor an old `main` tip, base **110 commits** past it,
and the restack conflicted on one of A's own commits — #629's QoS-SSoT commit
("one QoS SSoT, and the field four transcriptions disagreed about"), which #704
carried a stale copy of. The remedy is
to wait for A to land, retarget B to `main`, and rebase there.

That sentence used to name that commit by short hash, and the hash is gone,
because #629 was rebased again — which is the very failure this paragraph
describes, committed inside the paragraph describing it. `check-doc-commit-citations`
caught it, on `main`, where a red fast-line gate blocks every push in the
repository. A citation to a commit on an UNMERGED branch is a citation with an
expiry date; describe the commit instead.

**The `main`-based alternative self-cleans, because the queue rebase-merges.**
`merge_method=REBASE` replays A's commits onto `main` with new hashes and
IDENTICAL patch content, so `git rebase` drops B's copies by patch-id with no
intervention. Measured the same day: #699 went 22 commits to 1, #550 4 to 1,
#626 2 to 1, every drop verified present on `main` by subject. This property is
load-bearing on the merge method — under a squash queue the patch-ids would not
match and every carried commit would conflict instead.

When you do carry A's commits on a `main`-based branch: cherry-pick only what B
actually needs (usually A's interface, not its whole diff), say so in the PR
body so a reviewer does not read A's diff as B's work, and after each rebase
CHECK THE COMMIT COUNT and confirm every dropped commit is genuinely on `main`.
That check is what separates a legitimate patch-id skip from a silently lost
commit, and both happened in one afternoon.

## When the merge queue rejects your pull request

A merge group tests **`main` + your PR**, which is a commit that exists nowhere
else — not on your branch, not on `main`. So "it passed on my PR" and "it failed
in the queue" are both true and not in conflict. That is the whole point of the
queue, and it is why the next step is never obvious from the PR page alone.

**Start with `just queue-triage`.** GitHub already does the part people expect to
do by hand: it tests speculative PREFIXES of the queue concurrently, ejects only
the pull request it can attribute the failure to, and re-tests the innocent ones
automatically. What it cannot tell you is whether the failure is yours.

### If the check is red for several different PRs — it is not yours

Rebasing will not fix it, and re-queuing burns a batch slot against a check that
cannot go green for anyone. **Stop and say so** on the issue or the PR thread,
then either fix the check or drop it from the required set until it is fixed.
Ten agents independently rediscovering one broken gate is the expensive failure
here.

### If it is yours — reproduce the merged state, not your branch

```
git fetch origin && git rebase origin/main
just ci gate      # the full local gate, as a debugging tool
```

Two things reproduce this way, and the second is the reason the queue exists:

* **Your PR is simply broken.** The PR gate is deliberately cheap (source gates
  only), so a compile error reaches the queue rather than your PR. Rebasing is
  incidental; `just ci gate` finds it.
* **A semantic conflict.** Your change and something that landed while you
  waited are each correct alone and wrong together — a caller you added against
  a signature someone else changed. No textual conflict, so git merges cleanly
  and only the merged state fails. Rebasing is what surfaces it, and nothing
  cheaper can: it does not exist in either branch.

### Never re-queue an unchanged commit

The queue re-runs the same tree and fails the same way. Re-queue only with a new
commit, or with evidence the failure was a flake — and if you believe it was a
flake, **capture the merge-group log first and file it**, or the next author
pays the same hour you just did.

If it stays green locally after a rebase, you are looking at a flake or a
host difference, not a defect you can fix by pushing again. That is a finding to
record, not a reason to retry.

## Submitting work: what CI enforces, and what it cannot

Three obligations. **One is a gate. Two are conventions, and they are labelled
that way on purpose** — a rule CI cannot check, presented as though it could, is
the same defect as a gate that cannot fail.

### 1. A gate must run its own selftest — ENFORCED (`check-gate-selftests`)

Every script backing a `check-*` recipe must exercise its own failure path, and
must do it on the NORMAL path, not only behind `--selftest`. `check-board-tiers.py`
states the reason in its own comment: *a negative control nobody runs decays
into a comment.* A selftest behind a flag is run once, by its author, on the day
it is written; after that it is prose. Running it every time turns "someone once
demonstrated a red" from a claim in a commit message into something CI
re-verifies on every push.

Do NOT satisfy this by adding a second `--selftest` line to the justfile. That
is twice the cost and still leaves every direct caller unprotected.

It is a **baseline ratchet** (`.config/gate-selftest-baseline.txt`), because a
blanket rule would red 129 of 166 scripts on day one and never land. The
baseline may only shrink: the gate fails if a script outside it is
non-compliant, if a baselined script GAINS a selftest (remove the line), or if a
baselined script no longer exists (the issue-0743 stale-entry class). Today:
**37 of 166 compliant.**

### 2. Separate what you MEASURED from what you REASONED — convention

State plainly which claims came from running something and which came from
reading it, and give the command for the first kind. This is not enforceable —
CI can check that a section exists, never that it is honest — but it is the
single most valuable thing in an agent report, and the evidence is direct: the
one-day sample that produced this section had four agents volunteer their
unverified claims, and each one mattered. Two of four cache-key input classes
declared UNCOVERED with reasons; a `gh` rejection string admitted to be
unconfirmed against the real remote; an entire live registration path flagged as
never executed.

**Declining to claim something is a reason to trust a report more, not less.**

### 3. RUN it; do not read it — convention

Bugs that survive reading do not survive execution. In the same sample, running
rather than reading found a `printf '%s'` that silently dropped the last element
of a label list (so one label was never checked at all), a probe reading a bare
shell instead of the `activate.sh` environment every lane uses, and integer
formatting that printed `0 GiB` for every sub-gigabyte value. All three read
fine.

The corollary for whoever integrates the work: **re-run the evidence rather than
reading the summary.** It costs seconds and it is the difference between trusted
and verified.

## Practices & Pitfalls

Each rule lives in its guideline (`docs/guidelines/`, RFC-0147); the line here is a pointer. Facts that are not rules follow each list.

### Agent Practices

- [GL-0058](docs/guidelines/0058-run-the-tier-the-diff-earns.md) before every push or ready, run `just ci quick` green
- [GL-0159](docs/guidelines/0159-the-diff-picks-the-tier.md) the diff picks the tier; there is no knob
- [GL-0059](docs/guidelines/0059-rustfmt-is-nightly.md) format Rust with nightly `rustfmt`
- [GL-0060](docs/guidelines/0060-never-merge-in-git.md) never create a merge commit
- [GL-0098](docs/guidelines/0098-submodule-pins-move-forward.md) a submodule pin moves forward only; rebase local submodule work onto a moved pointer
- [GL-0062](docs/guidelines/0062-push-fork-branch-first.md) push a vendored fork's branch before bumping its pointer
- [GL-0156](docs/guidelines/0156-agent-fork-push-permissions.md) an agent pushes a vendored fork only fast-forward, to its recorded branch
- [GL-0063](docs/guidelines/0063-vendored-trees-untouched.md) vendored trees and build output are not edited
- [GL-0017](docs/guidelines/0017-generated-code-is-not-edited.md) generated code is never edited by hand
- [GL-0044](docs/guidelines/0044-packages-are-self-contained.md) packages are self-contained, colcon-style
- [GL-0056](docs/guidelines/0056-examples-are-boilerplate-free.md) copy-out examples are boilerplate-free
- [GL-0010](docs/guidelines/0010-no-dead-code-sprawl.md) dead code is removed, not allowed
- [GL-0038](docs/guidelines/0038-bootstrap-is-idempotent.md) bootstrap is idempotent and never uses `sudo`
- **Shared compiler cache (#5202).** Each host keeps a dedicated nano-ros sccache dir (`~/.cache/sccache-nano-ros`, or `NROS_SHARED_CACHE_DIR`), and `scripts/build/shared-cache.sh` rsyncs it with the lab NAS over SSH: a pull before `just ci gate` and `build-test-fixtures`, and a push after, which sends only the entries written since the last sync. With the cache on, every nano-ros compile uses its own sccache server (port `NROS_SHARED_CACHE_PORT`, default 4400 + uid % 1000) with that dir and the basedirs, so another project's compile can never start it with the wrong ones; `just cache status` warns if it reports another dir. It is off unless `~/.config/nano-ros/shared-cache.env` sets `NROS_SHARED_CACHE_REMOTE` (and `SCCACHE_BASEDIRS`, the directory your checkouts live under). A sync failure is one warning line and the build uses the local cache. **Rust objects hit only at the SAME checkout path**: sccache 0.17 strips basedirs from C/C++ preprocessor output alone, and a Rust key carries the cwd and an out-of-root path dep's `-C metadata`. So the runners, which build at one fixed path, share everything, while worktrees at their own paths share C/C++ objects only (#5228, measured 0.44 % across paths). `just cache status|pull|push` runs it by hand. Never sync a cargo `target/`. Only runner jobs (`GITHUB_ACTIONS=true`) and hosts with `NROS_SHARED_CACHE_PUSH=1` (a shared build path) push data until W6b, and only they pull by default (phase-596 W6: agent worktrees sent ~250 GiB a day nobody could hit; issue 3156: the runner-path entries a worktree host pulled evicted its own working set). Every other host keeps its local cache only; `NROS_SHARED_CACHE_PULL_MAX=<n>` makes it pull anyway, and `0` turns any host's pull off. **Eviction** (user ruling 2026-12-05): sccache evicts the local dir itself at `SCCACHE_CACHE_SIZE` (set for every compile, `NROS_SHARED_CACHE_SIZE`, default 30G); the NAS is pruned least-recently-used first by `shared-cache.sh evict` (7 days and 512 GiB, measured basis in phase-596 W6; a dry run, `--apply` only on the one host with `NROS_SHARED_CACHE_EVICTOR=1`, daily via `scripts/build/systemd/`), and a push reports local hits as `hit-`/`xhit-` manifests so an entry any host still uses stays.

### Platform Pitfalls

- [GL-0064](docs/guidelines/0064-activate-after-clone.md) activate the environment after cloning, entering a worktree or switching branch
- [GL-0065](docs/guidelines/0065-router-through-the-helpers.md) find, start and name the zenoh router through the helpers
- [GL-0007](docs/guidelines/0007-unsafe-has-safety-comment.md) every `unsafe` block has a `// SAFETY:` rationale
- [GL-0066](docs/guidelines/0066-rtos-backend-registration-explicit.md) on an RTOS, register backends by an explicit call
- [GL-0067](docs/guidelines/0067-domain-id-never-a-literal.md) never pin a ROS domain id to a literal in a conf
- [GL-0068](docs/guidelines/0068-zephyr-socket-timeout-100ms.md) keep the Zephyr zenoh socket timeout at 100 ms
- [GL-0033](docs/guidelines/0033-launches-from-runner-metadata.md) runtime launches come from the framework's runner metadata
- [GL-0069](docs/guidelines/0069-embedded-cyclone-ddsrt-allocators.md) embedded Cyclone allocates through `ddsrt_*`
- [GL-0070](docs/guidelines/0070-native-sim-pairs-distinct-seed.md) give each process of a native_sim pair its own `--seed`
- [GL-0071](docs/guidelines/0071-no-clang-format-on-cmake-templates.md) never clang-format `cmake/templates/`
- [GL-0008](docs/guidelines/0008-ffi-boundary-repr-c.md) FFI types are `#[repr(C)]`, and symbols are defined once
- [GL-0072](docs/guidelines/0072-zpico-shim-shares-zenoh-config.md) the zpico shim and zenoh-pico build from one generated config

- zenoh-pico is pinned at `packages/rmw/zenoh/zpico-sys/zenoh-pico/`; read its `version.txt`, not a doc. Its wire is proto-stable across 1.x, so it interoperates with a newer ROS zenoh (issue 0291).
- FreeRTOS: IP-seeded `srand()`; poll-task priority ≥ 4; a manual action server needs `try_handle_get_result()`; the app stack knob is `app_stack_bytes` (`NROS_MEMORY_APP_STACK_BYTES`), charged per task. Details: platform-implementation-notes.md "FreeRTOS pitfalls".
- Zephyr POSIX: zenoh-pico needs about 8 pthread mutexes, so raise `CONFIG_MAX_PTHREAD_MUTEX_COUNT` (the default 5 fails with -80).
- Zephyr's Rust allocator is the nros heap (`CONFIG_NROS_MEMORY_HEAP_BYTES`, issue 1324), not picolibc `malloc` and not `CONFIG_HEAP_MEM_POOL_SIZE`.
- NuttX spin uses `sem_timedwait` (a pthread condvar hangs). NetX Duo BSD `SO_RCVTIMEO` takes `nx_bsd_timeval*`, not `INT` ms.
- smoltcp multicast joins the group address, not `0.0.0.0`; LAN9118 needs promiscuous mode in QEMU.
- QEMU runs with `-icount shift=auto`; start it through `nros_tests::qemu::qemu_system_arm_cmd()`.
- XRCE: flush `uxr_buffer_request_data` immediately; reliable `STREAM_HISTORY ≥ 2`.

### CMake Pitfalls

- [GL-0073](docs/guidelines/0073-cmake-dir-capture-cache-internal.md) a CMake module that captures its own directory uses `CACHE INTERNAL`
- [GL-0074](docs/guidelines/0074-find-program-paths-not-hints.md) fallback locations for `find_program` go in `PATHS`, not `HINTS`
- [GL-0075](docs/guidelines/0075-case-normalize-cmake-enum-args.md) case-normalize enum-like CMake arguments first
- [GL-0076](docs/guidelines/0076-sources-keyword-after-multivalue.md) verbs take an explicit `SOURCES` keyword
- [GL-0051](docs/guidelines/0051-code-follows-the-current-design.md) code follows the current design, not a superseded one
- [GL-0077](docs/guidelines/0077-toolchain-files-never-removed.md) a file under `cmake/toolchain/` is never renamed away or deleted

- The ament shape (`find_package(nano_ros REQUIRED)`, `nano_ros_add_executable` / `nano_ros_add_node`, the deploy tuple in package.xml) is the only leaf shape; `nano_ros_bootstrap`, `nano_ros_link`, `nano_ros_deploy`, `nano_ros_application` and `nano_ros_component_register` are retired (`example_shape.rs` gates them).

### Rust Consumption (RFC-0048 W9)

- [GL-0078](docs/guidelines/0078-nros-sync-owns-managed-cargo.md) `nros configure` owns a leaf's managed cargo config
- [GL-0079](docs/guidelines/0079-central-patch-universal-crates-only.md) only universal crates go in the central patch file

- A missing cargo `include` target is a hard error at manifest parse, not a silent drop (measured on 1.96/1.97); `_require-leaf-includes` is the preflight that names the command to run.
- cargo's `config-include` is stable (1.96); no nightly gate.

### Test Pitfalls

- [GL-0026](docs/guidelines/0026-no-pass-on-unmet-precondition.md) a test never passes because a precondition is unmet
- [GL-0036](docs/guidelines/0036-setup-build-test-chain-is-honest.md) `setup → build → test` is complete for each scope
- [GL-0025](docs/guidelines/0025-tests-never-compile.md) tests never compile; they resolve prebuilt fixtures and check staleness
- [GL-0080](docs/guidelines/0080-fixture-mtime-treadmill.md) rebase once, rebuild, then test without pulling
- [GL-0028](docs/guidelines/0028-ignored-tests-name-their-issue.md) every ignored test names its reason and issue
- [GL-0081](docs/guidelines/0081-bisect-protocol-matches-failure.md) a bisect step reproduces the failing environment's protocol
- [GL-0082](docs/guidelines/0082-duration-bounds-on-host-clock.md) a lower bound on a duration is measured on the host clock
- [GL-0055](docs/guidelines/0055-class-fixes-sweep-siblings.md) a class fix sweeps every site, with one shared helper
- [GL-0031](docs/guidelines/0031-output-markers-in-one-place.md) output markers live in `output.rs`
- [GL-0027](docs/guidelines/0027-tests-named-by-behaviour.md) tests are named by behaviour, never by phase

- Bare `cargo nextest` counts `lane_skip!` panics as failures; only `just test-all`'s junit rewrite turns `[SKIPPED:lane]` into a skip. `[UNMET PRECONDITION]` (including "fixture not built") is a real red everywhere.

### Multi-Session / Shell Pitfalls

- [GL-0083](docs/guidelines/0083-history-reads-through-helpers.md) old trees are read through the history helpers
- [GL-0084](docs/guidelines/0084-reserve-numbers-with-new-recipes.md) numbers are reserved only with the `*-new` recipes
- [GL-0085](docs/guidelines/0085-resolved-issue-digest-in-archive.md) a resolved issue's digest goes in its archived file
- [GL-0086](docs/guidelines/0086-no-git-stash-as-scratch.md) don't use `git stash` as a scratch buffer
- [GL-0087](docs/guidelines/0087-no-submodule-deinit-in-worktree.md) never `git submodule deinit` in a linked worktree
- [GL-0089](docs/guidelines/0089-log-background-runs-to-files.md) write a background run's full log to a file
- [GL-0090](docs/guidelines/0090-kill-by-pid.md) kill only PIDs you started, never by pattern
- [GL-0157](docs/guidelines/0157-scratch-repos-outside-checkout.md) a scratch repository or `TMPDIR` never sits inside a checkout
- [GL-0158](docs/guidelines/0158-oneshot-scripts-in-scripts-oneshot.md) a one-shot script that is kept lives in `scripts/oneshot/`
- [GL-0091](docs/guidelines/0091-zsh-glob-and-word-split.md) in agent shells, guard globs and split lists explicitly

## Editing a justfile recipe or a workflow `run:` block

**A line at column 0 inside either is parsed as SYNTAX, not as text.** So a
heredoc cannot be used — its terminator must sit at column 0 — and `just`'s own
body-dedent then fights any `sed` strip you add to compensate.

Use `printf` with one argument per line and the indentation inside the quotes ([GL-0122](docs/guidelines/0122-no-heredoc-in-recipes.md)):

```
recipe:
    #!/usr/bin/env bash
    printf "%s\n" \
        "  first line" \
        "  second line"
```

This cost four separate failures in one day, and none of the errors named the
cause: `unknown start of token '—' (U+2014)`, `expected '*', ':', '$',
identifier, or '+', but found end of line`, `extraneous attribute`, and YAML's
`could not find expected ':'`. If a heredoc in a recipe or a `run:` block
produces a parse error about something unrelated, this is why.

## CLI Install & Submodule Operations

CLI install:

* `~/.cargo/bin/nros` + `~/.nros/bin/nros` are STALE shadows from pre-Phase-218 install paths — remove if present.
* Canonical install: `git submodule update --init packages/cli/third-party/play_launch`, then `just setup-cli`, then `source ./activate.sh`. **This is the CONTRIBUTOR path, not the user one** (RFC-0014 says so, and RFC-0090 says why it is still the only one): a user is meant to download `nros` and never clone this repo. The download is blocked on the codegen-version check, not on packaging. A consequence worth knowing while it lasts — the stale-CLI refusal (`stale_guard.rs`) can only fire for a binary INSIDE a checkout (`checkout_root_of`), so it is a cost contributors pay and users never meet. **NON-recursive on purpose** (phase-332): the CLI's only pin is the `play_launch` repo, whose layer 2 (`src/ros-launch-resolve` = resolver + parser) is REGULAR FILES, and `ros-launch-manifest` is a git-TAG cargo dep (`v0.1.0`) rather than a nested submodule — so nothing under play_launch needs recursing. `--recursive` here would pull play_launch's layer-3 runtime submodules (`src/vendor/*`, container, msgs), which nano-ros never builds (RFC-0060). PATH wires `nros`, `zenohd` from `~/.nros/sdk/*/bin/`; the launch helper `nros-launch-resolve` is built by `just setup-cli` whenever play_launch is initialised and the resolver is stale (issue 2851; `just setup-launch-resolve` builds it alone) and invoked by ABSOLUTE PATH, never via `$PATH` (issue 0285).
* **A named exemption from the no-wipe rule: an interrupted release CLI build (GitHub #7584).** The CLI's release profile is incremental, and a build killed mid-compile (a stopped pipeline, a timeout, an OOM kill) can leave rustc's incremental cache for one crate inconsistent — rustc carries work products forward by hard link and rewrites some in place (rust-lang/rust#81280). The link then fails on `undefined hidden symbol: … .llvm.<n>` inside one rlib, and it is STICKY: cargo's fingerprint is correct, so a rerun relinks the same objects, and even a `touch` reuses the poisoned session. That is a cache that cannot converge, not a missing edge, which is what earns the exemption beside the core-crate/`repr(C)` one in CLAUDE.md. `just setup-cli` repairs exactly that shape and nothing wider: `scripts/build/incremental-poison.py` reads the link error, moves only the named crates' `release/incremental/<crate>-*` dirs and that unit's `.fingerprint` entry aside into `packages/cli/target/nros-incremental-quarantine/` (git-ignored; one generation kept, so the evidence survives one run), and the build runs ONCE more. Any other failure, or a second one, stops and is yours to read. Measured on 139: 2 of 4 interrupted rebuilds poisoned a crate, 0 of 110 uninterrupted ones did.
* `just doctor` FAILs (not warns) on stale shadows + a missing `nros-launch-resolve`. The launch parser is linked into that resolver; the standalone `play_launch_parser` store tool is retired (issue 1413) — `nros-launch-resolve <launch file> --record -` prints the raw parse.

Agent-dispatch contract:

* Every `just <plat>` invocation needs `source ./activate.sh` first; dispatch templates MUST source it. The pre-218 `export PATH="$HOME/.nros/bin:$PATH"` is INSUFFICIENT (misses the SDK-provisioned tools). CLAUDE.md “Practices” carries this.

Submodule init landmine:

* Never `git submodule update --init --recursive` from a worktree — the transitive closure pulls QEMU → OpenSSL → pyca-cryptography (~30 min). Init only what the task needs.

## The zenoh router is ROS's, and we ship none

RFC-0075 / phase-362 retired the vendored `zenohd`: `rmw_zenohd` links the same
`libzenohc.so` as the `rmw_zenoh_cpp` a ROS node uses, so it cannot drift from
it, which a pinned copy did (issue 0609 measured the ROS package moving its
zenoh 1.2.0 → 1.8.0 with our pin taking no part in either the failure or the
fix).

Consequences that keep being rediscovered, so they are written here once:

* **`nros setup` does not provision a router**, and `zenohd` is not on `PATH`.
  A leftover `~/.nros/sdk/zenohd/` from an older checkout is a RETIRED entry —
  `just doctor` reports it with the `rm -rf` to remove it, because the SDK store
  accumulates and nothing prunes it (issue 0653).
* **Never spell the install path.** The router's location under the ROS prefix
  is only the THIRD of three resolution steps, so a line naming it is wrong on a
  ROS built from source or installed as a colcon overlay. Gated by
  `check-zenohd-flag-invocations`, which will reject the literal if you write
  it — including in prose explaining why not to.
* **One function per job** (`scripts/dev/zenohd.sh`): `nros_zenohd_bin` resolves,
  `nros_router_exec` starts, `nros_router_hint` prints the line for a human. The
  Rust twin is `nros_tests::process::ros_zenohd_path`, kept in step by
  `check-zenohd-resolution-parity` over a shared table. `just zenohd [locator]`
  is the entry point a human or a doc should name.
* **`rmw_zenohd` parses no argv.** `--listen` and friends are not rejected, they
  are UNREAD — the router silently comes up on its defaults, and the wrong port
  reads as a hang in `Executor::open`. Configuration travels in
  `ZENOH_CONFIG_OVERRIDE`.
