---
id: 3043
title: "`check-px4-thread-stacks` misses a refusal that CMake word-wrapped around a temp path"
status: resolved
type: bug
severity: low
area: [testing, cmake, px4]
related: [2400]
found: 2026-11-30
resolved: 2026-11-30
resolved_in: "fix/px4-stack-check-wrapped-message"
---

## What happened

`scripts/check-px4-thread-stacks.sh` (issue 2400's script) has a negative
control: a config header with no `NROS_EXECUTOR_MAIN_STACK_MIN` must be refused.
It checked the refusal by matching `*"defines no"*` against the CMake output.

CMake re-flows a `message()` paragraph to about 80 columns at word boundaries.
The refusal reads `nros_px4_add_module: <header path> defines no
NROS_EXECUTOR_MAIN_STACK_MIN, ...`, and the header path comes from `mktemp -d`,
so where the line breaks depends on the length of `$TMPDIR`. For some lengths
the break falls inside the phrase:

```
  <checkout>/tmp/z/tmp.KWzwxqGz1j/no-floor.h defines
  no NROS_EXECUTOR_MAIN_STACK_MIN, so the executor's stack floor is unknown.
```

The match missed, and the control printed `FAIL: a header with no
NROS_EXECUTOR_MAIN_STACK_MIN was not refused` although the refusal had fired.

## Reproduction

```
for n in 1 2 3 4 5; do
  d=$PWD/tmp/$(printf 'z%.0s' $(seq $n)); mkdir -p "$d"
  TMPDIR="$d" bash scripts/check-px4-thread-stacks.sh 2>&1 | tail -1
done
```

From a checkout whose path is 33 characters long: TMPDIR lengths 39, 40
and 41 FAILED, 42 and 43 passed (the window moves with the checkout path). It was first seen with a 39-character TMPDIR on another host; `/tmp` passes.

## Why

A substring match against CMake's output is only as stable as the line breaks,
and those move with every variable-length value earlier in the same paragraph.
The same script's `case_` helper had the latent form too: its multi-word
mentions (`without a stack walk`, `UNMEASURED stack floor 5000`) were matched
the same way. A wrapped phrase also makes a NEGATIVE check
(`! grep -q 'phrase'`) pass on a message that does say the phrase.

## Fix

One helper, `nros_cmake_says "$out" "phrase"` in
`scripts/lib/cmake-message.sh`, collapses every whitespace run to one space on
both sides before a fixed-string match. Its users:

- `scripts/check-px4-thread-stacks.sh`: the floor control, which now matches
  the whole `defines no NROS_EXECUTOR_MAIN_STACK_MIN`, and every `case_`
  mention.
- `tests/cmake-promise-unseeded-tests.sh`: `sized as configured` follows the
  fragment path in its paragraph, and `can be smaller` is also used as a
  negative.
- `tests/cmake-zephyr-sdk-dir-tests.sh`: it already flattened by hand for four
  checks, but its negative `! grep -q 'directory above'` read the unflattened
  output. The hand-written flattening is gone.

Verified: the PX4 script passes for TMPDIR lengths 39 to 93 (was FAILED at 39
to 41). With the refusal text mutated (`defines no` → `lacks`), the control
still fails.

Sweep, to re-run (lists multi-word output matches in scripts that run
`cmake -P`; the hits outside these three match rustc, Python or shell text,
which does not wrap):

```
git ls-files '*.py' '*.sh' '*.just' | grep -v third-party \
  | xargs grep -lE 'cmake[^|]*-P |"-P"' \
  | xargs grep -nE '[!=]= \*"[^"$*]* [^"$*]*"\*|grep -[A-Za-z]*q[A-Za-z]* .?[^ ]+ [^ ]+'
```
