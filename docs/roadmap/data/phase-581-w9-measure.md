# phase-581 W9 - measurements: the hand-kept lists folded

Date: 2026-11-20. Host: the `ros2` distrobox (Ubuntu 22.04, CMake 3.22.1,
Python 3.10.12), Zephyr 3.7.0 from the box's `~/.nros-box/workspaces/zephyr/3.7`,
Zephyr SDK 0.16.8 from the box's store, `nros` built by `just setup-cli` in
the W9 worktree. Every number below comes from a command that was run; what
was not run says NOT MEASURED and why.

## 1. The `.config` of each image, before and after

Method. Before any W9 edit to `zephyr/Kconfig` or the registry, with the CLI
built from the W8 base, each image below was configured (`--cmake-only`) and
its `zephyr/.config` kept; the same configure ran again after the fold, with
the CLI rebuilt from the W9 tree. The images are the C talker's
(`examples/zephyr/c/talker`), addressed as `nros build
nros_zephyr_talker_c_bringup:<image> --workspace <talker> --offline -- -d
<dir> -p always --cmake-only`, plus one GUEST (an application with no
`system.toml`, so its conf files set the knobs through
`Kconfig.knob-prompts`):
`west build -b mps2/an385 packages/testing/nros-tests/bins/sched-task-stacks-dtcm-zephyr-mps2 --cmake-only`,
whose `prj.conf` assigns four of the folded `NROS_ZEPHYR_*` symbols. The two
mps2 talker images take the fixture rows' `-DCONFIG_NROS_LOCATOR`, and the
boot-report image the row's `-DNROS_OVERRIDE_EXECUTOR_ARENA_BYTES=32`.

| image | board | lines before -> after | `CONFIG_*=` assignments before -> after | values that differ | `# CONFIG_* is not set` lines dropped |
| --- | --- | --- | --- | --- | --- |
| `zephyr_zenoh` | `native_sim/native/64` | 1907 -> 1891 | 606 -> 606 | 0 | 16 |
| `zephyr_xrce` | `native_sim/native/64` | 1688 -> 1684 | 457 -> 457 | 0 | 4 |
| `zephyr_cyclonedds` | `native_sim/native/64` | 1864 -> 1860 | 576 -> 576 | 0 | 4 |
| `mps2_zenoh` | `mps2/an385` | 2108 -> 2088 | 721 -> 721 | 0 | 20 |
| `mps2_boot_report` | `mps2/an385` | 1662 -> 1645 | 609 -> 609 | 0 | 17 |
| guest (DTCM test bin) | `mps2/an385` | 1887 -> 1887 | 644 -> 644 | 0 | 0 |

Every symbol has the same value before and after, in every image (a symbol
absent from the file counts as `n`). The guest's file holds the same lines
in a different order (the folded symbols moved into the generated section).

