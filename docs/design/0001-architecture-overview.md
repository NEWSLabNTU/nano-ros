---
rfc: 0001
title: "nano-ros Architecture Overview"
status: Stable
area: runtime-api
since: 2026-03
last-reviewed: 2026-11-13
implements-tracked-by: [phase-321]
supersedes: []
superseded-by: null
---

# nano-ros Architecture Overview

nano-ros is a lightweight ROS 2 client library for embedded real-time systems. It runs on bare-metal, FreeRTOS, NuttX, ThreadX, and Zephyr — as well as Linux/POSIX — with full `no_std` support throughout the core stack.

This document presents the overall nano-ros architecture: the layered crate structure, RMW abstraction, executor model, board crates, and how everything composes at compile time.

## Directory map

The layer map below this section is four mermaid diagrams, and a diagram cannot be grepped, read
in a diff, or checked by a gate. This table is the textual answer — added by issue 1211, which
found CLAUDE.md and ARCHITECTURE §1 both naming four `packages/` directories that do not exist
while omitting four that do, so a reader following the pointer from one to the other to here got
three stale answers and no authoritative list.

| directory | holds | note |
| --- | --- | --- |
| `packages/api/` | `nros`, `nros-c`, `nros-cpp` | the three user-facing language surfaces |
| `packages/boards/` | `nros-board-*` | the RMW × platform selection point (RFC-0012) |
| `packages/cli/` | the `nros` CLI, the `colcon-nano-ros` plugin, orchestration | a **sub-workspace**, own `Cargo.toml`/`Cargo.lock`; `just setup-cli` builds it |
| `packages/core/` | the crates that must run with no OS, plus `nros-rmw-abi` | membership is derived, not listed — see below |
| `packages/drivers/` | `packages/drivers/{can,ipc,net,serial}/` | split by what a crate talks to; members per category in `packages/drivers/README.md` |
| `packages/interfaces/` | pre-generated core msg packages | committed under `nros-`-prefixed names; the one `generated/` tree that IS tracked |
| `packages/platform/` | `nros-platform-*` | six of the RTOS ports are pure C, with no `Cargo.toml` |
| `packages/reference/` | reference / comparison material | |
| `packages/rmw/` | `packages/rmw/{bridge,cffi,cyclonedds,local,metadata,transport-callbacks,uorb,xrce,zenoh}/` | the three transports that used to be `packages/{zpico,xrce,dds}/` |
| `packages/runners/` | `nros-extension`, and the first-party runner packages (`nros_runner_*`) | a **sub-workspace**, own `Cargo.toml`/`Cargo.lock`, host tools (RFC-0119 D5); `just setup-cli` builds it |
| `packages/testing/` | `nros-tests`, `nros-bench`, `nros-smoke`, `nros-build-profile` | |
| `packages/tooling/` | `nros-build-*`, `nros-cc-flags`, `nros-zephyr-build`, … | build-support crates for this repo |
| `packages/verification/` | Kani / Verus harnesses | |

Two of the directories in the old list are gone rather than renamed: `packages/codegen` was
retired into `packages/cli/`, and `packages/{zpico,xrce,dds}` collapsed into `packages/rmw/`. The
list in CLAUDE.md and ARCHITECTURE §1 is now gated against `ls packages/` by
`check-package-directories`.

**"Core" is a property, not a directory listing.** A core crate is one that must compile for a
target with no operating system and no standard library; `packages/core/` is its home, and
membership is DERIVED from that directory with a per-crate `host-only` / `proc-macro` opt-out
rather than enumerated anywhere. `scripts/lib/core_crates.py` is the single implementation and
prints the current answer when run directly; ARCHITECTURE §2 "What core means" is the normative
statement, including the rulings on `nros-rmw-abi` (no Rust, correctly placed), `nros-macros` and
`nros-orchestration-ir` (host, correctly placed).

The layers as data are `config/layer-map.toml`: a layer per directory, plus per-crate overrides
that each give a reason. `just check layer-dependencies` (GL-0016) fails on any dependency that
points to a higher layer. A proc-macro's own dependencies are judged from the host layer,
because the macro runs in the compiler and none of them reach an image.

The diagrams below group crates by LAYER, and a layer does not always match a directory:
`nros-rmw-cffi` (`packages/rmw/cffi/`) and `nros-c` (`packages/api/nros-c/`) are drawn inside the
core stack because that is where they sit in the dependency order, not because they live in
`packages/core/`.

