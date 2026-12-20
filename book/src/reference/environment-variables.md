# Environment Variables Reference

<!-- type: reference · level: 3 -->

Set a runtime variable in the shell that starts the program. Set a
build-time knob in the shell before `nros build`, or per image in
`system.toml` (an `[image.<id>] env` row, or the knob-registry table where
the section below says so).

The checkout's `.env` file for in-tree builds: see
[Internals → Build Commands](../internals/dev-env/build-commands.html#the-env-file).

## Runtime Configuration

Read by a Linux or NuttX process. An image with no process environment
(FreeRTOS, ThreadX, Zephyr, bare metal) uses what its `system.toml` states.
When a variable overrides a value the image states, the process warns once,
naming both: `ROS_DOMAIN_ID=7 overrides system.toml's domain_id=42`.

An image with no process environment cannot follow a variable you export, so
`nros build` and `nros configure` say so, once per variable, when one of the
variables below is set in the shell that builds it:

```text
note: ROS_DOMAIN_ID=5 is set in this shell, but image `talker` (board mps2-an385-freertos) has no process environment: it uses system.toml's domain_id=7. Change system.toml to change it.
```

Whether a board's images have an environment is the board descriptor's
`process_env = true | false` under `[board.capabilities]`; left out, the
platform decides (a Linux or NuttX process has one).

| Variable                               | Description                                                     | Default              |
|----------------------------------------|-----------------------------------------------------------------|----------------------|
| `ROS_DOMAIN_ID`                        | ROS 2 domain ID                                                 | `0`                  |
| `NROS_LOCATOR`                         | RMW locator (`tcp/…`, `udp/…`, `serial/…`, or `tls/…`)          | `tcp/127.0.0.1:7447` |
| `NROS_SESSION_MODE`                    | Session mode: `client` or `peer`. A set value wins over the session file's `mode` | `client`             |
| `NROS_RMW`                             | Picks the backend among the ones the image links; compared with the image's `rmw` | the image's `rmw` |
| `NROS_NODE_NAME`                       | Renames the node of an image that states one node, warning once. In an image with several nodes, or one that does not state how many, it is ignored with a notice: name each node in `system.toml` or with a launch remap. Launch remaps written for the stated name still apply | the launch's or the application's name |
| `NROS_NODE_NAMESPACE`                  | Puts every node of the image in this namespace, warning once when a node stated a different one | the launch's namespace |
| `NROS_BRIDGE_<N>_LOCATOR`, `NROS_BRIDGE_<N>_DOMAIN` | The bridge binary: the locator and domain of the bridged `[[domain]]` named `<N>` (upper-cased, other characters as `_`). Warns when it differs from the `[[domain]]`; a domain that is not a number stops the bridge | the `[[domain]]`'s |

See [Linux host](../guide/platforms/linux-host.md) for the warnings
`NROS_NODE_NAME` and `NROS_NODE_NAMESPACE` print in each case.

### Middleware files

| Variable | Backend | What it does |
|---|---|---|
| `ZENOH_SESSION_CONFIG_URI` | zenoh | A zenoh session config file (json5, the file `rmw_zenoh` reads). It replaces the image's baked session file whole; when the image baked one, a warning says so. A value that is not UTF-8 is read as unset |
| `ZENOH_CONFIG_OVERRIDE` | zenoh | Key overrides in `rmw_zenoh`'s syntax, `key/path=json5value` entries separated by `;` (`mode="client";connect/endpoints=["tcp/10.0.0.1:7447"]`). Each entry is read as the same key in a session file would be, a key zenoh-pico cannot take included (refused), and applied over the session file. When it changes a key the image's file states, a warning names the key and the file's value. Its `mode` wins over `NROS_SESSION_MODE`, as in `rmw_zenoh`, where the override is applied last; when the two disagree, a warning names both |
| `CYCLONEDDS_URI` | Cyclone DDS | Cyclone's own configuration. It composes with the image's baked `rmw_config` file: Cyclone applies both, a value the variable sets over the file's, and a list element (such as a peer) appended. When the image baked a file, a warning says the two compose |

> **Retired names, refused at startup**: `ZENOH_LOCATOR` and `ZENOH_MODE`
> are no longer read. Setting either is a startup ERROR naming its
> replacement (`NROS_LOCATOR` / `NROS_SESSION_MODE`) — Rust panics in
> `resolve_hosted` / returns `InitError::RetiredEnvVar` from `nros::init`,
> C / C++ init returns `RCL_RET_INVALID_ARGUMENT` / `NROS_CPP_RET_INVALID_ARGUMENT`
> and logs the reason. Refused rather than ignored: an ignored locator would
> dial the default router and read as "no delivery".
>
> The six `ZENOH_*` variables nano-ros once read are refused the same way,
> where the zenoh session opens, each naming its `ZENOH_CONFIG_OVERRIDE` key:
>
> | Retired | Set instead |
> |---|---|
> | `ZENOH_LISTEN` | `ZENOH_CONFIG_OVERRIDE='listen/endpoints=[...]'` |
> | `ZENOH_MULTICAST_SCOUTING` | `ZENOH_CONFIG_OVERRIDE='scouting/multicast/enabled=...'` |
> | `ZENOH_SCOUTING_TIMEOUT` | `ZENOH_CONFIG_OVERRIDE='scouting/timeout=...'` |
> | `ZENOH_TLS_ROOT_CA_CERTIFICATE` | `ZENOH_CONFIG_OVERRIDE='transport/link/tls/root_ca_certificate=...'` |
> | `ZENOH_TLS_ROOT_CA_CERTIFICATE_BASE64` | `ZENOH_CONFIG_OVERRIDE='transport/link/tls/root_ca_certificate_base64=...'` |
> | `ZENOH_TLS_VERIFY_NAME_ON_CONNECT` | `ZENOH_CONFIG_OVERRIDE='transport/link/tls/verify_name_on_connect=...'` |

### Stock ROS 2 variables

A ROS 2 shell sets variables a nano-ros process either honours, does not
read, or refuses.

| Variable | What nano-ros does |
|---|---|
| `RCUTILS_CONSOLE_OUTPUT_FORMAT` | Honoured by the Linux console (Rust, C and C++): rcutils' tokens `{severity}`, `{name}`, `{message}`, `{file_name}`, `{line_number}`, `{time}`, `{time_as_nanoseconds}` (`{function_name}` is empty, as nano-ros records no function name; `{time}` and `{time_as_nanoseconds}` are the wall clock, seconds since the UNIX epoch as rcutils prints them, where the platform has one, as Linux does, and the board's monotonic clock where it has none). Unset: `[INFO] <logger>: [<stamp>] <message>` |
| `RCUTILS_COLORIZED_OUTPUT` | Honoured by the Linux console: `1` colours each line by severity as rcutils does, `0` never. Unset: no colour |
| `RUST_LOG` | The log level of the `linux` board's stdout sink, Rust road only |
| `ROS_LOCALHOST_ONLY`, `ROS_AUTOMATIC_DISCOVERY_RANGE`, `ROS_STATIC_PEERS` | Not read: discovery scope and peers are the middleware file's (`rmw_config`). Stock ROS 2's own defaults (`ROS_LOCALHOST_ONLY=0`, `ROS_AUTOMATIC_DISCOVERY_RANGE=SUBNET`) say nothing |
| `RMW_IMPLEMENTATION` | Not read: an image links its backends at build time and `NROS_RMW` picks among them. Says so only when it names another backend than the image's (`rmw_zenoh_cpp` on a zenoh image is silent) |
| `ROS_NAMESPACE` | Not read, as stock rcl does not read it; `NROS_NODE_NAMESPACE` is the override |
| `ROS_LOG_DIR`, `ROS_HOME` | Not read: nano-ros writes no log file |
| `RCUTILS_LOGGING_USE_STDOUT`, `RCUTILS_LOGGING_BUFFERED_STREAM` | Not read: one console sink per board |
| `ROS_DISABLE_LOANED_MESSAGES` | Not read (`0`, the stock default, says nothing) |
| `ZENOH_ROUTER_CONFIG_URI` | Not read: a router variable, and nano-ros ships no router |
| `ROS_SECURITY_KEYSTORE`, `ROS_SECURITY_ENCLAVE_OVERRIDE`, `ROS_SECURITY_STRATEGY`, `ROS_SECURITY_ENABLE` | Not read: nano-ros has no SROS2 |
| `ROS_SECURITY_ENABLE=true` with `ROS_SECURITY_STRATEGY=Enforce` | Refused: the process stops before its session opens (Rust panics in `resolve_hosted`, `nros::init` returns `InitError::EnvRefused`, C / C++ init returns an error), naming the variable and what to do, rather than run unsecured while security is enforced |

