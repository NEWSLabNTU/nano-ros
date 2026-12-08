---
id: 3153
title: "The nano-ros-sdk seed and the live repo drifted both ways, and the prebuilt QEMU has no user-mode build"
status: resolved
type: bug
severity: high
area: [sdk, ci, release]
related: [issue-1249, issue-2852]
found: 2026-12-07
resolved: 2026-12-08
resolved_in: "GitHub #5669 (0e2bad3b10); nano-ros-sdk 652f9ab05c and 405c7f341d; qemu-11.0.0-nros9"
---
## Seen

`ci/nano-ros-sdk/` is the reviewed copy of the NEWSLabNTU/nano-ros-sdk repo:
the `build-tool` workflow and the per-tool build scripts behind every
prebuilt host tool. Its README calls it a "drop-in skeleton" to delete once
the repo exists, but it was never deleted, and nano-ros's own gates kept
reading it (`check-qemu-configure.sh`, `check-qemu-source-features.py`,
`check-set-e-bare-assignment`). Nothing compared it with the live repo.

Measured on 2026-12-07, seed against nano-ros-sdk `main` (763802708c), ten
files:

| file | state |
| --- | --- |
| `ci/nano-ros-sdk/.github/workflows/build-tool.yml` | live ahead: `only` host selector, macos-15 runner, macOS 14.0 floor step |
| `ci/nano-ros-sdk/scripts/build-arm-none-eabi-gcc.sh` | live ahead (+350 lines: gdb Python stdlib, bundler); seed ahead: the GitHub #1249 `set -e` fix never published |
| `ci/nano-ros-sdk/scripts/build-openocd.sh` | live ahead (shared bundler) |
| `ci/nano-ros-sdk/scripts/build-qemu.sh` | live ahead: reads its configure flags from the index, shared bundler |
| `ci/nano-ros-sdk/scripts/build-xrce-agent.sh` | live ahead: builds a fork commit when upstream is a sha |
| `ci/nano-ros-sdk/scripts/build-cyclonedds.sh` | seed carried a marker comment for a gate that no longer exists |
| `ci/nano-ros-sdk/scripts/lib/bundle.sh`, `.gitignore` | live only |
| `ci/nano-ros-sdk/README.md`, `ci/nano-ros-sdk/scripts/build-riscv-none-elf-gcc.sh` | identical |

Two consequences:

1. **The prebuilt QEMU has no user-mode emulator.** `[tool.qemu.source.extra]`
   (the static `aarch64-linux-user` build the linux-aarch64-musl board runs
   under) says in `nros-sdk-index.toml` that "nano-ros-sdk's build-qemu.sh
   reads this table too". It does not: the live script builds only the system
   emulators. The next qemu release would have shipped without
   `qemu-aarch64`, and every host that takes the prebuilt dist would lose user
   mode.
2. **`check-qemu-configure.sh` certified the wrong file and then failed
   silently.** It diffed the index's flags against the seed's `./configure`
   line. Once the script reads the index instead, the extraction matched
   nothing, `grep` exited 1 under `pipefail`, and the check failed with no
   output at all.

## Decision: the seed is the source of truth

The seed is what nano-ros reviews and what its gates verify, so changes to
nano-ros-sdk land in the seed first, through a gated nano-ros pull request,
and are published to nano-ros-sdk from there. Deleting the seed instead would
leave those gates nothing to read, and making the live repo the source would
mean gating code nano-ros never reviews.

## Fix

- The seed imports the live repo's work once (all ten files).
- `check-sdk-seed-mirrors-live` (in `just check sdk-index`, which CI runs on
  every push to main) asks GitHub for the live tree and compares git blob ids
  both ways. A difference fails unless `.config/sdk-seed-pending.toml` names
  it as the exact (seed, live) blob pair, with a reason: a reviewed change not
  yet published. If either side moves, the file fails again; once it is
  published, the entry matches nothing and fails until deleted. Offline or
  rate-limited is NOT VERIFIED.
- The seed's `build-qemu.sh` builds the user-mode emulator from
  `[tool.qemu.source.extra]` on the hosts that table names.
- `check-qemu-configure.sh` accepts both script shapes, requires a script that
  reads the index to read `.extra` too when the index has one, and says why
  when it fails.

## Resolution

- GitHub #5669 (0e2bad3b10) made the seed the source of truth, imported the
  live repo once, and added `sdk-seed-mirrors-live` to `sdk-index`, so a
  difference in either direction now fails unless it is a listed, exact
  pending pair.
- With the user's OK, the seed's own changes were published to nano-ros-sdk
  as 652f9ab05c (the user-mode QEMU build, and the arm-none-eabi-gcc `set -e`
  fixes) and 405c7f341d (the pipefail and process-substitution fixes), so the
  pending list is empty.
- The macOS 14.0 floor failure the first dry run hit (a Homebrew
  `libp11-kit`) was fixed separately, with the floor read from the index.
- qemu-11.0.0-nros9 is published (nano-ros-sdk Actions run 48018703192, all
  three hosts green, built at 405c7f341d). Its linux-x86_64 asset (sha256
  checked) contains `bin/qemu-aarch64` beside `qemu-system-arm` and
  `qemu-system-riscv64`.

`nros setup` installs it once the index moves `[tool.qemu]` to 11.0.0-nros9,
which is a separate change.