## Crate names

A crate's name should say what it is, and its directory should carry the same name. Issue #6845's
audit found names that said something else (`nros-zephyr-build` is the configuration-knob registry
every build reads, not a Zephyr build driver; `cargo-nano-ros` is a library, not a cargo
subcommand) and directories that differed from the crate they hold.

**Directory = crate name.** A crate's directory is named exactly as its `[package] name`, and a
Python package's directory as its distribution name. `check-package-directories` enforces it; its
exception list names every crate that does not conform yet, each with the issue that renames it or
the reason it stays.

**One meaning per suffix.** For a new crate, pick the suffix by this table; if none fits, use no
suffix and let the stem say it.

| Suffix | Means | Examples |
| --- | --- | --- |
| `-sys` | raw bindings to a C library we do not own; nothing else in the crate | `zpico-sys`, `cyclonedds-sys` |
| `-cffi` | the Rust side of a C ABI that nano-ros defines, generated from our own headers (RFC-0054) | `nros-rmw-cffi`, `nros-platform-cffi`, `nros-board-cffi` |
| `-build` | build-time code that a build script or another build tool links, never linked into an image | `nros-knob-build`, `nros-sizes-build`, `nros-zpico-build` |
| `-core` | the logic a family's other crates share | `nros-core`, `nros-cli-core` |
| `-macros` | a proc-macro crate | `nros-macros`, `nros-log-macros` |
| `-ir` | an intermediate representation and its schema | `nros-orchestration-ir`, `nros-rt-ir` |
| `-api` | the trait or function surface of a seam, with no implementation | `nros-platform-api` |

Not used for new crates:
- **`-common`**: say what is shared instead.
- **`-ffi`**: a binding to someone else's C library is `-sys`; our own ABI is `-cffi`.

The existing crates that still use them are listed in #6845:
- `nros-baremetal-common`, `nros-board-common` and `qemu-rs-common`;
- `nros-nuttx-ffi` and `nros-nuttx-riscv-ffi`;
- `nros-build`, a CLI component that is not a build-script helper despite its suffix.

They stay until a ruling there renames them.

## High-Level Layer Diagram

```mermaid
block-beta
  columns 3

  block:app:3
    A["Application Code"]
  end

  space:3

  block:facade:3
    B["nano-ros façade (nros crate)"]
  end

  space:3

  block:core:3
    C["nros-node"]
    D["nros-params"]
    E["nros-core"]
  end

  space:3

  block:rmw:3
    H["nros-rmw (traits)"]
  end

  space:3

  block:backends:3
    I["nros-rmw-zenoh"]
    J["nros-rmw-xrce"]
    K["nros-rmw-cffi"]
  end

  space:3

  block:transport:3
    L["zpico-sys"]
    M["xrce-sys"]
    N["C vtable"]
  end

  app --> facade
  facade --> core
  core --> rmw
  rmw --> backends
  backends --> transport
```

Applications depend on the nano-ros façade crate (`nros`), which re-exports everything and enforces compile-time mutual exclusivity of feature axes. The core library stack is middleware-agnostic. Only the RMW backend crates know about specific transport protocols.

## Crate Dependency Graph

