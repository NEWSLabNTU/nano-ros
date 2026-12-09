# Phase-581 W13 - the middleware files and the `ZENOH_*` retirement

Measured 2026-11-21 on branch `phase-581-w13` (the W4 to W12 stack on main),
inside the `ros2` distrobox (Ubuntu 22.04, ROS 2 Humble), per
[phase-581 W13](../archived/phase-581-ros-env-vars.md) and
[RFC-0140](../../design/0140-configuration-registry.md) D9 and Decision 4.
Fixtures were built at build stage with
`scripts/build/workspace-fixtures-build.sh linux <lang> --id <row>`, after
`just setup-cli`; the tests read no source and compile nothing.

## 1. What the images are

`packages/testing/nros-tests/fixtures/connect_facts_ws` (W12's workspace):

| Image | Session file | Rows |
| --- | --- | --- |
| `<lang>_identity` | `rmw/peer.json5`: `mode: "peer"` (this build refuses peer mode, so the refusal shows the file decided the session) and `connect` to a closed port (TCP 9) | `workspace-connect-facts-{c,cpp,rust}-identity` |
| `<lang>_unstated` | none | `workspace-connect-facts-{c,cpp,rust}-unstated` |

Cyclone DDS: `examples/workspaces/cpp`'s `linux_cyclonedds` bakes
`demo_bringup/rmw/cyclonedds.xml` (row `workspace-cpp-native-cyclonedds`);
`examples/workspaces/rust`'s `linux_cyclonedds` bakes none (its bringup has no
`rmw/`; row `workspace-rust-native-cyclonedds`).

## 2. Read, as in W0

W0's method: an `LD_PRELOAD` shim logging every `getenv` name (W0's
`getenvlog.c`, rebuilt in the box under the W13 scratch directory). Each
`<lang>_identity` image run once with `ZENOH_CONFIG_OVERRIDE='mode="client"'`
and once with `ZENOH_LISTEN=x`:

```
3 getenv ZENOH_CONFIG_OVERRIDE SET
3 getenv ZENOH_LISTEN unset            (and each of the other five, 3 x unset)
6 getenv ZENOH_SESSION_CONFIG_URI unset
```

W0 measured `ZENOH_CONFIG_OVERRIDE` read on no road and the six read on the
Rust road only. Now C, C++ and Rust read `ZENOH_CONFIG_OVERRIDE`, and each
reads the six only to refuse them. The lines printed, the same on all three:

```
[WARN] nros.env: ZENOH_CONFIG_OVERRIDE overrides the image's baked session file's mode=peer
[ERROR] nros.env: ZENOH_LISTEN is retired and no longer read: use ZENOH_CONFIG_OVERRIDE='listen/endpoints=[...]'
```

## 3. The lasting tests

`cargo nextest run -p nros-tests --test host_connect_facts --test-threads 1`:
8 of 8 PASS in 55.4 s on the final tip (the 3 W12 tests and the 5 below) (the 3 W12 tests and the 4 below). Each line below is a
test's own record of one run.

### 3.1 `ZENOH_CONFIG_OVERRIDE` acts (`a_linux_image_acts_on_zenoh_config_override`)

With no `NROS_LOCATOR` and no `NROS_SESSION_MODE`, the identity image's baked
file (peer, closed port) cannot open a session. With
`ZENOH_CONFIG_OVERRIDE='mode="client";connect/endpoints=["<router>"]'` (a
unique `rmw_zenohd`), the node reaches the graph (`ros2 node list`). PASS in
8.2 s:

| Road | Graph | Override warnings | Peer refusal |
| --- | --- | --- | --- |
| C | `/stated_ns/probe` | 1 | 0 |
| C++ | `/stated_ns/listener` | 1 | 0 |
| Rust | `/stated_ns/talker` | 1 | 0 |

The warning names both keys the override changed (`mode=peer` and
`connect=tcp/127.0.0.1:9`).

### 3.2 The six refuse the boot (`a_linux_image_refuses_each_retired_zenoh_variable_naming_its_override_key`)

Per road and per variable (18 runs, 1.7 s): the refusal
`<VAR> is retired and no longer read: use <key>` exactly once, with the key
read from the zenoh package's `nros-knobs.toml`, and no peer-mode refusal
(the open stopped before the session file was used). All 18 runs:
`refused=1 peer refused=0`.

| Variable | Named key |
| --- | --- |
| `ZENOH_LISTEN` | `ZENOH_CONFIG_OVERRIDE='listen/endpoints=[...]'` |
| `ZENOH_MULTICAST_SCOUTING` | `ZENOH_CONFIG_OVERRIDE='scouting/multicast/enabled=...'` |
| `ZENOH_SCOUTING_TIMEOUT` | `ZENOH_CONFIG_OVERRIDE='scouting/timeout=...'` |
| `ZENOH_TLS_ROOT_CA_CERTIFICATE` | `ZENOH_CONFIG_OVERRIDE='transport/link/tls/root_ca_certificate=...'` |
| `ZENOH_TLS_ROOT_CA_CERTIFICATE_BASE64` | `ZENOH_CONFIG_OVERRIDE='transport/link/tls/root_ca_certificate_base64=...'` |
| `ZENOH_TLS_VERIFY_NAME_ON_CONNECT` | `ZENOH_CONFIG_OVERRIDE='transport/link/tls/verify_name_on_connect=...'` |

