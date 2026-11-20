# phase-581 W11 - measurements: the gate `config-reads-through-registry`

Date: 2026-11-21. Host: the `ros2` distrobox (Ubuntu 22.04), the W11
worktree on top of W2 to W10. Every number below comes from
`python3 scripts/check/check-config-reads-through-registry.py` (or its
`--list`) on that tree.

## 1. What the gate reads

The population is `git ls-files` through `scripts/lib/file_kinds.py`: every
tracked Rust and C/C++ source outside `third-party/` and `generated/`. Three
narrowings, each with its reason in the gate's `OUT_OF_SCOPE`:

| Narrowed out | Read primitives there | Reason |
| --- | --- | --- |
| `packages/core/nros-env/` | 5 | the one reader (RFC-0140 D11) |
| `packages/cli/` | 483 | host tooling: the CLI's own command environment, not an image's configuration |
| `packages/testing/` (but not `packages/testing/nros-tests/fixtures/`) | 195 | the test harness's lane and fixture controls; the contributor fixtures are packages and stay in |
| `tests/` and `benches/` directories elsewhere, and `#[cfg(test)]` items | 33 (directories) | test targets |

In scope: **1282 files, 651 reads, 131 watches.** A read is a call of
`env::var(`, `env::var_os(`, `getenv(`, `env_lookup(`, `option_env!(`,
`env!(` (Rust) or `getenv(`, `std::getenv(`, `secure_getenv(` (C/C++), or a
call of one of the 39 FORWARDERS (a helper that takes the name as a
parameter, such as `nros_build_paths::env_path` or
`nros_zephyr_build::knob`), whose argument is judged at each call instead of
inside the helper. A watch is a `cargo:` / `cargo::rerun-if-env-changed=`
directive (through `check-path-env-fingerprints`' scanner, which resolves a
name built from a constant), or a name a platform, RMW or board descriptor
hands a build script (`rerun_if_env_changed`, `required_env[].name`,
`if_env`, `defines_env.*.env`, `{env:NAME}`, `{envpath:NAME}`).

A name is accepted when it is a live or retired spelling of a registry row,
a resource variable of `nros-sdk-index.toml`, a name of
`config-exemptions.toml`, or a TOOLCHAIN variable (cargo's `CARGO_*`,
`OUT_DIR`, `TARGET`, `DEP_*`, ...; the C toolchain's `CC`, `CXX`, `AR`;
`PKG_CONFIG_PATH`; and four operating-system variables, `HOME`, `PATH`,
`XDG_CACHE_HOME`, `LD_LIBRARY_PATH`). A read whose name the scan cannot
resolve and that is not a forwarder needs a READERS entry, keyed on (file,
enclosing fn, argument expression), saying where its names come from: 31
entries, all closures handed to a forwarder, loops over literal cargo
variables, or registry-driven and descriptor-driven readers.

## 2. The baseline: 104 entries, 163 files, 230 reads

`.config/config-reads-baseline.toml`, one entry per (category, name) with the
exact files that read it.

| Category | Sub-category (in each reason) | Entries | Files | Reads |
| --- | --- | ---: | ---: | ---: |
| unregistered | build plumbing a build road sets (NuttX `APP_*`, `NUTTX_*`, `FREERTOS_PORT`, `DOTCONFIG`, `NROS_BOARD*`, `NROS_IMAGE*`, the entity-inventory facts) | 44 | 63 | 118 |
| unregistered | resource location with no index row (`NROS_HOME`, `NROS_BUILD_ROOT`, `NROS_PLATFORMS_DIR`, `*_CONFIG_DIR`, `NUTTX_EXPORT_DIR`, ...) | 20 | 34 | 41 |
| unregistered | a setting with no row (`NROS_BAREMETAL_STACK_KB`, `NROS_HEAP_SIZE`, `NROS_LINK_CAN/CUSTOM/ISOTP`, `NROS_CC_STRICT_DECLS`, `NROS_VERBOSE`, `NROS_ZPICO_LOG_TO_UART`) | 8 | 12 | 14 |
| unregistered | an example's run control (`NROS_FIB_STEP_TICKS`, `NROS_SPIN_MS`, `NROS_CUSTOM_TCP_TARGET`, four `PX4_*`, ...) | 10 | 15 | 15 |
| env-row | W12 identity (`NROS_LOCATOR`, `ROS_DOMAIN_ID`, in the PX4 examples) | 2 | 7 | 7 |
| env-row | W13 middleware files (`ZENOH_SESSION_CONFIG_URI`, `CYCLONEDDS_URI`, `NROS_BRIDGE_<N>_*`) | 4 | 4 | 4 |
| env-row | W14 (`RMW_IMPLEMENTATION`) | 1 | 1 | 1 |
| env-row | W15 operational (`NROS_ENTRY_SPIN_MS` in 7 files, census, profile, graph dump, trace, `NROS_XRCE_SERIAL_BAUD`, the Cyclone controls, `RUST_LOG`) | 12 | 24 | 27 |
| package-owned | `nros-platform-config` (core) resolves `NROS_ZENOH_CONNECT_FOREVER` and `NROS_ZENOH_CONNECT_TIMEOUT_MS` | 2 | 2 | 2 |
| dynamic | the six invented `ZENOH_*`, read in a loop in the zenoh shim (W13) | 1 | 1 | 1 |
| **Total** | | **104** | **163** | **230** |

## 3. The self-test and its controls

The self-test runs on every invocation and plants:

1. `getenv("NROS_SELFTEST_BYPASS")` in a C file: named as `unregistered`
   with its file.
2. `cargo:rerun-if-env-changed=NROS_X` beside `cargo::...=OUT_DIR` in a build
   script: `NROS_X` named, `OUT_DIR` not.
3. A read of a zenoh package knob (`NROS_ZENOH_*`, taken from the registry)
   in `packages/core/nros-node/src/`: `package-owned`; the same read in
   `packages/rmw/zenoh/`: nothing.
4. An env-row read through a `&str` constant, a `format!` pattern
   (`NROS_BRIDGE_<N>_DOMAIN`), `env!("CARGO_PKG_NAME")`, an `extern`
   `getenv` declaration and a `#[cfg(test)]` read: exactly the two env-row
   reads are named.
5. A literal at a call of the forwarder `nros_build_paths::env_path`: named
   at the caller; the forwarder's own parameter read is not a dynamic read in
   its home file, and is one anywhere else.
6. The baseline: a new file fails, a listed file that no longer reads its
   name fails, a reasonless entry fails, a wrong count fails.

Mutation run (each a fresh process): making `is_core` always false, removing
the C primitive, accepting every name as a toolchain variable, dropping the
env-row lookup, not blanking `#[cfg(test)]`, not resolving constants, and a
blind `compare` each fail the self-test.

Run time: 3.4 s on the fast line (buildless).