```mermaid
graph TD
    subgraph "User Code"
        APP[Application / Example]
    end

    subgraph "Façade"
        NROS["nros<br/><i>re-exports + feature gates</i>"]
    end

    subgraph "Core Library Stack (a LAYER, not packages/core/)"
        NODE["nros-node<br/><i>Executor, Node, handles</i>"]
        PARAMS["nros-params<br/><i>ParameterServer</i>"]
        CORE["nros-core<br/><i>RosMessage, RosService, RosAction</i>"]
        SERDES["nros-serdes<br/><i>CdrWriter, CdrReader</i>"]
        MACROS["nros-macros<br/><i>#[derive(RosMessage)]</i>"]
        RMW["nros-rmw<br/><i>Session, Publisher, Subscriber traits</i>"]
        CFFI["nros-rmw-cffi<br/><i>C vtable adapter</i>"]
        C_API["nros-c<br/><i>C FFI (rclc-style)</i>"]
    end

    subgraph "Zenoh Backend"
        RMW_Z["nros-rmw-zenoh<br/><i>ZenohSession, keyexpr, liveliness</i>"]
        ZPICO["zpico-sys<br/><i>C shim + zenoh-pico</i>"]
        ZSMOL["zpico-smoltcp<br/><i>TCP/UDP via smoltcp</i>"]
        ZPLAT["zpico-platform-*<br/><i>clock, malloc, libc stubs</i>"]
    end

    subgraph "XRCE-DDS Backend"
        RMW_X["nros-rmw-xrce<br/><i>XrceSession, entity mgmt</i>"]
        XSYS["xrce-sys<br/><i>Micro-XRCE-DDS FFI</i>"]
        XSMOL["xrce-smoltcp<br/><i>UDP via smoltcp</i>"]
    end

    subgraph "Board Crates"
        BOARD["nros-board-mps2-an385<br/>nros-board-freertos-*<br/>nros-board-threadx-*<br/>nros-board-nuttx-*"]
    end

    subgraph "Drivers"
        DRV["lan9118-smoltcp<br/>lan9118-lwip<br/>virtio-net-netx"]
    end

    subgraph "Interfaces"
        IFACE["nros-rcl-interfaces<br/>nros-builtin-interfaces"]
    end

    APP --> NROS
    APP --> BOARD

    NROS --> NODE
    NROS --> CORE
    NROS --> RMW
    NROS --> PARAMS
    NROS -.->|rmw-zenoh| RMW_Z
    NROS -.->|rmw-xrce| RMW_X
    NROS -.->|rmw-cffi| CFFI

    NODE --> RMW
    NODE --> CORE
    NODE --> PARAMS
    NODE -.->|param-services| IFACE
    PARAMS --> CORE
    CORE --> SERDES
    CORE --> MACROS
    CFFI --> RMW
    C_API --> NROS

    RMW_Z --> RMW
    RMW_Z --> ZPICO
    ZPICO --> ZSMOL
    ZPICO --> ZPLAT

    RMW_X --> RMW
    RMW_X --> XSYS
    XSYS --> XSMOL

    BOARD --> NROS
    BOARD --> ZPLAT
    BOARD --> ZSMOL
    BOARD --> DRV

    style NROS fill:#1864ab,color:#fff
    style RMW fill:#c92a2a,color:#fff
    style NODE fill:#2b8a3e,color:#fff
    style RMW_Z fill:#d9480f,color:#fff
    style RMW_X fill:#d9480f,color:#fff
```

Dashed arrows indicate feature-gated optional dependencies. Solid arrows are unconditional.

## Feature Axes

nano-ros has three orthogonal compile-time axes — but they do **not** all live on
the same crate, and the previous version of this section implied they did. It
showed a single `nros` feature block containing `rmw-zenoh`, `rmw-xrce` and six
`platform-*` features, and gave example manifests using them. None of those
features exist on `nros`; the snippets would not have resolved (phase-320 W1.h).

**RMW backend — on the `nros` façade.**

```
rmw-cffi        the generic C vtable seam (RFC-0054); the usual choice
rmw-cyclonedds  links the Cyclone DDS backend
rmw-lending     a CAPABILITY, not a backend (zero-copy loan/borrow)
```

The concrete backends — zenoh, XRCE-DDS, uORB — are **not** façade features.
They are selected by *linking the backend*: `target_link_libraries(…
NanoRos::Rmw::<name>)` in CMake, or a direct crate reference in Rust. The
runtime registers whatever was linked through `nros_app_register_backends`; on a
pure-Rust image the app crate must also carry a force-link anchor
(`nros::force_link_backend!`, issues 0155/0163/0330). This is why the façade
names no backend: naming one there would put a transport fact in an
RMW-agnostic layer.

**Platform — on `nros-platform`**, not on `nros`:

```
platform-posix  platform-zephyr  platform-nuttx  platform-freertos
platform-threadx  platform-cffi
platform-esp32-qemu  platform-esp32s3  platform-mps2-an385
platform-stm32f4  platform-orin-spe
```

Note this axis mixes OS-level and board-level entries; phase-321 W2 addresses
that. There is no `platform-bare-metal` **on this crate** — bare-metal images
select a board crate instead. The name does exist elsewhere, on the zenoh
backend (`nros-rmw-zenoh/platform-bare-metal`, selecting zpico's bare-metal
port), which is a different axis instance on a different crate. The same spelling
meaning different things on different crates is exactly why this section now says
which crate each axis lives on.

**ROS edition — on `nros`:** `ros-humble`, `ros-iron`, `ros-jazzy`.

**Cross-cutting (any combination):** `std`, `alloc`, `safety-e2e`,
`param-services`, `lifecycle-services`, `bridge`, `stream`,
`metadata-mode`.

