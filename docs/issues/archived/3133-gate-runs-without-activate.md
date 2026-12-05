---
id: 3133
title: "A `just` recipe from a shell that never sourced activate.sh runs with no sccache, even when the store holds the pinned copy"
status: resolved
resolved: 2026-12-06
type: bug
area: [ci, sdk, build]
severity: medium
found: 2026-12-06
related: [3123, 1563, 1646, 2284]
---

## What happens

The justfile chooses the compiler cache with

```
export NROS_SCCACHE_REAL := `command -v sccache 2>/dev/null || true`
```

and `RUSTC_WRAPPER` is empty when that is empty. Only `activate.sh` puts the
store's pinned sccache (`<store>/sdk/sccache/<pin>/bin`) on `PATH`. So a gate
started from a shell that never sourced it compiles every crate uncached,
and nothing in the gate log says so. The store-pins preflight (issue 3123)
stays quiet, because the pin IS in the store; it is just not on `PATH`.

RFC-0103 D6 says recipes must not need `activate.sh`: the justfile already
puts this checkout's own CLI first on `PATH` for exactly that reason
(justfile, the `export PATH` line). sccache was the one store tool the
recipes still reached only through activation.

## Measured

Host 142 (aarch64, 80 CPUs), main `018640c887`, 2026-12-06. A full
`just ci gate` from an unactivated shell: `NROS_SCCACHE_REAL` empty, no
sccache line anywhere in the log, rc=1 after 4353 s, with
`built-feature-sets-clippy` timing out at 2400 s. The same session's
`just check workspace-all` alone took 671 s. Both numbers describe a host
running without its compile cache, not the provisioned host the gate is
meant to measure. In a fresh `env -i` shell, `source ./activate.sh` puts
`~/.nros/sdk/sccache/0.17.0-nros2/bin/sccache` first, so activation itself
works.

## The C/C++ side has the same question

`scripts/build/zephyr-fixture-leaves.sh` passed the `sccache-no-jobserver`
launcher when `command -v sccache` found anything, and `ProvideCycloneDDS.cmake`
asks `find_program(NROS_SCCACHE sccache)`. Those also answer from `PATH`, so
they can disagree with `RUSTC_WRAPPER`. One host had a stranded store copy
(`sccache/0.8.2-nros1`) on `PATH` whose server hung every compile. A distro
sccache never did.

## Resolution

One resolver, `nros_sdk_tool_bin_or_path` in `scripts/lib/sdk-pin.sh`:

1. the pinned store copy (`nros_sdk_pinned_bin`, built from the pin and the
   store root, never by listing the store);
2. else the first `sccache` on `PATH`, skipping any that resolves under
   `<store>/sdk/sccache/` (a store copy off the pin, which `activate.sh`
   already leaves off `PATH`), naming the skip and `nros setup --tool sccache`
   on stderr. A host install is kept: the ci-base image bakes one;
3. else nothing.

- The justfile's `NROS_SCCACHE_REAL` is that answer, so `RUSTC_WRAPPER` no
  longer depends on activation.
- The pinned copy's directory goes on the recipes' `PATH` right after the
  checkout's CLI, so tools that run `sccache` by name (cmake's
  `find_program`, `scripts/bin/sccache-no-jobserver`) reach the same binary.
- `zephyr-fixture-leaves.sh` asks `NROS_SCCACHE_REAL` (or the helper outside
  just) instead of `command -v`.
- `just check sccache-resolve` is the negative control: six fake
  store/index/PATH shapes, then the justfile's own variable with no sccache on
  `PATH`. Reverting the justfile line to `command -v sccache` turns it red.

The C/C++ launcher script itself (`cmake-sccache-launcher.sh`) and
`sccache-no-jobserver` move onto the same helper in a separate change.
