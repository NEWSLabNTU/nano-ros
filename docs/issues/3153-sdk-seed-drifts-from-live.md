---
id: 3153
title: "The nano-ros-sdk seed and the live repo drifted both ways, and the prebuilt QEMU has no user-mode build"
status: open
type: bug
severity: high
area: [sdk, ci, release]
related: [issue-1249, issue-2852]
found: 2026-12-07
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

## Remaining

With the user's OK, the first two seed changes were published to nano-ros-sdk
as 652f9ab05c (the user-mode QEMU build, and the arm-none-eabi-gcc `set -e`
fixes). A `publish=false` qemu run of it (nano-ros-sdk Actions run
47761556476) built and installed `qemu-aarch64` on linux-x86_64; its macOS job
failed the 14.0 floor on a Homebrew `libp11-kit`, which is a separate fix.

Importing the live scripts brought in five sites that nano-ros's gates refuse:
two `| grep -q` assertions under `pipefail` and two unchecked process
substitutions (issues 1077 and 2424's classes). They were fixed in the seed
and, with the user's OK, published as nano-ros-sdk 405c7f341d, so
`.config/sdk-seed-pending.toml` is empty. Close this when a qemu release
ships `qemu-aarch64`.