Mutual exclusivity within the RMW and edition axes is enforced by
`compile_error!()` in the façade. Zero features on an axis is valid (reduced
functionality).

A desktop/test configuration:

```toml
[dependencies]
nros = { features = ["rmw-cffi", "ros-humble", "std"] }
nros-platform = { features = ["platform-posix"] }
```

An embedded configuration additionally links a board crate and a backend; see
the per-platform examples under `examples/` for the exact shape, which differs
by build system.

## RMW Abstraction

The `nros-rmw` crate defines the middleware boundary as a trait hierarchy. All core logic (`nros-node`, `nros-c`) is generic over `S: Session` and knows nothing about Zenoh, XRCE-DDS, or any specific transport.

```mermaid
classDiagram
    class Rmw {
        <<trait>>
        +open(config: &RmwConfig) Result~Session~
    }

    class Session {
        <<trait>>
        +create_publisher(topic, qos) Result~PublisherHandle~
        +create_subscription(topic, qos) Result~SubscriptionHandle~
        +create_service(service, qos) Result~ServiceHandle~
        +create_client(service, qos) Result~ClientHandle~
        +drive_io(timeout_ms)
        +close()
    }

    class Publisher {
        <<trait>>
        +publish_raw(data: &[u8])
        +publish~M: RosMessage~(msg, buf)
    }

    class Subscription {
        <<trait>>
        +has_data() bool
        +take_serialized(buf) Option~usize~
        +take~M~(buf) Option~M~
        +register_waker(waker: &Waker)
    }

    class ServiceTrait {
        <<trait>>
        +has_request() bool
        +handle_request~S: RosService~(req_buf, reply_buf)
    }

    class ClientTrait {
        <<trait>>
        +send_request_raw(data)
        +take_response_raw(buf) Option~usize~
        +register_waker(waker: &Waker)
    }

    Rmw --> Session : creates
    Session --> Publisher : creates
    Session --> Subscription : creates
    Session --> ServiceTrait : creates
    Session --> ClientTrait : creates
```

### Zenoh Backend

`nros-rmw-zenoh` implements the RMW traits on top of zenoh-pico via a C shim (`zpico.c`). Key responsibilities:

- **Key expression formatting** — maps ROS topic/service names to Zenoh keyexprs (`<domain>/<topic>/<type>/TypeHashNotSupported`)
- **Liveliness tokens** — ROS 2 graph discovery (compatible with `rmw_zenoh_cpp`)
- **AtomicWaker** — event-driven async waking from zenoh-pico C callbacks
- **FFI reentrancy guard** (`ffi-sync` feature) — wraps zpico calls in `critical_section::with()` for mixed-priority RTOS tasks

### XRCE-DDS Backend

`nros-rmw-xrce` implements the RMW traits on top of Micro-XRCE-DDS-Client. It uses an agent-based model: a lightweight client on the MCU communicates with an agent process on a gateway host that creates DDS entities.

### C FFI Backend

`nros-rmw-cffi` provides a vtable-based adapter (`nros_rmw_vtable_t`) allowing non-Rust transports to implement the `Session` trait through a C function table. Third-party RTOS vendors can plug in their own transport without writing Rust.

## Executor and Node

The executor is the runtime core. It manages callback registration, network I/O, and dispatch — all on the stack with zero heap allocation in `no_std` mode.

```mermaid
graph LR
    subgraph REG ["Registered Entities"]
        SUB["Subscription\n+ callback"]
        SVC["Service\n+ handler"]
        TMR["Timer\n+ callback"]
        ACT["ActionServer\n+ handlers"]
        GC["GuardCondition"]
    end

    subgraph EXEC ["Executor"]
        ARENA["Callback Arena\nflat byte storage\nfor handles + closures"]
        ENTRIES["Dispatch Table\noffset + fn pointers\n(type-erased)"]
        SESSION["Session\nnetwork connection"]
        TRIGGER["Trigger\nAny | All | One | Predicate"]
    end

    subgraph SPIN ["spin_once(timeout_ms)"]
        IO["1. session.drive_io(timeout)"]
        CHECK["2. Check has_data() per entry"]
        DISPATCH["3. Call try_process() on ready"]
    end

    SUB --> ARENA
    SVC --> ARENA
    TMR --> ARENA
    ACT --> ARENA
    GC --> ARENA

    SESSION --> IO
    TRIGGER --> CHECK
    IO --> CHECK --> DISPATCH
    ENTRIES --> DISPATCH
```

