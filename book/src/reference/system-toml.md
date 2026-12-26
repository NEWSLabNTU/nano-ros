# system.toml keys

<!-- type: reference · level: 3 -->

The keys a bringup's `system.toml` takes for an image, the files beside it,
and a bridge binary's `nros-bridge.toml`. The page is hand-kept; a gate holds
the `[image.<id>]` table's key set to the CLI's own schema, both ways, so a key
the CLI accepts cannot be missing here and a key it refuses cannot be listed.
The Kconfig symbols an image can also set are in
[Configuration surface](configuration-surface.md).

## Where each setting lives

| File | Owns | Per |
| --- | --- | --- |
| `system.toml` | The deployment: `[system]` (RMW, domain, capability `features`, `[safety]`, sched tasks), `[[component]]` (what runs), and one `[image.<id>]` per target with its `.run`, `.flash`, `.console` and `.knobs` tables. One schema for Rust, C and C++ | bringup package |
| `Cargo.toml` | Rust toolchain facts only: the crate, its language dependencies, the RMW feature menu. No board, no target triple | Rust node package |
| `CMakeLists.txt` | C and C++ toolchain facts only: targets and language dependencies. No platform, board or RMW `set()` | C or C++ node package |
| `package.xml` | Package identity and message `<depend>`s | every package |
| `build/<coord>/<image>_entry/nros-cargo.toml` | Generated, never edited: target, runner, rustflags, cross compiler, derived pool sizes as `[env]`, the `nros-*` profiles, the `[patch.crates-io]` rows | image |
| `config.toml` | Hand-written `no_std` apps with their own `main()` only: `[node]`, `[<interface>]`, `[network.<name>]` | application |

A `system.toml` beside a `Cargo.toml` or `CMakeLists.txt` is refused.
Precedence, highest first: a command-line or build flag, `[image.<id>]`,
`[system]`, the board descriptor's `[knobs]`, the built-in default.
`nros config show` prints the resolved values with where each came from.

## `[image.<id>]`

