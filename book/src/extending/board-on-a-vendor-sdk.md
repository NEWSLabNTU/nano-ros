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

## Build a vendor kernel older than V11

On FreeRTOS, the board's CMake module (`cmake/nano-ros-board-my-board.cmake`)
usually builds the kernel with `nros_freertos_build_kernel(PORT <port>)`.
That call uses the kernel's own CMake and needs FreeRTOS-Kernel V11 or
later, for its `freertos_config` target and its `A_CUSTOM_PORT` hook. A
vendor SDK that ships an older kernel (V10.5.x asks for
`FREERTOS_CONFIG_FILE_DIRECTORY` instead) is refused with a message that
says so.

On such an SDK, build the kernel and its port in the board module yourself,
as a library target named `freertos_kernel`, with a `freertos_config`
INTERFACE target carrying the `FreeRTOSConfig.h` directory, and leave
`nros_freertos_build_kernel` out. The platform links whatever
`freertos_kernel` the board declares.

## Run the vendor's bring-up before the scheduler

On FreeRTOS, a C or C++ image's `main()` calls
`void nros_board_freertos_early_init(void)` before it creates the first
task and starts the scheduler. The default is empty and weak. Define it for
the driver bring-up a vendor SDK expects at that point, such as TI's
`Board_init()` and `OS_init()`. The scheduler is not running yet, so the
hook may create kernel objects but must not block or delay.

Put the definition in a source file the image already links, for example
the file with your network hooks. A definition alone in a static library is
not pulled in to replace the weak default.

## Check it worked

`nros build` for an image on your board finishes, with the SDK read only
from where your environment variable points. Then unset the variable and
build again: the build stops before compiling and names the variable.
