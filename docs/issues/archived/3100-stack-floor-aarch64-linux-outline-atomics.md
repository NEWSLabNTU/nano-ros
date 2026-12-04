---
id: 3100
title: "The release's nros-cpp stack walk refuses on aarch64 Linux: the outline-atomics helpers have no frame in any input"
status: resolved
type: bug
severity: medium
area: [memory, build, release]
related: [issue-2400, issue-2897, issue-2514, phase-595]
found: 2026-12-04
---

## What

The first arm64 build of the release asset fails in `Stage the prefix`.
`scripts/build/cargo-out-dir-headers.py --stack-floor` walks the `nros-cpp`
staticlib staged for the PX4 POSIX archives, and the walk refuses:

```
nros-stack-floor: REFUSED
OPEN: root `nros_cpp_init`:
  - functions reached with no frame in any input (a missing frame would count as 0): __aarch64_cas1_acq, __aarch64_cas1_acq_rel, …
nros: the stack walk of 'nros-cpp' failed (see above)
```

The functions it names are the outline-atomics helpers
(`__aarch64_{cas,ldadd,ldclr,ldset,swp}<size>_<order>`): 20 of them on run
47193515394. On `aarch64-unknown-linux-gnu`, Rust emits a call to one of
these for each atomic read-modify-write by default (`+outline-atomics`). Each
helper picks LSE or an LL/SC loop at run time. x86_64 has no such calls, so
the x86_64 row of the same run is green.

The refusal is correct: a missing frame would count as 0. The gap is in the
walk's inputs. `scripts/lib/stack_builtins.py` has an AArch64 decoder
(`parse_member_a64`, issue 2897) for exactly these helpers. It reaches them
only through a toolchain-archive row in `config/stack-builtins.toml`, keyed
by an archive the link map names, which today is Zephyr's aarch64 libgcc. A
LIBRARY walk on an aarch64 Linux host has no such row and no link map.

## Measured

- `release-nros.yml`, dispatch rehearsal 47193515394 on `ubuntu-22.04-arm`
  (#5411), job `build + verify nros-linux-arm64`, step `Stage the prefix`.
- `build + verify nros-linux-x86_64` in the same run: success.

Not measured yet:
- whether the helpers are members of the staticlib (`compiler_builtins`) or
  left undefined for libgcc at the final link;
- the code key of `ubuntu-22.04-arm`'s libgcc.

Settle both first. They decide which of the fixes below applies.

## Impact

No arm64 release asset can be built: neither the nightly's (phase-595, user
ruling 2026-12-04) nor a stable one on the self-hosted arm64 row. #5411 stays
a draft until this is fixed. The x86_64 asset is unaffected.

## Fix

Read the helpers' frames the way issue 2514 settled for the riscv libc. Two
possibilities:

1. **The helpers are `compiler_builtins` members of the staticlib.** Walk
   them as linked runtime members of the archive with `parse_member_a64` (add
   `aarch64` where the member road is chosen by arch). Each one then takes
   its own frame.
2. **They are undefined in the staticlib.** Add a `config/stack-builtins.toml`
   row for the host's aarch64 libgcc. Generate it with the existing recipe;
   the code key is host-independent. Then let a library walk name that
   archive.

Either way, the self-test needs both directions:
- the helpers resolve to their measured frame (0 for the LSE/LL-SC bodies,
  as the 2897 test already holds for `__aarch64_ldadd8_acq_rel`);
- an unknown helper still refuses.

Do not build with `+lse` to avoid the calls. That raises the floor to
ARMv8.1, and ARMv8.0 hosts such as Cortex-A72 could no longer run the
asset.

## Resolution

Fixed on main by 0e5bb254ca (issue-3100 fix PR, 2026-12-04): option 1. The
helpers are `compiler_builtins` members, assembled from compiler-rt's `lse.S`
into objects named `<16 hex>-lse_<op><size>_<order>.o`; the walk now reads
them as linked runtime members with `parse_member_a64`, and an unknown helper
still refuses. A rehearsal with the fix built the arm64 asset green (run
47203927154), and the arm64 nightly PR (#5430, replacing #5411) is rehearsed
on top of it.