A variable that is set and not read gets one line, once per process however
many sessions it opens, on logger `nros.env`:
`ROS_LOCALHOST_ONLY is set, but nano-ros does not read it: Discovery scope is the middleware file's (rmw_config).`
A value that is stock ROS 2's own default changes nothing there either and
gets no line, so a sourced ROS 2 Humble shell (`ROS_LOCALHOST_ONLY=0`)
prints nothing.

### TLS Notes

- **POSIX**: requires `libmbedtls-dev` (install it with your host's package manager). File-path and base64 cert loading are both supported, as `transport/link/tls/*` keys of the session file or of `ZENOH_CONFIG_OVERRIDE`.
- **Bare-metal**: only the base64 certificate is supported (no filesystem), stated in the image's session file and embedded at build time.
- The `link-tls` Cargo feature must be enabled on both the example and the `nros` crate.

## Build-Time Configuration

| Variable         | Description                                                                                        | Required                            |
|------------------|----------------------------------------------------------------------------------------------------|-------------------------------------|
| `ZENOH_PICO_DIR` | CMake install prefix for pre-built zenoh-pico (use with `system-zenohpico` feature on `zpico-sys`) | Only with `system-zenohpico`        |
| `ZEPHYR_SDK_INSTALL_DIR` | The Zephyr SDK a Zephyr build uses: its root, the directory holding `sdk_version`. A directory one level above the root, such as the store's version directory, resolves to the SDK inside it, with a status line. A value that names no SDK stops the build, under `nros build` and a plain `west build` alike, and names the directory to set, rather than let CMake take another SDK from its package registry. `nros locate tool zephyr-sdk` prints the pinned SDK's root. | (unset: the pinned SDK in the store) |
| `NROS_EXTRA_BOARD_PATH` | Extra board-search roots (PATH-style `:` separated). Each entry is a directory shaped like `packages/boards/` — subdirs carrying `nros-board.toml` crates or `*/boards/<name>/board.cmake` bundles. Read by the `nros` CLI's board catalog AND `nano_ros_use_board()` (also settable as a CMake cache var there). Board keys stay global: a name found under two roots is an error, never shadowed. | (unset) |
| `NROS_BUILD_ROOT` | One writable directory for the probe-build caches `nros build` keeps, shared by every project that sets it. Unset, each project keeps its own; a build never writes into the installed release. See [one install for several users](../guide/build/install-options.md#one-install-for-several-users-or-a-read-only-one). | (unset) |
| `NROS_PROBE_FAILURE` | What a failed source probe does to `nros build` and `nros configure`. Before a build, `nros` configures the workspace's C and C++ packages once to read their metadata (the source probe). `warn` prints each failure and builds the failed packages' components on default sizes, and the build's last line counts the failures. `refuse` makes any failure an error: set it in CI, where nobody reads a warning. Another value is an error. When no probe in the workspace succeeds, the build stops under either value. | `warn` |

### ARM FVP (`FVP_BaseR_AEMv8R`)

User-provided: nano-ros does not download or distribute the model. Install the
AEMv8-R FVP from Arm (**x86_64 Linux only**), install its runtime dependency
`libatomic1`, then set one of the variables below. See the
[ARM FVP getting-started chapter](../internals/platform/arm-fvp.html) for the
end-to-end build+run walk-through.

| Variable          | Description                                                                          | Default |
|-------------------|--------------------------------------------------------------------------------------|---------|
| `ARMFVP_BIN_PATH` | Directory containing `FVP_BaseR_AEMv8R` (Zephyr-canonical, highest priority).        | (unset) |
| `ARM_FVP_DIR`     | Install root; resolver scans `models/Linux64_GCC-*/` underneath.                     | (unset) |

The model is found in this order: `ARMFVP_BIN_PATH`, `ARM_FVP_DIR`, then
`FVP_BaseR_AEMv8R` on `PATH`. Set `ARMFVP_BIN_PATH` at BUILD time as well as
run time, because Zephyr's `armfvp.cmake` caches the location at configure: a
build directory configured before the model was found caches `ARMFVP-NOTFOUND`
and must be re-configured. `nros doctor` reports whether the model resolves
and through which variable.

Changing how the FVP is resolved or run in the tree: see
[Internals → Zephyr in-tree examples](../internals/platform/zephyr-in-tree.html#arm-fvp-resolution).

### Vendored source trees

You normally set none of these. `nros setup` puts each tree in the shared
store, and every build locates it through one ladder: this
variable, then the project's `[sources]` row in `system.toml`, then a checkout
submodule you are editing, then the store, then the checkout's own copy.
`nros locate <name> --why` prints which rung answered. Set a variable only to
build against a tree of your own; to do that for one project, a `[sources]`
row is the per-project form (it can also replace nano-ros itself — see
[`[sources]`](system-toml.md#sources-build-against-your-own-copy-of-a-tree)).

| Variable                 | Tree                         |
|--------------------------|------------------------------|
| `FREERTOS_DIR`           | FreeRTOS kernel source       |
| `LWIP_DIR`               | lwIP source                  |
| `NUTTX_DIR`              | NuttX RTOS source            |
| `NUTTX_APPS_DIR`         | NuttX apps source            |
| `THREADX_DIR`            | ThreadX kernel source        |
| `NETX_DIR`               | NetX Duo source              |
| `CYCLONEDDS_SOURCE_DIR`  | Cyclone DDS source           |

### Provided resources

A provided resource is a directory nobody can download for you, such as the
sysroot of a device vendor's SDK. It is found through the same ladder with
two rungs: this variable, then the bringup's `[sources]` row in
`system.toml`. There is no store or checkout copy. A build that needs one and
finds neither stops and names both ways to state it.

| Variable                          | Directory                                                             |
|-----------------------------------|-----------------------------------------------------------------------|
| `NROS_SYSROOT_LINUX_AARCH64_MUSL` | The device's sysroot, which a `link = "dynamic"` image on `linux-aarch64-musl` links against |

`FREERTOS_PORT`, `FREERTOS_CONFIG_DIR`, `THREADX_CONFIG_DIR` and
`NETX_CONFIG_DIR` are board facts: each board's `nros-board.toml` states
them, and the build carries them from there. They are not user inputs.

## Buffer Tuning

All optional -- platform-appropriate defaults apply if unset. See
[Configuration](../guide/build/configure-an-image.md) for deployment-scenario
guidance and platform guides for target-specific sizing.

### Zenoh-pico (`NROS_ZENOH_*`)

Each knob here used to be spelled `ZPICO_<X>`. That old spelling is
**retired**: set in the environment or
in an `[image.<id>] env` row, it stops the build with an error naming the
`NROS_ZENOH_*` name to use.

| Variable                           | Description                                            | Default          | Crate          |
|------------------------------------|--------------------------------------------------------|------------------|----------------|
| `NROS_ZENOH_FRAG_MAX_BYTES`              | Max reassembled message size after defragmentation     | `65536` / `2048` | zpico-sys      |
| `NROS_ZENOH_BATCH_UNICAST_BYTES`         | Max unicast batch size before fragmentation            | `65536` / `1024` | zpico-sys      |
| `NROS_ZENOH_BATCH_MULTICAST_BYTES`       | Max multicast batch size                               | `8192` / `1024`  | zpico-sys      |
| `NROS_ZENOH_MAX_PUBLISHERS`             | Max concurrent publishers in zenoh shim                | `8`              | zpico-sys      |
| `NROS_ZENOH_MAX_SUBSCRIBERS`            | Max concurrent subscribers in zenoh shim               | `8`              | zpico-sys      |
| `NROS_ZENOH_MAX_QUERYABLES`             | Max concurrent queryables in zenoh shim                | `8`              | zpico-sys      |
| `NROS_ZENOH_MAX_LIVELINESS`             | Max concurrent liveliness tokens in zenoh shim. DERIVED when the image declares anything: one per node name plus the session's own, one per publisher, subscriber, service server and client, and the parameter and lifecycle families' servers and publisher. A stated value wins. | `16` when nothing is declared | zpico-sys      |
| `NROS_ZENOH_MAX_PENDING_GETS`          | Max concurrent in-flight service calls                 | `4`              | zpico-sys      |
| `NROS_ZENOH_MAX_TL_PUBLISHERS`          | Retention slots for TRANSIENT_LOCAL publishers in the zenoh shim. Each also takes one `NROS_ZENOH_MAX_QUERYABLES` slot: a transient-local publisher declares a queryable so a late joiner can query its last sample. An image whose endpoints are declared DERIVES this (an `action_server` row counts one for its `/status`), and a stated value below the declared demand fails the build naming the knob. | `2` | nros-rmw-zenoh |
| `NROS_ZENOH_TL_RETAIN_BYTES`            | Bytes one retained TRANSIENT_LOCAL sample may hold. A larger publish is SENT but not retained, and says so once at WARN. | `1024` | nros-rmw-zenoh |
| `NROS_ZENOH_TL_RETAIN_DEPTH`            | Samples each TRANSIENT_LOCAL publisher retains and replays, oldest first, to a late joiner. DERIVED from the deepest `KEEP_LAST(N)` a transient-local publisher declares; the publisher is granted and advertises `min(asked, this)`. Must be >= 1. | `1` when nothing is declared | nros-rmw-zenoh |
| `NROS_SUBSCRIBER_BUFFER_BYTES`      | `small` receive-class slot per subscriber in the zenoh shim; the executor arena reads the same name. (`ZPICO_SUBSCRIBER_BUFFER_SIZE` is a dead spelling — nothing reads it.) | `1024` | nros-rmw-zenoh |
| `NROS_ZENOH_SUBSCRIBER_LARGE_BYTES`      | `large` size-class slot, for subscriptions whose type does not fit the small block | `16384` | nros-rmw-zenoh |
| `NROS_ZENOH_SUBSCRIBER_LARGE_THRESHOLD_BYTES`  | The small/large class split: a subscription whose `rx_buffer_hint` exceeds it is served from `large`. The cmake message-bound derivation assumes the shipped value (`NROS_MESSAGE_BOUNDS_DEFAULT_SMALL_CEILING`), so moving it can make a derived class count disagree with runtime routing, which surfaces as a failed `create_subscription`. | `2048` | nros-rmw-zenoh |
| `NROS_ZENOH_PUBLISHER_TX_BUFFER_BYTES`   | Per-publisher TX arena for the zero-copy loan path; costs `NROS_ZENOH_MAX_PUBLISHERS` x this. | `1024` | nros-rmw-zenoh |
| `NROS_ZENOH_MAX_LARGE_SUBSCRIBERS`      | How many `large`-class blocks this image reserves. **`0` is legal**: an image whose subscribed types all fit `NROS_SUBSCRIBER_BUFFER_BYTES` declares 0 and stops paying `RING_DEPTH x LARGE_SIZE` — 65,536 B at the defaults — for a class it never routes into. A hint no class can hold then fails `create_subscription` rather than dropping every sample. **DERIVED, on both lanes** — a Zephyr image gets it from Kconfig's `-1` sentinel, and a cargo image gets it from the build settings `nros build` generates under `build/`, joined over the types the image's components subscribe to. Setting it here still wins. | `2` | nros-rmw-zenoh |
| `NROS_ZENOH_SERVICE_BUFFER_BYTES`        | Per-service-server static buffer in zenoh shim         | `1024`           | nros-rmw-zenoh |
| `NROS_PARAMS_SERVICE_INBOX_BYTES`   | Bytes one request slot holds in the inbox ring of a ROS parameter service queryable (six per node) or a REP-2002 lifecycle one (five per node) -- the BUILTIN family, which the zenoh shim selects by service name. **DERIVED**: with nothing stated, the contract's declared parameters bound it, as the largest request a `set_parameters` over the worst-declared node can produce (672 B on the one reference image, against the transport's 1,024). A contract declaring a string- or array-valued parameter needs the parameter store's capacities to price, which the RMW cannot see, so the shim abstains there and the user-service slot stands. Setting it here still wins. | derived, else `NROS_SERVICE_INBOX_BYTES` | nros-rmw-zenoh |
| `NROS_PARAMS_SERVICE_INBOX_DEPTH`   | Requests one parameter or lifecycle service queryable holds before the newest is dropped. One, because this traffic is one request and one reply from a client that waits (`ros2 param`, rclcpp's `SyncParametersClient`) and a node's services are polled serially in one spin. Raise it to 2 for an image serving a parameter dashboard. Must be >= 1. | `1` | nros-rmw-zenoh |
| `NROS_ZENOH_GET_REPLY_BUFFER_BYTES`         | Stack buffer for service client replies                | `4096`           | zpico-sys      |
| `NROS_ZENOH_GET_POLL_INTERVAL_MS`       | Single-threaded polling interval in `zenoh_shim_get()` | `10`             | zpico-sys      |
| `NROS_NET_MAX_SOCKETS`        | Max concurrent TCP sockets (smoltcp); brokered default. (`ZPICO_SMOLTCP_MAX_SOCKETS` is retired.) | `1` (brokered) | nros-smoltcp |
| `NROS_NET_MAX_UDP_SOCKETS`    | Max concurrent UDP sockets (smoltcp); 1 by default, 4 with the `nros-smoltcp/rtps` feature. (`ZPICO_SMOLTCP_MAX_UDP_SOCKETS` is retired.) | `1` (brokered) | nros-smoltcp |
| `NROS_NET_BUFFER_BYTES`        | Per-socket staging buffer (smoltcp). (`ZPICO_SMOLTCP_BUFFER_SIZE` is retired.)                          | `2048`           | nros-smoltcp  |
| `NROS_NET_CONNECT_TIMEOUT_MS` | TCP connection timeout (smoltcp). (`ZPICO_SMOLTCP_CONNECT_TIMEOUT_MS` is retired.)                      | `30000`          | nros-smoltcp  |
| `NROS_NET_SOCKET_TIMEOUT_MS`  | TCP read/write timeout (smoltcp). (`ZPICO_SMOLTCP_SOCKET_TIMEOUT_MS` is retired.)                       | `10000`          | nros-smoltcp  |

### Zenoh-pico transmit path

Build-time knobs of the zenoh-pico transmit path. The defaults are the
platform's (`[knobs.zenoh] tx_*` in its `nros-platform.toml`, over a built-in
default of off): the `native_sim` board turns batching and split locking on.
`nros knob list --platform <name>` prints the value each one resolves
to and the rung that set it.

| Variable | Image key | Zephyr Kconfig | Meaning | Default |
|---|---|---|---|---|
| `NROS_ZENOH_TX_BATCH` | `[image.<id>.knobs.zenoh] tx_batch` | `CONFIG_NROS_ZENOH_TX_BATCH` | Collect publishes and send one batch per flush | platform's |
| `NROS_ZENOH_TX_BATCH_FLUSH_MS` | `[image.<id>.knobs.zenoh] tx_batch_flush_ms` | `CONFIG_NROS_ZENOH_TX_BATCH_FLUSH_MS` | Flush period (ms): the most a batched sample waits | `50` |
| `NROS_ZENOH_TX_SPLIT_LOCK` | `[image.<id>.knobs.zenoh] tx_split_lock` | `CONFIG_NROS_ZENOH_TX_SPLIT_LOCK` | Send one batch while publishers fill the next; needs batching | platform's |
| `NROS_ZENOH_SUBSCRIBER_RING_DEPTH` | — | — | Samples one subscriber's receive ring holds; a full ring evicts the oldest. Derived from the declared QoS depths when unset | `4` when nothing is declared |

A publisher's `tx_express` QoS flag sends its samples outside the batch.

### XRCE-DDS (`NROS_XRCE_*`)

These are read by `nros-rmw-xrce-cffi`'s build script, either from the
environment or — on Zephyr — from `CONFIG_<name>` in `.config`. They set the
C client's own `#define`s, such as `XRCE_BUFFER_SIZE`. A define is not an
environment variable, so exporting `XRCE_BUFFER_SIZE` has no effect and
reports no error.

| Variable                           | Description                                                                 | Default | Min | Crate         |
|------------------------------------|-----------------------------------------------------------------------------|---------|-----|---------------|
| `NROS_XRCE_BUFFER_BYTES`            | Per-slot receive buffer. See the note below — this is the receive ceiling.   | `1024`  | 64  | nros-rmw-xrce |
| `NROS_XRCE_SUBSCRIBER_RING_DEPTH`  | Queued samples per subscriber                                               | `32`    | 1   | nros-rmw-xrce |
| `NROS_XRCE_MAX_SUBSCRIBERS`        | Max concurrent subscribers. On Zephyr, DERIVED — see below.                 | `8`     | 0   | nros-rmw-xrce |
| `NROS_XRCE_MAX_SERVICE_SERVERS`    | Max concurrent service servers. On Zephyr, DERIVED — see below.             | `4`     | 0   | nros-rmw-xrce |
| `NROS_XRCE_MAX_SERVICE_CLIENTS`    | Max concurrent service clients. DERIVED from the sizing descriptor — see below. | `4`     | 0   | nros-rmw-xrce |
| `NROS_XRCE_STREAM_HISTORY`         | Reliable stream history depth; sizes the per-session output buffer          | `16`    | 4   | nros-rmw-xrce |
| `NROS_XRCE_CUSTOM_TRANSPORT_MTU`   | Custom transport MTU; stream buffers are `MTU x STREAM_HISTORY`             | `4096`  | 128 | nros-rmw-xrce |
| `NROS_XRCE_TRANSPORT_MTU`          | UDP/TCP transport MTU, and the Zephyr default of `CUSTOM_TRANSPORT_MTU`     | `4096` (Zephyr `512`) | 128 | nros-rmw-xrce |
| `NROS_XRCE_SUBSCRIBER_BUFFER_BYTES` | Subscriber ring entry size; derived from the declared subscriptions when unstated (Zephyr: `-1`) | `buffer_bytes`'s | 1 | nros-rmw-xrce |
| `NROS_XRCE_SERVICE_REQUEST_BUFFER_BYTES` | Application service-server request entry size. DERIVED from the declared servers' requests beside the builtin split | `buffer_bytes`'s | 1 | nros-rmw-xrce |
| `NROS_XRCE_SERVICE_REPLY_BUFFER_BYTES`   | Service-client reply slot size. DERIVED from the declared clients' replies | `buffer_bytes`'s | 1 | nros-rmw-xrce |
| `NROS_XRCE_BUILTIN_SERVICE_SERVERS`     | How many service-server slots are the parameter / lifecycle services'. DERIVED beside the total | `0` (no split) | 0 | nros-rmw-xrce |
| `NROS_XRCE_BUILTIN_SERVICE_REQUEST_BUFFER_BYTES` | Request entry size of a builtin-family slot | `buffer_bytes`'s, raised to the parameter request | 1 | nros-rmw-xrce |

Dropping `MAX_SUBSCRIBERS`, `MAX_SERVICE_*` and `SUBSCRIBER_RING_DEPTH` to 1,
`BUFFER_BYTES` to 256, `STREAM_HISTORY` to 4 and `CUSTOM_TRANSPORT_MTU` to 512
takes the session struct from ~390 KB to ~10-20 KB.

Every variable in this table is a knob-registry row, so a project states it
per image as `[image.<id>.knobs.xrce] buffer_bytes = 256` — the name without
`NROS_XRCE_`, lowercased (`max_subscribers`, `max_service_servers`,
`max_service_clients`, `subscriber_ring_depth`, `subscriber_buffer_bytes`,
`service_request_buffer_bytes`, `service_reply_buffer_bytes`, `stream_history`,
`transport_mtu`, `custom_transport_mtu`) — rather than as an `env` row.

#### On Zephyr the three entity caps DERIVE, and the minimum is 0

`CONFIG_NROS_XRCE_MAX_SUBSCRIBERS` and `CONFIG_NROS_XRCE_MAX_SERVICE_SERVERS`
default to `-1`, which means *take the number from the entities this image
declares* (the contract sidecar beside the bringup's launch file, or beside the
bringup's `system.toml` when it has no `launch/`). A listener that declares
one subscription and no service is built with one subscriber slot and zero
service-server slots, which is what took the session struct from 427,968 bytes
to 59,088 on the zephyr cpp listener.
Stating a number in Kconfig or the environment still wins over the derivation,
in both directions.

`CONFIG_NROS_XRCE_MAX_SERVICE_CLIENTS` also defaults to `-1`, and its number
comes from the image's sizing descriptor on every road that writes one: the
declared service clients plus three per action client (`send_goal`,
`cancel_goal`, `get_result`). With no descriptor, or one that does not state
both counts, the crate default of 4 stands.

Zero is a legal, honoured value for all three caps — it is not rounded up to 1.
So creating an entity the image never declared does not truncate silently: the
create fails with `InvalidConfig` and the backend logs which cap it hit, which
knob moves it, and that the count came from the declaration.

`NROS_XRCE_SUBSCRIBER_RING_DEPTH` is deliberately NOT derivable — no inventory
knows how deep a burst a subscriber must survive — but it does have a
Kconfig symbol, and on Zephyr that is the way to set it: a Zephyr cargo build
sees only the knobs `nros_cargo_build.cmake` forwards, and shell exports do
not survive that.

#### `NROS_XRCE_BUFFER_BYTES` is the XRCE receive ceiling

A subscriber's receive ring entry is a fixed `uint8_t data[XRCE_BUFFER_SIZE]`,
so **a subscription's own buffer size cannot raise it**: asking for
`create_subscription_sized::<M, 16384>` still stops at 1024, because the 16384
buffer is the destination of a copy that never happens. A sample that does not
fit is refused on take with `MessageTooLarge`.

The static cost is `XRCE_SUBSCRIBER_RING_DEPTH x XRCE_BUFFER_SIZE` per
subscriber, which is why the default is small — raise it deliberately, and
consider lowering the ring depth at the same time.

A payload at or above the transport MTU (4096) arrives fragmented; the
receive path reads the fragment chain and delivers it whole.

#### Compile-time only (not environment variables)

These are `#define`s in `packages/rmw/xrce/nros-rmw-xrce/src/internal.h` with no
env or Kconfig knob. Changing them means editing that header.

| Define                            | Description                             | Default |
|-----------------------------------|-----------------------------------------|---------|
| `XRCE_ENTITY_CONFIRM_SLICE_MS`    | One listening slice of an entity-create wait (the whole wait is the `xrce.entity_confirm_timeout_ms` knob, 10000 ms) | `1000`  |
| `XRCE_SERVICE_REPLY_TIMEOUT_MS`   | Per-attempt service reply timeout       | `50`    |
| `XRCE_SERVICE_REPLY_TOTAL_MS`     | Total service reply budget              | `5000`  |
| `XRCE_SESSION_FLUSH_TIMEOUT_MS`   | Session flush timeout                   | `100`   |
| `XRCE_SESSION_CREATION_RETRIES`   | Session creation retries                | `3`     |
| `XRCE_MAX_PENDING_REPLIES`        | In-flight service replies               | `4`     |
| `XRCE_SERVICE_REQUEST_RING_DEPTH` | Queued service requests per server      | `4`     |
| `XRCE_DEFAULT_AGENT_PORT`         | Default agent port                      | `2018`  |
| `XRCE_SESSION_PROBE_MS`           | Silence before the backend asks the Agent whether it still holds the session; `0` turns the check off | `1000`  |

### CMake cache variables

For a CMake project that adds nano-ros with `add_subdirectory` and has no
`system.toml`. Set them before `add_subdirectory`. In a nano-ros workspace the
generated root sets them from the image, and none is yours to set.

| Variable | Default | Values |
| --- | --- | --- |
| `NROS_PLATFORM` | `posix` | `posix`, `freertos`, `nuttx`, `threadx` (also the legacy `freertos_armcm3`, `nuttx_armv7a`, `threadx_linux`, `threadx_riscv64`). `esp_idf` is refused |
| `NROS_BOARD` | (unset) | required for `threadx`: `threadx-linux` or `rv-virt-threadx` |
| `NROS_RMW` | `zenoh` | `zenoh`, `dds`, `xrce`, `cyclonedds` |
| `NROS_ROS_EDITION` | `humble` | `humble`, `iron`, `jazzy` |
| `NROS_FEATURES` | (empty) | extra cargo features for the Rust build, such as `rosout` |
| `NROS_SKIP_BOOTSTRAP` | `OFF` | `ON` skips the configure-time source bootstrap of a checkout; an installed SDK takes its sources from `nros setup` |
| `NROS_CARGO_PROFILE` | derived from `CMAKE_BUILD_TYPE` | the cargo profile for the Rust half; see [Build profiles](../guide/build/build-profiles.md) |

### Binary size (embedded)

Carried in the image's generated `[env]`, from the board's `[knobs]` or your
environment; a value you export wins.

| Variable | Default | Effect |
| --- | --- | --- |
| `NROS_LINK_IP` | on | `0` on a serial-only image drops zenoh-pico's TCP and UDP link code and, with `--gc-sections`, the smoltcp platform code |
| `NROS_ZENOH_NO_SMOLTCP` | off | `1` skips the smoltcp glue on bare metal |
| `NROS_MEMORY_HEAP_BYTES` | per platform crate | bare-metal static heap, in bytes (`memory.heap_bytes`); see [Build outputs](build-outputs.md#measured-footprint) |

### Logging

Also stated as `[knobs.log] <key>` on a board, `[image.<id>.knobs.log] <key>`
on an image, or `CONFIG_<knob>` on Zephyr.

| Variable | Key | Default | What it sizes |
| --- | --- | --- | --- |
| `NROS_LOG_MAX_LEVEL` | `max_level` | `trace` | compile-time ceiling: `trace`, `debug`, `info`, `warn`, `error`, `fatal`, `off`, or `0`–`6` |
| `NROS_LOG_BUFFER_BYTES` | `buffer_bytes` | 256 (128–4096) | the per-call formatting buffer, and the message in each early and `/rosout` slot |
| `NROS_LOG_EARLY_RECORDS` | `early_records` | 4 (0 = drop, counted) | records held before `init` installs the sinks |
| `NROS_LOG_ROSOUT_RECORDS` | `rosout_records` | 16 | the `/rosout` queue |
| `NROS_LOG_DYNAMIC_LOGGERS` | `dynamic_loggers` | 16, 32 on Linux hosts (0 = lookup only) | loggers created at run time |

### Core (`NROS_*`)

| Variable                        | Description                                                                              | Default | Crate       |
|---------------------------------|------------------------------------------------------------------------------------------|---------|-------------|
| `NROS_EXECUTOR_MAX_CBS`         | Max executor callback slots (compile-time fixed array size)                              | `4`     | nros-node   |
| `NROS_EXECUTOR_ARENA_BYTES`      | Executor arena size in bytes (compile-time fixed array size)                             | `4096`  | nros-node   |
| `NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES` | Default subscription/service buffer size (bytes)                                         | `1024`  | nros-node   |
| `NROS_MAX_CONCURRENT_GOALS`     | Max concurrent goals per action server (compile-time constant, not env-var configurable) | `4`     | nros-c      |
| `NROS_PARAMS_MAX_PARAMETERS`           | Max parameters in parameter server                                                       | `32`    | nros-params |
| `NROS_PARAMS_MAX_NAME_BYTES`       | Max parameter name length                                                                | `64`    | nros-params |
| `NROS_PARAMS_MAX_STRING_VALUE_BYTES`     | Max string parameter value length                                                        | `256`   | nros-params |
| `NROS_PARAMS_MAX_ARRAY_LEN`            | Max bool, integer or double array parameter length                                       | `32`    | nros-params |
| `NROS_PARAMS_MAX_STRING_ARRAY_LEN`     | Max string-array parameter length, in elements                                           | `32`    | nros-params |
| `NROS_PARAMS_MAX_BYTE_ARRAY_BYTES`       | Max byte array parameter length                                                          | `256`   | nros-params |
| `NROS_PARAMS_MAX_DESCRIPTION_BYTES` | Max parameter description length; longer is truncated and logged, 0 = none (max 256). Unset, a workspace image whose every node was probed by `nros configure` gets the longest description its code sets (at least 16) | `256`   | nros-params |

## Design background

- [RFC-0103: one owner per fact](https://github.com/nano-ros-project/nano-ros/blob/main/docs/design/0103-one-owner-per-fact.md) — the one source-location ladder, the `NROS_<ID>` knob spelling, and knob-registry rows
