# Phase-581 W14 - the IGNORE and REFUSE rows, and logging

Measured 2026-11-21 on branch `phase-581-w14` (the W4 to W13 stack on current main),
inside the `ros2` distrobox (Ubuntu 22.04, ROS 2 Humble), per
[phase-581 W14](../archived/phase-581-ros-env-vars.md) and
[RFC-0140](../../design/0140-configuration-registry.md) D9, D11 and
Decision 5. Fixtures were built at build stage, after `just setup-cli`, with
`scripts/build/workspace-fixtures-build.sh linux <lang> --id <row>`; the
tests read no source and compile nothing. Every image ran in its own temp
dir.

## 1. What a sourced ROS shell gains

The box's login shell sources Humble, which exports `ROS_VERSION=2`,
`ROS_PYTHON_VERSION=3`, `ROS_DISTRO=humble`, `AMENT_PREFIX_PATH` and
`ROS_LOCALHOST_ONLY=0`. Only the last is a registry row, and `0` is stock
ROS 2's own default, which changes nothing there either: the row lists it
as a `silent` value (ruled 2026-11-21), so a nano-ros `linux` image started
from that shell prints no new line at boot (3.1, 3.5). Before that ruling
it printed one:

```
[INFO] nros.env: [<stamp>] ROS_LOCALHOST_ONLY is set, but nano-ros does not read it: Discovery scope is the middleware file's (rmw_config).
```

`RMW_IMPLEMENTATION` is not exported by a stock Humble shell; a user's
`RMW_IMPLEMENTATION=rmw_zenoh_cpp` on a zenoh image prints nothing (3.2).

## 2. The images

| Image | What it is | Row |
| --- | --- | --- |
| `bins/env-notice-probe-c` | A one-package workspace (`src/env_notice_probe_c`, the owned entry, and its bringup); a C hand `main`: two `rclc_support_init` (two hosted resolves, two zenoh sessions; `[image.linux.knobs.zenoh] max_sessions = 2`), one `RCLC_LOG_WARN` on logger `env_notice_probe`, prints `env-notice-probe: sessions=2`, exits | `env-notice-probe-c` (new) |
| `connect_facts_ws` `<lang>_identity` | W12's images, C, C++, Rust; a baked peer-mode session file this build refuses, so the refusal line says the boot went on to the session | `workspace-connect-facts-{c,cpp,rust}-identity` |

