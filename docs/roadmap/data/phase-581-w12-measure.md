# phase-581 W12 - measurements: the identity rows

> **Superseded in part (2026-11-29).** The `NROS_NODE_NAME` /
> `NROS_NODE_NAMESPACE` rows below measured W12's first rule, which renamed
> every node through `nros_node::env_override` and warned
> `... overrides the launch's node name=`. Main's fix for issue 2739
> (`nros_node::executor::env_identity`, user ruling 2026-11-27) replaced it
> with the node-count rule, and W12 was reconciled onto that. The
> re-measurement over the reconciled code is in "Reconciled onto main's
> rule" at the end of this file.

Date: 2026-11-21. Host: the `ros2` distrobox (Ubuntu 22.04, ROS 2 Humble,
`rmw_zenohd` from `ros-humble-rmw-zenoh-cpp`), the W12 worktree on top of W2
to W11. Fixtures built at build stage by
`scripts/build/workspace-fixtures-build.sh linux <lang> --id <row>`; the
tests read them through `nros_tests::fixtures` and grep
`nros_tests::output` constants.

## 1. What changed, per row

| Row | Read through | Stated value it is compared with | Acts on | Warning (once per row and process) |
| --- | --- | --- | --- | --- |
| `ROS_DOMAIN_ID` | `nros_env::resolve` (W10) | `domain_id` | the session | `ROS_DOMAIN_ID=5 overrides system.toml's domain_id=42` (issue 2714, unchanged) |
| `NROS_LOCATOR` | `nros_env::resolve` (W10) | `locator` | the session | `NROS_LOCATOR=... overrides system.toml's locator=...` (unchanged) |
| `NROS_RMW` | `nros_env::get` + `resolve` | the image's stated `rmw` (Rust: `DeployOverlay::rmw`; C: `NROS_ENTRY_RMW` through `<rclc/detail/main.h>`; C++: `NROS_ENTRY_RMW` in `rclcpp/detail/main.hpp`) | the backend selector, unchanged | `NROS_RMW=xrce overrides system.toml's rmw=zenoh` (new) |
| `NROS_NODE_NAME` | `nros_env::get` + `resolve_from` | the launch-declared node name (`.nros_boot_config`) | EVERY node the process creates (new, issue 2739) | `NROS_NODE_NAME=renamed overrides the launch's node name=talker` (new) |
| `NROS_NODE_NAMESPACE` | `nros_env::get` + `resolve_from` | the launch-declared namespace | every node the process creates (new) | `NROS_NODE_NAMESPACE=/env_ns overrides the launch's namespace=/stated_ns` (new) |
| `NROS_SESSION_MODE` | `nros_env::get` + `resolve_from` | the session file's `mode` (the baked session properties) | the session; a set value now wins over the file (new) | `NROS_SESSION_MODE=client overrides the session file's mode=peer` (new) |

The rename is applied where the node is created, not on the session:
`nros_node::env_override` holds what the one reader found, and
`NodeBuilder::build`, the C legacy `rclc_node_init` and the C / C++ handles
read it. Tables keyed by the declared identity (launch remap rules, argv
`node:` rules, `node_id_by_name`) compare both sides through the override.

## 2. The fixture

`packages/testing/nros-tests/fixtures/connect_facts_ws` (issue 2714's
workspace) gains one image per language, `<lang>_identity`, rows
`workspace-connect-facts-{c,cpp,rust}-identity`:

- `launch/identity.launch.xml`: the node (`probe` in C, `listener` in C++,
  `talker` in Rust) under namespace `/stated_ns`;
- `[system] rmw = "zenoh"`;
- `rmw/peer.json5`: `mode: "peer"` and `connect` to a closed port. This build
  has no multicast transport, so a peer session refuses to open with
  `peer mode unsupported:` (`output::ZENOH_PEER_MODE_UNSUPPORTED_MARKER`):
  the refusal's presence is how the run sees which mode was used.

A first draft also stated `locator` on the image; the build refuses that
beside a session file (the endpoint would have two homes), so the endpoint is
the file's.

## 3. No router: `NROS_RMW`, `NROS_SESSION_MODE`

`cargo nextest run -p nros-tests --test host_connect_facts`,
`a_linux_image_takes_its_stated_rmw_and_session_mode_below_the_environment`:
PASS in 1.8 s (12 runs). Each line is the test's own record of one run: the
boot line's rmw and its source, how many times each warning was printed, and
how many times the peer-mode refusal was.

| Run | C | C++ | Rust |
| --- | --- | --- | --- |
| env unset | `zenoh (baked)`; rmw 0, mode 0; peer refused 1 | `zenoh (baked)`; 0, 0; 1 | `(unique) (default)`; 0, 0; 1 |
| `NROS_RMW=zenoh NROS_SESSION_MODE=peer` (equal) | `zenoh (env)`; 0, 0; 1 | `zenoh (env)`; 0, 0; 1 | `zenoh (env)`; 0, 0; 1 |
| `NROS_RMW=xrce` (differs) | `xrce (env)`; rmw 1, mode 0; 0 | `xrce (env)`; 1, 0; 0 | `xrce (env)`; 1, 0; 0 |
| `NROS_SESSION_MODE=client` (differs) | `zenoh (baked)`; rmw 0, mode 1; peer refused 0 | same | `(unique) (default)`; 0, 1; 0 |

With `NROS_RMW=xrce` the session does not open (`cannot select an RMW
backend — $NROS_RMW names a backend that is not registered`): the env's
value is the one used, and the image links only zenoh. With
`NROS_SESSION_MODE=client` the session tries the file's endpoint and fails
to connect, instead of refusing peer mode: the environment's mode won over
the file's. The warning texts, asserted verbatim:
`NROS_RMW=xrce overrides system.toml's rmw=zenoh` and
`NROS_SESSION_MODE=client overrides the session file's mode=peer`.