| Key | Meaning |
| --- | --- |
| `board` | nano-ros board id, resolved through the board catalog. Never a framework's own board string |
| `framework` | The entry framework the image boots with (`owned-spin`, `rtic`). Absent: the board's first listed framework. `zephyr` is refused: a Zephyr board decides its entry shape |
| `entry_shape` | An entry shape the image chooses. `"start-stop"`: the image is a staticlib for a host process that owns `main`, and it exports `nros_app_start()` / `nros_app_stop()` instead of a `main`. It needs `framework = "owned-spin"` and a board whose descriptor lists the shape in `entry_shapes` (`linux` does). With no hand-written entry, `nros build` generates one as a staticlib and reports the archive (`lib<id>_entry.a`) as the artifact to link. Absent: the framework's own entry |
| `link` | `"static"` (the default) or `"dynamic"`, on a cross Linux board (`linux-aarch64-musl`). A static image is one self-contained ELF that needs nothing on the device. A dynamic one is linked against the device's C library and loaded by its dynamic loader, which an image that links a vendor's shared libraries needs. The Rust runtime and the C/C++ link switch together. After the link, the build reads the ELF: a static image that names a program interpreter or needs a library is refused, naming `link = "dynamic"`. A dynamic image's libraries are looked up in the sysroot where the device's loader would look, and each symbol it needs must be exported by one of them. One the device's C library is too old for, or a library missing from the sysroot, stops the build. A sysroot with no device C library is reported "not verified". A dynamic image needs the device's sysroot, stated as `[sources] sysroot-linux-aarch64-musl = "<dir>"` in the bringup's `system.toml` or as `$NROS_SYSROOT_LINUX_AARCH64_MUSL`. The build refuses one that states neither. The link searches the sysroot's `lib/` and `usr/lib/`, and the C/C++ compile its `usr/include` after the C library's own headers, so a node can include a vendor header and link a vendor library with `nano_ros_device_link_libraries` in its own `CMakeLists.txt`. Refused on every other board, whose images link one way only |
| `launch` | Launch file, relative to the bringup. Absent: `[system] default_launch` |
| `args` | Launch arguments bound at resolve time, such as `{ host = "robot1" }` |
| `rmw` | Backend for this image. Absent: `[image_defaults] rmw`, then `[system] rmw`. With none of them, the build refuses and names the image. `[system] rmw` is a default, so a system whose every image states `rmw` can leave it out and keep `[system]` target-neutral |
| `domain_id`, `locator` | Override `[system]`'s. `locator` is what the image dials. On a `linux` image, `$ROS_DOMAIN_ID` / `$NROS_LOCATOR` override them at run time, and the image warns at boot naming both values when they differ |
| `os_config` | Layer-1 files, in order: a board network file (`.toml`), Zephyr `prj-*.conf` or `.overlay` fragments. `conf` is read as its alias. Paths are relative; see "Where `os_config` files are found" |
| `rmw_config` | The middleware's own file for this image, or `{ <domain> = "<file>" }` per `[[domain]]` |
| `panic` | Panic policy: `platform`, `halt` or `own` |
| `before_boot` | `"<pkg>::<fn>"` the generated entry calls before the board boots. Rust only |
| `profile` | Build profile: a cargo profile (`dev`, `release`, `nros-relwithdebinfo`, `nros-minsizerel`, or one of your own) or a CMake build type (`Debug`, `Release`, `RelWithDebInfo`, `MinSizeRel`). Each pair names the same build. A CMake image builds its C, C++ and Rust with it. A cargo profile of your own has no build type there and is refused: drop `profile` from that image and set the type with `nros build <image> -- -DCMAKE_BUILD_TYPE=<type>`. A Zephyr image refuses `profile` and takes its optimisation from Kconfig. See [Build profiles](../guide/build/build-profiles.md) |
| `opt_level` | Optimisation level for this image's Rust, over whichever profile it builds with: `0`, `1`, `2`, `3`, `"s"` or `"z"`, as cargo's `opt-level`. Build scripts see it as `OPT_LEVEL`. Absent: the profile's own level. See [Build profiles](../guide/build/build-profiles.md) |
| `variant` | Framework build variant (Zephyr `prj_<buildtype>.conf`) |
| `features` | Capability axes for this image, added to `[system]`'s |
| `build` | `[image.<id>.build] cmake_args = ["-DFOO=ON", …]`: arguments for every CMake configure of this image, one argument per entry, after `[image_defaults.build]`'s and before `nros build --cmake-args=`. The same rules as `--cmake-args=` apply: `-D`, `-U`, `-W*`, `--log-level`, `--log-context` and `--debug-find` only, and a name `nros build` passes itself or a `-DCONFIG_*` is refused, saying where it goes instead. There is no `cargo_args`: put features in the package's manifest. [Build arguments](build-arguments.md) lists every rule |
| `node_interfaces` | `"stock"` adds the node interfaces an rclcpp node has by default (the six parameter services, the `/rosout` publisher and the `use_sim_time` parameter with its `/clock` time source, i.e. the `param_services`, `rosout` and `sim_time` features) to this image; `"none"` removes them, even where `[system]` declared them. A list keeps exactly the named ones, e.g. `["rosout"]` keeps `/rosout` and drops the parameter services and `use_sim_time` (and every pool slot they claim); the names are `"param_services"`, `"rosout"` and `"sim_time"`, and any other name is refused. `["sim_time"]` with the `params` feature fixes `use_sim_time` at launch (a parameters file or `-p use_sim_time:=true`) with no parameter services. Also accepted in `[system]` and `[image_defaults]`; the most specific statement wins. Absent everywhere: `"stock"`, so every image serves the six parameter services, publishes `/rosout` and declares `use_sim_time` unless it states `"none"`. The exception is an image whose `framework` is `"rtic"`: the RTIC entry cannot serve the parameter services, so such an image gets none of them unless a table states `"stock"` or its `features` name one, and the build then refuses it with the reason. A memory-tight image (one service server, as on the Pico W) states `"none"` |
| `node_features` | Cargo features of the image's Rust node packages: `"<feat>"` in every node declaring it, `"<pkg>/<feat>"` in that node only. Refused on a C/C++ entry and for a feature no node declares |
| `serdes`, `ros_edition` | Serialization provider and ROS edition. Absent: the `[system]` value |
| `env` | `{ NAME = "value" }` for an application's own build variable. A registry knob here is an error naming its `knobs` spelling |
| `entry` | The workspace package that is this image's application, when it cannot be derived |
| `producers` | `false` builds without the host board's census recorder and profiler |
| `runs_nano_ros` | `false` states that this image's hand-written entry never initialises nano-ros (a test program that drives a device directly). Its census is then recorded empty without building or running the program on the host, and the image is sized for zero entities. Only an image sized by its owned entry's census may state it (a hand-written entry on a cross board, in a bringup with no `[[component]]`); on any other image it is refused. Without it, such a program exits 0 in census mode with no census, and the configure refuses. `true` is the default. Never folded from `[image_defaults]` |
| `params_files`, `ros_args` | Parameters and ROS arguments baked into the image for `rclcpp::init` |
| `no_inventory` | `"<reason>"`: why this image declares nothing to derive its pool sizes from (no contract wiring, no parameters), so it keeps the configured defaults by design. Optional: such an image gets a note either way, and this line records the reason in its place. An empty reason is refused, and so is the line on an image whose declarations DO derive its sizes. It never excuses a declaration that fails to derive: under `NROS_PROBE_FAILURE=refuse` (every fixture lane), that stops the build. Never folded from `[image_defaults]` |
| `stack_floor_image` | The key its measured stack peak (an `[[observed]]` row) is filed under in `config/stack-floors.toml`, `<template>/<lang>/<rmw>@<board>`. `nros new` writes it; unset, the image is keyed `<bringup>@<board>` |
| `stack_floor` | `"check"` (the default) or `"raise"`. The floor is a heuristic: the deepest call path a walk of the compiled code finds, plus a margin, usually well above the stack the image really uses ([A11](troubleshooting-index.md#a11-the-stack-is-below-the-images-floor)). With `"raise"`, a FreeRTOS image whose floor is above the stack it states is built once more at the floor instead of failing. The raise never lowers a stack, is worked out again on every build and is never stored. The build prints the value it used |

Retired and refused by name: `ip`, `gateway`, `netmask`, `transport`,
`[image.<id>.net.<if>]`, and the old `[deploy.<id>]` table.

## Folding over `[image_defaults]`

| Kind of key | How a specific block folds over the defaults |
| --- | --- |
| scalars (`board`, `rmw`, `profile`, …) | replaced |
| `node_features` | replaced as a whole when the image states it |
| `args` | merged |
| `no_inventory`, `runs_nano_ros` | never folded: each image states its own |
| `os_config`, `features` | concatenated, defaults first |

`[system] default_images = ["<id>", …]` is what a bare `nros build` builds.
Without it, a workspace with more than one image lists them and stops.

## `[system] entities`

How an image whose program is not a `[[component]]` gets its entity counts.
Each value applies to a bringup that declares no `[[component]]` and authors
no launch, where the image runs its own program as its `entry`:

| Value | Meaning |
| --- | --- |
| `"defaults"` | Size the image at the built-in defaults, chosen on purpose |
| `"census"` | On Linux, build the entry's program for the host once, count what it creates, and size the image from that. On a cross board a C or C++ entry is counted this way without it |
| `[]` | The program registers no ROS entity, such as a self-test whose `main` is the test, so every count is zero and nothing is built or run to count it. An image on the `local` backend, which has no default sizes, needs it to build. Refused on an image whose program the bringup describes |

A list of entities goes on the `[[component]]` that creates them, never on
`[system]`.

## Images that never run together: `[image_alternatives]`

```toml
[image_alternatives]
fvp-tap = ["fvp-tap", "fvp-tap-stats", "fvp-tap-trace", "fvp-tap-trace-ring"]
```

Each key names a group; its value lists two or more images that are one host
built different ways, of which only one is ever booted. Two images of one group
may state the same static address and the same `mac` on a network; any other
two images may not (see "Board network file" below). Membership is symmetric:
no member is the base. Building several members is fine; building is not
running. Nothing infers a group from image names, boards or `os_config` lists.

Refused, at parse: a member no `[image.<id>]` declares, an image in two groups
(merge them), a group of fewer than two images, and an image listed twice in
one group. A single-package leaf builds one image and refuses the table.

## Sharing a fragment between bringups: `include`

A workspace with several bringups can state what they share once, in a
fragment file, and name it from each bringup:

```toml
# src/pubsub_bringup/system.toml
include = ["../../shared/system-defaults.toml"]

[system]
name = "rust_pubsub"
default_launch = "system.launch.xml"
```

```toml
# shared/system-defaults.toml
[system]
rmw = "zenoh"
domain_id = 0

[image_defaults]
rmw = "zenoh"
```

[`examples/workspaces/rust`](https://github.com/nano-ros-project/nano-ros/blob/main/examples/workspaces/rust/shared/system-defaults.toml)
shares one fragment between its five bringups this way. The rules:

| Rule | |
| --- | --- |
| Paths | `include` is a list of paths, each relative to the file that names it. A fragment may include further fragments. |
| Tables | merge key by key, at every depth |
| A key in two files | refused, naming both files. A fragment does not override the bringup, and the bringup does not override the fragment. A bringup that needs another value does not include that fragment. |
| `[[component]]`, `[[domain]]`, other arrays of tables | concatenated: each include's entries in the listed order, then the file's own |
| A file reached twice, or through itself | refused |
| Not in a fragment | `[system] name` (the bringup names its system), `[sources]` and `[tools]` (this machine's paths, read from the bringup's own file) |

Every road reads the expansion: `nros build`, the CMake configure, west
and colcon. Editing a fragment rebuilds what it reaches, as editing the
`system.toml` does. `nros new --workspace --from` refuses to move a `system.toml`
that names fragments, because their paths are relative to it.

## Where `os_config` files are found

The two kinds of file in `os_config` are looked up from different places:

| File | Looked for in, first hit wins |
| --- | --- |
| Board network file (`.toml`) | The directory of `system.toml` |
| Zephyr fragment (`.conf`, `.overlay`, `.dts`) | `<bringup>/boards/<board>/`, then the west application's directory, then the directory of `system.toml` |

A generated application holds no files of yours, so a fragment is found beside
`system.toml`. When `entry` names a west application of your own, a fragment
with the same name in that application's directory is used in place of the
bringup's. That is how a board or an application overrides a shared fragment.

## Board network file

Named by `os_config`, beside `system.toml`. One table per interface, and any
network other than the built-in `qemu`:

| Key | Table | Meaning |
| --- | --- | --- |
| `network` | `[<if>]` | The network the interface is on. Default: the board's (`qemu` on QEMU boards) |
| `host` | `[<if>]` | Last octet within the network's subnet |
| `address` | `[<if>]` | Full IPv4, or `"dhcp"` on a network with `dhcp = true` |
| `mac` | `[<if>]` | Optional. Derived from the board's `mac_prefix` and the image's names when absent |
| `vlan` | `[<if>]` | Optional. An 802.1Q VLAN id, 1-4094, the interface's traffic is tagged with. Taken only where the board's interface states `vlan = true` (`s32z270-rtu0-zephyr`) |
| `subnet`, `gateway` | `[network.<name>]` | The network's addressing. An interface never states them |
| `dhcp` | `[network.<name>]` | The network leases addresses |
| `sync`, `offset_bound_us` | `[network.<name>.clock]` | Optional. How the devices' clocks on the network are synchronised (`"gptp"`, `"ntp"` or `"none"`), and the bound in µs on the offset between any clock on the network and any clock whose time stamps can reach it, including through a gateway |

The built-in `qemu` network is QEMU user-mode networking, `10.0.2.0/24`, with
gateway and router host `10.0.2.2`. An interface on `qemu` with no address
takes `10.0.2.15`. The resolved answer is written to
`build/nros/net/<image>.toml`.

The clock bound matters wherever a time stamp written on one device is judged on
another: a contract monitor that measures a message's latency (`max_latency`) reads
the image's own clock against the stamp. A stamp counts as the image's own only
when every node upstream of the topic runs in the image, on its real-time clock
rather than simulated time, and no other image of the bringup may run at the same
time (images listed together in one `[image_alternatives]` group never do). Otherwise the realized timing analysis charges the
largest `offset_bound_us` among the image's networks. A network with no
`[network.<name>.clock]`, `sync = "none"`, or a method with no bound leaves the
offset unknown. A safety image then stops with `NROS-0027` (`clock-offset`) until
it is stated:

```toml
[network.ctrl]
subnet = "192.168.50.0/24"

[network.ctrl.clock]
sync = "gptp"
offset_bound_us = 1
```

Refused, naming the image: an address outside its subnet or equal to the
gateway; a network no file defines; two images with one static address or MAC
on a network other than `qemu`, unless both are in one `[image_alternatives]`
group; two files defining one network differently; a
board network file on a board whose network belongs to the host OS (`linux`,
`freertos-posix`, `threadx-linux`) or that declares no interfaces; an image on
a network other than `qemu` with no `locator`, when its RMW's descriptor states
a host peer (`[rmw.host] peer` other than `"none"`: zenoh, XRCE-DDS). A
Cyclone DDS image has no router to name and is not refused.

### On a Zephyr board

A Zephyr board takes a board network file once its `[board.net]` declares its
interface (`fvp-aemv8r-smp`, `mps2-an385-zephyr` and `s32z270-rtu0-zephyr`
do). `nros build` renders
the resolved interface into Zephyr's own Kconfig,
`build/nros/net/<image>.conf`, appended last to `EXTRA_CONF_FILE`:

| Resolved | Rendered |
| --- | --- |
| any address | `CONFIG_NET_CONFIG_SETTINGS=y`, `CONFIG_NET_CONFIG_AUTO_INIT=y`, `CONFIG_NET_CONFIG_NEED_IPV4=y` |
| a static address (`address` or `host`) | `CONFIG_NET_DHCPV4=n`, `CONFIG_NET_CONFIG_MY_IPV4_ADDR`, `CONFIG_NET_CONFIG_MY_IPV4_NETMASK` from the subnet |
| a network `gateway` | `CONFIG_NET_CONFIG_MY_IPV4_GW` |
| `address = "dhcp"` | `CONFIG_NET_DHCPV4=y`, `CONFIG_NET_CONFIG_MY_IPV4_ADDR=""` |

Zephyr configures the first auto-started interface at boot and, on a lease,
waits for it (up to `CONFIG_NET_CONFIG_INIT_TIMEOUT`) before the application
starts. Refused: a board or file with a second interface (Zephyr's
`NET_CONFIG` configures one; configure another in the application), a stated
`mac` (the driver takes it from devicetree or generates one), and an
`os_config` fragment that sets a rendered symbol, naming the fragment, the
symbol, both values and the board network file. A symbol the file does not
render, such as `CONFIG_NET_DHCPV4_INITIAL_DELAY_MAX`, stays the fragment's.

An interface with a `vlan` tag keeps the address rows above, with these in
place of `NET_CONFIG_AUTO_INIT=y` and `NET_CONFIG_NEED_IPV4=y`:

| Resolved | Rendered |
| --- | --- |
| `vlan = <tag>` | `CONFIG_NET_CONFIG_AUTO_INIT=n`, `CONFIG_NET_VLAN=y`, `CONFIG_NET_IF_MAX_IPV4_COUNT=2`, `CONFIG_NROS_NET_VLAN_TAG=<tag>` |

Zephyr's VLAN is a virtual interface attached to the Ethernet one, and its own
boot-time configuration (`CONFIG_NET_CONFIG_MY_VLAN_ID`) tags the Ethernet
interface but still adds the address, or starts DHCPv4, on the untagged one.
So the nros module does it instead, at the same init level: it tags the first
Ethernet interface, makes the VLAN interface the default, and hands it to
Zephyr's `net_config_init_by_iface` with the rendered address or lease, which
waits for the address up to `CONFIG_NET_CONFIG_INIT_TIMEOUT`. The untagged
interface stays up with no address.

## `[image.<id>.startup]`

| Key | Meaning |
| --- | --- |
| `lifecycle_activation_us` | The longest time, in µs, the image's managed (lifecycle) nodes take to reach the active state after boot |

The timing analysis states when an image's guarantees begin. The start-up
horizon is the backend's session set-up and discovery plus, for an image with a
managed node, this activation, plus the latest first response of any callback.
The backend states its two numbers in its `nros-rmw.toml`:

```toml
[rmw.realtime.startup]
session_us = 200000
discovery_us = 500000
```

On an image with a deadline, a number that nobody states is reported as
`NROS-0027` (`startup`). That stops a safety image until the number is stated.
An image with no deadline reports nothing. `[image_defaults.startup]` sets it for every image.

## `[image.<id>.run]`, `.flash` and `.console`

| Table | Key | Meaning |
| --- | --- | --- |
| `.run` | `nic` | `"slirp"` (default on `qemu`), `{ bridge = "<dev>" }` or `{ tap = "<dev>" }`, for the first interface under QEMU or an Arm FVP. An FVP has no bridge mode, so it takes `"slirp"` or `{ tap = "<dev>" }` |
| `.run` | `icount` | QEMU's instruction counting for this image, over the board's default: `"auto"` (the guest clock follows the host's), `"off"` (no instruction counting; the guest runs as fast as the host lets it), or a fixed shift `0`–`10` (one guest instruction is 2^shift ns, so guest time does not depend on host load). `nros run --icount` overrides it for one run, and the run plan always states the mode used. Read only on a QEMU board |
| `.run.fvp` | `params` | Arm FVP model parameters this image chooses, each as after `-C`: `["bp.pl011_uart1.out_file=trace.log"]`. Read only on a board whose emulator is an FVP, and refused on any other. A parameter cannot hold whitespace or `;`, so an `out_file` path with a space in it cannot be stated |
| `.flash` | `command` | Replaces the board's flash method; `{hex}` and other placeholders are checked |
| `.flash` | `prepare` | Human steps before flashing: `{ say = "…", wait_for = "<event>" }` |
| `.console` | `baud`, … | Overrides a key of the board's `[board.console]` |

An image on a network other than `qemu` with no `nic` is physical only, and
launching it under QEMU is refused.

On an Arm FVP board, the board's own model parameters (`[board.run.fvp]
params` in its descriptor) come first, then the image's `nic`, then the
image's `[image.<id>.run.fvp] params`, which are `[image_defaults.run.fvp]`'s
followed by its own. Each layer adds to the ones before it rather than
replacing them. The model keeps the last value a parameter is given, so an
image overrides a board parameter by naming it again. They are bound when the
image is configured, so `west build -t run` and `nros run` boot the same
model. The cost is that changing one, such as the TAP name, re-configures the
image.

## `[image.<id>.test]`

An image becomes a test by stating what its console must show. The keys are
`nros run`'s grading flags, with the same meaning:

```toml
[image.linux.test]
expect = ["Publishing: 'Hello World: 1'"]
timeout = 30
```

| Key | Meaning |
| --- | --- |
| `expect` | Lines of text. Each must appear on some console line, in any order |
| `expect_regex` | As `expect`, with regular expressions. Mixed with `expect`, every one must match |
| `forbid` | Text that fails the test the moment a line contains it, before or after the expectation is met |
| `forbid_regex` | As `forbid`, with regular expressions |
| `settle` | Once the expectation is met, keep watching this many seconds |
| `timeout` | Seconds to the expectation, or to the target's end for a test that states only `exit`. Past it, the test fails. Default 60 |
| `exit` | The exit code the target must end with, where it reports one |

The image stays an ordinary image: `nros build`, `nros run` and `nros flash`
treat it as before. A table that states neither an expectation nor `exit` is
refused, since it could never fail, and so is `[image_defaults.test]`: a test
is about one image's output.

## `[image.<id>.can]` and `[canN]`

The CAN frame driver (`<nros/platform_can.h>`) opens one default device,
named in exactly one place, chosen by the board's `[board.net] stack`:

| Board stack | The device is named in | Its rates live in |
| --- | --- | --- |
| `"host"` (`linux`, `freertos-posix`, `threadx-linux`) | `[image.<id>.can] device = "vcan0"` (or `[image_defaults.can]`) | the host OS (`ip link`) |
| `"os"` (Zephyr, `native_sim` too) | the devicetree overlay in `os_config`: `chosen { nros,can = &can1; };`, default `zephyr,canbus` | devicetree (`bus-speed`, `bus-speed-data`) |
| `"board"` (FreeRTOS, ThreadX, bare metal) | the board network file's `[canN]` table | the same table: `bitrate`, `dbitrate` |

| Key | Table | Meaning |
| --- | --- | --- |
| `device` | `[image.<id>.can]` | The host interface the driver opens. Host boards only |
| `driver` | `[image.<id>.can]` | `"mock"` or `"udp"`, the backends an image chooses. `"mock"` only on a board that runs as a host process: `[board.run] host = true` and no `[board.flash]` (`linux`, `freertos-posix`, `threadx-linux`, `zephyr` on `native_sim`). `"udp"` on a board whose descriptor states `[board.net] sockets = "bsd"` and a `udp` link |
| `peer` | `[image.<id>.can]` | With `driver = "udp"`: the IPv4 address the frames go to, a literal. Required |
| `port` | `[image.<id>.can]` | With `driver = "udp"`: the peer's UDP port. Required |
| `local_port` | `[image.<id>.can]` | With `driver = "udp"`: the port the image binds and receives on. Default `port` |
| `bitrate` | `[canN]` | The nominal bitrate, bit/s. Required |
| `dbitrate` | `[canN]` | The CAN FD data-phase bitrate, bit/s |
| `frames` | `[canN]` | With several `[canN]` tables, marks the one the driver opens |

`driver = "udp"` sends each frame as one UDP datagram to `peer:port` and
receives from that address only, for an image with a network and no CAN
controller (an emulator such as the Arm FVP) or a rig that wants its frames on
the host. A host gateway puts them on a SocketCAN interface, both ways: it
listens on the image's `peer:port`, sends to the image's address and
`local_port`, takes frames only from that address, and on exit reports what
it forwarded and what it refused, with the sequence numbers the image skipped
or reordered. Every datagram
carries a 14-byte header (magic `NC`, version 1, a 16-bit sequence number, id,
flags and length) followed by the payload, little-endian; each frame can be
lost on its own, as on a bus. The boards that state `sockets = "bsd"` today
are `linux`, `freertos-posix`, `zephyr` (`native_sim`) and `fvp-aemv8r-smp`.
On Zephyr the image's os_config needs `CONFIG_NET_SOCKETS`, `CONFIG_NET_UDP`
and `CONFIG_NET_IPV4`; the build refuses a `udp` row without them.

Every other backend is derived from the board, never stated. Refused, each
naming the right home: `device` on an `"os"` or `"board"` board, a `[canN]` on
a host or `"os"` board, `driver = "mock"` on a board that is not a host
process, several `[canN]` with none marked (or more than one marked), any
other `driver`, a device on a board whose `[board.net] links` lack `can`, and
for `driver = "udp"`: a missing `peer` or `port`, a `peer` that is not an IPv4
literal, a `device` beside it, `peer`, `port` or `local_port` without it, and a
board without `sockets = "bsd"` or a `udp` link.
The resolved device rides `NROS_IMAGE_NET` as a `can` row and is written to
`build/nros/net/<image>.toml` under `[can]`. The application opens it with
`nros_platform_can_open(&can, NULL, want_fd)`: on a host board the board
hands the device to the SocketCAN backend at boot (a Rust entry), or a
generated constructor does before `main` (a C or C++ entry). A
second device is opened by its name instead of `NULL`.

From C++, `rclcpp/can.hpp` wraps the same calls: `rclcpp::can::Bus` owns the
handle and closes it, `open(nullptr, want_fd)` opens the image's device,
`send` / `send_batch` / `recv` return an `rclcpp::can::Status` that names its
code, and `Status::no_backend()` is true where the image has no CAN backend.
Every image links the five calls, so code using `Bus` always links: a Zephyr
image without `CONFIG_CAN`, like a `"board"` board with no CAN driver, links
weak defaults whose `open` reports `NROS_PLATFORM_CAN_ENOTSUP`, and an
application's own strong definitions win over them.

## The middleware's own file

| Backend | Default file, beside `system.toml` | Same document ROS 2 reads as |
| --- | --- | --- |
| zenoh | `rmw/zenoh.json5` | `ZENOH_SESSION_CONFIG_URI` |
| Cyclone DDS | `rmw/cyclonedds.xml` | `CYCLONEDDS_URI` |
| XRCE-DDS | none: the endpoint is the image's `locator` | — |

`[system] rmw_config` names another default file; `[image.<id>] rmw_config`
names one image's. A named file that does not exist is refused. An image with
a zenoh file that also states a `locator` is refused. The flat
`rmw/zenoh.conf` is retired.

## `[image.<id>.knobs.<group>]`

The same shape as a board descriptor's `[knobs.<group>]`. The key is the knob
registry row's board key where it has one (`executor.max_cbs`); otherwise the
`NROS_*` name without `NROS_`, split at the first `_`
(`NROS_EXECUTOR_MAX_SC` is `executor.max_sc`). An unknown key, a wrong type
or an out-of-range value stops `nros build`, naming the key. The image rung
sits above the board and below an exported variable.

One knob has a per-board spelling too. `connect_timeout_ms` in a
`[board_config."<board>"]` block sets `zenoh.connect_timeout_ms` for every
zenoh image in the file that builds for that board. Images that dial
`tcp/10.0.2.2` through QEMU's user network need one: by default the session
makes one connect attempt, and the user network can drop a handshake frame
on a loaded host. An image's own `[image.<id>.knobs.zenoh]` value, or
`[image_defaults]`'s, wins.

```toml
[board_config."mps2-an385-freertos"]
connect_timeout_ms = 10000
```

## `[sources]`: build against your own copy of a tree

`[sources]` names a directory on this machine to build against instead of
the copy `nros setup` provisioned. A relative path is relative to the
directory holding this `system.toml`, never to where you run `nros`. Rows are
read from the bringup's own file; an included fragment may not set them.

```toml
[sources]
nano-ros = "../vendor/nano-ros"       # nano-ros itself, for this project only
zenoh-pico = "../vendor/zenoh-pico"   # any vendored source tree, by its name
```

- `nano-ros` replaces the SDK root this toolchain ships: the runtime crates
  every cargo build patches in, the `nano_ros` package a cmake build finds,
  and the Zephyr module a west build loads. It must be a nano-ros checkout or
  an unpacked SDK root. The `nros` you run is still the pinned toolchain, so
  a tree whose runtime does not accept the code this `nros` generates is
  refused, naming both versions.
- Any other name is a vendored source tree; `nros locate --all` lists them.

Every build that uses a row says so on stderr, with the tree's commit when it
is a git checkout. `nros locate <name> --why` prints which rung answered.
`--nano-ros-path`, or an exported variable for a tree that has one, still
wins over a row.

## Standalone `config.toml`

| Table | Keys |
| --- | --- |
| `[node]` | `domain_id`, `locator` |
| `[<interface>]` | as the board network file, plus a board's own facts (`[uart0] baud`, `[eth0] device` on ThreadX Linux) |
| `[network.<name>]` | `subnet`, `gateway` |
| `[node.rt.<rtos>]` | raw task priorities, such as `app_priority`, `zenoh_read_priority` on FreeRTOS |

Read with `Config::from_toml(include_str!("../config.toml"))`. A file in the
retired `[[transport]]` shape panics at boot, naming the new spelling.

## Cargo features of the `nros` crate

| Feature | Selects |
| --- | --- |
| `rmw-cffi` | the C-vtable RMW registry the backend registers into |
| `platform-bare-metal`, `platform-freertos`, `platform-nuttx`, `platform-threadx`, `platform-zephyr`, `platform-posix` | the platform |
| `ros-humble`, `ros-iron` | the ROS edition |
| `std`, `alloc` | optional, by target |

The generated entry selects these from the image. `rmw` in `system.toml`
picks which linked backend is active.

## `nros-bridge.toml`

A bridge binary's own file, beside `system.toml`'s keys because it configures
the same thing, a running image, but read at run time by the program, not by
the build.

Consumed by `nros::run_from_config` (Rust) and the future C/C++ mirror
(`nros::run_from_config` in `nros-cpp`).

> **Not the orchestration `nros.toml`.** This is the **bridge** runtime
> config (multi-RMW byte forwarding). It is named `nros-bridge.toml` to
> avoid colliding with the orchestration `nros.toml`
> (component/system build config) — different lifecycle, different
> schema.

The file lives next to the binary (or anywhere the program can read
it) and selects:

1. Which RMW backends to open, under what locator / domain.
2. How those backends are wired into bridge entries that forward
   traffic between them.

The binary's `Cargo.toml` (or `target_link_libraries`) still selects
which backends are *linked* — the TOML file selects which of the
linked backends are *used* in this run. Backend names in the file
that don't match a linked backend surface as
`ConfigError::OpenSession`.

### Top-level structure

```toml
# nros-bridge.toml — sibling of the binary
[[node]]
name    = "field"
rmw     = "zenoh"
locator = "tcp/10.0.0.1:7447"

[[node]]
name    = "control"
rmw     = "cyclonedds"
locator = "domain=0"

[[bridge]]
type      = "std_msgs/Int32"
type_hash = "RIHS01_..."
from      = { node = "field",   topic = "/sensor/raw" }
to        = { node = "control", topic = "/sensor/raw" }
```

Run via:

```rust
fn main() -> Result<(), nros_bridge::ConfigError> {
    nros_bridge::run_from_config("nros-bridge.toml")
    // or, via the umbrella feature: nros::run_from_config("nros-bridge.toml")
}
```

### `[[node]]`

One block per backend session. The first `[[node]]` becomes the
primary session (`extra_sessions[0]` in `Executor::open_multi`); the
rest open as extras keyed by `rmw`.

| Key         | Type   | Default | Notes |
|-------------|--------|---------|-------|
| `name`      | string | required | Logical name. Bridge entries reference this. |
| `rmw`       | string | required | Canonical backend name: `"zenoh"`, `"xrce"`, `"cyclonedds"`. Must match a backend the binary linked in. |
| `locator`   | string | `""` | Backend-specific locator. Zenoh uses `tcp/...`, `udp4/...`, `serial/...`; DDS uses `domain=<n>`; XRCE uses `udp4://...:port`. |
| `domain_id` | u32    | `0` | ROS domain id passed to the backend. |
| `namespace` | string | `"/"` | Default namespace applied to handles created on this node. |

#### Locator scheme grammar (zenoh)

| Scheme            | Example                          | Meaning |
|-------------------|----------------------------------|---------|
| `tcp/<host>:<p>`  | `tcp/10.0.0.1:7447`              | TCP unicast |
| `udp/<host>:<p>`  | `udp/10.0.0.1:7447`              | UDP unicast |
| `serial/<dev>`    | `serial//dev/ttyUSB0`            | UART (host-side) or board UART (bare-metal) |
| `tls/<host>:<p>`  | `tls/router.example.org:7447`    | TLS over TCP (requires `link-tls` on backend) |

DDS / XRCE follow their native locator conventions; consult each
backend's docs for the exact form.

### `[[bridge]]`

One block per topic forwarded between two `[[node]]`s. Each bridge
creates a `RawSubscription` on the source side and an
`EmbeddedRawPublisher` on the destination side and pumps bytes once
per executor tick.

| Key         | Type      | Default | Notes |
|-------------|-----------|---------|-------|
| `type`      | string    | required | ROS type name (`"std_msgs/Int32"`). Backends use it for liveliness / discovery. |
| `type_hash` | string    | `""` | ROS 2 RIHS type hash for the typed binding. May be left empty if both sides ignore it. |
| `from`      | endpoint  | required | `{ node = "<name>", topic = "<topic>" }`. The source node + topic. |
| `to`        | endpoint  | required | `{ node = "<name>", topic = "<topic>" }`. The destination node + topic. |

Bidirectional bridges are two `[[bridge]]` entries — one in each
direction. The runtime stamps a `bridge_origin` attachment field on
forwarded frames and drops on receive when the origin matches the
local backend, so an echo pair does not loop.

### Error semantics

`run_from_config` returns `ConfigError`:

| Variant | Cause |
|---------|-------|
| `Io`    | File read failed (missing / unreadable). |
| `Parse` | TOML malformed or a required field missing. |
| `UnknownNode` | A `[[bridge]]` references a `node` name no `[[node]]` declared. |
| `OpenSession` | `Executor::open_multi` rejected a spec — usually a backend name no `RMW_INIT_ENTRIES` entry registered under. |
| `BuildNode` | `create_node_on` failed (registry exhausted, name too long, …). |
| `BuildEntity` | Creating the source subscription or destination publisher failed (typically backend rejection of the topic name / type / QoS). |

Any error short-circuits the runtime; bridges that opened cleanly
before the failure are not pumped.

### Linked-backend matrix

| Backend name | Cargo dep that contributes the `RMW_INIT_ENTRIES` entry |
|--------------|---------------------------------------------------------|
| `zenoh`      | `nros-rmw-zenoh = { ... }` |
| `xrce`       | `nros-rmw-xrce-cffi = { ... }` |
| `cyclonedds` | `nros-rmw-cyclonedds` static lib (CMake side, `--whole-archive`) |

Add a backend to your `Cargo.toml` (or `target_link_libraries`) to
make its name available in the TOML; remove it to fence off use even
when the TOML file lists it (yields `OpenSession` at startup).

## Design background

- [RFC-0004: configuration and transports](https://github.com/nano-ros-project/nano-ros/blob/main/docs/design/0004-configuration-and-transports.md)
- [RFC-0065: colcon-like workspace builder](https://github.com/nano-ros-project/nano-ros/blob/main/docs/design/0065-colcon-like-workspace-builder.md)
- [RFC-0098: generated leaf build config](https://github.com/nano-ros-project/nano-ros/blob/main/docs/design/0098-generated-leaf-build-config.md)
- [RFC-0109: network config layers](https://github.com/nano-ros-project/nano-ros/blob/main/docs/design/0109-network-config-layers.md)
- [RFC-0118: target execution model](https://github.com/nano-ros-project/nano-ros/blob/main/docs/design/0118-target-execution-model.md)
