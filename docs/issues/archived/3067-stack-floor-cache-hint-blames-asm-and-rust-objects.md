---
id: 3067
title: "The stack walk's compiler-cache hint blames the cache for assembly, Rust and compiler-builtins objects, which never have a `.su`"
status: resolved
type: bug
severity: low
area: [memory, build]
found: 2026-12-01
resolved: 2026-12-02
related: [issue-3058]
---

## What happens

Issue 3058 added a hint to `scripts/nros-stack-floor.py`. When a function with
no frame is defined by an object this build compiled, and no `.su` beside it
carries that object's stem, the walk says a compiler cache restored the object
without its `-fstack-usage` output:

```
nros-stack-floor: 26 function(s) with no frame are in objects this build compiled
with no `.su` beside them (a compiler cache hit drops it)
```

On an NXP s32z270 island build, the objects it listed were:

- `cpu_idle.S.obj`, `exc_exit.S.obj`, `swap_helper.S.obj`: Zephyr assembly;
- `udivsi3.o`: compiler-rt, built inside `compiler_builtins`;
- a `compiler_builtins` rlib codegen unit: Rust.

None of these ever gets a `.su`, cache or not. `-fstack-usage` is a C/C++
compiler flag: assembly has no frame it can report, and Rust frames come from
the save-temps bitcode, not `.su`. So for these objects the hint names a cause
that cannot apply, and it points the reader at the wrong fix.

## Why

`note_cache_dropped_frames` asks two questions only: is the object under a build
root, and is its `.su` absent. It never asks whether the object came from a
compile that could have written a `.su`. The refusal text from
`cache_hint_problem` has the same gap.

## Fix plan (as filed)

Hint only for objects that came from a C or C++ compile.

- **Evidence.** The positive evidence is an output of the build's
  `compile_commands.json` and of cc-rs's per-compile fragments (issue 2658),
  which the walk already reads.
- **Fallback.** Use the object name's source suffix (`<src>.c.obj`, `.cpp.obj`,
  `.cc.o`), never an exclusion list of `.S`/`.rcgu`.
- **Members of an `.rlib` are never C/C++ by this test**, unless their compile is
  in a fragment.
- **Report the rest separately**, as frameless objects outside any C/C++
  compile: assembly and Rust leaves with no frame. That is a different
  remedy: a declared frame or an external, not a cache bypass.

Regression test: a link map with one `.c.obj`, one `.S.obj` and one rlib
member, none with a `.su`. Only the `.c.obj` function is hinted.

## Resolution

`scripts/nros-stack-floor.py` now asks whether a frameless object came from a C or
C++ compile before it blames a compiler cache.

- **Evidence first.** `c_compile_objects` reads every `--compile-commands` file
  and cc-rs fragment (`--cc-fragments`, and the fragment files a staticlib
  build records). It collects the base name of each object a C or C++ entry
  produces. Assembler entries do not count.
- **Suffix fallback.** With no compile command naming it, an object counts as C
  only when its name carries the source suffix (`<src>.c.obj`, `.cpp.o`, ...).
  There is no exclusion list.
- **`.rlib` members** are never C by suffix; only a compile command can claim
  one.
- **The rest go to `FRAMELESS_NON_C`.** The refusal gives them their own line,
  `non_c_frameless_problem`, with the remedy that applies (`--frame NAME=BYTES`
  or `--external`). The run prints a separate count.

On the s32z270 case, the three `.S.obj` objects, `udivsi3.o` and the
`compiler_builtins` codegen unit move to the second line. The cache hint keeps
only C objects.

Regression in `--self-test`: one map holds a `.c.obj`, a `.S.obj`, two rlib
members and a cc-rs-style `<hash>-shim.o`, none with a `.su`.

- With no compile commands, only the `.c.obj` is hinted.
- With a compile command naming `<hash>-shim.o` (and one naming the `.S.obj`
  from an assembler entry), the shim joins the hint and the assembly does not.

Mutation: making `_from_c_compile` answer yes for everything fails 5 of the
new checks.