### 3.3 Each file row warns once when the image baked a file (`a_linux_image_warns_once_when_a_zenoh_file_variable_meets_its_baked_file`)

The URI file is `{ mode: "client", connect: { endpoints: ["tcp/127.0.0.1:9"] } }`.
PASS in 2.6 s; the same counts on C, C++ and Rust:

| Case | Image | URI warnings | Override warnings | Peer refusal (file's mode used) |
| --- | --- | --- | --- | --- |
| `ZENOH_SESSION_CONFIG_URI` | identity (baked) | 1 | 0 | 0 |
| `ZENOH_SESSION_CONFIG_URI` | unstated (none) | 0 | 0 | 0 |
| override `mode="client"` (a baked key) | identity | 0 | 1 | 0 |
| override `scouting/timeout=1000` (a key the file does not state) | identity | 0 | 0 | 1 |
| override `connect/endpoints=[...]` | unstated | 0 | 0 | 0 |
| URI and override `mode="client"` | identity | 1 | 0 | 0 |

The last row: over a URI file the override changes nothing the image stated,
so only the URI warns.

### 3.3a The override's `mode` against `NROS_SESSION_MODE` (`a_zenoh_config_override_mode_wins_over_nros_session_mode`)

Ruled 2026-11-21: the override wins (rmw_zenoh applies it last) and warns
once naming both when they disagree. The shim's peer decision now follows a
`mode` property either way, as zpico does (it inserts properties after the
mode argument). Same on C, C++ and Rust:

| `NROS_SESSION_MODE` | Override | Mode warnings | Peer used |
| --- | --- | --- | --- |
| `client` | `mode="peer"` | 1 | yes |
| `peer` | `mode="client"` | 1 | no |
| `client` | `mode="client"` | 0 | no |

### 3.4 Cyclone composes (`a_cyclone_image_says_cyclonedds_uri_composes_with_its_baked_file`)

`CYCLONEDDS_URI` set (the issue 1009 loopback profile, itself a
`CYCLONEDDS_URI`), each image run in a temporary working directory (the
baked file's `<Verbosity>warning</Verbosity>` makes hosted Cyclone open its
default `cyclonedds.log` there). PASS in 17.3 s:

| Image | Compose warnings |
| --- | --- |
| C++ `linux_cyclonedds`, baked `cyclonedds.xml` | 1 |
| Rust `linux_cyclonedds`, no baked file | 0 |

The line: `nros-rmw-cyclonedds: CYCLONEDDS_URI=<v> composes with the image's
baked rmw_config: Cyclone applies both, the variable's values over the
file's (a list element appends)`. It is the backend's own `stderr` line
beside its read, not logger `nros.env`: the Cyclone C++ build does not yet
reach `<nros/env.h>`, which W15 moves its reads behind.

## 4. Unit tests

- `nros-env`: 10 pass, including `resolve_named_from` (a patterned row, each
  filled-in variable warned once, a malformed value an error) and `warn_once`.
- `nros-zenoh-session-config`: 9 pass, including the override's lowering (a
  `;` inside brackets does not split; the entry replaces every property of
  the leaves it names, and an empty `connect/endpoints` clears the file's),
  each of the six's keys, and refusals naming the entry.
- `nros-knob-build`: 4 pass (`emit_env` renders the env rows alone).
- `nros-rmw-zenoh` `zenoh_integration`
  `test_retired_zenoh_env_refuses_the_session_open` (`--features
  platform-posix`): pass. It replaces two tests that set
  `ZENOH_MULTICAST_SCOUTING` as a property default.
- `nros-bridge` (`--features std,config`): 17 pass, including
  `a_malformed_bridge_domain_is_refused_and_an_empty_locator_is_unset`.

### 4.1 The migrated `nano2nano` tests

`ZENOH_LISTEN` and `ZENOH_TLS_ROOT_CA_CERTIFICATE` became
`ZENOH_CONFIG_OVERRIDE` keys (`listen/endpoints=[...]`,
`transport/link/tls/root_ca_certificate="<path>"`). Fixtures
`linux-rust-zenoh-talker-peer`, `workspace-rust-native-listener-peer-mode`,
`linux-rust-zenoh-{talker,listener}-tls` built; `cargo nextest run -p
nros-tests --test nano2nano -E "test(peer_mode_communication) |
test(tls_talker_listener)"`: 2 of 2 PASS (2.3 s and 2.6 s; the TLS pair
delivered through a TLS `rmw_zenohd`). zenoh-pico merges the session's
`tls_*` keys into the TLS link's config (`_z_tls_merge_config`).

## 5. Not measured

- `NROS_BRIDGE_<N>_*` on a running bridge binary: covered by the unit tests
  only (the warning goes through `nros_env`, whose once-per-variable rule
  the `nros-env` tests hold).
- NuttX: the zenoh package's sweep compiles for it (`nros-env` reads its
  environment there); no NuttX zenoh image was run.

## 6. Counts

- W11 baseline (`.config/config-reads-baseline.toml`): 103 to 99 entries,
  157 to 153 files. Gone: the zenoh `dynamic` loop over the six, and the
  `env-row` entries `ZENOH_SESSION_CONFIG_URI`, `NROS_BRIDGE_<N>_LOCATOR` and
  `NROS_BRIDGE_<N>_DOMAIN`. `CYCLONEDDS_URI` stays, its reason moved to W15.
- Naming lint baseline (`config-names.toml`): 6 to 0 (Appendix A.3's six are
  no longer read).
