# Build a board on a vendor SDK

<!-- type: how-to · level: 4 -->

**Needs first:** [Add a board](add-a-board.md)

Your board's RTOS, compiler or drivers come from a vendor SDK that each user
installs, such as TI's Processor SDK RTOS, not from nano-ros. By the end of
this page, an image builds against that SDK with no copy of it in your board
package.

## Before you start

- Your board package exists and `nros board info my-board` resolves it, as
  [Add a board](add-a-board.md) leaves it.
- The SDK is installed, and an environment variable names its root (here
  `TI_PSDK_RTOS_ROOT`).

## Name the SDK's variable

Say which environment variable holds the SDK's root, in the board's
`nros-board.toml`:

```toml
[board.sdk]
root_env = "TI_PSDK_RTOS_ROOT"
```

If the vendor's own tools already read a variable for the SDK's root, use
that name, so users set it once.

Every build of an image for the board then checks it first. If the variable
is unset, or names no directory, the build stops before compiling anything
and says which variable to export
([NROS-0020](../reference/diagnostic-codes.md#NROS-0020)). Say in your board
package's README which SDK release it supports.

## Point the board at the SDK

In the descriptor's `cargo_config`, a value can start from `${env:NAME}`, an
environment variable the user sets:

```toml
cargo_config = '''
[env]
FREERTOS_DIR = "${env:TI_PSDK_RTOS_ROOT}/source/kernel/freertos"
'''
```

Write the token inside double quotes. Both the C and C++ road and the Rust
road read it. If the variable is unset when an image builds, the build stops
and names it; `nros board info` still loads the board. A project's
`[board_config.<board>]` block in `system.toml` writes the same thing as
`{env:VAR}`. Each file keeps its own spelling.

Nothing from the SDK is copied into the board package, so the same package
builds wherever each user installed the SDK.

## Give every C compile the SDK's headers

A vendor kernel's headers often need more of the SDK than the kernel's own
include directory: a `portmacro.h` that includes the SDK's OS layer, or a
`FreeRTOSConfig.h` that picks a per-core file by a define. List those once,
in the descriptor:

```toml
[board.c]
include_dirs = ["${env:TI_PSDK_RTOS_ROOT}/pdk/packages", "${board_dir}/config"]
defines      = ["BUILD_MCU2_0"]
```

Every C compile of the image uses them: the CMake targets that read the
kernel's headers, and the C that cargo compiles, such as zenoh-pico. A
project adds its own entries in `[board_config.<board>]` with `include_dirs`
and `defines`, after the board's. A define whose value holds a `;` works for
the C that cargo compiles, and is refused when CMake drives the build,
because a CMake list cannot hold one.

When CMake drives the build (a C or C++ image), the C that cargo compiles
uses the compiler and archiver your board's CMake toolchain file sets, so
an SDK compiler such as TI Arm Clang builds the whole image and the board
does not restate it.

## Check it worked

`nros build` for an image on your board finishes, with the SDK read only
from where your environment variable points. Then unset the variable and
build again: the build stops before compiling and names the variable.
