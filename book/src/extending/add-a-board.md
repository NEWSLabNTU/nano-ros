# Add a board

<!-- type: how-to · level: 4 -->

**Needs first:** [How a build becomes an image](../background/how-a-build-becomes-an-image.md)

You have a board that nano-ros does not ship, on a platform it already
supports. By the end of this page, `nros board info` resolves your board from
your own tree, and an image built for it runs. If nano-ros has no platform for
your RTOS yet, [add the platform](add-a-platform.md) first.

## Before you start

- nano-ros is [installed](../start/install.md), and you have built and run an
  image on one of its own boards.
- You know which platform the board runs: `zephyr`, `freertos`, `nuttx`,
  `threadx`, `bare-metal` or `posix`.
- You know who owns your build. That decides what you write:

  | Your build | What you write |
  | --- | --- |
  | Zephyr, with `west` | A board package: a descriptor, a `package.xml`, Kconfig and devicetree fragments. No Rust crate. |
  | FreeRTOS, ThreadX or NuttX, driven by `nros build` | A board package and a small board crate on the family crate (`nros-board-freertos`, `nros-board-threadx`, `nros-board-nuttx`). |
  | Bare metal | A board package and a board crate of your own. There is no family crate; `nros-board-mps2-an385` is the reference. |
  | A vendor IDE or CMake tree | No board crate: [build inside your tree](../guide/build/existing-cmake-or-vendor-tree.md). |

## Steps

1. Scaffold the board package outside nano-ros:

   ```sh
   nros board new my-board --platform freertos --out-of-tree ./boards \
       --workspace "$(nros locate nano-ros)"
   ```

   ```text
   wrote ./boards/nros-board-my-board

   next:
     export NROS_EXTRA_BOARD_PATH=./boards   # how this board is reached
     ./boards/nros-board-my-board/cmake/nano-ros-board-my-board.cmake   # the C/C++ road: port, linker script, startup
     ./boards/nros-board-my-board/Cargo.toml + `board_crate` and [board.entry] in nros-board.toml   # the Rust road
     nros check my-board   # resolves the board, its announcement, network, projection and build roads
   ```

   The command writes two files: the descriptor `nros-board.toml`, which says
   what the board lowers to, and a `package.xml` whose
   `<nano_ros_provides kind="board" name="my-board"/>` announces that the
   board exists. nano-ros needs both. For a Zephyr board, add
   `--west-board <board>/<soc>/<variant>`; the command then also writes an
   empty `prj.conf`.

2. Make the board reachable, and check that nano-ros finds it:

   ```sh
   export NROS_EXTRA_BOARD_PATH="$PWD/boards"
   nros board info my-board
   ```

   ```text
   {
     "name": "my-board",
     "board_dir": ".../boards/nros-board-my-board",
     "descriptor": ".../boards/nros-board-my-board/nros-board.toml",
     "cmake_vars": null
   }
   ```

   `NROS_EXTRA_BOARD_PATH` takes several directories, separated by `:`. Each
   has the layout of nano-ros's own board directory: one package directory per
   board. For a Zephyr board, `cmake_vars` holds the variables
   `nano_ros_use_board()` sets, so you can read what CMake will see without
   configuring anything.

