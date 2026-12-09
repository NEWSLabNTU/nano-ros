# Phase-581 W15 - Operational rows and the embedded build note

Measured 2026-11-21 on branch `phase-581-w15` (the W5 to W14 stack on current
main), for [phase-581 W15](../archived/phase-581-ros-env-vars.md) and
[RFC-0140](../../design/0140-configuration-registry.md) D2, D9, D10 and D11.
Everything ran in the ros2 distrobox, after `just setup-cli`. Fixtures were
built at build stage with
`scripts/build/workspace-fixtures-build.sh linux <lang> --id <row>`; the
tests read no source and compile nothing; every image ran in its own temp
dir.

## 1. The operational rows through `nros-env`

`nros-env` gains one reader per operational row: `entry_spin` (an
`EntrySpin`: `Unbounded`, `Forever`, `Bounded(ms)`) and `entry_spin_ms`,
`entry_spin_step_ms`, `entry_expect_message_callbacks`, `path` (a
path-valued row, empty read as unset) and `is_on` (a switch, set at all);
the C ABI gains `nros_env_entry_spin_ms` and `nros_env_warn_once`.
`nros-c`, `nros-cpp` and the boards depend on `nros-env` directly; the
`nros::main!` expansion reaches it through `nros`'s hidden macro-support
module. `nros` does not re-export it: the rows are not public API.

`NROS_ENTRY_SPIN_MS`, seven readers before, one after:

| Reader before | Spelling of the read | After |
| --- | --- | --- |
| `nros::main!` expansion (`__nros_env_usize`, `forever` by hand) | `std::env::var`, `usize` | `nros_env::entry_spin()` |
| `nros-cpp` `entry_spin_ms` | `nros::env::var`, `u64` | `nros_env::entry_spin_ms()` |
| `<rclcpp/detail/main.hpp>` `component_spin_loop` | `std::getenv`, leading digits | `nros_cpp_entry_spin_ms()` (FFI over `nros_env`) |
| `nros_rtos_run_components.c` | `getenv`, leading digits | `nros_cpp_entry_spin_ms()` |
| `nros-board-linux` `entry_spin_deadline` | `std::env::var`, `u64` | `nros_env::entry_spin_ms()` |
| `nros-board-threadx-linux` `entry_spin_ms` | the board's own `getenv` (`env_str`, deleted) | `nros_env::entry_spin_ms()` |
| `nros-bridge` `run_from_config_str_until` | `std::env::var`, `u64` | `nros_env::entry_spin_ms()` |

`git grep NROS_ENTRY_SPIN_MS` over the sources, comments and tests left out,
names one read: `nros-env/src/lib.rs`, `entry_spin`. The two C funnels lost
their hosted guard: `nros_cpp_entry_spin_ms` answers 0 on a target with no
environment, so a firmware image is unbounded as before. One behaviour
changes, and the unit test pins it: `10ms` was 10 in the two C funnels and
unbounded in the Rust ones; it is unbounded everywhere now
(`the_entry_spin_has_one_reading`).

The others: `NROS_ENTRY_SPIN_STEP_MS` and
`NROS_ENTRY_EXPECT_MESSAGE_CALLBACKS` (the expansion), `NROS_CENSUS_OUT`
(`nros-c`, `nros-cpp`, `nros-board-linux`, the expansion), `NROS_PROFILE_OUT`
and `NROS_PROFILE_INPUTS` (`nros-cpp`, `nros-board-linux`),
`NROS_RMW_TRACE_OPEN` (`nros-rmw-cffi`, which gains the `nros-env` edge: one
line in each of the 12 committed locks that hold it), `NROS_GRAPH_DUMP`
(the zenoh shim, the Cyclone graph), `RUST_LOG` (`nros-board-linux`),
`NROS_XRCE_SERIAL_BAUD`, `NROS_CYCLONEDDS_MATCH_TIMEOUT_MS` and
`NROS_CYCLONEDDS_SKIP_PREFIX`.

## 2. The C/C++ backends behind `<nros/env.h>`

`<nros/env.h>`'s inline "unset" arm now covers every target with no process
environment (freestanding, `__ZEPHYR__`, anything not `__linux__` or
`__NuttX__`), the C twin of `nros_env::HAS_ENVIRONMENT`, so a backend
includes it on every road and calls it unconditionally. The include
directory is on each road that compiles a backend: the Cyclone and XRCE
CMake targets, their cargo build scripts, the Zephyr module, `nros_c-static`
(every C/C++ cmake image) and the PX4 module. Cyclone's `env_lookup` and
XRCE's `xrce_env_lookup` are deleted. The generated `<owner>_env.h` (both
renderers: `scripts/gen-knob-registry.py` in-tree, `nros-knob-catalog`'s
`env_header` out of tree) now carries `nros_<owner>_env_refuse_retired()`,
which refuses each set retired spelling through `nros_env_refuse_retired`.
The Cyclone `CYCLONEDDS_URI` compose warning goes through
`nros_env_warn_once` on logger `nros.env`; a value over 64 characters is
shown as `(long)`, so the record fits `nros_log`'s 256-byte body. The
backends' own C/C++ test executables, which link no Rust, link
`packages/core/nros-env/test-double/nros_env_test_double.c`.