### Zero-Cost Opt-Out

When `NROS_EXECUTOR_MAX_CBS=0` and `NROS_EXECUTOR_ARENA_SIZE=0`, the arrays are zero-sized. This means manual-polling code (using `create_node()` + `take()` without callbacks) pays zero overhead for the callback infrastructure.

### Spin Variants

| Method                                   | `no_std` | Description                                                        |
|------------------------------------------|----------|--------------------------------------------------------------------|
| `spin_once(timeout: Duration)`          | Yes      | Single iteration: drive I/O, dispatch ready callbacks              |
| `spin_one_period(period_ms, elapsed_ms)` | Yes      | Caller-timed loop (caller provides clock + sleep)                  |
| `spin(SpinOptions)`             | No       | Loop with optional timeout/max_callbacks                           |
| `spin_period(Duration)`                  | No       | Wall-clock-timed loop                                              |

### Node Factory

`Node<'a, S>` borrows the session from the executor and creates typed communication handles:

```mermaid
graph LR
    EX["Executor::open(&config)"] --> NODE["executor.create_node(name)"]
    NODE --> PUB["node.create_publisher&lt;M&gt;(topic)"]
    NODE --> SUB["node.create_subscription&lt;M&gt;(topic)"]
    NODE --> SRV["node.create_service&lt;Svc&gt;(name)"]
    NODE --> CLI["node.create_client&lt;Svc&gt;(name)"]
    NODE --> AS["node.create_action_server&lt;A&gt;(name)"]
    NODE --> AC["node.create_action_client&lt;A&gt;(name)"]

    PUB --> P["EmbeddedPublisher&lt;M&gt;"]
    SUB --> S["Subscription&lt;M&gt;"]
    SRV --> SS["EmbeddedServiceServer&lt;Svc&gt;"]
    CLI --> SC["EmbeddedServiceClient&lt;Svc&gt;"]
    AS --> ASH["ActionServer&lt;A&gt; (5 channels)"]
    AC --> ACH["ActionClient&lt;A&gt;"]
```

Handles can be used in two modes:

1. **Callback mode** — register with `executor.add_subscription(sub, |msg| { ... })`, dispatched by `spin_once()`
2. **Manual-poll mode** — call `sub.take()` or `client.call()` → `Promise` directly

### Executor Semantics

Two dispatch strategies, selected at construction:

- **RclcppExecutor** (default) — interleaved dispatch; each callback sees the latest data
- **LogicalExecutionTime (LET)** — all subscriptions are pre-sampled at spin start before any callback runs; ensures deterministic snapshot semantics for safety-critical systems

### No async-runtime integration

The executor is driven only by nano-ros's own runtime (sched tasks on OS threads,
`nros::main!`, the runners) or by a framework whose task mapping
`nros::main!` generates (RTIC). A foreign async runtime (tokio, Embassy) or
event loop would decide when callbacks run, so no real-time bound could be
stated there; RFC-0113 retired `spin_async`, the readiness notifier and the
host-owned `nros::setup!` for that reason.

## Board Crates

Board crates provide a turn-key entry point for a specific hardware + RTOS combination. They initialize hardware, set up the network stack, and expose a `run(config, closure)` API.

```mermaid
graph TD
    subgraph "Board Crate (e.g. nros-board-mps2-an385)"
        RUN["run(config, |config| { ... })"]
        HW["Hardware Init<br/><i>Ethernet driver, clocks</i>"]
        NET["Network Stack<br/><i>smoltcp / lwIP / NetX / NuttX sockets</i>"]
        PLAT["Platform Primitives<br/><i>zpico-platform-* symbols</i>"]
        SEED["RNG Seed<br/><i>IP-based for unique Zenoh session IDs</i>"]
    end

    subgraph "User Application"
        OPEN["Executor::open(&config)"]
        NODE2["executor.create_node(...)"]
        SPIN["executor.spin(...)"]
    end

    RUN --> HW --> NET --> PLAT --> SEED
    SEED --> OPEN --> NODE2 --> SPIN
```

### Supported Boards

Which boards exist, and the evidence held for each, is not restated here: a hand-kept table in
this section listed two retired ESP32 boards and six of the twenty-odd board packages. The one
registry is `packages/boards/board-support.toml` (RFC-0114), from which `scripts/gen-board-support.py`
writes the book's support pages ([board support levels](../../book/src/reference/board-support-levels.md))
and `just check board-registry` holds every view to it.

