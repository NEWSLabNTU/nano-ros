---
rfc: 0146
title: "`nros test`: run a project's test images on their targets, graded by their console"
status: Stable
area: cli
since: 2026-11
last-reviewed: 2026-11
implements-tracked-by: [phase-578]
supersedes: []
superseded-by: null
---

# RFC-0146 — `nros test`: run a project's test images on their targets, graded by their console

**Status:** Stable. Ruled by the user 2026-11-29 (Q1, Q2, Q3 and Q5 as
recommended; the manager called Q4 as proposed). Written as decided, before
any code. Work: phase-578 W6.

## Summary

An image becomes a test by stating what its console must show, in an
`[image.<id>.test]` table. `nros test` builds every test image that runs on
this machine (the host, a qemu-user or QEMU system emulator), runs it, grades
it by its console with the same rules `nros run --expect` uses, and checks its
exit code where the target reports one. It prints one line per test and a
summary, and exits non-zero if any test failed. A board that needs real
hardware is tested only when it is named (`--board`) or `--all` is given, and
a named board that is not attached is a failure, named, never a skip.

## Background

The grading already exists. `nros run`, `nros flash --monitor` and `nros
monitor` all grade a console through one module (`target_session`) and one
set of flags (`GradeArgs`): `--expect`, `--expect-regex`, `--forbid`,
`--forbid-regex`, `--settle`, plus `--timeout`. The book's probe tests a
chapter with them (`probe-expect`). What is missing is the part a peer
toolchain's `test` verb gives: the expectation written down beside the image,
so nobody retypes it, and one command that runs every test image and says
which failed.

Two existing rules bind the design:

- **Scope decides what runs, never presence** (issue 1758). A test that
  cannot run because a board is absent fails; it is never skipped.
- **The runner protocol grades stdout.** A runner's stdout is the console,
  whatever the target (stdio, semihosting, a UART through the bench port).

## Design

### D1 — A test image is an image with `[image.<id>.test]`

```toml
[image.linux]
board = "linux"

[image.linux.test]
expect = ["Publishing: 'Hello World: 1'"]
timeout = 30
```

The table belongs to one image, which stays an ordinary image: `nros build`,
`nros run` and `nros flash` treat it as before, and every road that builds it
builds the test. There is no second image to keep in step and no naming
convention.

`[image_defaults.test]` is refused, naming `[image.<id>.test]`. An expectation
is about one program's output, and a shared one would assert it of images
that never print it.

### D2 — The verdict: the console, then the exit code

The table's keys are `nros run`'s grading flags, with the same meaning:

| Key | Meaning |
| --- | --- |
| `expect` | Lines of text. Each must appear on some console line, in any order. |
| `expect_regex` | As `expect`, with regular expressions. Mixed with `expect`, every one must match. |
| `forbid` | Text that fails the test the moment a line contains it, before or after the expectation is met. |
| `forbid_regex` | As `forbid`, with regular expressions. |
| `settle` | Once the expectation is met, keep watching this many seconds: a `forbid` line or a failing exit inside the window still fails. |
| `timeout` | Seconds to the expectation, or to the target's end for a test that states only `exit`. Past it, the test fails. Default 60. |
| `exit` | The exit code the target must end with, where it reports one. |

A test passes when its expectation is met (and, with `settle`, nothing
fails inside the window). A target that ends before the expectation is met
fails the test. An `exit` code is checked whenever the target reports one: a
host process and a qemu-user process always do. A QEMU system image can,
through semihosting (`qemu:mps2-an385`'s console is semihosting); W6.b
measures whether the runner carries that code through, and until it does
such a target reports none. A test that
states `exit` and no expectation passes when the target ends with that code.
That is the shape of a program that runs to completion. A table that states
neither an expectation nor `exit` is refused, since it could never fail.
A table with no `timeout` waits 60 seconds: a test must end, and a target
that never prints its line, or never exits, fails rather than hangs.

The keys are parsed once, into the same `GradeArgs` the flags fill, so a
key and its flag cannot come to mean different things.

### D3 — What `nros test` runs

```text
nros test [<image>…] [--board <name>] [--all] [--json]
```

- **By default:** every test image in the project whose board runs on this
  machine, i.e. a board whose `[board.run]` states `host = true` or an
  emulator (`qemu`, `qemu-user`, an Arm FVP, Renode).
- **`--board <name>`:** the test images built for that board, including real
  silicon, which is flashed and watched through the bench port, as `nros
  flash --monitor` does.
- **`--all`:** every test image, real silicon included.
- **`<image>…`:** only those, on their own boards.

A selected board that needs hardware and is not attached FAILS, naming the
board and how to attach it (`nros bench scan`). It is never skipped, and the
default never selects one, so a plain `nros test` never fails for a board
nobody asked for.

Each test is the image built (`nros build <image>`), then its plan executed
with its grade, exactly as `nros run` or `nros flash --monitor` would. A
zenoh router the image needs is started the way `nros run` starts one. Tests
run one after another, since two can need one port, router or emulator
network.

### D4 — Output

One line per test, as it finishes:

```text
PASS  talker_bringup:linux            host            3.1 s
FAIL  talker_bringup:freertos         qemu:mps2-an385 30.0 s  timed out waiting for "Publishing: 'Hello World: 1'"
```

Then a summary: how many passed and failed, and for each failure the
expectation it missed and the last console lines, with the path of its full
`console.log`. `--json` prints the same as one JSON document for CI. The exit
code is 0 when every test passed and non-zero otherwise. A selection that
names no test image is an error saying so, never a pass.

### D5 — The talker templates carry a test

`nros new`'s talker templates gain an `[image.<id>.test]` on their existing
image, expecting the first `Publishing:` line. A fresh project therefore has
a test that `nros test` runs with nothing added, on the host board and on the
FreeRTOS QEMU board alike, which is the phase's acceptance.

### Out of scope

- **Host unit tests.** `cargo test` and `ctest` stay as they are.
- **Multi-image tests**, e.g. a talker and a listener graded together. They
  are parked as a later item.

## Rulings (user, 2026-11-29)

- **Q1** — a test is `[image.<id>.test]` (D1), not a separate `[test.*]`
  table or a naming convention.
- **Q2** — console expectations with `nros run`'s keys, plus the exit code
  where the target reports one (D2).
- **Q3** — local runnable boards by default; hardware only with `--board` or
  `--all`; a named board that is not attached is a named FAIL (D3).
- **Q4** — output as proposed (D4), the manager's call.
- **Q5** — the talker templates gain a test on their existing image (D5).
- Host unit tests and multi-image tests are out of scope, parked.

## Acceptance (phase-578 W6)

A project from `nros new` with the talker template, built for the host board
and for the FreeRTOS QEMU board, passes `nros test` on both with nothing
added. A test whose expectation the image never prints fails, reported with
its console output, and `nros test` exits non-zero.

## Alternatives

- **A separate `[test.<name>] image = "<id>"` table.** It allows several
  tests of one image, at the cost of a second table to keep in step with the
  image. Several gradings of one image are not asked for, and
  `[image.<id>.test]` does not foreclose adding them later.
- **Exit code only.** Most targets here never exit: an embedded image runs
  until it is reset. The console is the one channel every target has.
- **Skipping a board that is not attached.** It reports green over a test
  that never ran, which is what issue 1758 removed from the test suite.

## Changelog

- 2026-11 — created, Stable (ruled 2026-11-29).
- 2026-11 — D2: `timeout` defaults to 60 seconds. The ruled text stated no
  default, and an untimed test of an image that never prints its line, or
  never exits, would never end. Added when the verb was built (phase-578
  W6.b).
