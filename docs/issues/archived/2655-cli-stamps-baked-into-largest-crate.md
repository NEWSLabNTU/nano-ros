---
id: 2655
title: "Every commit rebuilds the CLI's 218k-line crate, because its freshness stamps are baked into it"
status: wontfix
type: perf
area: [cli, build]
severity: medium
found: 2026-11-16
resolved: 2026-12-02
resolved_in: "user ruling 2026-12-02, on the measurement below"
related: [phase-489]
---

**Home: [phase-489](../../roadmap/phase-489-ci-build-speedup.md)** (build speed). Measured 2026-11-16 on host 118 (48 cores, load 11–36 from other sessions), `packages/cli` at main `c49aaaaef0`, each build in its own target dir. Raw logs and `--timings` reports: `cli-profile/` in the measuring worktree.

## Measured

`nros-cli-core/build.rs` watches the git index (`rerun-if-changed` on
`--git-path index`) and bakes `NROS_CLI_SOURCE_STAMP`, `NROS_CLI_PLANNING_STAMP`
and `NROS_PLAY_LAUNCH_SHA` into the crate with `cargo:rustc-env`, read through
`env!` at about a dozen sites. So ANY index move (a commit, rebase, `git add`,
branch switch), whether or not it touches a CLI source, re-runs the build
script and recompiles all of `nros-cli-core`:

| build | wall | units |
| --- | --- | --- |
| release, touch the index only | **38.8 s** | 2 (build script + `nros-cli-core`, 37.3 s) |
| release + incremental (issue 2654), touch the index | 5.0 s | 2 |

Who pays it (measured after issue 2654): a DIRECT cargo invocation in
`packages/cli` (`bootstrap.sh`, the `cli-tests` gate, a contributor's `cargo
build`). `just setup-cli` does not: after a commit that touches no CLI source
it asks `source-stamp`, finds the binary fresh, and runs no cargo (0.87 s).
When a pull DOES change a CLI source, `setup-cli` takes 11.4 s with
incremental (36.6 s without). The stamp's changed value re-bakes the `env!`
constants, which is the part this issue would remove.

## Opportunity

Bake the stamps into a crate that holds nothing else (or into a generated file
the binary reads), so the 218k-line crate does not depend on them. An index move
then rebuilds the tiny crate and relinks: estimated about 1–2 s, against 38.8 s
today (5 s with issue 2654).

## Cost and risk

- Medium: about 12 `env!` sites move to the new crate's constants.
- The freshness rules (issues 0561, 1018, 1336, 1360) must keep their reach:
  the stamp still has to re-bake on every index move, so the watch stays, on
  the small crate.
- `check-stale-cli-attribution` and `check-cli-source-dirs` must still hold.

## Ruling (2026-11-16, user): HELD

Not approved for now. Issue 2654 goes first, and its measured every-commit
rebuild time decides whether this comes back.

## Measured again (2026-12-02, after issue 2654), for the ruling

The 2026-11-16 ruling waits on "2654's measured every-commit rebuild time".
2654 is resolved: the CLI's release profile is incremental. Re-measured on host
175 (20 cores, load 22–28 from other sessions, so expect noise), `packages/cli`
at main `b489f2b76b`, in a warm release target. Each trial staged a docs-only
edit, which moves the git index and touches no CLI source, and then built:

| build | trials | wall |
| --- | --- | --- |
| `cargo build --release`, after an index move | 4 | **7.8, 9.0, 10.1, 9.7 s** |
| `cargo build --release`, nothing changed | 1 | 0.5 s |
| `just setup-cli`, after an index move | 4 | 9.5, 5.9, 4.9, 8.3 s |
| `just setup-cli`, nothing changed | 3 | 8.0, 11.0, 8.1 s |

- **The direct build still pays.** An index move recompiles **5 units**, not
  the 2 counted on 2026-11-16: `nros-cli-core` and the four crates that link
  it (`cargo-nano-ros`, `colcon-nano-ros`, `nros-build`, `nros-cli`). That is
  about 9 s a commit here, under load, against 5.0 s on host 118. This is the
  cost the move in "Opportunity" would remove, for `bootstrap.sh`, the
  `cli-tests` gate and a contributor's own `cargo build`.
- **`just setup-cli` does not compile after an index move.** It found the
  binary fresh and ran no cargo, as on 2026-11-16. Its wall time here is its
  own freshness check under this load (as long with nothing changed), so it
  says nothing about this issue.

## Ruling (2026-12-02, user): closed

Closed on the measurement above. After issue 2654, a commit costs a direct
`cargo build` in `packages/cli` about 8–10 s (5 units, under load), and
`just setup-cli`, the CLI's usual road, compiles nothing for it. The move
proposed in "Opportunity" is not taken.
