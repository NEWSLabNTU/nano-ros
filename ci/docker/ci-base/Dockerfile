# nano-ros CI base image (Phase 196.9).
#
# The stable, heavy provisioning every host/per-platform CI lane re-installs each
# run — ROS 2 Humble (base image, for the interface codegen's AMENT lookup) + the
# host build tools (cmake/ninja/dtc/gperf, uv, just, rustup + cross targets) +
# the arm cross-compiler. NOT baked: the `nros` CLI (released binary, version-
# pinned, fetched per-run via install.sh) or any board SDK/source (provisioned
# per-run by `nros setup`, the way a user does).
#
# Sibling of the zephyr CI image, which carries the ~1 GB Zephyr SDK layer. NOTE
# they are SIBLINGS, not parent/child: `ci/docker/zephyr-ros/Dockerfile` is
# `FROM ros:humble-ros-base` itself and inherits NOTHING from this file. This
# header used to claim it was `FROM` this one, which is how a fix landing here
# could look like it covered both (issue 0866). A change to the shared base
# environment still has to be made in BOTH — EXCEPT for the apt closure, which
# is no longer duplicated: `ci/docker/apt-packages.txt` is one list both images
# COPY and install, because the hand-mirrored halves had drifted by `unzip` and
# `python3-tomli` and that drift is what emptied every scheduled lane of its
# verdict (issues 1359, 1364; phase-466). `platform-ci.yml` + `host-unit-
# tests` run their cells in this image — no per-cell `setup-ros` / apt / tool
# installs, and the AMENT/ROS gap that fails `nros generate-rust` is closed.
#
# Build/publish via the `ci-base` job in .github/workflows/publish.yml →
#   ghcr.io/nano-ros-project/nano-ros-ci:humble  (tag = ROS distro; bump = new tag)
FROM ros:humble-ros-base

ENV DEBIAN_FRONTEND=noninteractive

# ---- ROS 2 environment, baked (issue 0866) --------------------------------
#
# The image HAS ROS; what it lacked was ROS's ENVIRONMENT. `ros:*` images ship
# `/ros_entrypoint.sh`, which sources `setup.bash` — but GitHub Actions runs a
# job's steps directly and does NOT use the image's ENTRYPOINT, so every `just`
# invocation in these lanes ran with `AMENT_PREFIX_PATH` unset and ROS's
# site-packages off `PYTHONPATH`.
#
# `ROS_DISTRO=humble` IS set by the base image, so "is ROS here?" probes that
# read only that variable answered YES while nothing else was wired — which is
# how this stayed invisible.
#
# What it broke: `scripts/cyclonedds/msg_to_cyclone_idl.py` resolves ROS's stock
# `rosidl_adapter`, and requires not just the directory but that a subprocess
# can `import rosidl_adapter`. Measured in this exact image:
#
#     $ docker run --entrypoint bash ros:humble-ros-base \
#         -c 'python3 -c "import rosidl_adapter"'
#     ModuleNotFoundError: No module named 'rosidl_adapter'
#
# which is verbatim the failure that script's own comment predicts for "a host
# with ROS installed but not sourced through to the nested cmake/ninja
# invocation". Every cold cyclonedds build in CI died on it
# (`check-rmw-cyclonedds` → `AddTwoInts.idl` Error 1).
#
# Baked as ENV rather than sourced per-lane so it reaches EVERY process without
# each workflow, recipe and nested build remembering to source it — the
# propagation this exact bug is about. Values captured from
# `. /opt/ros/humble/setup.bash` in this image, not hand-written:
#
#     docker run --entrypoint bash ros:humble-ros-base -c \
#       'env|sort >/tmp/a; . /opt/ros/humble/setup.bash; env|sort >/tmp/b; diff /tmp/a /tmp/b'
#
# `LD_LIBRARY_PATH` names the arch triplet because setup.bash does; these lanes
# run on x86_64 runners. `PATH` is extended here and the Rust block below
# prepends to it, so cargo still wins.
#
# CAVEAT: this is a SNAPSHOT of what sourcing produces for THIS package set. It
# holds for anything installed into the single `/opt/ros/humble` prefix (the apt
# packages below are), but a ROS package that installs to a DIFFERENT prefix, or
# one whose own setup extends these variables further, would need this block
# updated — `ros-humble-rmw-zenoh-cpp` adding
# `<prefix>/opt/zenoh_cpp_vendor/lib` to `LD_LIBRARY_PATH` is the case issue
# 0774 is about. Re-run the capture command above after changing the ROS package
# set rather than assuming. (It has happened: adding ros-humble-rmw-zenoh-cpp
# put `zenoh_cpp_vendor/lib` FIRST, re-captured 2026-10-02. Without it the
# router's SONAME lookup takes whatever libzenohc the loader finds -- 0774.)
ENV AMENT_PREFIX_PATH=/opt/ros/humble \
    LD_LIBRARY_PATH=/opt/ros/humble/opt/zenoh_cpp_vendor/lib:/opt/ros/humble/lib/x86_64-linux-gnu:/opt/ros/humble/lib \
    PYTHONPATH=/opt/ros/humble/lib/python3.10/site-packages:/opt/ros/humble/local/lib/python3.10/dist-packages \
    ROS_VERSION=2 \
    ROS_PYTHON_VERSION=3 \
    ROS_LOCALHOST_ONLY=0
