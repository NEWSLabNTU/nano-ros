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

## Check it worked

`nros build` for an image on your board finishes, with the SDK read only
from where your environment variable points. Then unset the variable and
build again: the build stops before compiling and names the variable.