### Platform Primitives

Each platform provides OS-level primitives that the transport libraries (zenoh-pico, XRCE-DDS) require at link time:

| Primitive | POSIX | Bare-metal | FreeRTOS | NuttX | ThreadX | Zephyr |
|-----------|-------|------------|----------|-------|---------|--------|
| Threading | pthreads | N/A (single-threaded) | xTaskCreate | pthreads | tx_thread_create | k_thread_create |
| Mutex | pthread_mutex | spin / critical-section | xSemaphore | pthread_mutex | tx_mutex | k_mutex |
| Clock | clock_gettime | DWT / cycle counter | xTaskGetTickCount | clock_gettime | tx_time_get | k_uptime_get |
| Sleep | usleep | busy-wait | vTaskDelay | usleep | tx_thread_sleep | k_sleep |
| Network | BSD sockets | smoltcp | lwIP | BSD sockets | NetX Duo | Zephyr sockets |
| RNG | /dev/urandom | IP-seeded PRNG | IP-seeded srand() | /dev/urandom | IP-seeded | sys_rand32_get |

## C API

`nros-c` is a thin FFI wrapper over `nros-node`, following the rclc naming convention. C headers are auto-generated by cbindgen from `#[repr(C)]` types.

```mermaid
graph TD
    subgraph "C Application"
        CMAIN["main.c<br/>rclc_support_init(), rclc_node_init_default(), ..."]
    end

    subgraph "nros-c (staticlib)"
        CAPI["C FFI functions<br/>#[unsafe(no_mangle)]"]
        CEXEC["CExecutor = Executor&lt;RmwSession, MAX, ARENA&gt;"]
    end

    subgraph "Rust Core"
        RNODE["nros-node"]
        RNROS["nros (façade)"]
    end

    CMAIN -->|"rclc_support_init()<br/>rcl_publish()"| CAPI
    CAPI --> CEXEC
    CEXEC --> RNODE
    CAPI --> RNROS
```

The C API resolves the generic `S: Session` parameter to the concrete backend type via the nano-ros internals module. All C structs (`rcl_publisher_t`, `rcl_subscription_t`, etc.) are `#[repr(C)]` with `pub` fields for cbindgen visibility. The entry points carry rclc's and rcl's own names where upstream has a counterpart (RFC-0089).

## Message Codegen

Message types are generated from `.msg`/`.srv`/`.action` files — never hand-written.

```mermaid
graph LR
    MSG[".msg / .srv / .action files<br/>(bundled in packages/interfaces/)"]
    PARSER["rosidl-parser<br/><i>logos lexer + chumsky parser</i>"]
    CODEGEN["rosidl-codegen<br/><i>askama templates</i>"]
    BINDGEN["rosidl-bindgen<br/><i>orchestrator</i>"]
    CLI["cargo nano-ros generate-rust"]
    OUTPUT["generated/<br/>Serialize + Deserialize + RosMessage impls"]

    MSG --> PARSER --> CODEGEN --> BINDGEN
    CLI --> BINDGEN --> OUTPUT
```

No ROS 2 installation is required — bundled `.msg` files in `packages/interfaces/` provide all standard message definitions. Generated crate names use the `nros-` code prefix (e.g., `nros-std-msgs`).

## Data Flow: Publish

```mermaid
sequenceDiagram
    participant App as Application
    participant Pub as EmbeddedPublisher
    participant CDR as CdrWriter
    participant RMW as ZenohPublisher
    participant ZP as zenoh-pico

    App->>Pub: publish(&msg)
    Pub->>CDR: new_with_header(buf)
    Note right of CDR: writes [0x00, 0x01, 0x00, 0x00]
    Pub->>CDR: msg.serialize(&mut writer)
    CDR-->>Pub: serialized bytes
    Pub->>RMW: publish_raw(&buf[..len])
    RMW->>ZP: zpico_publish(handle, data, len)
    ZP-->>ZP: z_publisher_put(...)
```

## Data Flow: Subscribe (Callback Mode)

