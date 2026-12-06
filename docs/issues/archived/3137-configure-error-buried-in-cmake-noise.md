---
id: 3137
title: "A toolchain file's FATAL_ERROR is buried under CMake's follow-on errors and the echoed configure line"
status: resolved
type: bug
severity: low
area: [cli, build, ux]
related: [3138]
found: 2026-12-06
resolved: 2026-12-06
---
## Seen

An installed-CLI trial (nightly-2026-12-06, `NROS_HOME` install, no
checkout) of an out-of-tree TI J784S4 R5F FreeRTOS board, with TI Arm
Clang not installed. `nros setup j784s4-r5f-freertos` had passed. Then:

```console
$ nros build
CMake Error at .../share/nano-ros/cmake/toolchain/arm-freertos-tiarmclang-cr5f.cmake:26 (message):
  arm-freertos-tiarmclang-cr5f: TI_ARM_CLANG_ROOT does not name a TI Arm
  Clang install (a directory holding bin/tiarmclang).  It is licence-gated
  and never fetched: install it from TI, then set TI_ARM_CLANG_ROOT in the
  environment or pass -DTI_ARM_CLANG_ROOT=<dir>.
Call Stack (most recent call first):
  /usr/share/cmake-3.22/Modules/CMakeDetermineSystem.cmake:124 (include)
  CMakeLists.txt:24 (project)


CMake Error: CMake was unable to find a build program corresponding to "Unix Makefiles".  CMAKE_MAKE_PROGRAM is not set.  You probably need to select a different build tool.
CMake Error: CMAKE_C_COMPILER not set, after EnableLanguage
CMake Error: CMAKE_CXX_COMPILER not set, after EnableLanguage
-- Configuring incomplete, errors occurred!
Error: configure failed: `NROS_RESOLVED_ENTITY_RECORD_SHA256=f4de... cmake -S build/freertos-zenoh-j784s4-r5f-freertos-zcu_node_bringup-freertos -B .../cmake -DNROS_BRINGUP_DIR=... -DNROS_KNOB_CATALOG=... (about 1.4 kB of -D flags) ...` exited exit status: 1
```

The first message is the right one and says what to do. Everything after it
is noise from the same failure:

- "unable to find a build program corresponding to Unix Makefiles" points
  at a build tool that is not the problem (ninja is provisioned);
- "CMAKE_C_COMPILER not set" and "CMAKE_CXX_COMPILER not set" look like a
  second, separate problem;
- the final `Error:` line, the one a user reads first after the run, holds
  the whole configure command and no reason.

## Why it matters

Guideline 0037 (errors are actionable): the error a user acts on must be
the one they see. Here the toolchain file already wrote a good message;
nros's output hides it in the middle and ends on a command line.

## Where

`packages/cli/nros-cli-core/src/cmd/build.rs`, the configure step
(`configure failed: ... exited ...`, three call sites near line 5790).
Configure output is streamed straight through (`.status()`), so nros never
sees which error came first.

## What closes this

- On a failed configure, nros prints the first `CMake Error ... (message):`
  block (the one a `message(FATAL_ERROR)` writes), and its own last line
  names the failure in words ("configure failed: the toolchain file
  refused (above)"), not the command.
- CMake's follow-on errors and the full configure command are shown only
  under `-v`, or written to a log the last line names.
- A test with a toolchain file that calls `message(FATAL_ERROR ...)`: the
  output holds that message, and neither "CMAKE_C_COMPILER not set" nor the
  `-D` flags appear without `-v`.

## Resolution (2026-12-06)

`nros build`'s configure step runs through `builder::configure_report`,
which reads the configure's output line by line:

- every line up to and including the first `CMake Error` block prints as it
  arrives, so a long configure still shows progress;
- after it, nothing more prints; a failed run writes the whole transcript,
  headed by the configure command, to `<build dir>/nros-configure.log`;
- the failure line says "CMake stopped at the error above" and names that log
  and `-v`, never the command;
- under `-v` the configure passes straight through, as before.

All three configure attempts (first, the fresh reconfigure after a changed
compiler, the online retry) use it. Its tests drive the transcript recorded
above through `sh`: the refusal and its call stack show, while "CMAKE_C_COMPILER
not set" and the `-D` flags do not.
