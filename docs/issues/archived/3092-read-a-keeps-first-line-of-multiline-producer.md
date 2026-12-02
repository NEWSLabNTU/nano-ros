---
id: 3092
title: "`read -ra nx <<<\"$(nros_cargo_nextest_args)\"` keeps only the first line, so `just ci quick` runs nextest with a bare `--cargo-profile`"
status: resolved
type: bug
severity: medium
area: [ci, testing]
related: [issue-1249, issue-2424]
found: 2026-12-02
resolved: 2026-12-02
resolved_in: "fix/ci-read-multiline"
---

## What happens

`just ci quick origin/main` on a diff that touches a root-workspace package
reaches its root nextest step and stops:

```text
--- ci quick: nextest -E 'rdeps(=nros-zephyr-build)' (.) ---
error: a value is required for '--cargo-profile <NAME>' but none was supplied
```

The recipe then reports `ci quick: RED`. Every other step can be green. Seen on
PR #5290 at a0ce3610fa: check fast 695 passed, clippy clean, and the CLI
workspace's `all()` passed 4321. The root step, run by hand with the flags read
whole, passed 2137.

## Why

`just/ci.just` `_quick-inner` read the root workspace's nextest flags with

```bash
read -ra nx <<<"$(nros_cargo_nextest_args)"
```

`nros_cargo_nextest_args` (`scripts/build/cargo.sh`) prints ONE FLAG PER LINE:
`--cargo-profile`, `nros-relwithdebinfo`, `--locked`, and
`--test-threads=N` under a CPU share. `read` stops at the first newline, so
`nx` held `--cargo-profile` alone. The here-string makes it read like "split
this output into words", which it is not. It came in with the fix of the `*` glob
in the same loop (dcf741f255). The shape is a sibling of issues 1249 (a bare
assignment under `set -e`) and 2424 (`< <(producer)` drops the status). Neither
of those gates can see it.

## Resolution

- `just/ci.just`: the flags are captured with their status, and then split on
  lines with `mapfile -t nx <<<"$nx_out"`. A failing producer now fails the
  step, where `read` would have swallowed it.
- The sweep, every `read -a` / `read -ra` / `read -r -a` in tracked shell
  (`just/`, `justfile`, `scripts/`, `.githooks/`, `.github/`, `cmake/`,
  `tests/`). 26 sites in all:
  - **Multi-line, fixed:** `just/ci.just:242` (this issue).
  - **A command substitution whose producer prints one line, now stated:**
    - `scripts/check-cargo-dir-knob-key.sh:280`. It joined lines with
      `tr '\n' ' '`, and now uses the parameter expansion
      `${inventory//$'\n'/ }`, with no substitution.
    - `scripts/lib/claim-provision.sh:194`. One `tiers:` line, so a
      `read-a-one-line:` comment.
    - `just/check/lanes.just:1709`. `nros dev profile args` prints one line,
      so a `read-a-one-line:` comment.
  - **A variable or a literal, each one line by construction**, so out of
    scope: a manifest field, `$PATH`, `$AMENT_PREFIX_PATH`, a
    `prereq-packages.py` answer for one key (one line), one plan line
    (`leaf-cache.sh`), one `ps` stat line (`subtree-guard.sh`), and `justfile:2440`,
    which already replaces newlines before it reads.
- New gate `check::read-array-substitution`
  (`scripts/check-read-array-substitution.py`, `just/check/conventions.just`,
  on the fast line like its siblings). It refuses a command substitution
  written straight into a `read -a` here-string, unless a `read-a-one-line:`
  comment on or above the line states the producer's one-line contract. It
  self-tests 11 cases. Run against main before this fix, it names exactly the
  four substitution sites above.