## 3. W11's baseline: emptied and deleted

| | Before W15 | After |
| --- | --- | --- |
| baseline entries / files | 98 / 152 | file deleted |
| `env-row` bypasses | 14 names | 0 (routed through `nros-env`) |
| `package-owned` bypasses | 2 (the zenoh connect budget in core) | 0 (moved, section 4) |
| `unregistered` bypasses | 82 names | 0 (82 `read` exemptions) |
| gate | ratchet | every bypass fails |

The gate's last run: `1297 files, 611 reads, 132 watches; 0 bypasses, no
baseline; 82 read exemptions, each naming a read`. Its self-test now also
plants a stale `read` exemption and one on a registry row and requires both
named. `check-hand-kept-config-lists` accepts the new `read` list and leaves
its staleness to the reads gate.

**The rule used per name.** A name is a resource row only when it locates an
`nros-sdk-index.toml` entry nano-ros provisions (a source tree, a tool, a
gated SDK) and nothing else. Everything else is an exemption whose reason
says which kind it is: build plumbing a build hands itself, a sub-path, port
or config of a provisioned tree, a user's own prefix, another project's
variable, or an example's own variable. The count by kind:

| Kind | Names |
| --- | --- |
| build plumbing (`nros` or cmake hands it to a build script) | 28 |
| resource location with an in-tree default or a user-supplied tree | 26 |
| another project's build fact (NuttX's export, FreeRTOS / ThreadX ports, Zephyr's `.config`) | 12 |
| an example application's own variable | 10 |
| a debugging switch (`NROS_CC_STRICT_DECLS`, `NROS_ZPICO_LOG_TO_UART`) | 2 |
| a SETTING the registry does not hold yet (`NROS_HEAP_SIZE`, `NROS_BAREMETAL_STACK_KB`) | 2 |
| a test fixture's own variable (`FIXTURE_R5F_SDK_ROOT`) | 1 |
| the CLI's verbosity switch (`NROS_VERBOSE`) | 1 |
| total `read` exemptions | 82 |
| resource rows added to the index | 0 |

No name met the resource-row rule: the four index entries that already carry
an `env` (`FREERTOS_DIR`, `THREADX_DIR`, `NETX_DIR`, `NUTTX_DIR`) have one
variable each, and the names around them (`FREERTOS_PORT`,
`THREADX_CONFIG_DIR`, `NETX_CONFIG_DIR`, the `NUTTX_*` export facts) name a
port or a sub-path of the tree, not the tree. Two are candidates the
exemption reasons name: `NROS_RISCV64_PREFIX` (the riscv toolchain, an
`env` on `[tool.riscv-none-elf-gcc]`, which would change what `nros locate`
and setup do, not measured) and `NV_SPE_FSP_DIR` (a `[gated.*]` row like the
NXP and TI ones, whose pinned version is not established).

## 4. The zenoh connect budget leaves core

`resolve_zenoh_connect_timeout_ms` is deleted from `nros-platform-config`.
`nros-rmw-zenoh`'s build script reads the two rows
(`NROS_ZENOH_CONNECT_FOREVER`, `NROS_ZENOH_CONNECT_TIMEOUT_MS`) through the
ladder and hands them to `build_connect_budget.rs`, which
`packages/rmw/zenoh/nros-rmw-zenoh/tests/connect_budget.rs` includes (3 tests PASS: one attempt by default,
`forever` over a budget, an over-`int32` budget saturates).
`check-knob-single-reader` names the zenoh build script as the two knobs'
reader; core's tests keep only that the platform tenant carries them.
`BUILTIN_ZENOH_CONNECT_TIMEOUT_MS` stays in core as a value (the CLI's
`config explain` prints it), no read.

## 5. The PX4 uORB bridge

`UorbBridge.cpp` reads `NROS_LOCATOR` through `nros_env_get`, and
`NanoRosPx4Module.cmake` puts `<nros/env.h>` on the module's path. Built on
the PX4 lane: `just px4 build-bridge-example` (PX4 SITL, 1121 steps) with a
private venv holding PX4's Python build modules (the box lacks
`kconfiglib`), exit 0; `UorbBridge.cpp.o` compiled, `bin/px4` linked, and
`nm` finds `nros_env_get` defined (`T`) in it.

## 6. The boot line

`report` names the backend the resolved config opens on when no selector
chose one (`nros_rmw_cffi::backend_identifier`), labelled `baked` (it is the
image's stated `rmw`, the one the build linked). `host_connect_facts`'s
identity test now asserts `rmw zenoh (baked)` on the C, C++ and Rust images
with the environment unset; W12 measured `(unique) (default)` on Rust.

## 7. The D10 build note

`[board.capabilities] process_env = true | false`, inferred from the
platform when absent (POSIX, threadx-linux and NuttX have an environment;
FreeRTOS, ThreadX on a target, Zephyr and bare metal do not);
`freertos-posix` states `true`. `nros build` / `nros configure` print, for
an image whose board has none, one note per RESPECT row the shell sets,
before the toolchain preflight, so a host without the cross toolchain still
prints it. `packages/cli/nros-cli/tests/configure_build_note.rs` runs the
real binary on a copy of `examples/mps2-an385-freertos/c/talker` under the
repo's `tmp/`, every RESPECT variable removed first:

```
note: ROS_DOMAIN_ID=5 is set in this shell, but image `mps2-an385-freertos` (board mps2-an385-freertos) has no process environment: it uses system.toml's domain_id=0. Change system.toml to change it.
```

with `ROS_DOMAIN_ID=5`: exactly one such line; with nothing set: none. The
first run of the test failed for a reason it was built to catch: the
configure's metadata probe compiles `<rclcpp/detail/main.hpp>`, which named
`nros_cpp_entry_spin_ms` before `just regen-c-headers` had put it in
`nros_cpp_ffi.h`.

## 8. The `nros fix` table test (W5, W6, W7)

`fix::plan(road, spelling)` is the contract per retired entry, over the
compiled registry (core and the in-tree packages): a mechanical `toml:` or
`env:` entry is a `Rename` (to the row's image key or build env, the factor,
the row's range); a `kconfig:`, `cmake:` or `run:` one a `Report`; an
`instead` entry or a row retired outright `Manual`. `nros fix` now edits
both editable roads: a `[image.<id>.knobs]` key moves to its new table and
name (`Edit::MoveKey`, through `toml_edit`), an `[image.<id>.env]` name is
renamed with its value scaled in its own quotes, and a scaled value outside
the new range is refused naming the limit.

`nros_fix_handles_every_retired_spelling_by_its_road` writes one
`system.toml` per entry, runs the collector and `apply`, and checks the
rewritten file: `nros fix table: 131 rewritten, 95 reported, 6 manual` (46
`toml:` and 85 `env:` renames, values scaled; 47 `kconfig:`, 35 `cmake:`,
the statement rows' 2 and the run-time rows' 11 reported or manual; 6
`instead` entries with no edit), and the rewritten file holds no retired
spelling. With `a_scaled_value_outside_the_new_range_is_refused_not_written`
and `a_unit_change_in_an_env_row_scales_the_value_and_keeps_its_quotes`, 10
of 10 `fix::` tests PASS.

## 9. The host tests

After `just setup-cli`, with the 12 fixtures the two files use rebuilt
(`workspace-connect-facts-{c,cpp,rust}-{stated,unstated,identity}`,
`env-notice-probe-c`, `workspace-{cpp,rust}-native-cyclonedds`):
`cargo nextest run -p nros-tests --test host_connect_facts --test
host_env_notices`, 13 tests, 13 PASS, 23.5 s. Two of them carry W15's
assertions: the identity test reads `rmw zenoh (baked)` from the C, C++ and
Rust images (section 6), and the Cyclone test finds the compose warning
once, on logger `nros.env`, on the image that baked a file and not on the
one that baked none.

## 10. The tip

On the branch tip with the code and docs committed, after `just setup-cli`
and the 12 fixtures rebuilt (12 OK): the generators (`gen-knob-registry.py`,
`just regen-c-headers`, `gen-cli-source-dirs.py`) leave no diff;
`cargo +nightly fmt --check` passes at the root and in `packages/cli`;
`just check fast` 632 run, 632 passed, 151 skipped (lane skips), 461 s;
`just check test-targets` and `just check workspace-all` pass; `nros-env`
16 of 16, `connect_budget` 3 of 3, the CLI's `fix::`, `env_build_note::` and
`source_file::` 16 of 16, `configure_build_note` 1 of 1, and the host tests
13 of 13 PASS. `just ci gate` was not run.

The first tip run of `just check fast` failed five gates, each fixed in its
own commit before this one: `comment-names` (the deleted `env_lookup` named
as live), `user-surface-ids` (RFC and phase ids in three public doc
comments), `cpp-fmt` (`main.hpp`), `phase-item-status` (W5's status line)
and `unsafe-census` (the counts moved: one block and one extern less in each
of `nros-rmw-cffi` and `nros-board-threadx-linux`, the getenv each had; four
blocks and one extern more in `nros-env`, its two new C ABI functions and
their tests).

The Cyclone and XRCE backends' own CMake test lanes, which now link
`nros_env_test_double.c`: `just check rmw-cyclonedds` 39 of 39 PASS
(including `topic_prefix_test`, `config_compose` and both `ros2_*_e2e`), and
`just check rmw-xrce` 17 of 17 PASS. Neither needed a change.
