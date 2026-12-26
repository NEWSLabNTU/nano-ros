# Working on a Mac

nano-ros does not support macOS as a host. `scripts/install.sh` refuses
Darwin, there is no macOS release asset, and the host board is `linux` only.
This page is for a contributor who has a Mac anyway. It says what runs
natively, where the native path stops, and how to do everything else in an
Ubuntu container on the same machine.

Everything below was checked on an Apple-silicon Mac (arm64) at
`nros-0.6.0-nros11`. The CLI build was also checked on `main`, where it needs
the openpty/ioctl fix in `nros-cli-core/src/builder/handoff.rs` that
accompanies this page.

## What runs natively

**The `nros` CLI builds from a checkout.** The contributor front door works on
macOS once Rust is installed through rustup:

```sh
git clone https://github.com/NEWSLabNTU/nano-ros
cd nano-ros
./scripts/bootstrap.sh --no-prompt nros
source ./activate.sh
nros --version
```

Pass the `nros` subcommand explicitly. With no subcommand, macOS's stock
bash 3.2 stops at `args[@]: unbound variable`, because it treats an empty
array under `set -u` as unset. `--no-prompt` leaves your shell rc alone; drop
it if you want `activate.sh` added to `~/.zshrc`.

**`nros setup <board>` provisions boards** into `~/.nros`, as on Linux
(checked with `linux`, `freertos-posix` and `s32z270-freertos`).

**CMake must be 3.22 or newer** (the repository root's
`cmake_minimum_required`). An old CMake earlier on `PATH`, such as a stale
MacPorts 3.x in `/opt/local/bin`, fails the Corrosion step with a version
error. Homebrew's `cmake` or the one a pixi or conda environment provides
works; put it first on `PATH`.

## Where the native path stops

**`nros build` of any image fails.** It fails even for a cross-compiled image,
because the build probes the host's metadata first. That probe compiles
nano-ros's POSIX platform (`packages/platform/nros-platform-posix/`), which
calls Linux-only APIs. macOS has no `pthread_condattr_setclock`, and
`sem_timedwait` does not exist there for unnamed semaphores. A macOS port of
that file is the missing piece. Until someone writes one, build images in a
Linux container.

**ROS 2 from RoboStack does not drop in.** RoboStack (conda/pixi) does run
ROS 2 Humble natively on a Mac. But `activate.sh` and the interop tests expect
`/opt/ros/<distro>/setup.bash`, and RoboStack ships no `rmw_zenoh_cpp`. Use
the container's ROS 2 for interop checks.

**Python tools without a macOS wheel**, such as `play_launch`, are missing
natively.

## The route that works: an Ubuntu container

An Ubuntu 22.04 container with ROS 2 Humble runs every Linux lane on the Mac.
[Colima](https://github.com/abiosoft/colima) is a lightweight Docker runtime
that needs no Docker Desktop licence:

```sh
brew install colima docker
colima start --cpu 8 --memory 16 --disk 80
```

A starting `Dockerfile`, based on the official ROS image:

```dockerfile
FROM ros:humble-ros-base
RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential cmake ninja-build pkg-config zstd curl git sudo \
      python3-colcon-common-extensions python3-catkin-pkg python3-empy \
      python3-lark python3-yaml python3-pip ros-humble-rmw-zenoh-cpp \
    && rm -rf /var/lib/apt/lists/*
ARG UID=501
ARG GID=20
RUN (getent group ${GID} || groupadd -g ${GID} dev) \
    && useradd -m -u ${UID} -g ${GID} -s /bin/bash dev \
    && echo "dev ALL=(ALL) NOPASSWD:ALL" > /etc/sudoers.d/dev
USER dev
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --default-toolchain none
ENV PATH=/home/dev/.cargo/bin:$PATH
RUN echo 'source /opt/ros/humble/setup.bash' >> ~/.bashrc
```

The user takes the Mac's uid and gid (`id -u`, `id -g`), so files written into
the mounted checkout stay yours.

Build it and start a long-lived container. Mount the checkout at the **same
absolute path** it has on the Mac, and keep the board store and the Cargo
output in volumes:

```sh
docker build -t nros-dev:humble .
docker run -d --name nros-dev \
    -v "$PWD":"$PWD" -w "$PWD" \
    -v nros-store:/home/dev/.nros \
    -v nros-target:/home/dev/target -e CARGO_TARGET_DIR=/home/dev/target \
    nros-dev:humble sleep infinity
docker exec nros-dev sudo chown dev /home/dev/.nros /home/dev/target
docker exec -it nros-dev bash
```

The same path matters because `nros configure` writes absolute paths. A
checkout mounted at `/work` gives every path-keyed cache two names, which is
the hazard in [ROS 2 on a non-Ubuntu host](./ros2-on-non-ubuntu.md). The
separate `CARGO_TARGET_DIR` keeps Linux and macOS objects out of each other's
`target/`.

Inside the container, bootstrap the same checkout and work as on Linux:

```sh
./scripts/bootstrap.sh --no-prompt nros
source ./activate.sh
nros setup linux
```

Two caveats:

- nano-ros publishes no linux-arm64 release, so `install.sh` does not help in
  an arm64 container either. The source build above is the route.
- `build/` holds the paths and objects of whichever side wrote it. Delete it
  when you switch between a native and a container build.

## Run a Cortex-R52 image in QEMU

The `mps3-an536-freertos` board targets QEMU's Arm MPS3-AN536 machine, a
Cortex-R52. It runs inside the container like any emulated board:

```sh
nros setup mps3-an536-freertos      # fetches nano-ros's patched QEMU
nros run <bringup>:<image>          # boots it, with a zenoh router
```

`nros run` starts a zenoh router on `tcp/127.0.0.1:7447` in the container. The
guest reaches it at `10.0.2.2` through QEMU's user network, so a ROS 2 Humble
`ros2 topic echo` in the container with `RMW_IMPLEMENTATION=rmw_zenoh_cpp`
hears the guest's topics.

Homebrew's `qemu` also has the `mps3-an536` machine (`brew install qemu`;
`qemu-system-arm -M help | grep an536`). `nros run` uses the patched QEMU
from the board store, not that one. Timing under QEMU (`-icount
shift=auto`) is not a measurement of real hardware.
