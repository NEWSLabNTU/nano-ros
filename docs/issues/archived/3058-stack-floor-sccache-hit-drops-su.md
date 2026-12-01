---
id: 3058
title: "A Zephyr C file compiled through sccache has no stack frame for the walk: a cache hit restores the object and not its `-fstack-usage` file"
status: resolved
type: bug
severity: high
area: [memory, zephyr, build, ci]
found: 2026-11-30
resolved: 2026-12-01
resolved_in: "fix/3058-stack-walk-no-compiler-cache"
related: [issue-2400, issue-2897]
---

The C twin of the Rust half of [issue 2400](../2400-stack-floor-from-measured-frames.md)'s
cache defect: `nros_stack_floor_zephyr_cargo_env` already empties
`RUSTC_WRAPPER`, because "a sccache hit restores the rlib and not the save-temps
bitcode". The C files of a Zephyr image still go through sccache, and a hit drops
their frames the same way.

## What happens

Release re-cut 6's tier 2 nightly (run 46395500432, commit c9cf98690d) failed
`every_role_of_an_aarch64_zephyr_image_gets_a_floor`. All three roles of the
SMP SNTP image (`OPEN`, `TASK_HIGH`, `SNTP_RESYNC`) were refused for the same
reason:

```
functions reached with no frame in any input (a missing frame would count as 0):
__add_map.constprop.0, context_sendto.constprop.0, dns_resolve_init_locked,
k_mem_map_phys_bare, net_arp_prepare, net_config_init_app, net_conn_change_remote,
net_conn_register, net_context_bind, net_icmpv4_init, net_icmpv4_input, ...
```

The test asserts the right thing (no role refused). The image did not start
reaching new code: Zephyr's networking, DNS and memory-mapping files lost their
frames.

## Why

The walk reads a C function's frame from the `.su` file that `-fstack-usage`
writes beside each object (`nros_stack_floor_zephyr_check` in
`cmake/NanoRosStackFloor.cmake` adds the flag to every Zephyr library). Zephyr
fixture images compile their C through sccache:
`scripts/build/zephyr-fixture-leaves.sh` passes
`-DCMAKE_C_COMPILER_LAUNCHER=…/sccache-no-jobserver` whenever sccache is
installed.

sccache restores only the object on a hit. Measured with sccache 0.17.0,
compiling one file with `gcc -O2 -fstack-usage -c t.c` through sccache in two
fresh directories:

| compile | writes |
|---|---|
| first (cache miss) | `t.o`, `t.su` |
| second (cache hit) | `t.o` only |

So every file a build gets from the cache has no frame, and WHICH files those
are depends on what the cache holds. No commit causes it. A change that makes
some files recompile lands them as hits wherever the cache already has them.

## The proof that it is build state, not code

At c9cf98690d, on the same host (newslab-118) in the same run, the tier 2
(1-wise) job PASSED this test (11:06) and the tier 2 nightly job FAILED it
(12:59). Two jobs at one commit can only disagree on what they built. The
nightly cells ran in two runs since the previous green: 46040603441 at
419949e6a5 (PASS) and this one (FAIL). The 1-wise job passed in every run.

The Zephyr build output is neither printed nor uploaded, so which files hit the
cache in the nightly job cannot be read back from the run. The local
measurement above is the evidence for the mechanism.

## Fix plan

1. **The class, at the walk's own wiring.** Where the walk applies to an image,
   no C or C++ compile may go through a cache that drops `-fstack-usage` or
   `-fcallgraph-info` output. Clear `C_COMPILER_LAUNCHER` and
   `CXX_COMPILER_LAUNCHER` on every target at the end of configure, where the
   walk already defers its script. Keep Zephyr's own ccache path off for those
   images. One place, not the fixture script alone, so a user's west build
   with its own launcher is covered too.
2. **The siblings.**
   - `ProvideCycloneDDS.cmake` sets an sccache launcher for Cyclone's C, which
     the walk reads on a Cyclone image.
   - The FreeRTOS cmake road's `nros_stack_floor_cargo_env`: check that it
     empties `RUSTC_WRAPPER` as the Zephyr one does, since cc-rs adopts sccache
     from `RUSTC_WRAPPER` for a build script's C.
3. **Name the cause.** When a refused frameless function's object has no `.su`
   beside it in the build directory, the walk says the file was compiled
   through a cache that does not restore `-fstack-usage` output, instead of the
   generic "no frame in any input".
4. **A regression test.** One file through the launcher, compiled twice so the
   second is a hit, and the walk still finds its frame. Putting the launcher
   back turns it red.

## Interim for re-cut 7

Ruled (243's user, 2026-12-01): no interim; the fix lands before re-cut 7.
The options that were on the table:
- build the Zephyr fixture images with sccache disabled;
- or one cold-cache rebuild of the failing image.

A plain re-run may pass or fail, depending on what is cached.

## Not this issue

Tier 1 reports the same test as FAIL on every run. That is the out-of-lane skip
(`nros_tests::fixtures::lane`), which a bare nextest run prints as a failure.

## Resolution

The four steps of the plan, as built:

1. **No compiler cache where the walk applies.**
   `_nros_stack_floor_uncached_compiles()` in `cmake/NanoRosStackFloor.cmake`
   clears `C_COMPILER_LAUNCHER`, `CXX_COMPILER_LAUNCHER` and
   `RULE_LAUNCH_COMPILE` on every target and directory of the configure, and
   the GLOBAL `RULE_LAUNCH_COMPILE`. It runs once the configure has run, from
   both deferred hooks the walk already had: the cmake road's
   `_nros_stack_floor_apply_closures` and the Zephyr road's
   `_nros_stack_floor_zephyr_write`. So it applies exactly to images the walk
   checks, and the configure says which launcher it bypassed.
2. **The siblings.**
   - CycloneDDS's own launcher (a variable `ProvideCycloneDDS.cmake` sets in its
     directory) is cleared by the same pass, since its targets are in the
     image's configure.
   - The FreeRTOS cmake road's cargo env (`nros_stack_floor_cargo_env` and
     `nros_stack_floor_cargo_env_list`) now empties `RUSTC_WRAPPER`, as the
     Zephyr lanes and `nros stack-floor` already did.
3. **The walk names the cause.** `note_cache_dropped_frames` maps each frameless
   function to the object the link map placed it from. When that object was
   compiled under the build dir and no `.su` there carries its stem, the
   refusal adds a line saying a compiler cache restored the object without its
   `-fstack-usage` frames, naming the objects and the launcher settings.
4. **The regression test.** `just check stack-floor-compiler-cache`
   (`tests/stack-floor-compiler-cache-tests.sh`) builds one three-library
   project against a private sccache: one library per way a launcher reaches a
   compile (the `-D` variable, a subdirectory's variable, RULE_LAUNCH_COMPILE).
   - A walk-off control that hits the cache loses every `.su`. This is the
     negative control.
   - The walked build keeps all three and takes no hit.
   - Removing the clear from the cmake hook turns it red (0 of 3 `.su`, 4 hits),
     and so does dropping `RUSTC_WRAPPER=` from the FreeRTOS env.
   - The walker's own selftest covers step 3, and fails when the `.su` stem
     check is removed.