The probe runs against a unique `rmw_zenohd` so both sessions open; every run
starts from an environment with every registry row removed (core's
`knobs.toml` and the zenoh package's `nros-knobs.toml`) and then sets the
row under test.

## 3. The lasting tests

`cargo nextest run -p nros-tests --test host_env_notices --test
host_connect_facts --test-threads 1`. Each line below is a test's own record.

### 3.1 Each IGNORE row, two sessions (`each_ignored_variable_is_noticed_once_per_process_over_two_sessions`)

`notice` counts the line `<VAR> is set, but nano-ros does not read it:
<help>` (the row's `help`, read from the registry); `notices` counts every
such line; `sessions=2` is the probe's own line. With nothing set: 0 notices,
2 sessions.

```
RCUTILS_LOGGING_BUFFERED_STREAM=1: notice=1 notices=1 sessions=2
RCUTILS_LOGGING_USE_STDOUT=1: notice=1 notices=1 sessions=2
ROS_AUTOMATIC_DISCOVERY_RANGE=1: notice=1 notices=1 sessions=2
ROS_DISABLE_LOANED_MESSAGES=1: notice=1 notices=1 sessions=2
ROS_HOME=1: notice=1 notices=1 sessions=2
ROS_LOCALHOST_ONLY=1: notice=1 notices=1 sessions=2
ROS_LOG_DIR=1: notice=1 notices=1 sessions=2
ROS_NAMESPACE=1: notice=1 notices=1 sessions=2
ROS_SECURITY_ENCLAVE_OVERRIDE=1: notice=1 notices=1 sessions=2
ROS_SECURITY_KEYSTORE=1: notice=1 notices=1 sessions=2
ROS_SECURITY_STRATEGY=1: notice=1 notices=1 sessions=2
ROS_STATIC_PEERS=1: notice=1 notices=1 sessions=2
ZENOH_ROUTER_CONFIG_URI=1: notice=1 notices=1 sessions=2
ROS_SECURITY_ENABLE=true: notice=1 notices=1 sessions=2
```

14 cases, 14 PASS: each once per process over two sessions, no other notice,
and the boot goes on. `ZENOH_ROUTER_CONFIG_URI` is the zenoh package's row,
swept where each session opens; the others are core's, swept at each
resolve. `ROS_SECURITY_ENABLE=true` without `Enforce` is non-enforced
security, noticed as ignored.

The first run of this test found the security row's notice cut short: its
`help` (then ~200 characters) plus the notice's words passed the 256-byte log
buffer and ended in `...`. The help is now 140 characters; the test compares
the whole line, so a long help fails it.

Each row's `silent` values (stock ROS 2's defaults), set, on the same probe:

```
ROS_AUTOMATIC_DISCOVERY_RANGE=SUBNET (stock default): notices=0
ROS_DISABLE_LOANED_MESSAGES=0 (stock default): notices=0
ROS_LOCALHOST_ONLY=0 (stock default): notices=0
```

3 of 3 silent, both sessions open. The values are rcl's defaults:
`ROS_LOCALHOST_ONLY` is on only at `1`, the discovery range defaults to
`SUBNET`, and loans are disabled only at `1`.

### 3.2 `RMW_IMPLEMENTATION` (`rmw_implementation_is_noticed_only_when_it_names_another_backend`)

```
RMW_IMPLEMENTATION=rmw_zenoh_cpp: notice=0 notices=0
RMW_IMPLEMENTATION=rmw_cyclonedds_cpp: notice=1 notices=1
RMW_IMPLEMENTATION=rmw_fastrtps_cpp: notice=1 notices=1
```

The noticed line: `RMW_IMPLEMENTATION=rmw_cyclonedds_cpp is set, but
nano-ros does not read it: this image's backend is zenoh (an image links its
backends at build time; NROS_RMW picks among them)`.

On every road (`host_connect_facts`, 3.5): the Rust identity image resolves a
UNIQUE backend (`rmw (unique)`), C and C++ a baked one; all three are silent
on `rmw_zenoh_cpp` and notice `rmw_cyclonedds_cpp` once.

### 3.3 Enforced security (`enforced_security_refuses_the_boot_naming_the_row_and_what_to_do`)

`ROS_SECURITY_ENABLE=true` and `ROS_SECURITY_STRATEGY=Enforce`:

```
enforced security: refused=1 session 1 refused=1
```

The line, once: `ROS_SECURITY_ENABLE is set, and nano-ros refuses to start
with it: nano-ros has no SROS2 support; unset ROS_SECURITY_ENABLE or
ROS_SECURITY_STRATEGY`. The probe's first `rclc_support_init` fails, so no
session opens. On every road (3.5): refused before the session file is read
(no peer-mode line); the Rust road also panics with the same reason
(`resolve_hosted`), which the test does not count as the log's line.

### 3.4 The console format (`a_c_image_console_follows_rcutils_format_and_colour`)

The probe's WARN line on stderr:

| Environment | Line |
| --- | --- |
| neither set | `[WARN] env_notice_probe: [<stamp>] env-notice-probe: two sessions open` |
| `RCUTILS_CONSOLE_OUTPUT_FORMAT='[{severity}] {message}'` | `[WARN] env-notice-probe: two sessions open` |
| the same and `RCUTILS_COLORIZED_OUTPUT=1` | `\x1b[33m[WARN] env-notice-probe: two sessions open\x1b[0m` |
| `RCUTILS_COLORIZED_OUTPUT=0` | `[WARN] env_notice_probe: [<stamp>] env-notice-probe: two sessions open`, no escape anywhere |
| `RCUTILS_CONSOLE_OUTPUT_FORMAT='{time} {message}'` | `1795240777.431880596 env-notice-probe: two sessions open` |

`{time}` is the wall clock, seconds since the UNIX epoch with nine digits
of fraction as rcutils prints it (the POSIX port's `CLOCK_REALTIME`; the
`linux` board's `log` bridge reads `SystemTime`); the test checks it is
within 120 s of the test's own clock. A board without a wall clock renders
the record's monotonic stamp (a unit test of `nros_log::console`; no such
board was run). `<stamp>` in the default layout stays the monotonic stamp.

Neither variable is noticed (they are RESPECT rows).

### 3.5 Every road (`a_linux_image_notices_ignored_variables_and_refuses_enforced_security_on_every_road`)

`lines` counts the marker's log lines (logger `nros.env`); `peer refused`
counts the session file's peer-mode refusal, which says the boot went on to
the session:

```
c identity, ROS_LOCALHOST_ONLY=0: lines=0 peer refused=1
c identity, ROS_LOCALHOST_ONLY=1: lines=1 peer refused=1
c identity, RMW_IMPLEMENTATION=rmw_zenoh_cpp: lines=0 peer refused=1
c identity, RMW_IMPLEMENTATION=rmw_cyclonedds_cpp: lines=1 peer refused=1
c identity, enforced security: lines=1 peer refused=0
c identity, RCUTILS_CONSOLE_OUTPUT_FORMAT: formatted lines=1
cpp identity, ROS_LOCALHOST_ONLY=0: lines=0 peer refused=1
cpp identity, ROS_LOCALHOST_ONLY=1: lines=1 peer refused=1
cpp identity, RMW_IMPLEMENTATION=rmw_zenoh_cpp: lines=0 peer refused=1
cpp identity, RMW_IMPLEMENTATION=rmw_cyclonedds_cpp: lines=1 peer refused=1
cpp identity, enforced security: lines=1 peer refused=0
cpp identity, RCUTILS_CONSOLE_OUTPUT_FORMAT: formatted lines=1
rust identity, ROS_LOCALHOST_ONLY=0: lines=0 peer refused=1
rust identity, ROS_LOCALHOST_ONLY=1: lines=1 peer refused=1
rust identity, RMW_IMPLEMENTATION=rmw_zenoh_cpp: lines=0 peer refused=1
rust identity, RMW_IMPLEMENTATION=rmw_cyclonedds_cpp: lines=1 peer refused=1
rust identity, enforced security: lines=1 peer refused=0
rust identity, RCUTILS_CONSOLE_OUTPUT_FORMAT: formatted lines=1
```

`ROS_LOCALHOST_ONLY=0` (a sourced Humble shell) prints nothing on any
road, `ROS_LOCALHOST_ONLY=1` prints the notice once. The last case of each
road sets `ROS_LOCALHOST_ONLY=1` and
`RCUTILS_CONSOLE_OUTPUT_FORMAT='<{severity}|{name}> {message}'` and finds
the notice exactly once as
`<INFO|nros.env> ROS_LOCALHOST_ONLY is set, but nano-ros does not read it: Discovery scope is the middleware file's (rmw_config).`:
the format reaches the console sink on the C, C++ and Rust roads, not only
the C probe of 3.4.

### 3.6 The rest of `host_connect_facts`

The same run, on the branch tip after `just setup-cli` with every fixture
rebuilt: 13 tests, 13 PASS (the 8 W12 and W13 tests and the 1 W14 test of
`host_connect_facts`, the 4 of `host_env_notices`), 67 s. The W12 and W13
tests were unchanged by the notices: each counts its own marker, and the
sourced shell's variables are removed (section 4).

## 4. What a test environment had to change

`host_connect_facts.rs`'s `IDENTITY_VARS` (every variable its identity cells
remove before setting their own) gains the rows a sourced shell carries or
this work reads: `ROS_LOCALHOST_ONLY`, `ROS_AUTOMATIC_DISCOVERY_RANGE`,
`ROS_STATIC_PEERS`, `RMW_IMPLEMENTATION`, `ROS_SECURITY_ENABLE`,
`ROS_SECURITY_STRATEGY` and the two `RCUTILS_*` console variables. No
existing assertion counted those lines (each counts its own marker), so none
failed; the removal makes the cells independent of the shell that runs them.
`host_env_notices.rs` removes every registry row before each run.

A static search of `packages/testing/nros-tests/{tests,src}` for assertions
on whole stderr content, on line counts of a host image's console, or on the
absence of `[INFO]` / `[WARN]` lines found none that a notice line can break
(`logging_smoke`'s round-2 check asserts the absence of `[INFO] demo: round
2`, a marker no notice carries). Linux fixtures beyond the rows above were
not built here, so that is a reading, not a run.

## 5. Not measured

NuttX shares the hosted resolver (the sweep, the notices and the refusal
are the same code), but no NuttX image ran in this work, so the changelog
and the book say Linux only.
