---
id: 3148
title: "The codegen accepted range is parsed out of Rust source by about eleven readers, which disagree on edge cases, and the CMake check skips silently"
status: resolved
resolved: 2026-12-09
resolved_in: "#5665: the accepted range is one data file, codegen_version.range, read through one rule by every reader, with a shared case table and a reader gate"
type: bug
severity: medium
area: [codegen, cmake, cli, build]
related: [rfc-0090, issue-2530]
found: 2026-12-07
---

## What happens

RFC-0090 makes the codegen version the compatibility token. The range a
runtime accepts is declared once, as two Rust consts in
`packages/core/nros-core/src/codegen_version.rs`, and every consumer outside
Rust parses that Rust source as text. Found while matching the PlatformIO
hook to the CMake contract (issue 2530). On main `f452b40a89` there are
about eleven such parsers, each with its own regex or `sed`:

- CMake: `nros_codegen_accepted_range` (`^pub const`), read by
  `_nros_bootstrap_codegen_assert_accepted`;
- Rust: `abi_guard::const_u32_in` (trims leading whitespace; also reused by
  a test in `sdk_store.rs`);
- Python: `check-config-fallback-macros` (unanchored),
  `check-config-header-producers` (anchored, `re.M`),
  `check-codegen-version-surface`, `check-tracked-generated-codegen-version`,
  `check-release-manifest`, and the PlatformIO hook (issue 2530);
- shell: `release-nros.yml` and `release-nightly.yml` (`sed`, the latter
  through `git show <sha>:`), and `tests/cmake-codegen-tool-cache-tests.sh`.

They disagree:

1. **CMake is silent where it skips.** When the range cannot be read, or the
   CLI cannot answer `--codegen-version`, `_nros_bootstrap_codegen_assert_accepted`
   returns with no output. Its own comment calls that "note-and-continue",
   and it never notes (GL-0052).
2. **Rust and CMake answer differently for the same file.** Rust errors when
   the file exists but holds no declaration, where CMake continues; Rust
   trims leading whitespace, where CMake anchors at column 0. One contract,
   several spellings (GL-0050).

## Design

Three languages cannot share one function, so the contract becomes trivially
parseable instead: **the range moves to a data file every side reads with no
regex.**

- A new file, `codegen_version.range` beside `codegen_version.rs` in
  nros-core (to be created), holds exactly one
  line, `<min> <max>` (for example `18 21`).
- Rust keeps its consts: they become `const fn` parses of
  `include_str!("codegen_version.range")`, so nros-core stays buildless (no
  build script in every image's core crate), a malformed file is a compile
  error, and cargo already tracks the file. The existing const assert keeps
  `min <= max`.
- Every other reader splits on whitespace: CMake `file(STRINGS)` plus
  `separate_arguments`, Python `.split()`, shell `read min max`. Each parser
  listed above is replaced; `bindings-cache.sh` hashes the new file; the
  CMake configure dependency and `abi_guard` point at it.
- The file ships automatically: `stage-sdk-root.sh` archives `packages/core`
  whole, and a PlatformIO `lib_deps` clone is the whole repository.

Why not "one side is the reader and the others ask it": the only candidate
is the CLI, and no command answers for a TREE today (`--codegen-version`
reports the CLI's own emitted number). A new one would add an "older CLI
cannot answer" case, it would ask the CLI under judgement to report the range
that judges it, and most readers (five gates, two release workflows, the
bindings cache) run with no CLI at all.

## Contract

- **File absent:** the check is not made; every side says so in a printed
  line naming the file (CMake a `STATUS` line), and continues.
- **File present but malformed** (not exactly two integers, or `min > max`):
  every side refuses. It is this tree's own file, so malformed is a defect in
  the tree, not absence of evidence; Rust already refuses this at compile
  time.
- **CLI cannot answer `--codegen-version`:** not checked, said in a printed
  line, continue (today's behaviour, made loud).
- **CLI outside the range:** refused, naming both sides.

## Acceptance

- One shared case table (a new `codegen_range_cases.tsv` under nros-core's
  tests, to be created)
  (name, file content or absent, emitted version or none, expected outcome:
  accept, refuse, unchecked-range, unchecked-cli, malformed), loaded by a
  Rust test, a `cmake -P` driver and the Python gate. Rows: in range and both
  ends, below, above, absent, empty, one number, three numbers, non-digit,
  `min > max`, CRLF, trailing whitespace, CLI cannot answer.
- No reader of the range parses `codegen_version.rs` as text (a gate).
- The CMake skip prints a line.
- The release workflows read the new file, and a nightly that reads an OLD
  commit through `git show <sha>:` (one with no `.range` file) still answers
  or says "not checked"; nros12's frozen branch is not touched.
- The CLI's freshness closure sees the file: `check-cli-source-dirs` holds,
  and touching `codegen_version.range` re-stales the CLI.
- Measured before the sweep: `include_str!` inside `codegen_version.rs`
  resolves when the file is `include!`d by rosidl-codegen and
  nros-build-helpers.

## Resolution (2026-12-09)

Landed in #5665:

- The range is one data file, `packages/core/nros-core/src/codegen_version.range`,
  which `codegen_version.rs` reads with `include_str!`. Every reader splits it by
  one rule: Rust through `codegen_version.rs`, CMake through
  `cmake/NanoRosCodegenRange.cmake`, Python through `scripts/lib/codegen_range.py`,
  and the PlatformIO hook through its own `parse_range`, which refuses a
  malformed file.
- `packages/core/nros-core/tests/codegen_range_cases.tsv` is the shared case
  table, loaded by a Rust test, `scripts/check/codegen-range-cases.cmake` and
  the Python gate.
- `check-codegen-range-readers` refuses a reader that parses
  `codegen_version.rs` as text.
- The CMake check prints a line when it cannot check, instead of skipping
  silently.
- `release-nightly.yml` reads the `.range` file at the commit it builds, and
  falls back to that commit's `codegen_version.rs` when the commit predates
  the file. nros12's frozen branch is untouched.