```mermaid
sequenceDiagram
    participant ZP as zenoh-pico
    participant SUB as ZenohSubscriber
    participant EX as Executor::spin_once()
    participant ARENA as Arena Entry
    participant CB as User Callback

    ZP->>SUB: C receive callback<br/>atomic_store(data, READY)

    Note over EX: spin_once(timeout_ms)
    EX->>SUB: session.drive_io(timeout)
    EX->>ARENA: entries[i].has_data()?
    ARENA->>SUB: has_data() → true
    EX->>ARENA: entries[i].try_process()
    ARENA->>SUB: take_serialized(buf) → Some(len)
    ARENA->>ARENA: CdrReader::new(buf)<br/>M::deserialize(reader)
    ARENA->>CB: callback(&msg)
```

## Formal Verification

nano-ros includes two verification approaches, both running in CI:

- **Kani** — bounded model checking (160 harnesses, ~3 min). Checks memory safety, integer overflow, and panic freedom for CDR serialization, scheduling, and protocol logic.
- **Verus** — unbounded deductive proofs (102 proofs, ~1 sec). Proves functional correctness of algorithms, CDR roundtrips, and E2E safety properties.

Verification crates live in `packages/verification/` and are excluded from the main workspace to avoid Verus limitations with closures and function pointers in production code.

## Safety Features