What did change: for a `system.toml` image the folded symbols have no prompt
(the knob section's rule since phase-484 W5b), and Kconfig writes `# CONFIG_X
is not set` only for a VISIBLE bool, so an `n` bool that is a knob is now
absent from `.config` instead of commented. The dropped lines are exactly
the folded bools that are off in that image: on `zephyr_zenoh` `FAULT_LOG`,
`MONITOR_ARM_ON_CALL`, `SNTP_EPOCH`, `TRACE_CALLBACKS`,
`VIOLATION_DRAIN_REPORT`, the five off zenoh links, `RAWETH_TRANSPORT`,
`SCOUTING`, `WALL_CLOCK_EPOCH` and the three `*_IN_DTCM`. So the files are
value-identical, not byte-identical; a byte-identical `.config` is not
reachable while the knob section is prompt-less.

`mps2_boot_report` is the image whose conf file used to assign two of the
folded symbols (`CONFIG_NROS_BOOT_REPORT=y`,
`CONFIG_NROS_ARENA_EXHAUSTION_IS_FATAL=y` in
`packages/testing/nros-tests/fixtures/zephyr-boot-report/arena-exhausted.conf`).
They now come from `[image.mps2_boot_report.knobs.boot] report` and
`.knobs.arena] exhaustion_is_fatal`, and both are `=y` after, as before.
`zephyr_cyclonedds` keeps `CONFIG_HEAP_MEM_POOL_SIZE=4194304` with the kernel
heap default moved after the per-member blocks (section 2).

Logs and files: `/mnt/wd/nt/p581w9-zb-base/` (before) and
`/mnt/wd/nt/p581w9-zb-w9/` (after), `<image>.config` and `<image>.log`;
compared by `/mnt/wd/nt/p581w9-cmp.py`.

Not measured: Zephyr 4.4 (the box's Python is 3.10, and 4.4's
`python.cmake` needs 3.12, as in W8); `nucleo_f767zi` (its HAL is not in the
3.7 workspace's module allowlist). The images were configured, not built or
run: the fold changes Kconfig definitions only, and the values that reach
the compiler are the `.config` values compared above.

## 2. The kernel heap default, independent of the RMW member

`configdefault HEAP_MEM_POOL_SIZE default 8192` moved from under
`if NROS_RMW_ZENOH` to after the three per-member blocks, unconditional
inside `if NROS`. The W8 fixture
(`packages/testing/nros-tests/fixtures/zephyr-module-rmw`, its tracked files
copied to a scratch workspace as in W8) dropped its own
`configdefault HEAP_MEM_POOL_SIZE default 8192 if NROS_RMW_STUB` and was built
in full:

```
nros build demo_bringup:zephyr --workspace <copy> -- -d <dir> -p always
```

Exit 0; `zephyr/.config` holds `CONFIG_HEAP_MEM_POOL_SIZE=8192`,
`CONFIG_NROS_RMW_STUB=y`, `CONFIG_STUB_RMW_TRANSPORT=y`; `zephyr.exe` linked
(2,906,120 bytes). W8's first build of the same fixture failed in NSOS's
`BUILD_ASSERT(CONFIG_HEAP_MEM_POOL_SIZE > 0)` without the fixture's own
default.

## 3. The lists

`just check hand-kept-config-lists` on the W9 tip: 25 hand Kconfig entries
(both files), 55 typed tenant fields, 111 cmake cache entries and options
(51 distinct names), 42 build-script reads; 51 exemptions, 34 pending.

| list | before W9 | folded into rows | exempt | pending |
| --- | --- | --- | --- | --- |
| zephyr/Kconfig hand settings | 61 (66 before the rebase) | 51 (56 before the rebase) | - | 10 |
| zephyr/Kconfig structure | 8 | - | 8 | - |
| integrations/nuttx/Kconfig (named entries outside the generated RMW members) | 7 | - | 7 (`NROS`, `C_API` and `CPP_API` share their entry with zephyr's) | - |
| typed tenant fields | 55 | already rows | - | - |
| cmake names | 51 | - | 36 (16 resource, 20 plumbing) | 15 |
| build-script names outside the registry | 15 | 3 (by the Kconfig fold) | 3 | 9 |

`nros knob list` printed 167 rows, all the folded keys among them;
`nros knob show zenoh.lease_ms` prints the row's prompt, surface
(`[image.<id>.knobs.zenoh] lease_ms`), package `nros_rmw_zenoh`, default
60000 and its help.

**Recount (phase-581 W16, from the registry).** The 56 and 66 above were
counted on W9's first base. The branch was then rebased over the clock rows
(phase-582 W1c), which had already registered five of those settings: the
three SNTP settings as `sntp.server`, `sntp.timeout_ms` and `clock.source`,
and the zenoh wall-clock epoch and its interval as `clock.source` and
`clock.hlc_interval_ms`. On the branch as it landed, the first part's commit
adds 51 knob rows (15 core, 24 zenoh, 10 zephyr, 2 cyclonedds) and removes
the same 51 hand `config` entries from `zephyr/Kconfig`; with the second
part's 10, W9 folded 61 hand settings, and 6 hand `config` entries remain,
all exempt structure (`git show` of the commit and its parent, `config`
lines outside the generated blocks, against the `[[knob]]` rows of `knobs.toml`
and the three package files). The `.config` lists above (`SNTP_EPOCH`,
`WALL_CLOCK_EPOCH`) are from the first base and stand as measured there.

## 4. Second part (2026-11-20)

The ten pending hand settings folded (the four capability axes,
`NROS_PARAMS_STORE`, `NROS_ZENOH_LINK_SERIAL`, the two `NROS_XRCE_AGENT_*`
as knob rows; `NROS_LOCATOR` and `NROS_DOMAIN_ID` as the `[[statement]]`
rows' generated Kconfig section), eight build carriers as rows, fourteen
cmake names exempt. Same method as section 1, same Zephyr 3.7 workspace,
the configure re-run on the second part's tip, compared with the first
part's tip and with the W8 base. The rust talker's `mps2_serial` image (a
generated west application, so it carries the capability overrides, and the
image whose serial link is now implied by its `serial/...` locator) joins
the set.

| image | assignments | value diffs vs first part | value diffs vs W8 base | `# is not set` lines dropped vs first part |
| --- | --- | --- | --- | --- |
| C talker `zephyr_zenoh` (native_sim/native/64) | 606 | 0 | 0 | 5 |
| C talker `zephyr_xrce` | 457 | 0 | 0 | 5 |
| C talker `zephyr_cyclonedds` | 576 | 0 | 0 | 5 |
| C talker `mps2_zenoh` (mps2/an385) | 721 | 0 | 0 | 6 |
| C talker `mps2_boot_report` | 609 | 0 | 0 | 6 |
| rust talker `mps2_serial` | 511 | 0 | (not in the base set) | 5 |
| guest `sched-task-stacks-dtcm-zephyr-mps2` | 644 | 0 | 0 | 0 (same lines, reordered) |

The dropped lines are the newly prompt-less bools that are off
(`NROS_CAPABILITY_LIFECYCLE`, `_PARAM_SERVICES`, `_ROSOUT`, `_SIM_TIME`,
`NROS_PARAMS_STORE`, and `NROS_ZENOH_LINK_SERIAL` on the two TCP mps2
images). `mps2_serial` still has `CONFIG_NROS_ZENOH_LINK_SERIAL=y` and
`CONFIG_NROS_LOCATOR="serial/uart@40005000#baudrate=115200"`;
`zephyr_xrce` still has the agent at `"127.0.0.1"`:2018 with the snippet's
lines gone (both were the defaults). The guest's `.config` holds the same
lines in another order, because the statement symbols moved into their
generated section.

`just check hand-kept-config-lists` on the second part's tip: 15 hand
Kconfig entries (all exempt structure), 55 tenant fields, 111 cmake entries,
42 build-script reads; 65 exemptions, 1 pending
(`NROS_EXECUTOR_BACKING_SECTION`).

## 5. Third part (2026-11-20)

`executor.backing_section` folded (a typed ladder field, no Kconfig symbol)
and the typed tenants generated into `nros-platform-config/src/tenants.rs`.
Same seven images, re-configured on the third part's tip: every `.config` is
byte-identical to the second part's (0 value diffs, 0 lines changed), so
the values against the W8 base are unchanged from section 4.

`just check hand-kept-config-lists` on the third part's tip: 15 hand
Kconfig entries (all exempt structure), 56 tenant fields (0 hand-written),
111 cmake entries, 42 build-script reads; 65 exemptions, 0 pending.
`nros knob list` prints 175 rows.