3. Fill in the descriptor. The scaffold sets `names`, `platform`, `toolchain`,
   `platform_feature`, `entry_kind` and an empty `supported_netstacks`. Add
   what your board needs:

   - `board_crate`, the crate that holds the board's code, and
     `cargo_config`, the target triple and link flags its images build with.
     On a vendor SDK, see
     [Build a board on a vendor SDK](board-on-a-vendor-sdk.md).
   - `chip`, and `supported_netstacks`: who brings up the network. An empty
     list is a statement, not an omission: an image that names a network
     stack the board does not list is refused.
   - `[board.entry] type`, the board's marker type that `nros::main!`
     names (`"::my_board::MyBoard"`), for any board whose images have a
     Rust entry. `nros build` hands it to the macro, and the generated entry
     depends on the crate it names. A copied Linux host board keeps
     `"::nros_board_linux::LinuxBoard"`.
   - The rest of `[board.entry]`, when `entry_kind = "board-run"`: the
     `main` signature the generated entry calls. Copy the block from the
     in-tree board nearest yours.

   Then say how the board runs. A board states this once, and `nros run`,
   `nros flash` and the generated board pages read it:

   - `[board.run]` holds `emulator = "<kind>:<machine>"` (`qemu`, `fvp`
     or `renode`) or `host = true`. A QEMU board adds
     `[board.run.qemu]`. An Arm FVP board adds `[board.run.fvp] params`
     for the parameters every image on it needs, each as it would follow
     `-C` (`"bp.smsc_91c111.enabled=1"`). Real silicon with no
     emulator twin leaves `[board.run]` out.
   - `[board.flash]` names the flasher `method` (`west`, `probe-rs`,
     `openocd`, `picotool`, …), the `chip` in that flasher's spelling, its
     `runner` (`west --runner`), and `prepare` steps done first.
     Each step is `say`, `wait_for` (an
     event such as `usb:<vid>:<pid>`) or `run`.
   - `[board.console]` gives the console `kind` (`stdio`, `serial`, `rtt` or
     `semihosting`), and for serial its `baud`, plus the `usb` id
     `nros bench scan` matches when the USB bridge is on the board.

   A board nano-ros does not ship has no row in its SDK index, so name the
   index packages `nros setup my-board` installs for it:

   ```toml
   [board.provisioning]
   tools = ["freertos-kernel", "lwip"]
   ```

   A Zephyr board with no MMU leaves `[knobs.memory] heap_bytes` out; see
   [Size the heap on Zephyr](../guide/build/configure-an-image.md#size-the-heap-on-zephyr).

   Rerun `nros board info my-board` after each edit. An unknown key fails,
   naming the key, the file and the allowed keys.

4. Write the board crate (every platform but Zephyr). A board is a marker type
   that implements four traits from `nros_platform`:

   | Trait | What your board does in it |
   | --- | --- |
   | `BoardInit` | `init_hardware()`: clocks, pin mux and peripherals, once, before the executor opens. |
   | `BoardPrint` | `println(args)`: write one line wherever the board's console is. |
   | `BoardExit` | `exit_success()` and `exit_failure()`: halt, reset or end the emulator. |
   | `BoardEntry` | `run(setup)`: bring the link up, open the executor, call `setup`, spin. On FreeRTOS, ThreadX and NuttX, delegate to the family crate's `run_entry`. |

   `BoardEntry::run_with_deploy` takes the image's network settings from its
   `system.toml`; implement it as well, so the board dials the locator the
   image names. The members and their contracts are in the
   [`nros_platform` rustdoc](../api/rust/nros_platform/index.html).

   On FreeRTOS, the family crate brings up lwIP and calls two C hooks for the
   network interface, `nros_board_register_netif` and
   `nros_board_poll_netif`. Its defaults are weak and report no Ethernet. Give
   strong definitions that attach your MAC driver to lwIP, or leave them out
   and reach the router over a serial locator.

   On FreeRTOS, the board's CMake module
   (`cmake/nano-ros-board-my-board.cmake`) usually builds the kernel with
   `nros_freertos_build_kernel(PORT <port>)`. That call uses the kernel's own
   CMake and needs FreeRTOS-Kernel V11 or later: the `freertos_config`
   target and the `A_CUSTOM_PORT` hook. A vendor SDK that ships an older
   kernel (V10.5.x asks for `FREERTOS_CONFIG_FILE_DIRECTORY` instead) is
   refused with a message that says so. On such an SDK, build the kernel and
   its port in the board module yourself, as a library target named
   `freertos_kernel` (and a `freertos_config` INTERFACE target carrying the
   `FreeRTOSConfig.h` directory), and leave `nros_freertos_build_kernel` out.
   The platform links whatever `freertos_kernel` the board declares.

   On FreeRTOS, a C or C++ image's `main()` calls
   `void nros_board_freertos_early_init(void)` before it creates the first
   task and starts the scheduler. The default is empty and weak. Define it
   for driver bring-up a vendor SDK expects at that point, such as TI's
   `Board_init()` and `OS_init()`. The scheduler is not running yet, so the
   hook may create kernel objects but must not block or delay. Put the
   definition in a source file the image already links (for example the
   file with your netif hooks): a definition alone in a static library is
   not pulled in to replace the weak default.

   A board that knows the time of day can be the image's wall clock on
   Linux, FreeRTOS and bare metal: define `nros_board_wall_clock_ns` and
   select it with `[knobs.clock] source = "board"`. See
   [Set the wall clock from the board](../guide/deploy/set-the-wall-clock-from-the-board.md).

5. On Zephyr, consume the board from the application's `CMakeLists.txt`, with
   one call before `find_package(Zephyr)`:

   ```cmake
   nano_ros_use_board(my-board)
   find_package(Zephyr REQUIRED HINTS $ENV{ZEPHYR_BASE})
   project(my_app LANGUAGES CXX)
   ```

   The call sets `BOARD`, the default RMW and the board's devicetree
   overlay, and merges its `prj.conf` and Kconfig fragments first, so yours
   win. It
   comes from nano-ros's Zephyr module, which `nros build` passes for you; a
   `west build` you run yourself names it with
   `ZEPHYR_EXTRA_MODULES="$(nros locate nano-ros)"`.

6. Provision the board, then build and run an image on it:

   ```sh
   nros setup my-board
   nros new sensor_ws --board my-board --template talker
   cd sensor_ws
   nros run sensor_node
   ```

   On hardware, use `nros flash --monitor` instead of `nros run`. Check the
   talker against a stock ROS 2 peer, as in
   [Talk to ROS 2](../tutorial/talk-to-ros2.md).

## Example

An STM32F429 with Ethernet, on bare metal, kept in its own repository. No
nano-ros lane boots this chip, so verifying it is yours.

```tree
my-stm32f4-board/
  Cargo.toml        # depends on nros and the bare-metal platform
  nros-board.toml   # the descriptor
  package.xml       # announces kind="board" name="my-stm32f4"
  build.rs          # emits the memory map
  memory.x          # FLASH and RAM origin and length for the chip
  src/lib.rs        # the board marker type, its trait impls and its entry
```

The descriptor. nano-ros supplies both the MAC driver and the IP stack here
(`smoltcp`), so nothing outside the crate brings up the network:

```toml
[[board]]
names               = ["my-stm32f4"]
platform            = "bare-metal"
toolchain           = "stable"
platform_feature    = "platform-bare-metal"
link_kind           = "none"
entry_kind          = "board-run"
supported_netstacks = ["smoltcp"]
chip                = "stm32f429"
board_crate         = "my-stm32f4-board"
cargo_config = '''
[build]
target = "thumbv7em-none-eabihf"

[target.thumbv7em-none-eabihf]
rustflags = ["-C", "link-arg=-Tlink.x"]
'''

[board.entry]
type       = "::my_stm32f4_board::MyStm32f4Board"
crate_name = "my_stm32f4_board"
signature  = "#[my_stm32f4_board::entry]\nfn main() -> !"

[board.flash]
method  = "probe-rs"
chip    = "STM32F429ZITx"
prepare = [
    { say = "Set BOOT0 to 1, then press RESET", wait_for = "usb:0483:df11" },
]

[board.console]
kind = "serial"
usb  = "0483:374b"
baud = 115200
```

The board's `Config` composes the shared network fields rather than declaring
them again. `BaseConfig` carries the MAC, IP, netmask, gateway, locator and
domain, and applies the image's settings, so your board stays in step with the
others when those fields change:

```rust
pub struct Config {
    pub base: nros_board_common::BaseConfig,
    pub phy_addr: u8,
}
```

The cost of this board is the network driver: no RTOS brings up the NIC, so
the MAC driver is part of your board. Budget for it first.

## Get your board into this book

A board kept out of tree runs from its descriptor and needs nothing more. It
has no support status, since nano-ros holds no evidence for it.

For a status, contribute the board package and the commands that build,
flash and run it, by an issue or a pull request on GitHub. The maintainers
then add the board's row to the board-support registry, and
[Supported boards](../reference/supported-boards.md) derives its status
word from that row. A board gets a page in this book only with an emulator
twin or a probe track that replays its chapter;
[Board support levels](../reference/board-support-levels.md) explains each
word.

## Declaring knobs in your own package

A board's own settings go in `nros-knobs.toml` beside `nros-board.toml`,
owner word `my_stm32f4`: [the format](package-knobs.md).

## If it doesn't work

- **`has no sibling package.xml announcing a board`.** The descriptor has no
  announcement beside it. Write the `package.xml` the error prints, naming the
  descriptor's `names`, canonical first. `nros board new` writes it for you.
- **`no board named my-board`.** `NROS_EXTRA_BOARD_PATH` is unset in this
  shell, or names the package directory itself instead of the directory that
  holds it.
- **``board `my-board` builds no image``, from `nros check`.** The package
  has neither a CMake board module nor a board crate yet; `nros board new`
  listed both under `next:`.
- **The Zephyr build ignores the board.** `nano_ros_use_board()` ran after
  `find_package(Zephyr)`. Zephyr reads `BOARD` and the fragments during that
  call, so move it above.
- **`could not auto-detect nano-ros workspace root`.** `nros board new` ran
  outside a nano-ros source tree without `--workspace`. Pass
  `--workspace "$(nros locate nano-ros)"`.

## See also

- [Add a platform](add-a-platform.md), for an RTOS nano-ros has no platform
  for.
- [Add a transport](add-a-transport.md), for a link that is not Ethernet,
  serial or WiFi.
- [Supported boards](../reference/supported-boards.md) and the generated board
  pages.
- The in-tree boards, as working code to copy:
  [`nros-board-mps2-an385-freertos`](https://github.com/NEWSLabNTU/nano-ros/tree/main/packages/boards/nros-board-mps2-an385-freertos)
  (FreeRTOS with its own Ethernet driver) and
  [`nros-board-mps2-an385`](https://github.com/NEWSLabNTU/nano-ros/tree/main/packages/boards/nros-board-mps2-an385)
  (bare metal).

## Design background

- [RFC-0064: board support organization](https://github.com/NEWSLabNTU/nano-ros/blob/main/docs/design/0064-board-support-organization.md): board packages, family crates and why an unverified board stays out of tree
- [RFC-0114: board support registry primitives](https://github.com/NEWSLabNTU/nano-ros/blob/main/docs/design/0114-board-support-registry-primitives.md): the evidence a registry row records and the derived status word
- [RFC-0115: emulator-first board policy](https://github.com/NEWSLabNTU/nano-ros/blob/main/docs/design/0115-emulator-first-board-policy.md): which boards the user book admits (D4)
- [RFC-0118: target execution model](https://github.com/NEWSLabNTU/nano-ros/blob/main/docs/design/0118-target-execution-model.md): `[board.run]`, `[board.flash]` and `[board.console]` (D4)