| Feature              | Description                                                                                   | Compile Flag                              |
|----------------------|-----------------------------------------------------------------------------------------------|-------------------------------------------|
| E2E Safety           | CRC-32/ISO-HDLC integrity + sequence tracking (AUTOSAR E2E / EN 50159)                        | `safety-e2e`                              |
| FFI Reentrancy Guard | Wraps zenoh-pico FFI calls in `critical_section::with()` (a backend feature, not `nros`'s)    | `nros-rmw-zenoh/ffi-sync`                 |
| LET Semantics        | Logical Execution Time — deterministic snapshot dispatch                                      | `ExecutorSemantics::LogicalExecutionTime` |
| Mutex Backends       | `sync-spin` (default), `sync-critical-section` (RTIC/Embassy), or `RefCell` (single-threaded) | `sync-spin` / `sync-critical-section`     |

## TSN (Time-Sensitive Networking)

nano-ros is designed to integrate with IEEE 802.1 TSN for deterministic real-time Ethernet in automotive and industrial deployments. TSN and nano-ros form complementary safety layers — TSN provides network-level guarantees (bounded latency, jitter, fault containment), while nano-ros's E2E protocol provides application-level guarantees (data integrity, freshness).

### Safety Layer Model

```mermaid
block-beta
  columns 1

  block:L5:1
    A["Layer 5 — Application Safety\nnano-ros heartbeat, watchdog"]
  end
  block:L4:1
    B["Layer 4 — E2E Data Safety\nCRC-32, sequence counter, freshness (safety-e2e feature)"]
  end
  block:L3:1
    C["Layer 3 — Transport\nzenoh-pico / XRCE-DDS pub/sub, QoS"]
  end
  block:L2:1
    D["Layer 2 — Network Safety (TSN)\n802.1Qbv TAS, 802.1Qav CBS, 802.1Qci PSFP, 802.1CB FRER"]
  end
  block:L1:1
    E["Layer 1 — Physical\nEthernet CRC, link integrity"]
  end

  style L4 fill:#2b8a3e,color:#fff
  style L2 fill:#1864ab,color:#fff
```

Layers 4 (E2E) and 2 (TSN) are the two safety-critical layers. Layer 4 is implemented today via the `safety-e2e` feature. Layer 2 is available through RTOS-native TSN stacks.

### TSN Standards

| Standard     | Name                                       | Guarantee                                                   |
|--------------|--------------------------------------------|-------------------------------------------------------------|
| 802.1AS-2020 | Generalized Precision Time Protocol (gPTP) | Sub-microsecond clock sync                                  |
| 802.1Qbv     | Time-Aware Shaper (TAS)                    | Hard real-time bounded latency via gate control lists       |
| 802.1Qav     | Credit-Based Shaper (CBS)                  | Statistical bounded latency (Class A: 2 ms, Class B: 50 ms) |
| 802.1Qci     | Per-Stream Filtering and Policing (PSFP)   | Ingress policing, babbling idiot protection                 |
| 802.1CB      | Frame Replication and Elimination (FRER)   | Zero-delay failover, redundant paths                        |
| 802.1Qbu     | Frame Preemption (FPE)                     | Preempt low-priority frames for express traffic             |
| 802.1DG-2025 | Automotive TSN Profile                     | OEM reference profile for in-vehicle Ethernet               |

### RTOS TSN Support

TSN capabilities are accessed through the platform's native networking stack, not through nano-ros directly. Each RTOS provides different levels of TSN support:

| RTOS     | TSN Stack             | gPTP | TAS (Qbv) | CBS (Qav) | FPE (Qbu) | Certification   |
|----------|-----------------------|------|-----------|-----------|-----------|-----------------|
| ThreadX  | NetX Duo TSN          | Yes  | Yes       | Yes       | Yes       | IEC 61508 SIL 4 |
| FreeRTOS | NXP GenAVB/TSN        | Yes  | Yes       | Yes       | No        | —               |
| Zephyr   | Native gPTP + drivers | Yes  | Partial   | Partial   | No        | —               |
| NuttX    | —                     | No   | No        | No        | No        | —               |

ThreadX + NetX Duo provides the most complete TSN support with safety certification. The NetX Duo TSN APIs (`nx_shaper_cbs_*`, `nx_shaper_tas_*`, `nx_shaper_fpe_*`) are available in `third-party/threadx/netxduo/tsn/`.

### TSN Hardware Platforms

| Platform                   | MCU           | TSN Features                     | RTOS Path                 |
|----------------------------|---------------|----------------------------------|---------------------------|
| NXP MIMXRT1180-EVK         | i.MX RT1180   | Integrated 5-port GbE TSN switch | FreeRTOS + GenAVB/TSN     |
| NXP FRDM-MCXE31B           | MCX E31       | 10/100M Ethernet + TSN           | ThreadX + NetX Duo        |
| TI AM243x LaunchPad        | Sitara AM243x | PRU-ICSSG with gPTP, TAS, CBS    | FreeRTOS (enet-tsn-stack) |
| Microchip SAM E70 Xplained | SAME70        | QAV (CBS) via GMAC               | Zephyr                    |

### Integration Architecture

TSN operates below the nano-ros transport layer. The RTOS network stack configures TSN shapers and filters on the Ethernet MAC, providing deterministic delivery guarantees to all traffic — including zenoh-pico sessions — without any changes to nano-ros application code.

```mermaid
graph TD
    subgraph "nano-ros application"
        APP["Executor + Node<br/>publish / subscribe"]
    end

    subgraph "nano-ros transport"
        E2E["E2E Safety<br/>CRC-32 + sequence (optional)"]
        RMW_BACK["RMW Backend<br/>zenoh-pico / XRCE-DDS"]
    end

    subgraph "RTOS Network Stack"
        SOCK["Sockets / lwIP / NetX Duo"]
        TSN_SHAPER["TSN Shapers<br/>TAS (Qbv) · CBS (Qav) · FPE (Qbu)"]
        PTP["gPTP Clock Sync<br/>802.1AS"]
    end

    subgraph "Hardware"
        MAC["TSN-capable Ethernet MAC"]
        PHY["Ethernet PHY"]
    end

    APP --> E2E --> RMW_BACK
    RMW_BACK --> SOCK
    SOCK --> TSN_SHAPER
    PTP --> TSN_SHAPER
    TSN_SHAPER --> MAC --> PHY

    style E2E fill:#2b8a3e,color:#fff
    style TSN_SHAPER fill:#1864ab,color:#fff
    style PTP fill:#1864ab,color:#fff
```

For detailed TSN analysis, see [docs/research/tsn-safety-island-assessment.md](../research/tsn-safety-island-assessment.md) and [docs/research/zonal-vehicle-architecture.md](../research/zonal-vehicle-architecture.md).

## Summary

```mermaid
block-beta
  columns 3

  block:row1:3
    A1["Application Code"]
  end

  block:row2:3
    B1["nano-ros façade — re-exports + feature-axis gates"]
  end

  block:row3:3
    C1["nros-node\nExecutor, Node"]
    C2["nros-params\nParameterServer"]
    C3["nros-c\nC FFI (rclc)"]
  end

  block:row4:3
    D1["nros-core — RosMessage, RosService, RosAction\nnros-serdes — CDR serialization"]
  end

  block:row5:3
    E1["nros-rmw — Session, Publisher, Subscriber traits"]
  end

  block:row6:3
    F1["rmw-zenoh\nzenoh-pico"]
    F2["rmw-xrce\nXRCE-DDS"]
    F3["rmw-cffi\nC vtable"]
  end

  block:row7:3
    G1["Board Crates — HW init, network stack, run() API\nDrivers — lan9118, virtio-net"]
  end

  row1 --> row2
  row2 --> row3
  row3 --> row4
  row4 --> row5
  row5 --> row6
  row6 --> row7
```