ENV PATH=/opt/ros/humble/bin:$PATH

# The apt closure EVERY image installs, from the one list (phase-466). Its own
# header says what belongs there; the short version is "a package the REPO needs
# on any host", as against the per-image extras below.
COPY ci/docker/apt-packages.txt /opt/nros-ssot/ci/docker/apt-packages.txt
# NOT a pipe into `xargs -r`: Docker's default shell is `sh -c` with no
# `pipefail`, so a `sed` that failed would leave `xargs -r` a silent no-op and
# the image would build clean with NOTHING installed -- which is the exact
# shape of the defect this file exists to remove, one layer down. `set -e`
# aborts on the failed assignment instead, and the word count refuses a list
# that has gone empty or garbled: a step that cannot fail is not a step.
RUN set -eu; \
    pkgs="$(sed -e 's/#.*//' /opt/nros-ssot/ci/docker/apt-packages.txt)"; \
    n="$(echo $pkgs | wc -w)"; \
    if [ "$n" -lt 10 ]; then echo "apt-packages.txt yielded only $n package(s)" >&2; exit 1; fi; \
    echo "shared apt closure ($n): $(echo $pkgs)"; \
    apt-get update; \
    apt-get install -y --no-install-recommends $pkgs; \
    rm -rf /var/lib/apt/lists/*

# ci-base's OWN packages — the ones the zephyr image has no use for. A name here
# that is ALSO in the shared list is refused by `check-ci-image-apt-packages`:
# restating a shared package privately is how two lists come back.
#
# The arm cross-compiler (the setup-time zenoh-pico build +
# freertos/nuttx/threadx/qemu cross builds need it on PATH before `nros setup`
# provisions the index toolchain), the QEMU runtime libs, and the tooling the
# host gates run.
RUN apt-get update && apt-get install -y --no-install-recommends \
        lld \
        gcc-arm-none-eabi gcc-riscv64-unknown-elf picolibc-riscv64-unknown-elf \
        libnewlib-arm-none-eabi libstdc++-arm-none-eabi-newlib \
        `# ^ the ARM cross compiler's LIBC and libstdc++. Debian ships these` \
        `# separately from gcc-arm-none-eabi, and RISC-V got` \
        `# picolibc-riscv64-unknown-elf while ARM got nothing — so the ARM` \
        `# toolchain could compile only freestanding code. Two gates paid for` \
        `# it: check-sched-dim-arms(freertos) died on "string.h: No such file` \
        `# or directory" and FAILED the merge group, while` \
        `# cross_libc_precedence_gate SKIPPED with "no usable libstdc++" —` \
        `# one absent package, one hard red and one silent coverage hole.` \
        kconfig-frontends socat parallel flex bison \
        libslirp0 libpixman-1-0 \
        libmbedtls-dev \
        clang \
        `# ^ NOT clang-format (that is pinned separately by just setup-clang-` \
        `# format). api-parity extracts OUR C and C++ surface by running` \
        `# clang -Xclang -ast-dump=json over the public headers, so without` \
        `# the compiler that gate cannot run in this container at all --` \
        `# which is why check-api-parity is today the only ci-gate step run` \
        `# by NO workflow, on any event. That is how phase-421's two` \
        `# serialization_format accessors landed unledgered.` \
        ros-humble-rmw-cyclonedds-cpp \
        `# ^ the STOCK Cyclone RMW the interop cells talk to. ros-base does` \
        `# not carry it: rmw-implementation depends on "rmw-fastrtps-cpp |` \
        `# rmw-cyclonedds-cpp | rmw-connextdds" and apt takes the first, so` \
        `# /opt/ros/humble/lib had librmw_fastrtps_cpp.so and nothing else.` \
        `# check-rmw-cyclonedds's two ros2 cells (ros2_pubsub_e2e,` \
        `# ros2_srv_e2e) then failed on EVERY host-tests run that reached` \
        `# them -- the ros2 peer died in rcl on "librmw_cyclonedds_cpp.so:` \
        `# cannot open shared object file" and the cells spent 126 s and` \
        `# 600 s on deadlines. Same package docker/ros-editions installs.` \
        `# Installs into /opt/ros/humble only; its hooks touch only` \
        `# AMENT_PREFIX_PATH and PATH, so the ENV snapshot above holds.` \
        ros-humble-demo-nodes-cpp \
        `# ^ the stock add_two_ints_server ros2_srv_e2e's B.2 sub-case calls` \
        `# (nros client -> stock server). Without it B.2 printed "SKIP" and` \
        `# the cell still passed, so that direction had never run in CI.` \
        ros-humble-examples-rclcpp-minimal-action-server \
        `# ^ the stock Fibonacci action server ros2_action_e2e's two n2r` \
        `# cells drive (issue 1685): a separate package from the distro and` \
        `# the RMW, so without it both cells were capability skips on every` \
        `# host-tests run and check-skip-budget refused them as undeclared.` \
        ros-humble-rmw-zenoh-cpp \
        `# ^ the ROUTER (rmw_zenohd) and the stock zenoh RMW. We ship no` \
        `# router (RFC-0075): nros_zenohd_bin resolves rmw_zenohd under` \
        `# AMENT_PREFIX_PATH. phase-475's census measured 32 nros-tests` \
        `# targets skipping in this image for its absence alone. Unlike the` \
        `# two above it EXTENDS LD_LIBRARY_PATH (zenoh_cpp_vendor) -- issue` \
        `# 0774 -- so the ENV snapshot above was re-captured with it in.` \
    && rm -rf /var/lib/apt/lists/*

# The Zephyr 3.7 line's Python tools, the same pinned set the sibling
# `zephyr-ros` image installs. Issue 1651: host-tests' integration job now runs
# `just setup tier1`, whose modules include `zephyr`, in THIS image — and the
# first run stopped in `just zephyr setup` on `python-deps: MISSING for west,
# zephyr-build` (run 37547660332), because only the Zephyr image carried them.
# Same source, same gate: `scripts/check-python-deps.py`'s `west` +
# `zephyr-build` groups, held against BOTH Dockerfiles by
# `scripts/check-ci-image-python-deps.py`.
RUN pip3 install --no-cache-dir \
        west==1.2.0 \
        pyelftools==0.31 \
        PyYAML==6.0.2 \
        pykwalify==1.8.0 \
        packaging==24.2 \
        jsonschema==4.23.0 \
    && python3 -c 'import west, elftools, yaml, pykwalify, packaging, jsonschema' \
    && west --version

# uv (Python 3.12 venvs) + just (recipe runner) via their canonical installers.
# PINNED, not latest. Both were `curl | sh` fetching whatever was current at
# image-build time, so two rebuilds of the "same" image could ship different
# build tooling with no signal — the floating half of the drift axis in
# `docs/development/ci-image-provisioning.md`. The versions here are the ones
# running on the reference dev host, so CI and a developer's tree agree.
#
# Bump deliberately, and bump the image tag with it (see `publish.yml`): the tag
# encodes what is baked precisely so a bump cannot be silent.
#
# `just` comes from `scripts/ci/install-just.sh` (issue 1760), the same script
# the bare-runner `probe.yml` jobs use: its pin and SHA-256 live there, once,
# and it fetches the release asset from github.com with `--retry-all-errors`
# rather than piping `just.systems/install.sh`.
ARG UV_VERSION=0.12.5
RUN curl -LsSf "https://astral.sh/uv/${UV_VERSION}/install.sh" \
        | env UV_INSTALL_DIR=/usr/local/bin sh \
    && uv --version | grep -q "$UV_VERSION"
COPY scripts/ci/install-just.sh /opt/nros-ssot/scripts/ci/install-just.sh
RUN bash /opt/nros-ssot/scripts/ci/install-just.sh --to /usr/local/bin

# Rust toolchain + the cross targets the platforms build for. Pinned to a fixed
# root on PATH for all users (so in-container jobs need no per-cell rustup).
ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo
ENV PATH=/usr/local/cargo/bin:$PATH
# The PINNED toolchains, baked — every channel any tracked `rust-toolchain.toml`
# names, with the components and targets those files declare (issue 1868).
#
# This used to bake a floating `stable` plus the nightly, while the root
# `rust-toolchain.toml` pins `1.99.0` and `nros-verification` pins `1.93.0`. So
# neither pinned channel was in the image unless `stable` happened to equal one,
# and the rustup proxy downloaded it at the first `cargo` of a merge-gating job:
# `channel-rust-1.99.0.toml.sha256` failed `setup-cli` and ejected a batch,
# `channel-rust-1.93.0` failed `leaf-lockfiles`. A gate's verdict depended on
# static.rust-lang.org being up at that moment.
#
# `config/rust-toolchains.txt` is DERIVED from the toolchain files
# (`scripts/gen-rust-toolchains.py`; gate `check-rust-toolchains-list`), so a pin
# bump that forgets it fails before it merges, and the bump republishes this
# image on merge (the list is in `publish.yml`'s filter and content tag). Line 1
# is the root channel and becomes the default. The same installer runs before
# every gate fan-out, where on this image it finds nothing missing and makes no
# request.
#
# Baking the full set also keeps the anti-race property the old comment named:
# rustup auto-installs any declared component/target on first use, and under a
# parallel fan-out that races on /usr/local/rustup/downloads.
COPY config/rust-toolchains.txt /opt/nros-ssot/config/rust-toolchains.txt
COPY scripts/lib/install-rust-toolchains.sh /opt/nros-ssot/scripts/lib/install-rust-toolchains.sh
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path \
        --default-toolchain none \
    && bash /opt/nros-ssot/scripts/lib/install-rust-toolchains.sh --set-default \
    && rustup target add \
        x86_64-unknown-none armv7a-none-eabi armv7r-none-eabihf aarch64-unknown-none \
        thumbv7m-none-eabi thumbv7em-none-eabi thumbv7em-none-eabihf \
        riscv32imc-unknown-none-elf riscv64imac-unknown-none-elf riscv64gc-unknown-none-elf

# cargo-nextest at the INDEX's pin (phase-543 W0). This was a bare
# `cargo install cargo-nextest --locked`, i.e. whatever crates.io had the day the
# image was built, while `[tool.cargo-nextest]` pinned 0.9.143 and
# `.config/nextest.toml` is version-sensitive (issue 0743). `index_tool.py`
# installs the row's prebuilt for this host, checks its sha256, and needs no
# `nros` CLI, which the gate runner never has. It reads `config/ci-base-tools.toml`,
# the index rows this image bakes (generated; gate `ci-base-tools`), so an edit
# to any other index row does not rebuild the image.
COPY config/ci-base-tools.toml /opt/nros-ssot/config/ci-base-tools.toml
COPY scripts/lib/index_tool.py scripts/lib/index_packages.py /opt/nros-ssot/scripts/lib/
RUN python3 /opt/nros-ssot/scripts/lib/index_tool.py install cargo-nextest --prefix /usr/local \
        --index /opt/nros-ssot/config/ci-base-tools.toml \
    && cargo-nextest nextest --version

# phase-489 W13 — pinned ninja 1.13.2 and GNU make 4.4.1 at the INDEX's pins,
# from the same generated rows. These are the two halves of one FIFO jobserver
# token pool (make 4.4 serves it, ninja 1.13 joins it); the apt make 4.3 and
# ninja 1.10 can do neither. ninja is the row's prebuilt; make ships no
# prebuilt, so it is built here once from `[tool.make.source]` (tarball +
# sha256; ~12 s). Under `/usr/local`, ahead of the apt copies on PATH, and
# `nros_pinned_make` / `nros_pinned_ninja` accept them by the rows' smoke
# probes. The smoke runs below are this layer's proof that they landed.
RUN python3 /opt/nros-ssot/scripts/lib/index_tool.py install ninja --prefix /usr/local \
        --index /opt/nros-ssot/config/ci-base-tools.toml \
    && python3 /opt/nros-ssot/scripts/lib/index_tool.py install-source make --prefix /usr/local \
        --index /opt/nros-ssot/config/ci-base-tools.toml \
    && make --version | head -1 | grep -F 'GNU Make 4.4.1' \
    && ninja --version | grep -Fx 1.13.2

# ...and then every target the tree DECLARES, read from the SSoT rather than
# hand-listed. Issue 0833 split this list into `config/rust-targets.txt`
# because two hand-written copies had drifted; this image was a THIRD copy and
# had drifted the same way -- it never gained `armv8r-none-eabihf`, so
# `check-tier-preconditions` failed on every container job that ran a tier.
#
# Additive on purpose: the list above carries targets the SSoT does not
# declare, and dropping them here would be a silent capability loss. The rows
# below can only add. `scripts/lib/rust-targets.sh` is the one parser (it
# locates the list relative to itself, hence the mirrored paths).
COPY scripts/lib/rust-targets.sh /opt/nros-ssot/scripts/lib/rust-targets.sh
COPY config/rust-targets.txt     /opt/nros-ssot/config/rust-targets.txt
RUN . /opt/nros-ssot/scripts/lib/rust-targets.sh \
    && nros_rust_targets rustup | xargs -r rustup target add

# sccache — the compiler cache the justfile ALREADY wires: `RUSTC_WRAPPER` is
# `command -v sccache || true`, so every `just` recipe picks it up the moment
# the binary is on PATH, and no workflow needs to opt in.
#
# BAKED, not installed per run: `nros setup --tool sccache` builds it from
# source (vendored-openssl), which is minutes on a cold runner and would cost
# more than it saves. The prebuilt release tarball is the same 0.17.0 the
# `[tool.sccache]` index row pins — keep the two in lockstep.
#
# issue 0874 — 0.8.2 (2024-09-28) predates GitHub's Actions Cache v2, which
# replaced the v1 service on 2025-02-01. Its GHA backend asks for the retired
# `ACTIONS_CACHE_URL` and fails permanently; because sccache is the
# `RUSTC_WRAPPER`, that failed every `rustc` rather than merely losing a cache,
# and took down `main` plus every open PR. ghac v2 landed in sccache 0.10.0
# ("Bump opendal to 0.52 to support ghac v2") and moved to v4 in 0.11.0, so the
# floor is 0.10.0 and this takes the current release.
#
# Why sccache rather than caching `target/`: it is CONTENT-hashed, so a restored
# cache cannot make a stale artifact read as fresh. Restoring a `target/` dir
# into a fresh checkout gives artifacts mtimes newer than their sources, which
# is exactly the museum-binary class CLAUDE.md's fixture-mtime treadmill
# describes. Content addressing sidesteps it entirely.
ARG SCCACHE_VERSION=0.17.0
RUN set -eux; \
    arch="$(dpkg --print-architecture)"; \
    case "$arch" in \
        amd64) target="x86_64-unknown-linux-musl" ;; \
        arm64) target="aarch64-unknown-linux-musl" ;; \
        *) echo "unsupported arch: $arch" >&2; exit 1 ;; \
    esac; \
    url="https://github.com/mozilla/sccache/releases/download/v${SCCACHE_VERSION}/sccache-v${SCCACHE_VERSION}-${target}.tar.gz"; \
    curl -fsSL "$url" -o /tmp/sccache.tar.gz; \
    tar -xzf /tmp/sccache.tar.gz -C /tmp; \
    install -m0755 "/tmp/sccache-v${SCCACHE_VERSION}-${target}/sccache" /usr/local/bin/sccache; \
    rm -rf /tmp/sccache.tar.gz "/tmp/sccache-v${SCCACHE_VERSION}-${target}"; \
    sccache --version

# The pinned nightly (tools/rust-toolchain.toml) is installed above, from the
# list, WITH its declared components; this adds the cross targets the fixture
# builds need on it (esp32 `-Z build-std` for riscv32imc, `-Z emit-stack-sizes`,
# nightly-only target adds). The channel is READ from the list, so a nightly
# bump moves no line here.
RUN nightly="$(awk -F'\t' '$1 ~ /^nightly-/ {print $1; exit}' /opt/nros-ssot/config/rust-toolchains.txt)" \
    && [ -n "$nightly" ] \
    && rustup +"$nightly" target add \
        x86_64-unknown-none armv7a-none-eabi armv7r-none-eabihf aarch64-unknown-none \
        thumbv7m-none-eabi thumbv7em-none-eabi thumbv7em-none-eabihf \
        riscv32imc-unknown-none-elf riscv64imac-unknown-none-elf \
    && . /opt/nros-ssot/scripts/lib/rust-targets.sh \
    && nros_rust_targets rustup | xargs -r rustup +"$nightly" target add

# bindgen-cli — what `check-abi-bindings` needs to have an opinion at all.
#
# Issue 1464: `bindgen` was in NEITHER CI image, so that gate reported
# `[SKIPPED] abi-bindings: bindgen-cli not installed` in every lane, on every
# event. The skip's SHAPE was right (it goes through `nros_check_skip`, which is
# issue 1043's third outcome working as designed) and nothing else answered the
# question — so the committed bindgen output under `packages/rmw/cffi/`,
# `packages/platform/nros-platform-cffi/` and `packages/boards/nros-board-cffi/`
# had never been verified by CI. That is issue 1226's shape one lane over: a gate
# that WORKS is not a gate that RUNS.
#
# This image is the right place because `check-fast` — where the gate lives —
# runs here on both merge-gating events, and the marginal cost is small against
# what is already baked: one `cargo install` (~100 crates, next to the
# `cargo-nextest` one above) and an 8.6 MB binary in an 8.1 GB image. A dedicated
# lane would pay that install PER RUN instead of once per image.
#
# libclang: already here and NOT an extra package. bindgen `dlopen`s
# `libclang.so.1` at run time (it has no `DT_NEEDED` on it), and `clang` — added
# above for `check-api-parity` — pulls `libclang1-14`. Measured in this image:
# `/usr/lib/x86_64-linux-gnu/libclang-14.so.1` is present. Also measured: the
# generated bytes do not depend on the libclang major (12 and 14 produce all
# three files byte-identical), so the apt-pinned clang is not a second moving
# input beside the bindgen pin.
#
# The VERSION is `BINDGEN_PIN` in `scripts/gen-abi-bindings.sh`, and no gate
# holds the two in lockstep because the script itself already does: it refuses to
# run when `bindgen --version` differs from its pin, naming the drift
# ("output would drift; reinstall the pin"). A wrong number here is therefore a
# loud, correctly-diagnosed failure, not a bindings diff blamed on the headers.
ARG BINDGEN_VERSION=0.72.1
RUN cargo install bindgen-cli --locked --version "$BINDGEN_VERSION" \
    && bindgen --version | grep -q "bindgen $BINDGEN_VERSION"

# git-as-root in CI containers: avoid "dubious ownership" on the checkout + the
# source submodules `nros setup` provisions.
RUN git config --system --add safe.directory '*'