"Env unset uses the stated value" for `NROS_RMW`: the stated backend is the
image's only linked one and is the one that opens (the peer refusal is
zenoh's). The boot line attributes it differently per road because the
SELECTOR the resolver sees differs: the C and C++ entries bake
`NROS_ENTRY_RMW` as the selector, the Rust `nros::main!` bakes one only for
an image that registers its own backend. W12 compares the stated backend
for the warning and leaves the selector alone.

## 4. Against a router: `NROS_NODE_NAME`, `NROS_NODE_NAMESPACE` (issue 2739)

`a_linux_image_takes_its_launch_declared_node_identity_below_the_environment`:
PASS in 20.0 s (9 runs), each image on a unique `rmw_zenohd`
(`ZenohRouter::start_unique`) with `NROS_LOCATOR` set to it and
`NROS_SESSION_MODE=client`; the graph read with `ros2 node list --no-daemon`
(Humble, `rmw_zenoh_cpp`), i.e. from the node's liveliness token.

| Run | C | C++ | Rust | Warnings (name, namespace) |
| --- | --- | --- | --- | --- |
| unset | `/stated_ns/probe` | `/stated_ns/listener` | `/stated_ns/talker` | 0, 0 on all three |
| equal (`NROS_NODE_NAME=<name> NROS_NODE_NAMESPACE=/stated_ns`) | `/stated_ns/probe` | `/stated_ns/listener` | `/stated_ns/talker` | 0, 0 on all three |
| differs (`renamed`, `/env_ns`) | `/env_ns/renamed` | `/env_ns/renamed` | `/env_ns/renamed` | 1, 1 on all three |

