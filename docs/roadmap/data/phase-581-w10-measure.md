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

### 4.1 The QEMU run with `ROS_DOMAIN_ID` set by NSH `set`

The first attempt here (above, before the fixture existed) could not run it:
the in-tree NuttX QEMU image starts its app as the init task
(`CONFIG_INIT_ENTRYPOINT="nros_nuttx_entry"`), so no NSH prompt precedes the
app. It is now a lasting test over its own fixture:

- Fixture row `nuttx_env_probe` (`[[compile_check_fixture]]`, builder
  `fixture-script`, platform `nuttx`, output `nuttx`):
  `packages/testing/nros-tests/fixtures/nuttx-env-probe/build.sh` builds a
  NuttX QEMU arm-virt kernel on the make road, in the row's own clones of the
  kernel and apps trees (`build/compile-check-fixtures/nuttx_env_probe/trees/`,
  never the shared kernel tree). The config is `nsh-entry.defconfig`: the
  board's arm fragment with `CONFIG_INIT_ENTRYPOINT="nsh_main"`, NSH builtins,
  `CONFIG_NROS` and the probe. The probe (`app/nros_env_probe_main.c`, NSH
  builtin `nros_env_probe`) calls `nros_env_resolve_u32("ROS_DOMAIN_ID", ...)`
  and `nros_env_get`, the C ABI of `<nros/env.h>`, linked from the image's
  nano-ros archive.
- Test `nuttx_nsh_env::nuttx_nsh_ros_domain_id_from_env`: boots the kernel
  with no NIC, waits for `nsh> `, then types `set ROS_DOMAIN_ID 42`,
  `nros_env_probe`, `unset ROS_DOMAIN_ID`, `nros_env_probe`,
  `set ROS_DOMAIN_ID abc`, `nros_env_probe`, and compares each probe line with
  `nros_tests::output`.

Run here, in the `ros2` distrobox, against the pinned kernel and apps
commits (`aea00d736d698994a7c0a7339b56b04af30ec21e`,
`e4b84b29d47b98a666df524d6f2d38904c972de5`). This worktree's own submodules
are not initialised, and the source ladder re-roots a `NUTTX_DIR` that points
into another checkout back to this one (issue 1280), so the sources were
`git clone --shared` copies of those commits in a directory outside any
checkout, named by `NUTTX_DIR` / `NUTTX_APPS_DIR`. No shared kernel tree was
configured or built in.

```
NROS_FIXTURE_ID=nuttx_env_probe bash scripts/build/compile-check-fixtures.sh
   built .../build/compile-check-fixtures/nuttx_env_probe/nuttx (5547556 bytes)
cargo nextest run -p nros-tests --test nuttx_nsh_env --no-fail-fast
   PASS [ 0.716s] (1/1) nros-tests::nuttx_nsh_env nuttx_nsh_ros_domain_id_from_env
```

The console, booted by hand on the same line with the same commands typed:

```
NuttShell (NSH)
nsh> set ROS_DOMAIN_ID 42
nsh> nros_env_probe
nros_env_probe: domain_id=42 (env)
nsh> unset ROS_DOMAIN_ID
nsh> nros_env_probe
nros_env_probe: domain_id=0 (default)
nsh> set ROS_DOMAIN_ID abc
nsh> nros_env_probe
nros_env_probe: refused ROS_DOMAIN_ID=abc: ROS_DOMAIN_ID is set but is not a decimal integer
```

Also measured:

- The build stage reuses an unchanged row (`reused ... inputs unchanged
  (.inputsig)`, 4.4 s). The row's signature covers its own directory plus 722
  in-repo files from the build's recorded dep-info, among them
  `packages/core/nros-env/src/*.rs`, `integrations/nuttx/*` and the board's
  arm defconfig.
- A forced rebuild (`NROS_COMPILE_CHECK_REBUILD=1`) over the kept trees
  returned them to their checkout with `git clean` first; it took 69 s and
  the test passed on it. Since the gap below was fixed, `build.sh` cleans a
  kept, configured tree with `make distclean` instead, the make road's own
  clean (4.2).
