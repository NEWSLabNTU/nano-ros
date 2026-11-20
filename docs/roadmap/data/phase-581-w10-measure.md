# phase-581 W10 - measurements: the shared run-time reader, `nros-env`

Date: 2026-11-20. Host: the `ros2` distrobox (Ubuntu 22.04), the W10
worktree after `just setup-worktree` and `just setup-cli`. Every number below
comes from a command that was run; what was not run says NOT MEASURED and why.

## 1. One row resolved twice warns once

`cargo test -p nros-env` (7 tests, all pass). The acceptance case is
`tests::a_row_resolved_twice_warns_once`: a capturing `nros_log` sink is
installed, `NROS_ENV_TEST_TWICE=7` is set, and one row stating
`domain_id = 42` is resolved twice. Both resolves return `Some(7)`; the sink
holds exactly 1 record mentioning `NROS_ENV_TEST_TWICE=7 overrides`, at
severity Warn, on logger `nros.env`, with the text
`NROS_ENV_TEST_TWICE=7 overrides system.toml's domain_id=42`.

The other six tests: the environment wins whenever set and a warning appears
only on a difference (equal, unstated and unset cases print nothing); a
malformed integer is an error and a blank one is unset; the sweep refuses a
retired spelling on presence (an empty value included) and logs it once over
two sweeps, prints no IGNORE notice from `sweep` while
`SWEEP_NOTICES` is off, and with notices on prints one over two sweeps; a REFUSE
row with a condition is left to its reader while an unconditioned one
refuses; the C ABI (`nros_env_get`, `nros_env_resolve_u32`,
`nros_env_resolve_str`, `nros_env_refuse_retired`) agrees with the Rust calls
and shares their once-bits by name; the generated core table holds the
identity rows with their statement keys.

`nros`'s own env tests, run with the workspace's features:
`cargo nextest run --workspace -E 'package(nros) | package(nros-env) |
package(nros-knob-build) | package(nros-knob-catalog) |
package(nros-zephyr-build)'` ran 161 tests, 161 passed, among them the 18
`nros env::tests` (the retired-spelling refusals now over core's two pairs,
the ladder, issue 2714's override grid) and `nros-knob-build`'s
`a_package_on_nros_env_gets_typed_rows` (a package that depends on
`nros-env` gets `nros_env::EnvRow` statics with its retired `run:` spelling).

## 2. `<nros/env.h>` freestanding: NULL, and no `getenv`

`/mnt/wd/nt/p581w10-free/use_env.c` calls all five functions of the header
and is the image's `_start`:

```
arm-none-eabi-gcc -mcpu=cortex-m3 -mthumb -ffreestanding -nostdlib -O2 \
    -Wall -Wextra -Werror -I packages/core/nros-env/include use_env.c -o use_env_free.elf
```

Arm GNU Toolchain 13.2.rel1. The link succeeds with no C library and no
runtime: `arm-none-eabi-nm -u use_env_free.elf` prints nothing, and
`arm-none-eabi-nm use_env_free.elf | grep -c -E 'getenv|nros_env'` is 0. The
symbols are `probe`, `_start` and the linker's section markers only.

Control, the same source compiled HOSTED (`gcc -O2 -c`): `nm -u` lists
`nros_env_get`, `nros_env_notice_if_set`, `nros_env_refuse_retired`,
`nros_env_resolve_u32` (and `__stack_chk_fail`), the C ABI that `nros-env`
defines.

## 3. The packages' own tables

`python3 scripts/gen-knob-registry.py` writes
`packages/rmw/cyclonedds/nros-rmw-cyclonedds/src/cyclonedds_env.h` and
`packages/rmw/xrce/nros-rmw-xrce/src/xrce_env.h`; `retired_env.rs` keeps
core's two pairs (`ZENOH_LOCATOR`, `ZENOH_MODE`), down from five.
`/mnt/wd/nt/p581w10-free/pkg_headers.c` includes both headers, built as C99
and as C++17 with `-Wall -Wextra -Werror`, and asks each with a lookup that
answers for one variable:

| variable set | cyclonedds header finds | xrce header finds |
| --- | --- | --- |
| none | none | none |
| `XRCE_SERIAL_BAUD` | none | `XRCE_SERIAL_BAUD -> NROS_XRCE_SERIAL_BAUD` |
| `NROS_RMW_CYCLONEDDS_SKIP_PREFIX` | `-> NROS_CYCLONEDDS_SKIP_PREFIX` | none |
| `NROS_CYCLONE_MATCH_TIMEOUT_MS` | `-> NROS_CYCLONEDDS_MATCH_TIMEOUT_MS` | none |
| `NROS_XRCE_SERIAL_BAUD` (the new name) | none | none |

C and C++ printed the same. The session opens of both backends call it
(`session.cpp`, `session.c`); a Cyclone or XRCE image with a retired
spelling set was NOT RUN here (no Cyclone or XRCE fixture was built).

`python3 scripts/check-rmw-agnostic.py`: OK, 6 exemptions (the two W6
entries for `retired_env.rs` deleted, one added for core's generated
`nros-env/src/rows.rs`, which carries the `ZENOH_*` retired spellings).

## 4. NuttX

`cargo +nightly-2026-04-11 check -p nros-env -p nros --target
armv7a-nuttx-eabihf -Zbuild-std=core,alloc`: Finished, no warning, so
`nros::env` and `nros-env` build for `target_os = "nuttx"` (the getenv arm).
`cargo +nightly-2026-04-11 check -p nros-board-nuttx --target
armv7a-nuttx-eabihf -Zbuild-std=core,alloc`: Finished; its one warning
(`unreachable expression` at `lib.rs:1414`) is in code W10 does not touch.

The QEMU run with `ROS_DOMAIN_ID` set by NSH `set`: NOT MEASURED.

- No NuttX kernel is provisioned in this worktree:
  `nros locate nuttx-kernel --why` reports `$NUTTX_DIR` unset and
  `third-party/nuttx/nuttx not initialised`. The only configured kernel on
  the host is the main checkout's shared tree, which this work may not
  reconfigure or build in.
- The in-tree NuttX QEMU image runs its app as the init task
  (`CONFIG_INIT_ENTRYPOINT="nros_nuttx_entry"` in
  `nros-board-nuttx-qemu/nuttx-config/arm/defconfig`), so there is no NSH
  prompt before the app starts and nothing can `set` a variable for it. The
  measurement needs an image whose app NSH launches (an NSH entry point and
  the app as a builtin), i.e. a kernel configured differently in a scratch
  tree.

## 5. Issue 2714's `host_connect_facts`

The six `workspace-connect-facts-*` rows (C, C++ and Rust, stated and
unstated) were built from this branch with
`scripts/build/workspace-fixtures-build.sh linux <lang> --id <row>` (all six
rc 0), then:

```
cargo nextest run -p nros-tests --test host_connect_facts --no-fail-fast
PASS [ 3.698s] (1/1) nros-tests::host_connect_facts
    a_linux_image_takes_its_stated_connect_facts_below_the_environment_and_warns_when_overridden
Summary: 1 test run: 1 passed, 0 skipped
```

The test is unchanged; the warning it greps (`<VAR>=<env> overrides
system.toml's <key>=<stated>`) is now printed by `nros_env::resolve`, once
per row and process, on logger `nros.env` (it was logger `nros`; the test
does not read the logger name).
