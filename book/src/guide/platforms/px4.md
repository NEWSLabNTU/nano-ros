# PX4 Autopilot (external module)

<!-- type: how-to · level: 2 -->

> **Support level:** [`px4_sitl_default`](../../reference/board-support-levels.md#px4-sitl). Each page states what nano-ros can show for the board (where it runs, how often, and its breadth), generated from the board support registry; [Board Support Levels](../../reference/board-support-levels.md) explains the words.

Single-node starter on PX4 Autopilot via the **external-module
copy-out template**. PX4's `EXTERNAL_MODULES_LOCATION` pattern lets
downstream firmware drop in nano-ros without forking PX4 itself.
C++ only — PX4's uORB binding is C++-only (Rust + C not in the
[coverage matrix](https://github.com/nano-ros-project/nano-ros/blob/main/examples/README.md)).

> **Prereqs.** A PX4-Autopilot ≥ v1.16 clone, the matching cross
> toolchain (e.g. `gcc-arm-none-eabi` for Pixhawk targets), and
> `python3` with the PX4 development requirements installed
> (`bash ./Tools/setup/ubuntu.sh` once).

## Project layout

PX4 external modules live **outside** the PX4 source tree and are
hooked in at PX4's host configure. The template — shipped in the SDK root at
`integrations/px4/module-template/` (the SDK root is the installed release's
`share/nano-ros`, `nros locate nano-ros` prints it) — has
the PX4-required
`src/modules/<name>/` shape:

```tree
my_drone_firmware/
├── PX4-Autopilot/                        # PX4 source tree (submodule)
└── px4-modules/                          # EXTERNAL_MODULES_LOCATION
    └── nano-ros/                         # copied from the module template
        └── src/
            ├── CMakeLists.txt            # fills config_module_list_external
            └── modules/
                └── nano_ros_app/
                    ├── CMakeLists.txt    # px4_add_module(MAIN nano_ros_app)
                    └── nano_ros_app.cpp  # the user-editable app
```

> **Prereq.** PX4 is your own checkout — the firmware tree you
> already build. Clone it (or use the one you have) and initialize its
> submodules; nano-ros is tested against PX4 v1.17.0.

```bash probe=30
git clone --branch v1.17.0 https://github.com/PX4/PX4-Autopilot.git
git -C PX4-Autopilot submodule update --init \
    --depth 1 --recommend-shallow --recursive
```

PX4's own build tools and Python dependencies come from its `Tools/setup`
scripts. On Ubuntu, once per host (the SITL build needs neither the NuttX
toolchain nor the simulators, so leave those out until you build for a
Pixhawk or run Gazebo):

```bash probe=32
bash PX4-Autopilot/Tools/setup/ubuntu.sh --no-nuttx --no-sim-tools
```

Other hosts: see PX4's development-environment documentation.

Copy the template into your firmware repo; PX4 is pointed at the copy at
build time:

```bash probe=40
mkdir -p px4-modules
sdk="$(nros locate nano-ros)"   # this project's nano-ros SDK root
cp -r "$sdk/integrations/px4/module-template" px4-modules/nano-ros
```

(Releases after 0.6.0-nros4 ship the template; with an older one, copy
it from
[GitHub](https://github.com/nano-ros-project/nano-ros/tree/main/integrations/px4/module-template).)

PX4 enforces the `src/modules/<name>/` layout exactly. To make the module
your own, rename `nano_ros_app` in all three places at once: the directory,
the module list in `src/CMakeLists.txt`, and the `MAIN` name in the module's
own `CMakeLists.txt`. PX4 has no central module registry, so copying the
template into your tree is how it is distributed.

PX4's own `make <target>` is the build verb, and it configures and builds ONE
tree, `PX4-Autopilot/build/<target>/`. The module joins it through
`EXTERNAL_MODULES_LOCATION`, passed on that same `make` line — PX4's
`Makefile` forwards it to its CMake configure — and pointing at the dir that
contains the template's `src/` (that's `px4-modules/nano-ros`, not its
parent: PX4's root `CMakeLists.txt` does
`add_subdirectory("${EXTERNAL_MODULES_LOCATION}/src" …)`).

The template finds nano-ros itself: an explicit `-Dnano_ros_ROOT=<path>`
cache variable wins, otherwise it asks the `nros` on PATH,
which answers with the SDK that binary belongs to. No environment variable is
read. To name the root anyway, pass it through PX4's
`CMAKE_ARGS`:

```bash
make -C PX4-Autopilot px4_sitl_default \
    EXTERNAL_MODULES_LOCATION="$PWD/px4-modules/nano-ros" \
    CMAKE_ARGS="-Dnano_ros_ROOT=$sdk"    # optional
```

> **Not replayed.** The `px4` probe track builds the plain SITL line under [Build](#build); this form, with `CMAKE_ARGS`, is not run by any probe.

Inside the module, the canonical pattern bridges uORB → nano-ros.
The module is a `PX4Module` subclass that runs in its own work
queue, opens an nros executor, and forwards uORB messages onto a
zenoh / DDS topic (or vice versa). Edit `nano_ros_app.cpp` to add
your topic bindings.

## Generate px4_msgs

`nros px4 msgs` generates CDR-serializable `px4_msgs::msg::*` bindings from a
PX4-Autopilot `.msg` tree (`--px4 <dir>`, default `$PX4_AUTOPILOT_DIR`) into
`--output`. `--lang rust` (the default) writes a `px4_msgs` crate for an XRCE
companion; `--lang cpp` writes headers and FFI glue for an in-firmware PX4
module. `--topics` keeps only the messages a bridge carries (by message name
or uORB topic name), pulling in nested types:

```sh
nros px4 msgs --output generated/px4_msgs --topics vehicle_status
```

`nros px4` is a command package (`nros_px4_tools`), not a built-in: `nros`
runs its executable with the arguments unchanged, and
`nros px4 msgs --help` prints its flags.

## Configure

The template does **not** ship a Kconfig overlay (no `Kconfig.projbuild`
files). Module enablement is implicit once `EXTERNAL_MODULES_LOCATION`
points at the template. Which RMW backends the module registers is the
`BACKENDS` list of `nros_px4_add_module(...)` in
`src/modules/nano_ros_app/CMakeLists.txt` — the template ships `BACKENDS uorb`
— not a cache variable. (Adding a Kconfig overlay so the module appears under
`menuconfig → External modules` is a follow-up task; for now the template is
always enabled.)

## Build

One `make`, one tree. For the SITL simulator (POSIX target — easier to
develop against):

```bash probe=50
make -C PX4-Autopilot px4_sitl_default \
    EXTERNAL_MODULES_LOCATION="$PWD/px4-modules/nano-ros"
```

Or for a Pixhawk (`px4_fmu-v5_default` here; use your board's PX4 target):

```bash
make -C PX4-Autopilot px4_fmu-v5_default \
    EXTERNAL_MODULES_LOCATION="$PWD/px4-modules/nano-ros"
```

The firmware lands in PX4's own tree, `PX4-Autopilot/build/<target>/`
(`px4_fmu-v5_default.px4` for the Pixhawk). The first build cross-compiles
nano-ros's Rust staticlibs alongside PX4's NuttX kernel + apps (~10 min on a
fresh checkout). Note that the module links prebuilt nano-ros archives
(`nros_px4_add_module` resolves them in PX4's host configure and, when one is
missing, stops naming the command that builds it).

**Stack sizes on a Pixhawk.** Opening a nano-ros session runs in the module's
NuttX main task and needs about 15 KB of stack on a Cortex-M7. PX4's default
main task is 2048 B. So once your module opens a session (your own node code in
`nano_ros_app_main`, or an entry generated from a bringup), state
`STACK_MAIN 32768` in `nros_px4_add_module(...)`. A module generated from a
bringup (`BRINGUP`) also spins on a PX4 work queue (`rate_ctrl` by default,
3150 B). Raise it in your board config, e.g.
`CONFIG_WQ_RATE_CTRL_STACKSIZE=8192`. For a `BRINGUP` module on NuttX, the
host configure checks both against the executor's floor and refuses with the
setting to raise. SITL needs neither.

## Run on the SITL simulator

PX4's SITL runs the autopilot as a host process. It boots without a
simulator attached, which is enough to see the module start. From the SITL
build directory, start the PX4 daemon:

```bash probe=60 probe-run=120 probe-keep
cd PX4-Autopilot/build/px4_sitl_default
bin/px4 -d etc/init.d-posix/rcS
```

It is up once its startup script reports:

```text probe-expect=60
Startup script returned successfully
```

Then, in a second terminal in the same directory, start the module through
the daemon's client command:

```bash probe=70 probe-run=60 probe-exit=0
cd PX4-Autopilot/build/px4_sitl_default
bin/px4-nano_ros_app start
```

```text probe-expect=70
nano-ros uORB backend registered
```

Ctrl-C stops the daemon.

To fly a simulated vehicle, run SITL against a simulator instead. With
Gazebo (Harmonic) installed per PX4's documentation:

```console
make -C PX4-Autopilot px4_sitl_default gz_x500 \
    EXTERNAL_MODULES_LOCATION="$PWD/px4-modules/nano-ros"
# In the PX4 console:
pxh> nano_ros_app start

# Verify from stock ROS 2 on the same network (only after you have
# added uORB → nano-ros forwarders to nano_ros_app.cpp — the shipped
# template forwards nothing on its own):
source /opt/ros/humble/setup.bash
export RMW_IMPLEMENTATION=rmw_zenoh_cpp
ros2 topic echo /vehicle_local_position px4_msgs/msg/VehicleLocalPosition
```

## Flash a real board

PX4's own upload target flashes over the bootloader USB, with the same
`EXTERNAL_MODULES_LOCATION` as the build (it rebuilds if anything changed):

```bash
make -C PX4-Autopilot px4_fmu-v5_default upload \
    EXTERNAL_MODULES_LOCATION="$PWD/px4-modules/nano-ros"
```

> **Not replayed.** No probe runs this flash line (a CI runner has no board), so it is written from the board's runner, not measured ([tracking issue](https://github.com/nano-ros-project/nano-ros/blob/main/docs/issues/archived/2176-unprobed-fvp-sitl-flash-lines.md)).

QGroundControl can flash the same `build/px4_fmu-v5_default/px4_fmu-v5_default.px4`
instead. Start the module from the NSH console (`nano_ros_app start`) or the
board's startup script.

No probe runs the upload line (a CI runner has no board): it stands
unverified until run against a named board. PX4 SITL is the replay that can
run in CI: the `px4` probe track replays this chapter's SITL build and its
headless run.

**Readiness signal.** After `nano_ros_app start` in the PX4
console, the shipped template logs `nano-ros uORB backend
registered` and returns immediately — it doesn't start a
publisher loop or print a "bridge started" line on its own.
You're expected to edit `nano_ros_app.cpp` to wire your
uORB → nano-ros forwards. If `nano_ros_app` reports `register
failed`, check:

1. Module didn't register — the template logs
   `nros_rmw_uorb_register() -> <rc>` on startup (search the PX4 boot
   log for `nros_rmw_uorb_register`). A non-zero `<rc>` usually means
   a NuttX kernel-config / feature-gate mismatch.
2. Once you've added forwarders, `zenohd` must be reachable from
   the autopilot's network (Pixhawk: configured via QGroundControl
   or `param set`).
3. uORB topic not advertised yet — start the upstream PX4 module
   that publishes it (`commander start` etc.) first.
4. See [Troubleshooting — First 10 Minutes](../../reference/troubleshooting-index.md).

## GitHub source

- PX4 external-module template:
  [`integrations/px4/module-template/`](https://github.com/nano-ros-project/nano-ros/tree/main/integrations/px4/module-template)
- Worked PX4 example, the source of truth for the register-check shape
  (including the weak `nros-rmw-cffi` register stub on the Rust side):
  [`packages/testing/nros-px4-register-check/`](https://github.com/nano-ros-project/nano-ros/tree/main/packages/testing/nros-px4-register-check)
- PX4 integration roadmap notes:
  [`integrations/px4/README.md`](https://github.com/nano-ros-project/nano-ros/blob/main/integrations/px4/README.md)

## Constraints to be aware of

- **uORB binding is C++-only.** The PX4 example collapses uORB
  registration to a C++ port; Rust / C variants exist for non-PX4
  RTOSes but not for PX4.
- **PX4's NuttX kernel.** Underneath, PX4 runs NuttX; if you need
  to debug at the kernel layer, the
  [NuttX starter](nuttx.md) page applies too.
- **uORB throughput vs zenoh hops.** uORB is in-process pub/sub at
  ~µs latency; zenoh adds network-RTT. Plan accordingly when
  bridging high-rate streams.

## Next

- Add your own uORB topics to the bridge: see the
  `nano_ros_app.cpp` template's topic-table section.
- Multi-vehicle: PX4-XRCE-Agent → nano-ros XRCE backend gives you
  the standard PX4-ROS bridge with nano-ros on the autopilot side.
- For pure-NuttX (no PX4) firmware: see the
  [NuttX starter](nuttx.md).