- Out of lane (`NROS_TEST_COORDS` naming only `linux,rust,zenoh`), the test
  stops at `[SKIPPED:lane] out of lane: nuttx_env_probe runs on NuttxArm`,
  before any probe of the host.
- The refusal line restates the ladder's wording, because
  `nros_env_resolve_u32` answers a malformed value with -1 and prints
  nothing. `output::ROS_DOMAIN_ID_PARSE_REFUSAL` is unit-tested equal to
  `BootConfigError::DomainIdParse`'s text.

### 4.2 Fixed gap: a make-road tree did not rebuild after `make distclean`

FIXED by issue 2781: the staging script now installs `apps/external/Makefile`,
so `make clean` and `make distclean` reach the external apps, and
`scripts/nuttx/make-road-build.sh` checks the relink after a `distclean`. The
fixture's `build.sh` now uses that path; the rebuild measurement is under
"Rebuilt with `make distclean`" below. What was found:

Found by this fixture's first version, which reused its kernel tree with
`make distclean`. In a make-road tree that has built once, `make distclean`,
a reconfigure from the same config, and `make` fail to LINK: the image lacks
the integration shell's `platform.c` objects
(`packages/platform/nros-platform-posix/src/platform.c`, compiled under the
shell's `PREFIX`, `apps/external/.nros-build/<arch>/`):

```
undefined reference to `nros_platform_clock_ns'
undefined reference to `nros_platform_condvar_wait_until'
undefined reference to `nros_platform_condvar_drop'
undefined reference to `nros_platform_condvar_signal_all'
make: *** [tools/Unix.mk:565: nuttx] Error 2
```

Repro, in a kernel and apps tree that are this build's own (not the shared
tree):

1. Stage the shell and configure the kernel from the board's arm fragment
   with `CONFIG_NROS=y` and `CONFIG_INIT_ENTRYPOINT="nsh_main"`, then `make`.
   It links (here: the `nuttx_env_probe` fixture, which adds one C app).
2. `make distclean` in the kernel tree.
3. Stage and configure again, exactly as in step 1, and `make`. The link
   fails as above.

The cause (issue 2781): the apps tree cleans only top-level directories
that hold a Makefile, and `apps/external` had none, so each external app's
objects and `.built` stamp survived while the library they were archived
into was gone, and they were never archived again.

Rebuilt with `make distclean`: measured here over the row's kept trees (configured and
built by the previous W10 run, staged before `apps/external/Makefile`
existed), twice in a row, each a forced rebuild
(`NROS_COMPILE_CHECK_REBUILD=1`): `build.sh` re-staged the shell, ran
`make distclean`, staged and configured again and built. Both builds linked
(5556312 bytes; 3 min 46 s, then 2 min 15 s) and kept their trees, and the
test passed after them:

```
cargo nextest run -p nros-tests --test nuttx_nsh_env --no-fail-fast
   PASS [ 0.888s] (1/1) nros-tests::nuttx_nsh_env nuttx_nsh_ros_domain_id_from_env
```

### 4.3 On a provisioned host

A host with the NuttX kernel and apps sources (`nros setup --source
nuttx-kernel --source nuttx-apps`, or `NUTTX_DIR` / `NUTTX_APPS_DIR` naming
trees outside any checkout), kconfig-frontends, the arm-none-eabi toolchain
and QEMU, from the repo root after `source ./activate.sh` and
`just setup-cli`:

```
NROS_FIXTURE_ID=nuttx_env_probe bash scripts/build/compile-check-fixtures.sh
cargo nextest run -p nros-tests --test nuttx_nsh_env --no-fail-fast
```

Both also run inside the lanes: `just build-test-fixtures lane=<a lane with a
nuttx coordinate>` builds the row in its compile-check stage,
`just nuttx build-fixtures-arm` builds it by id, and `just nuttx test` runs
`nuttx_nsh_env` beside the other NuttX targets.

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