In every run the graph shows exactly one node, so the renamed node is not
ALSO on the graph under its stated name. The session-mode warning appears
once in each of the nine runs (the client mode that puts the image on the
router overrides the file's peer). Warning texts, asserted verbatim:
`NROS_NODE_NAME=renamed overrides the launch's node name=<name>` and
`NROS_NODE_NAMESPACE=/env_ns overrides the launch's namespace=/stated_ns`.

W0 measured the same variables on the in-tree talkers before the fix: read,
and the node kept its own name (Rust liveliness `.../%/%/talker`, C++
`Node created: talker`). This run was not repeated on the pre-fix tree.

## 5. Unchanged: `ROS_DOMAIN_ID`, `NROS_LOCATOR`

`a_linux_image_takes_its_stated_connect_facts_below_the_environment_and_warns_when_overridden`
(issue 2714's test, unchanged): PASS in 2.8 s on the same tree, for C, C++
and Rust, over its five cells (stated and unstated images; env unset, equal,
differing).

## 6. The `freertos-posix` Rust road (Decision 11)

Measured once, by hand: no lasting test (section 9). The rust bringup was
given, for the run only, `[image.rust_freertos] board = "freertos-posix"`
with `domain_id = 42` and `locator = "tcp/127.0.0.1:9"`, and a fixture row
for it; `workspace-fixtures-build.sh freertos-posix rust` built it in 42 s.
Both were then removed again.

| Run | Boot line / result |
| --- | --- |
| env unset | `boot config: domain 42 (baked), locator tcp/127.0.0.1:9 (baked), rmw zenoh (baked)` |
| `ROS_DOMAIN_ID=5 NROS_LOCATOR=tcp/127.0.0.1:19` | `domain 5 (env), locator tcp/127.0.0.1:19 (env)`; the session dialed `:19` |
| `NROS_RMW=xrce` | `rmw xrce (env)`, then `$NROS_RMW names a backend that is not registered` |
| `NROS_SESSION_MODE=peer` | `peer mode unsupported:` (the API mode reached the backend) |
| router at `tcp/127.0.0.1:17491`, `NROS_LOCATOR` to it | `ros2 node list` (domain 42): `/talker` |
| the same, `NROS_NODE_NAME=renamed NROS_NODE_NAMESPACE=/env_ns` | `/env_ns/renamed` |

Before W12 this board's Rust entry resolved `ExecutorConfig::resolve`, with
no environment rung (W0, by reading). No warning on this road: its baked
rung is the board's config (`over_board_defaults`) whether or not
`system.toml` stated it, as on `threadx-linux` (issue 2714's reasoning).

## 7. Unit tests

- `nros-env`: `a_statement_elsewhere_is_named_where_it_lives` (one warning
  for two resolves, with the source named).
- `nros-node`: `env_override` (2 tests) and
  `the_environment_renames_a_declared_node_and_its_launch_rules_follow_it`
  (a launch rule for `talker` at `/stated_ns` still applies to the node
  renamed `renamed` at `/env_ns`, reached by either identity; `~/private`
  expands to `/env_ns/renamed/private`; `node_id_by_name` finds it by the
  declared identity).
- `nros`: `an_identity_override_is_reported_exactly_when_both_state_it_and_differ`
  (the grid, an empty statement is no statement) and
  `the_rung_hands_the_core_what_the_environment_set`.
- `nros-c` and `nros-cpp` lib tests: 166 passed.

## 8. The PX4 examples

The three Rust companions (`px4-stub`, `offboard-companion`, `px4-probe`)
were built as `just px4 build-fixtures` builds them: `nros px4 msgs` against
a PX4-Autopilot `msg` tree, `nros configure`, `cargo build --target-dir
target-xrce`. All three finished (about 21 s each), no error. The worktree
has no PX4 tree of its own, so the msg tree was the main checkout's, read
only; the recipe itself re-roots `PX4_AUTOPILOT_DIR` onto the worktree, so
it was run by hand. The uORB bridge builds only inside a PX4 SITL tree
(`just px4 build-bridge-example`), which this host does not have: its edit
was reverted, and its `NROS_LOCATOR` read stays in W11's baseline for W15.

## 9. Not done

- A lasting test for the `freertos-posix` Rust road. A fixture row at
  `(FreertosPosix, Rust, Zenoh, Workspace)` must be modeled by a
  `matrix::CELLS` cell (`fixture_rows_all_modeled_by_matrix`), and that cell
  is generated from the board-support registry, where it becomes evidence
  for the board's Rust road in the book. Ruled 2026-11-21: W16 adds it with
  that board-support row.
- The uORB bridge (section 8): W15.

## Reconciled onto main's rule

Date: 2026-11-29. Same host, W12 replayed onto W2 to W11 over main, which
carries `nros_node::executor::env_identity`. Each `<lang>_identity` image
states one node, so `NROS_NODE_NAME` renames it. The C and C++ identity rows
now name their own per-image build dirs
(`build/posix-zenoh-linux-<lang>_bringup-<lang>_identity/cmake`), as every
C/C++ workspace image has its own configure on main.

`cargo nextest run -p nros-tests --test host_connect_facts`: 3 of 3 pass.
`a_linux_image_takes_its_launch_declared_node_identity_below_the_environment`,
against `rmw_zenohd`, read through `ros2 node list`:

| case | C | C++ | Rust | warnings (name, namespace, mode) |
| --- | --- | --- | --- | --- |
| unset | `/stated_ns/probe` | `/stated_ns/listener` | `/stated_ns/talker` | 0, 0, 1 on all three |
| equal | `/stated_ns/probe` | `/stated_ns/listener` | `/stated_ns/talker` | 0, 0, 1 on all three |
| differs (`renamed`, `/env_ns`) | `/env_ns/renamed` | `/env_ns/renamed` | `/env_ns/renamed` | 1, 1, 1 on all three |

The name warning is main's `NROS_NODE_NAME=renamed renames node `<name>`,
the image's only node`, and the namespace warning `NROS_NODE_NAMESPACE=/env_ns
overrides node `renamed`'s namespace `/stated_ns``. The mode warning is the
environment's client mode over the session file's peer, once per process.
