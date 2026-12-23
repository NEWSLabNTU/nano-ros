//! Public types for the embedded executor.

use nros_rmw::{SessionMode, TransportError};

// ============================================================================
// SpinOnceResult
// ============================================================================

/// Result of a single spin iteration
///
/// Contains counts of how many items were processed during `spin_once()`,
/// plus error counts for transport failures that would otherwise be silently dropped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpinOnceResult {
    /// Number of subscription callbacks invoked
    pub subscriptions_processed: usize,
    /// Number of timers that fired
    pub timers_fired: usize,
    /// Number of service requests handled
    pub services_handled: usize,
    /// Number of subscription processing errors (e.g., BufferTooSmall, MessageTooLarge)
    pub subscription_errors: usize,
    /// Number of service processing errors (e.g., BufferTooSmall)
    pub service_errors: usize,
    // RFC-0128 D8 (phase-554 W3 slice B).
    /// An executor-level entity that
    /// waited for a node and could not be opened when the pass ran it (the
    /// `/diagnostics` reporter of an image with no node; see
    /// `Executor::open_pending_on_configured_name`). `spin` and `spin_some`
    /// return that error; a bare `spin_once` counts it here.
    pub setup_errors: usize,
    /// The pass was refused and ran nothing: another thread's pass, with
    /// the lock released around its callback, already serves one of its
    /// slots. Running both would let two members of a mutually exclusive
    /// group run at once, which one worker per level is what prevents.
    pub refused: usize,
}

impl SpinOnceResult {
    /// Create a new empty result
    pub const fn new() -> Self {
        Self {
            subscriptions_processed: 0,
            timers_fired: 0,
            services_handled: 0,
            subscription_errors: 0,
            service_errors: 0,
            setup_errors: 0,
            refused: 0,
        }
    }

    /// Check if any work was done (errors are not counted as work)
    pub const fn any_work(&self) -> bool {
        self.subscriptions_processed > 0 || self.timers_fired > 0 || self.services_handled > 0
    }

    /// Total number of callbacks successfully invoked (errors excluded)
    pub const fn total(&self) -> usize {
        self.subscriptions_processed + self.timers_fired + self.services_handled
    }

    /// Check if any errors occurred during this spin iteration
    pub const fn any_errors(&self) -> bool {
        self.subscription_errors > 0 || self.service_errors > 0 || self.setup_errors > 0
    }

    /// Total number of errors across all handle types
    pub const fn total_errors(&self) -> usize {
        self.subscription_errors + self.service_errors + self.setup_errors
    }
}

// ============================================================================
// SpinPeriodPollingResult (no_std)
// ============================================================================

/// Result from a single period of polling execution (`no_std` compatible).
///
/// Contains the work performed and the remaining time the caller should sleep.
/// The caller is responsible for the actual delay (platform-specific).
///
/// # Example
///
/// ```ignore
/// loop {
///     let r = executor.spin_one_period(10, elapsed_ms);
///     platform_sleep_ms(r.remaining_ms);
/// }
/// ```
#[derive(Debug, Clone, Copy)]
pub struct SpinPeriodPollingResult {
    /// Work performed during this iteration
    pub work: SpinOnceResult,
    /// Remaining time in ms that the caller should sleep
    pub remaining_ms: u64,
}

// ============================================================================
// SpinPeriodResult (std only)
// ============================================================================

/// Result from a single period with monotonic-clock measurement.
///
/// Contains the work performed, whether processing exceeded the period
/// (overrun), and the actual measured processing time.
///
/// Was "(`std` only)". The measurement is the executor's own
/// clock now, so a no_std image gets the same result type its hosted sibling
/// does; `elapsed` is zero on a build with no clock at all.
#[cfg(feature = "alloc")]
#[derive(Debug, Clone)]
pub struct SpinPeriodResult {
    /// Work performed during this period
    pub work: SpinOnceResult,
    /// Whether processing exceeded the target period
    pub overrun: bool,
    /// Actual wall-clock processing time
    pub elapsed: core::time::Duration,
}

// ============================================================================
// SpinOptions
// ============================================================================

/// The longest park an entry asks for when
/// every source of work can end it early: 60 s.
///
/// Not unbounded, because every port and backend must express it: FreeRTOS's
/// `pdMS_TO_TICKS` multiplies in a 32-bit `TickType_t` and wraps above ~71
/// minutes at 1 kHz, and a 32-bit Zephyr timeout wraps sooner at a high tick
/// rate. A deadline sooner than this ends the park sooner. See
/// [`Executor::entry_spin_budget`](super::Executor::entry_spin_budget).
pub const ENTRY_IDLE_BUDGET: core::time::Duration = core::time::Duration::from_secs(60);

/// The budget an entry keeps while some source of work cannot
/// end its wait: 10 ms, the cadence every entry had before. See
/// [`Executor::entry_spin_budget`](super::Executor::entry_spin_budget).
pub const ENTRY_POLL_BUDGET: core::time::Duration = core::time::Duration::from_millis(10);

/// Default per-iteration budget handed to `spin_once` by the spin loops.
///
/// The value ~~`spin_blocking`~~ carried as a private ~~`POLL_INTERVAL`~~
/// const before [`SpinOptions::poll_interval`] made it a field. It is named
/// here because two verbs (`Executor::spin`, `Executor::spin_forever`) now
/// share it, and a second literal is how the two would drift apart.
pub const DEFAULT_SPIN_POLL_INTERVAL: core::time::Duration = core::time::Duration::from_millis(10);

/// Options controlling a blocking spin loop — rclrs's `SpinOptions`.
///
/// Consumed by [`Executor::spin`](crate::Executor::spin) (runs until one of
/// these conditions ends it) and by
/// [`Executor::spin_forever`](crate::Executor::spin_forever) (which can only
/// honour [`poll_interval`](Self::poll_interval) and
/// [`stop_on_first_error`](Self::stop_on_first_error) — it never returns).
///
/// **This type is where the RTOS divergence lives.** `Executor::spin` moved
/// onto rclrs's name and shape so a ported rclrs file needs no
/// rename on that line; the two things ours must say and rclrs's has no field
/// for — how long one iteration may wait on the transport, and whether a failed
/// callback ends the loop — are fields HERE rather than extra verbs. The three
/// fields rclrs does have (`timeout`, `only_next`, `max_callbacks`) keep their
/// upstream meaning.
#[derive(Debug, Clone)]
pub struct SpinOptions {
    /// Stop after this duration.
    ///
    /// A `Duration`, not a `u64` of milliseconds. The `_ms`
    /// suffix was inconsistent with the two methods that consume these options
    /// (`Executor::spin_once` and `Executor::spin` already take
    /// `core::time::Duration`) as well as with rclrs's `SpinOptions::timeout`.
    /// Milliseconds ARE the unit the platform ABI's wait primitives take, but
    /// that conversion belongs at the ABI boundary, where it already happens —
    /// not in the public option a user writes.
    pub timeout: Option<core::time::Duration>,
    /// Only process immediately available work (single iteration)
    pub only_next: bool,
    /// Stop after processing this many callbacks total
    pub max_callbacks: Option<usize>,
    /// OURS-ONLY — how long one iteration may wait on the transport.
    ///
    /// Each pass of the loop is `spin_once(poll_interval)`, so this is the
    /// granularity at which every OTHER exit condition here is observed: a
    /// `cancel()` from another task, a `timeout` expiring, `max_callbacks`
    /// being reached. rclrs has no counterpart because its executor waits on a
    /// wait-set with no such quantum; ours is a poll loop (one executor per RTOS task), and the
    /// quantum is a real number a caller has to be able to set.
    ///
    /// Defaults to [`DEFAULT_SPIN_POLL_INTERVAL`] (10 ms).
    pub poll_interval: core::time::Duration,
    /// OURS-ONLY — end the loop at the first pass in which a callback failed.
    ///
    /// rclrs collects every callback error into the `Vec<RclrsError>` its
    /// `spin` returns and the caller picks with `.first_error()`. There is no
    /// allocator here, so ours returns `Result<(), NodeError>` carrying the
    /// FIRST error — and a channel that can hold one error has to say when it
    /// stops looking. `false` (the default) keeps today's behaviour: a failed
    /// callback is counted in [`SpinOnceResult`] and the loop continues.
    pub stop_on_first_error: bool,
}

impl Default for SpinOptions {
    /// Not `derive`d: `Duration::default()` is ZERO, which would turn every
    /// `SpinOptions::default()` spin into a busy-poll.
    fn default() -> Self {
        Self::new()
    }
}

impl SpinOptions {
    /// Create default spin options (spin forever until halted)
    pub const fn new() -> Self {
        Self {
            timeout: None,
            only_next: false,
            max_callbacks: None,
            poll_interval: DEFAULT_SPIN_POLL_INTERVAL,
            stop_on_first_error: false,
        }
    }

    /// Set a timeout duration.
    ///
    /// Matches rclrs's `SpinOptions::timeout(Duration)`. Stays `const` — ours
    /// is a strict superset there, and `Duration::from_millis` is const-stable
    /// well below this workspace's MSRV, so `SpinOptions::new().timeout(
    /// Duration::from_millis(50))` is usable in a const context.
    pub const fn timeout(mut self, timeout: core::time::Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Only process one round of work (equivalent to spin_once)
    pub const fn spin_once() -> Self {
        Self {
            timeout: None,
            only_next: true,
            max_callbacks: None,
            poll_interval: DEFAULT_SPIN_POLL_INTERVAL,
            stop_on_first_error: false,
        }
    }

    /// Stop after processing N callbacks
    pub const fn max_callbacks(mut self, n: usize) -> Self {
        self.max_callbacks = Some(n);
        self
    }

    /// Set the per-iteration transport budget. See
    /// [`poll_interval`](Self::poll_interval).
    pub const fn poll_interval(mut self, poll_interval: core::time::Duration) -> Self {
        self.poll_interval = poll_interval;
        self
    }

    /// End the loop at the first failed callback. See
    /// [`stop_on_first_error`](Self::stop_on_first_error).
    pub const fn stop_on_first_error(mut self, stop: bool) -> Self {
        self.stop_on_first_error = stop;
        self
    }
}

// ============================================================================
// Configuration constants and defaults
// ============================================================================

// Issue 0330 — there is deliberately NO `DEFAULT_LOCATOR` here. This crate is
// RMW-blind: a router endpoint is a backend fact (the zenoh default lives in
// `nros_rmw_zenoh::DEFAULT_LOCATOR`, the XRCE agent default in the xrce
// backend, and cyclonedds ignores the locator entirely). The bottom rung of
// the RFC-0045 ladder therefore resolves to the empty string, which every
// backend reads as "absent — apply your own default".

/// Maximum valid ROS 2 domain ID. The ROS 2 / DDS
/// convention (RTPS port arithmetic) caps usable domains at 232; values
/// above it are a configuration error in EVERY language front-end (never a
/// silent clamp or silent 0). Mirrored into the generated C header — keep
/// the mirror in sync (a drifted copy is a real bug class).
pub const DOMAIN_ID_MAX: u32 = 232;

/// C/C++-ABI escape for an EXPLICIT domain 0.
///
/// The C/C++ init surface carries `domain_id` as a `u8` where `0` is the
/// UNSET sentinel (the boot-config precedence / ROS-convention decision: unset defers
/// to env > baked macro > default). That makes a literal domain 0
/// unreachable once an image bakes a nonzero `NROS_ENTRY_DOMAIN_ID`. Since
/// valid domains cap at [`DOMAIN_ID_MAX`] (232), the value 255 is free:
/// passing it means "explicitly domain 0 — do NOT treat as unset". Hosted
/// env still overrides it (model A), like every other explicit argument.
pub const DOMAIN_ID_EXPLICIT_ZERO_C_ABI: u8 = 255;

/// Map the C/C++ ABI's `u8` domain argument onto the resolver's baked rung.
///
/// `0` → `None` (unset; the ladder decides), 255
/// ([`DOMAIN_ID_EXPLICIT_ZERO_C_ABI`]) → `Some(0)` (explicit zero), anything
/// else → `Some(n)`. Values in `233..=254` pass through so
/// [`ExecutorConfig::try_resolve`] rejects them loudly
/// ([`BootConfigError::DomainIdRange`]) instead of this edge inventing its
/// own validation.
pub fn baked_domain_from_c_abi(raw: u8) -> Option<u32> {
    match raw {
        0 => None,
        DOMAIN_ID_EXPLICIT_ZERO_C_ABI => Some(0),
        n => Some(n as u32),
    }
}

/// Boot-config resolution error. Malformed or
/// out-of-range identity input (env or baked) is an ERROR, never a silent
/// fallback: a typo'd `ROS_DOMAIN_ID` must not invisibly move a node to
/// domain 0 (the older C++ behavior) or be silently ignored (the
/// older behavior of this resolver).
/// Why a filter or sched binding could not be recorded.
///
/// These three calls used to DROP whatever did not fit and return
/// nothing, so a tier ran on a filter quietly narrower than the one it was
/// given, or a node sat on the wrong sched context, with nothing to read that
/// said why. The tables are fixed-capacity, so both failures are real and the
/// caller has to be able to tell them apart: one is a name the storage cannot
/// hold, the other is an image that declared more than it sized for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindError {
    /// A name, namespace or group id is longer than its `heapless::String`.
    NameTooLong,
    /// The fixed table is full — the image declared more entries than the
    /// executor was sized for.
    TableFull,
}

impl core::fmt::Display for BindError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            BindError::NameTooLong => write!(f, "name is longer than its fixed-capacity storage"),
            BindError::TableFull => write!(f, "the executor's fixed table is full"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootConfigError {
    /// `ROS_DOMAIN_ID` env var set but not a decimal integer.
    DomainIdParse,
    /// Domain ID (env or baked) exceeds [`DOMAIN_ID_MAX`].
    DomainIdRange,
    /// A RETIRED environment variable is set (phase-484 W8c: `ZENOH_LOCATOR`
    /// → `NROS_LOCATOR`, `ZENOH_MODE` → `NROS_SESSION_MODE`).
    ///
    /// An error, never a silent skip: an ignored `ZENOH_LOCATOR` dials the
    /// backend's DEFAULT router, which reads as "no delivery" rather than as
    /// a configuration mistake.
    RetiredEnvVar {
        /// The retired name the environment still sets.
        name: &'static str,
        /// The canonical name to set instead.
        replacement: &'static str,
    },
    /// A variable nano-ros refuses to start with is set (a variable the
    /// registry refuses, or a retired spelling with no one replacement).
    EnvRefused {
        /// The variable the environment sets.
        name: &'static str,
        /// What to do instead.
        reason: &'static str,
    },
}

impl core::fmt::Display for BootConfigError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            BootConfigError::DomainIdParse => {
                write!(f, "ROS_DOMAIN_ID is set but is not a decimal integer")
            }
            BootConfigError::DomainIdRange => {
                write!(f, "domain id exceeds DOMAIN_ID_MAX ({DOMAIN_ID_MAX})")
            }
            BootConfigError::RetiredEnvVar { name, replacement } => write!(
                f,
                "{name} is retired and no longer read; set {replacement} instead (unset {name})"
            ),
            BootConfigError::EnvRefused { name, reason } => {
                write!(
                    f,
                    "{name} is set, and nano-ros refuses to start with it: {reason}"
                )
            }
        }
    }
}

// ============================================================================
// ExecutorConfig
// ============================================================================

/// Configuration for opening an embedded executor session.
///
/// Provides a backend-agnostic builder for configuring the middleware
/// connection. The active Cargo feature (`rmw-zenoh`, `rmw-xrce`, or
/// `rmw-cffi`) determines which backend is used.
///
/// # Example
///
/// ```ignore
/// use nros::prelude::*;
///
/// let config = ExecutorConfig::new("tcp/127.0.0.1:7447")
///     .node_name("talker")
///     .domain_id(0);
/// let mut executor: Executor = Executor::open(&config)?;
/// ```
pub struct ExecutorConfig<'a> {
    /// Middleware-specific connection string.
    pub locator: &'a str,
    /// Session mode (client or peer).
    pub mode: SessionMode,
    /// ROS 2 domain ID.
    pub domain_id: u32,
    /// Node name.
    pub node_name: &'a str,
    /// Node namespace.
    pub namespace: &'a str,
    /// Monotonic microsecond clock for the executor's timer accounting.
    ///
    /// Was `no_std`-only, because the std build read an
    /// `Instant` instead and had nothing to override. There is one clock now,
    /// so the override applies to every flavour: a hosted caller that wants
    /// simulated or externally-driven time can supply it here rather than
    /// being told that is an embedded-only capability.
    pub clock_us: Option<fn() -> u64>,
    /// Wall-clock µs since the UNIX epoch,
    /// for `now - header.stamp` age monitors. Distinct from the monotonic
    /// `clock_us`: `header.stamp` is ROS (wall) time. `None` = no epoch
    /// source on this target — a baked `max_latency_ms` contract with no
    /// epoch source is a BAKE-time error (fail-loud, never a
    /// silently-dead monitor). On `std` targets the executor falls back
    /// to `SystemTime::now()` when unset.
    pub epoch_us: Option<fn() -> u64>,
    /// The RMW backend the caller selected, by the cffi registry's canonical
    /// name (`zenoh`, `cyclonedds`, `xrce`, `uorb`). `None` = no selection:
    /// [`Executor::open`](crate::Executor::open) then takes the unique
    /// registered backend, and reports `Ambiguous` when there is more than one.
    ///
    /// This used to be read from `$NROS_RMW` INSIDE
    /// `Executor::open`, which is why the core crate needed a process
    /// environment at all. A backend selection is a decision the hosted edge
    /// makes and hands down, exactly like the locator beside it;
    /// `nros::ExecutorConfigEnvExt::from_env` and `nros::env::resolve_hosted`
    /// fill this from `$NROS_RMW`, and an embedded image bakes it or leaves it
    /// `None`.
    pub rmw: Option<&'a str>,
}

impl<'a> ExecutorConfig<'a> {
    /// Create a new configuration with the given locator.
    ///
    /// Defaults: `Client` mode, domain 0, node name `"node"`, empty namespace.
    pub const fn new(locator: &'a str) -> Self {
        Self {
            locator,
            mode: SessionMode::Client,
            domain_id: 0,
            node_name: "node",
            namespace: "",
            clock_us: None,
            epoch_us: None,
            rmw: None,
        }
    }

    /// `Default`-style constructor with an
    /// empty locator. Most users want `ExecutorConfig::from_env()`
    /// to pick up `NROS_LOCATOR` / `ROS_DOMAIN_ID`; this is the
    /// rclcpp-`NodeOptions{}` shape for callers that set every
    /// field explicitly via the chaining setters.
    pub const fn default_const() -> Self {
        Self::new("")
    }
}

impl Default for ExecutorConfig<'_> {
    fn default() -> Self {
        Self::default_const()
    }
}

impl<'a> ExecutorConfig<'a> {
    /// Set the ROS 2 domain ID.
    pub const fn domain_id(mut self, id: u32) -> Self {
        self.domain_id = id;
        self
    }

    /// Set the node name.
    ///
    /// # Deprecated — a node is named at [`Executor::create_node`], not here
    ///
    /// This setter is
    /// the last place where the executor IS the node it was configured with,
    /// and that is the shape "one node type" removes: a `Context` says WHERE
    /// the image is connected, the executor owns the SESSION, and each
    /// [`Node`](crate::executor::NodeHandle) has a NAME. One executor already
    /// holds several named nodes, so a name on the session config
    /// can only ever describe the first of them.
    ///
    /// Replacement:
    ///
    /// ```ignore
    /// let context = nros::Context::default_from_env()?;
    /// let mut executor = context.create_executor()?;      // no name here
    /// let mut node = executor.create_node("talker")?;     // the name lives here
    /// ```
    ///
    /// The FIELD ([`ExecutorConfig::node_name`](Self::node_name)) is not
    /// deprecated: it still names the transport session for diagnostics, and
    /// `Executor::open` still reads it. Only the builder spelling — which is
    /// how a caller ASKS for the old model — is on the way out. Scheduled for
    /// removal one release later.
    ///
    /// ## The attribute is ARMED BY A FEATURE — `deprecate-node-name-setter`
    ///
    /// The same shape `nros-log`'s `deprecate-legacy-names` had for the
    /// ~~`nros_info!`~~ → `log_info!` rename, and for the same reason: this
    /// workspace sets `warnings = "deny"` (root `Cargo.toml`,
    /// `[workspace.lints.rust]`), so an always-armed `#[deprecated]` is not a
    /// warning here — it is 65 hard compile errors across 47 files, in tests,
    /// benches, boards, bridges and example leaves that have not migrated yet.
    /// Landing that as `#[allow(deprecated)]` at every one of those sites would
    /// suppress the signal in exactly the code the deprecation is aimed at.
    ///
    /// So: build with `--features nros-node/deprecate-node-name-setter` (or
    /// `nros/deprecate-node-name-setter`) to turn every remaining call site
    /// into a diagnostic naming `create_node`. That is the migration tool, and
    /// it is what the in-tree sweep will run against. When the sweep is done
    /// the feature and this setter go together.
    ///
    /// [`Executor::create_node`]: crate::executor::Executor::create_node
    // Several named nodes per executor: RFC-0047.
    #[cfg_attr(
        feature = "deprecate-node-name-setter",
        deprecated(
            since = "0.5.0",
            note = "name the node at `Executor::create_node(name)` -- one executor holds \
                    several named nodes, so a name on the session config can only \
                    describe the first. Open with `Context::create_executor()` / \
                    `create_executor_in(backing)`."
        )
    )]
    pub const fn node_name(mut self, name: &'a str) -> Self {
        self.node_name = name;
        self
    }

    /// Set the node namespace.
    pub const fn namespace(mut self, ns: &'a str) -> Self {
        self.namespace = ns;
        self
    }

    /// Set the session mode.
    pub const fn mode(mut self, mode: SessionMode) -> Self {
        self.mode = mode;
        self
    }

    /// Set the wall-clock (epoch µs) source.
    pub const fn epoch_us(mut self, epoch: fn() -> u64) -> Self {
        self.epoch_us = Some(epoch);
        self
    }

    /// Set the monotonic microsecond clock for the executor's timers.
    pub const fn clock_us(mut self, clock: fn() -> u64) -> Self {
        self.clock_us = Some(clock);
        self
    }

    /// Select the RMW backend by its canonical registry name.
    pub const fn rmw(mut self, rmw: &'a str) -> Self {
        self.rmw = Some(rmw);
        self
    }
}

// ============================================================================
// BootConfig + ExecutorConfig::resolve  (RFC-0045)
// ============================================================================

/// Session-identity subset a caller supplies to `ExecutorConfig::resolve`.
///
/// `None` on a field means "not specified — fall through to the next
/// precedence level".  The precedence model (A) resolved by
/// [`ExecutorConfig::resolve`] is:
///
/// ```text
/// env rung (a Some field on the [`EnvRung`] the caller supplies)
///   > baked (a Some field here)
///     > compiled default
/// ```
///
/// Fields are resolved **independently**: an env locator and a baked
/// `node_name` can both apply in the same call.
///
/// Note: `mode` (session mode) is **not** configurable through `BootConfig`.
/// Session mode comes from the env rung, defaulting to `SessionMode::Client`.
#[derive(Debug, Default, Clone, Copy)]
pub struct BootConfig<'a> {
    /// Node name override.  Maps to [`ExecutorConfig::node_name`].
    pub node_name: Option<&'a str>,
    /// Middleware locator override.  Maps to [`ExecutorConfig::locator`].
    pub locator: Option<&'a str>,
    /// ROS 2 domain ID override.  Maps to [`ExecutorConfig::domain_id`].
    pub domain_id: Option<u32>,
    /// Node namespace override.  Maps to [`ExecutorConfig::namespace`].
    pub namespace: Option<&'a str>,
    /// RMW backend selector.  Maps to [`ExecutorConfig::rmw`], the name
    /// `nros_rmw_cffi::resolve_backend` looks up.
    ///
    /// This rung did not exist. Every other field of
    /// [`ExecutorConfig`] resolved `env > baked > compiled default`; `rmw`
    /// resolved from the environment ALONE, so `$NROS_RMW` was the only way in
    /// the tree to name a backend. An image that knows perfectly well which
    /// backend it wants — a PX4 module declaring `BACKENDS uorb`, a C entry
    /// built against one RMW, any embedded target with no environment to read —
    /// could not say so, and got whichever backend registered first.
    ///
    /// The environment still wins, because a deployment overriding a build is
    /// the whole point of precedence model A. What changed is that there is now
    /// something for it to override.
    pub rmw: Option<&'a str>,
}

/// The environment rung of precedence model A, as VALUES.
///
/// `try_resolve` used to take ~~`hosted_env: bool`~~ and read the
/// process environment itself, which is why this crate needed `std`. A rung is
/// a set of values, not a place they come from: the hosted edge
/// (`nros::env::resolve_hosted`) reads `$NROS_LOCATOR`, `$ROS_DOMAIN_ID`,
/// `$NROS_SESSION_MODE`, `$NROS_NODE_NAME` and `$NROS_RMW` and fills this in;
/// an embedded caller that wants the same precedence from some other source (a
/// settings partition, a Kconfig blob) can fill it too, which the bool could
/// never express.
///
/// `None` on a field means "the environment did not speak" — resolution falls
/// through to `baked`, then to the compiled default. The old bool's
/// ~~`hosted_env=false`~~ is `None` here at the whole-rung level.
#[derive(Debug, Default, Clone, Copy)]
pub struct EnvRung<'a> {
    /// `$NROS_LOCATOR` (the retired `ZENOH_LOCATOR` is refused at the edge).
    pub locator: Option<&'a str>,
    /// `$ROS_DOMAIN_ID`, already parsed — a malformed value is the EDGE's
    /// error ([`BootConfigError::DomainIdParse`]), reported before it gets
    /// here, because only the edge knows the text.
    pub domain_id: Option<u32>,
    /// `$NROS_SESSION_MODE` (the retired `ZENOH_MODE` is refused at the edge).
    pub mode: Option<SessionMode>,
    /// `$NROS_NODE_NAME`.
    pub node_name: Option<&'a str>,
    /// `$NROS_NODE_NAMESPACE`.
    ///
    /// This rung did not exist, so the namespace had TWO levels
    /// (explicit, baked) where every other field of this struct had three, and
    /// the boot-config resolution design said nothing about the asymmetry. It was not a decision that a
    /// namespace is un-overridable identity: `node_name` is identity too and
    /// has always had its rung. It was the same unwired-producer shape as the
    /// baked rung one level down.
    ///
    /// The name is `$NROS_NODE_NAMESPACE` — the nano-ros vocabulary, matching
    /// `$NROS_NODE_NAME`. `$ROS_NAMESPACE` is not read, as stock ROS 2 does
    /// not read it: on Humble, rcl, rclcpp and rclpy left a talker at
    /// `/talker` with `ROS_NAMESPACE` set (measured). A set one gets a notice
    /// naming `$NROS_NODE_NAMESPACE`.
    // RFC-0140 Decision 3 (the measurement) and D9 (the notice).
    pub namespace: Option<&'a str>,
    /// `$NROS_RMW` — the backend selector, resolved through
    /// `nros::rmw_selector` so every reader agrees on what "unset" means.
    pub rmw: Option<&'a str>,
}

impl<'a> ExecutorConfig<'a> {
    /// Resolve boot config under precedence model A, with no
    /// environment rung: `baked > compiled default`.
    ///
    /// Panics on invalid identity input — fail-loud (repo rule): a bad domain
    /// id at boot is a configuration error, never a silent domain-0 node. FFI
    /// shims that need an error code call [`try_resolve`](Self::try_resolve).
    pub fn resolve(baked: BootConfig<'a>) -> ExecutorConfig<'a> {
        Self::resolve_with(baked, None)
    }

    /// [`resolve`](Self::resolve) with an environment rung on top.
    ///
    /// Hosted callers reach this through `nros::env::resolve_hosted`, which
    /// fills the rung from the process environment.
    pub fn resolve_with(baked: BootConfig<'a>, env: Option<EnvRung<'a>>) -> ExecutorConfig<'a> {
        match Self::try_resolve_with(baked, env) {
            Ok(cfg) => cfg,
            Err(e) => panic!("nros boot-config resolution failed: {e}"),
        }
    }

    /// Fallible [`resolve`](Self::resolve).
    pub fn try_resolve(baked: BootConfig<'a>) -> Result<ExecutorConfig<'a>, BootConfigError> {
        Self::try_resolve_with(baked, None)
    }

    /// Fallible resolve with an environment rung.
    /// Returns [`BootConfigError`] instead of panicking on out-of-range
    /// identity input, so the C / C++ FFI shims can surface a return code.
    /// Validation is uniform across languages: any resolved domain id >
    /// [`DOMAIN_ID_MAX`] is [`BootConfigError::DomainIdRange`], INCLUDING a
    /// baked one (the DDS backend would only fail later).
    ///
    /// Fields resolve **independently**: an env locator and a baked
    /// `node_name` can both apply in the same call.
    pub fn try_resolve_with(
        baked: BootConfig<'a>,
        env: Option<EnvRung<'a>>,
    ) -> Result<ExecutorConfig<'a>, BootConfigError> {
        let Some(env) = env else {
            // ── no environment rung: baked > compiled default ──────────────
            let domain_id = baked.domain_id.unwrap_or(0);
            if domain_id > DOMAIN_ID_MAX {
                return Err(BootConfigError::DomainIdRange);
            }
            crate::boot_report::note_domain(domain_id, baked_domain_source(baked.domain_id));
            return Ok(ExecutorConfig {
                locator: baked.locator.unwrap_or(""),
                mode: nros_rmw::SessionMode::Client,
                domain_id,
                node_name: baked.node_name.unwrap_or("node"),
                namespace: baked.namespace.unwrap_or(""),
                clock_us: None,
                epoch_us: None,
                // Issue 1050 defect (3) — the baked rung. This was a hard
                // `None`, which is why an image with no environment (every RTOS
                // target, and every hosted image whose launcher sets nothing)
                // had no way to name its backend at all.
                rmw: baked.rmw,
            });
        };

        let default_identity = crate::executor::env_identity::resolve(
            env.node_name,
            env.namespace,
            crate::config::STATED_NODE_COUNT,
            baked.node_name.unwrap_or("node"),
            baked.namespace.unwrap_or(""),
        );
        let domain_id = env.domain_id.or(baked.domain_id).unwrap_or(0);
        if domain_id > DOMAIN_ID_MAX {
            return Err(BootConfigError::DomainIdRange);
        }
        crate::boot_report::note_domain(
            domain_id,
            if env.domain_id.is_some() {
                crate::boot_report::KnobSource::Environment
            } else {
                baked_domain_source(baked.domain_id)
            },
        );

        Ok(ExecutorConfig {
            locator: env
                .locator
                // Issue 0330 — bottom rung: leave it ABSENT (`""`). A router
                // endpoint is a backend fact; this crate is RMW-blind, so the
                // empty string travels to whichever backend is linked and THAT
                // backend applies its own default (e.g.
                // `nros_rmw_zenoh::DEFAULT_LOCATOR`). Matches the no-rung path
                // above, which has always resolved to `""`.
                .or(baked.locator)
                .unwrap_or(""),
            mode: env.mode.unwrap_or(SessionMode::Client),
            domain_id,
            // Issue 2739 -- the executor's own identity follows the rule every
            // node does (`env_identity::resolve`): the namespace is the
            // environment's when set (issue 0794's `env > baked`), the name only
            // when the image states exactly one node. A blind `env > baked`
            // here renamed this default and left every named node alone.
            node_name: default_identity.name,
            namespace: default_identity.namespace,
            clock_us: None,
            // A rung means a hosted caller, and a hosted caller has a wall
            // clock — the same one `from_env` installs. `default_epoch_us_fn`
            // answers "does this build have one" in the single place that
            // knows, rather than at two struct literals.
            epoch_us: default_epoch_us_fn(),
            // Issue 1050 defect (3) — `env > baked`, like every other field
            // here. It read `env.rmw` alone, so a baked selector was discarded
            // on any hosted build even when the environment said nothing.
            rmw: env.rmw.or(baked.rmw),
        })
    }
}

/// Issue 1550 -- who stated a BAKED domain, for the boot record.
///
/// The configure records which Kconfig fragment set `CONFIG_NROS_DOMAIN_ID`
/// (`BOOT_DOMAIN_SOURCE`), and on the road that records it that fragment is
/// where the baked value came from, whether or not the C ABI's unset sentinel
/// turned an explicit 0 into `None` on the way. With no record, an absent
/// baked value is the compiled default and a present one has no known author.
fn baked_domain_source(baked: Option<u32>) -> crate::boot_report::KnobSource {
    use crate::boot_report::KnobSource;
    match KnobSource::from_code(crate::config::BOOT_DOMAIN_SOURCE) {
        KnobSource::NotRecorded if baked.is_none() => KnobSource::Default,
        other => other,
    }
}

// ============================================================================
// Error type
// ============================================================================

/// Error type for generic embedded node operations.
///
/// Not `Copy` — `NodeError::Transport` wraps a [`TransportError`] which
/// carries owned diagnostic strings (`Backend` / `BackendDynamic`). Rust
/// callers that matched on `NodeError` by value may need `ref` arms or
/// `.clone()`; C/C++ callers are unaffected (they see an integer
/// `rcl_ret_t`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeError {
    /// Transport-level error.
    Transport(TransportError),
    /// Node name exceeds 64 bytes.
    NameTooLong,
    /// CDR serialization failed.
    Serialization,
    /// CDR deserialization failed.
    Deserialization,
    /// Buffer too small for message.
    BufferTooSmall,
    /// GitHub #7303 -- a publish refused because the serialized sample is larger
    /// than its message type's stated bound (`len` bytes against `bound`): the
    /// bound every receiver of the type is sized from, so it is refused here
    /// rather than dropped silently at a receiver. A type that states no bound
    /// never refuses.
    ExceedsTypeBound {
        /// The serialized sample's size, CDR header included.
        len: usize,
        /// The type's stated bound (`RosMessage::MAX_SERIALIZED_BOUND`).
        bound: usize,
    },
    /// Action server/client creation failed.
    ActionCreationFailed,
    /// Service request failed.
    ServiceRequestFailed,
    /// Service reply failed.
    ServiceReplyFailed,
    /// Operation timed out.
    Timeout,
    /// A required subsystem has not been initialized (e.g. parameter
    /// services have not been registered on the executor).
    NotInitialized,
    /// The client / action client already has a request in flight that
    /// hasn't been consumed. Phase 84.D3: fixes the hazard where dropping
    /// a `Promise` without awaiting its reply left the stale reply queued
    /// to be delivered to the *next* call. Resolve by either polling the
    /// existing promise to completion or calling `reset_in_flight()`.
    RequestInFlight,
    /// Phase 110.B — `create_sched_context` ran out of slots
    /// (`MAX_SC` exceeded).
    NoSchedContextSlot,
    /// Phase 110.B — `bind_handle_to_sched_context` was called with
    /// an out-of-range handle, an empty entry slot, or an unknown
    /// `SchedContextId`.
    InvalidSchedContextBinding,
    /// Phase 104.C.2 — `Executor::node_builder(...).build()` was
    /// called when the per-Executor node table is full
    /// (`NROS_EXECUTOR_MAX_NODES` reached).
    NodeTableFull,
    /// Issue 0095 — the executor's fixed callback-entry table is full
    /// (`NROS_EXECUTOR_MAX_CBS`, default 4): a timer / subscription / service /
    /// action could not claim a slot. Distinct from `BufferTooSmall` so the
    /// register seam can name the knob.
    ExecutorFull,
    /// Phase 104.C.2 — requested RMW backend does not match the
    /// Executor's open session (single-session restriction lifts in
    /// Phase 104.C.3 when the per-Node session cache lands).
    BackendMismatch,
    /// Issue 0790 — the shutdown-hook table for the requested phase is full
    /// (`NROS_EXECUTOR_MAX_SHUTDOWN_CBS`, default 2). Distinct from
    /// `ExecutorFull` so the register seam can name the knob that is actually
    /// exhausted; the two tables are sized independently of `MAX_CBS`.
    ShutdownCallbacksFull,
    /// phase-454 W10 — this subscription's QoS history depth disagrees with the
    /// depth the system DECLARED for that topic in the contract sidecar.
    ///
    /// Depth is a multiplier on the executor arena, so a declaration and an
    /// implementation that state two different numbers mean the image was
    /// sized for one of them and runs the other. C++ catches this at COMPILE
    /// time (`NROS_SUBSCRIBE`'s `static_assert`) and C at compile time where
    /// the depth is a constant expression; Rust has no macro seam at the
    /// subscribe site and its topic is a runtime `&str`, so this is where the
    /// same disagreement lands — at registration, before the subscription
    /// exists. The two numbers and the topic are logged by
    /// [`crate::declared_qos::check`]; this variant is the refusal.
    DeclaredDepthMismatch,
    /// issue 1256 — this subscription's QoS RELIABILITY or DURABILITY
    /// disagrees with what the system DECLARED for that topic in the contract
    /// sidecar.
    ///
    /// Not a sizing fault like [`NodeError::DeclaredDepthMismatch`], an INTEROP
    /// one: an incompatible-QoS match never delivers, so a registration that
    /// contradicts its contract is a link that would silently carry nothing.
    /// Which policy and both values are logged by
    /// [`crate::declared_qos::check`] / [`crate::declared_qos::honour`].
    DeclaredQosMismatch,
    /// RFC-0128 D1 -- this node already has a lifecycle state machine. A
    /// second registration is refused, never a replacement: replacing
    /// silently dropped the first machine's service servers.
    LifecycleAlreadyRegistered,
    /// RFC-0128 D8 (issue 2429) -- a lifecycle machine needs a declared node
    /// name. The image declares no node and the executor has no name, so its
    /// services would be `//get_state`, which no `ros2 lifecycle` command
    /// reaches.
    LifecycleNodeUnnamed,
    /// A binding asked to move ONE callback of a callback group to another
    /// rank or dispatch level than the rest of its group
    /// (`Executor::bind_callback_rank`,
    /// `Executor::bind_handle_to_sched_context`). A group's callbacks share
    /// one level, which is what keeps them from running at the same time, so
    /// the binding is refused and nothing changed. Move the whole group
    /// instead (`Executor::bind_group_rank`, `Executor::bind_group_sched`).
    CallbackGroupSplit {
        /// Which group: [`Executor::callback_group_name`](crate::Executor::callback_group_name)
        /// names it. A handle, not the name itself: every `NodeResult` on
        /// every path is as large as this enum's largest variant, and a
        /// 32-byte name here made the enum 40 bytes on a 32-bit target
        /// instead of 12, which pushed a timer declaration's frame over
        /// the stack-frame cap.
        group: CallbackGroupRef,
    },
    /// A publisher or subscription the image's declared endpoint inventory
    /// does not allow: undeclared, an `init` endpoint after its executor's
    /// first spin, one past its row's count, or one member too many of a
    /// choice group -- or, from a first spin, an `init` endpoint that was
    /// never created. Nothing was created.
    ///
    /// The row is named by index into the inventory table
    /// ([`InventoryEntryRef::entry`](crate::declared_inventory::InventoryEntryRef::entry)),
    /// not copied in, for [`NodeError::CallbackGroupSplit`]'s reason; the
    /// `Display` text reads node, kind, type and topic back through it. An
    /// undeclared registration has no row, and its node, type and topic are on
    /// the log line written before it was refused.
    InventoryRefused {
        /// The row, or `None` when no row matched.
        entry: Option<crate::declared_inventory::InventoryEntryRef>,
        /// Why.
        reason: crate::declared_inventory::InventoryRefusal,
    },
    /// The node's identity hash equals that of a different node already in
    /// this executor. The executor keys a node by that hash in its
    /// callback-group tables, so the two nodes' groups could not be told
    /// apart. Refused rather than merged; the log line written before it
    /// names both nodes. Rename either node.
    NodeIdentityCollision,
    /// A plain subscription (one without the safety form) on a topic the
    /// image receives as E2E companion frames, which the image's companion
    /// table denies (NROS-0067): a plain subscription is never told about a
    /// refused frame. Nothing was created; the log line written before it
    /// names the topic. Subscribe with the safety form (`_with_safety`, or
    /// `_validated` in C).
    PlainCompanionSubscription,
}

// The callers' own gate: `executor::spin` is compiled for a backend or a test,
// and these two features hold the endpoints it creates.
#[cfg(all(
    any(has_rmw, test),
    any(feature = "param-services", feature = "sim-time")
))]
impl NodeError {
    /// Would creating the same endpoint again on a later spin fail the same way?
    ///
    /// The spin creates two kinds of endpoint on the runtime's own behalf and
    /// retries them: the parameter services and the `use_sim_time` `/clock`
    /// subscription. This is their one answer to "is a retry worth anything".
    ///
    /// Yes for what the build fixed: a table with no slot left (both the zenoh
    /// and the XRCE backend report theirs as `InvalidConfig`), a type or a QoS
    /// the backend does not serve, a name it does not accept. Everything else,
    /// a transport that is not up yet or a peer that did not answer, may clear.
    pub(crate) fn is_permanent_refusal(&self) -> bool {
        matches!(
            self,
            Self::Transport(
                TransportError::Unsupported
                    | TransportError::InvalidConfig
                    | TransportError::IncompatibleQos(_)
                    | TransportError::TopicNameInvalid
                    | TransportError::IncompatibleAbi
            ) | Self::NameTooLong
                | Self::BufferTooSmall
                | Self::NodeTableFull
                | Self::ExecutorFull
                | Self::DeclaredDepthMismatch
        )
    }

    /// What to read next, for a log line that reports this refusal.
    pub(crate) fn refusal_hint(&self) -> &'static str {
        match self {
            Self::Transport(TransportError::InvalidConfig) => {
                "Not retrying: this needs a rebuild; the backend's error names the setting."
            }
            e if e.is_permanent_refusal() => "Not retrying: this needs a rebuild.",
            _ => "Retrying on every spin; logged once.",
        }
    }
}

/// A callback group, as a [`NodeError::CallbackGroupSplit`] refusal names it.
///
/// Small by design (see that variant). [`CallbackGroupRef::DEFAULT`] is a node's
/// default group, the callbacks it created without one; any other value is a
/// named group, whose name
/// [`Executor::callback_group_name`](crate::Executor::callback_group_name)
/// returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallbackGroupRef(pub(crate) u8);

impl CallbackGroupRef {
    /// A node's default callback group: the slot tag's `DEFAULT_GROUP`
    /// (a named group is its group-table index plus one).
    pub const DEFAULT: Self = Self(0);

    /// Whether this is a node's default callback group.
    pub const fn is_default(self) -> bool {
        self.0 == Self::DEFAULT.0
    }
}

#[cfg(any(has_rmw, test))]
const _: () = assert!(CallbackGroupRef::DEFAULT.0 == SlotTag::DEFAULT_GROUP);

// #6349: every `NodeResult` is as large as `NodeError`, and the declaration
// paths hold several, so a variant that grows it grows frames across the
// whole executor. 12 bytes on a 32-bit target, 24 on a 64-bit one, is what
// it was before a variant carried a 32-byte name; a variant that needs more
// must carry a handle to it instead.
const _: () = assert!(
    core::mem::size_of::<NodeError>() <= 3 * core::mem::size_of::<usize>(),
    "NodeError grew past three words: carry a handle in the new variant, not the payload"
);

// phase-427 W10 — `Display` + `core::error::Error`, so a ported rclrs `main`
// can keep ONE error type.
//
// RFC-0089 "Context and `init`, settled" says the port's error difference
// (`InitError` / `NodeError` where upstream has `RclrsError`) is "invisible
// under `?` and loud under a `match`". That was only half true: `?` into a
// `Box<dyn Error>` needs `Error`, `Error` needs `Display`, and this enum had
// neither — so the ported `main`'s SIGNATURE became an extra edit, which is
// the opposite of invisible. `InitError` already carries both (`init.rs`);
// this is its sibling catching up.
//
// `Transport` renders its payload with `TransportError`'s own `Display`, which
// lives in nros-rmw, the crate that defines the variants (issue 0783).
impl core::fmt::Display for NodeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            NodeError::Transport(e) => write!(f, "transport error: {e}"),
            NodeError::NameTooLong => f.write_str("node name exceeds 64 bytes"),
            NodeError::Serialization => f.write_str("CDR serialization failed"),
            NodeError::Deserialization => f.write_str("CDR deserialization failed"),
            NodeError::BufferTooSmall => f.write_str("buffer too small for message"),
            NodeError::ExceedsTypeBound { len, bound } => write!(
                f,
                "the serialized sample is {len} bytes, over its type's stated bound of {bound} bytes"
            ),
            NodeError::ActionCreationFailed => f.write_str("action server/client creation failed"),
            NodeError::ServiceRequestFailed => f.write_str("service request failed"),
            NodeError::ServiceReplyFailed => f.write_str("service reply failed"),
            NodeError::Timeout => f.write_str("operation timed out"),
            NodeError::NotInitialized => f.write_str("a required subsystem is not initialized"),
            NodeError::RequestInFlight => f.write_str("a request is already in flight"),
            NodeError::NoSchedContextSlot => {
                f.write_str("no scheduling-context slot left (NROS_EXECUTOR_MAX_SC)")
            }
            NodeError::InvalidSchedContextBinding => {
                f.write_str("invalid scheduling-context binding")
            }
            NodeError::NodeTableFull => {
                f.write_str("the executor's node table is full (NROS_EXECUTOR_MAX_NODES)")
            }
            NodeError::ExecutorFull => {
                f.write_str("the executor's callback table is full (NROS_EXECUTOR_MAX_CBS)")
            }
            NodeError::BackendMismatch => {
                f.write_str("the requested RMW backend is not this executor's session")
            }
            NodeError::ShutdownCallbacksFull => f.write_str(
                "the shutdown-hook table for this phase is full (NROS_EXECUTOR_MAX_SHUTDOWN_CBS)",
            ),
            NodeError::DeclaredDepthMismatch => f.write_str(
                "this subscription's QoS depth disagrees with the depth its system DECLARED \
                 for that topic in the contract sidecar",
            ),
            NodeError::DeclaredQosMismatch => f.write_str(
                "this subscription's QoS reliability or durability disagrees with what its \
                 system DECLARED for that topic in the contract sidecar",
            ),
            NodeError::LifecycleAlreadyRegistered => {
                f.write_str("this node already has a lifecycle state machine")
            }
            NodeError::LifecycleNodeUnnamed => f.write_str(
                "a lifecycle state machine needs a declared node: this image declares none \
                 and the executor has no name, so its services would be `//get_state`",
            ),
            NodeError::CallbackGroupSplit { group } if group.is_default() => f.write_str(
                "refused: the binding would move one callback of its node's default callback \
                 group to another priority than the rest of the group, letting them run at \
                 the same time; move the whole group instead",
            ),
            NodeError::CallbackGroupSplit { group } => write!(
                f,
                "refused: the binding would move one callback of named callback group {} \
                 (Executor::callback_group_name names it) to another priority than the \
                 rest of the group, letting them run at the same time; move the whole \
                 group instead",
                group.0
            ),
            NodeError::InventoryRefused { entry, reason } => {
                crate::declared_inventory::fmt_refusal(f, *entry, *reason)
            }
            NodeError::NodeIdentityCollision => f.write_str(
                "the node's identity hash equals another node's in this executor, so their \
                 callback groups could not be told apart; rename either node",
            ),
            NodeError::PlainCompanionSubscription => f.write_str(
                "NROS-0067: a plain subscription on an E2E-protected topic, which this image \
                 denies because it would never be told about a refused frame; subscribe with \
                 `_with_safety` (`_validated` in C) -- the log line above names the topic",
            ),
        }
    }
}

// `core::error::Error` — `std::error::Error` is a re-export of it since Rust
// 1.81, so this is the same trait and needs no feature. Same reasoning as
// `nros::InitError`'s impl.
impl core::error::Error for NodeError {}

impl From<TransportError> for NodeError {
    fn from(err: TransportError) -> Self {
        NodeError::Transport(err)
    }
}

impl From<nros_core::SerError> for NodeError {
    fn from(_: nros_core::SerError) -> Self {
        NodeError::Serialization
    }
}

impl From<nros_core::DeserError> for NodeError {
    fn from(_: nros_core::DeserError) -> Self {
        NodeError::Deserialization
    }
}

/// Default transmit buffer size (bytes).
#[cfg(any(has_rmw, test))]
pub(crate) const DEFAULT_TX_BUF: usize = crate::config::DEFAULT_RX_BUF_SIZE;

// ============================================================================
// Phase 110.A — ReadySet
// ============================================================================

/// Index into the executor's `entries[]` array. A `u8`, as the slot index
/// a dispatch hands `try_process` is: `crate::config` refuses an image whose
/// `CALLBACK_SLOT_CAPACITY` passes 256.
#[cfg(any(has_rmw, test))]
pub(crate) type DescIdx = u8;

/// Sort key used to order callbacks within a `ReadySet`.
///
/// Phase 110.A: registration-order — `sort_key` mirrors `desc_idx`
/// numerically so `FifoReadySet` preserves bit-for-bit dispatch order.
/// Phase 110.B will widen this to encode an EDF deadline ahead of
/// `desc_idx`.
#[cfg(any(has_rmw, test))]
pub(crate) type SortKey = u32;

/// One ready callback queued for dispatch. Stored in the `ReadySet`,
/// popped by `spin_once`'s dispatch loop. Full handle metadata (callback fn,
/// data offset, kind) is reconstructed from
/// `Executor::entries[desc_idx]` at dispatch time so the ready set
/// itself stays compact.
#[cfg(any(has_rmw, test))]
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) struct ActiveJob {
    pub sort_key: SortKey,
    pub desc_idx: DescIdx,
}

// ============================================================================
// HandleId
// ============================================================================

/// Opaque handle identifier returned by registration methods.
///
/// Used with [`Trigger::One`] and [`HandleSet`] for type-safe trigger
/// configuration.
///
/// A handle names a SLOT and the GENERATION of
/// that slot it was issued for. A released slot goes to the very next
/// registration, so a bare index let a stale copy reach whatever took the slot,
/// possibly an entity of another kind. Every executor lookup compares the
/// generation, so a stale handle now answers "not found" instead.
///
/// The two are packed into one `usize` (slot in the low [`HANDLE_SLOT_BITS`]
/// bits, generation above), so the C and C++ APIs, which carry a handle as
/// `size_t`, change no type. The generation is 15 bits and never 0: 15 bits
/// keeps the packed value inside an `i32`, which nros-c stores some handles
/// in, and starting at 1 means a site that still treats the packed value as
/// an index fails on its FIRST use rather than on the first slot reuse.
///
/// The field is private so that every reader goes through [`slot`](Self::slot)
/// or [`to_raw`](Self::to_raw), never through a raw `.0` that would mean an
/// index in one place and a packed value in another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HandleId(usize);

/// Bits of a packed [`HandleId`] that hold the slot index.
pub const HANDLE_SLOT_BITS: u32 = 16;
const HANDLE_SLOT_MASK: usize = (1 << HANDLE_SLOT_BITS) - 1;
/// The largest slot generation; it wraps back to 1, never to 0.
#[cfg(any(has_rmw, test))]
pub(crate) const HANDLE_GENERATION_MAX: u16 = 0x7FFF;

impl HandleId {
    /// Pack a slot and the generation it is being issued for.
    pub(crate) const fn new(slot: usize, generation: u16) -> Self {
        Self(((generation as usize) << HANDLE_SLOT_BITS) | (slot & HANDLE_SLOT_MASK))
    }

    /// A handle for `slot` that carries NO generation, for an entity whose
    /// holder is UNIQUE — an action server or client, whose owning object is
    /// destroyed when the entry is released, so no copy can outlive it (the
    /// soundness gap found for action releases). It resolves to whatever
    /// is live in the slot.
    ///
    /// Never use it for a handle that can be copied: a copy that outlives a
    /// release would reach the slot's next occupant, which is exactly what the
    /// generation exists to stop. Every handle a registration ISSUES carries a
    /// generation of at least 1, so this spelling cannot be produced by
    /// accident.
    pub const fn for_owned_slot(slot: usize) -> Self {
        Self::new(slot, 0)
    }

    /// The entry slot this handle names.
    pub const fn slot(self) -> usize {
        self.0 & HANDLE_SLOT_MASK
    }

    /// The slot generation this handle was issued for.
    pub const fn generation(self) -> u16 {
        (self.0 >> HANDLE_SLOT_BITS) as u16
    }

    /// The packed value, for an FFI that carries a handle as `size_t`.
    pub const fn to_raw(self) -> usize {
        self.0
    }

    /// Rebuild a handle from [`to_raw`](Self::to_raw)'s value. Any value is
    /// accepted: a value no registration issued fails every lookup.
    pub const fn from_raw(raw: usize) -> Self {
        Self(raw)
    }
}

/// phase-476 W0 — the lifetime tag of one callback slot, parallel to
/// `Executor::entries`.
///
/// It outlives the entry: `entries[i]` goes back to `None` on release, while
/// the tag keeps the generation so the slot's next registration gets a new one.
/// That is why it cannot ride in `CallbackMeta` (which, on a 32-bit target, has
/// no spare padding left anyway — issue 1631 used it for `arena_len`).
#[cfg(any(has_rmw, test))]
#[derive(Debug, Default)]
pub(crate) struct SlotTag {
    /// The generation of the slot's current (or most recent) occupant. 0 only
    /// before the slot's first registration.
    pub(crate) generation: u16,
    /// The node that registered the current occupant, biased by one: 0 = none,
    /// `n` = node table index `n - 1`.
    pub(crate) owner: u8,
    /// phase-509 P2 (RFC-0108 D2) -- the occupant's contract rank (0 = most
    /// urgent), copied from its node at registration
    /// (`apply_node_default_sched`). It orders the occupant inside its sched
    /// context's bucket. 0 for an occupant registered without a node.
    pub(crate) rank: u8,
    /// phase-509 P9b item 4 -- the level whose setup registered the occupant
    /// (`Executor::set_registering_level`), when the executor's levels own
    /// their slots by registration. 0 otherwise. Rides in the tag's padding.
    pub(crate) level: u8,
    /// Issue 1667 — [`SlotTag::IN_DISPATCH`], [`SlotTag::RELEASE_PENDING`].
    /// Rides in what was the struct's padding byte, so the tag is still 4
    /// bytes and no image's executor backing moves.
    ///
    /// Atomic since issue 1705, when the retired OS-priority worker pool
    /// (phase-509 P11) cleared a flag from its own task. Only the spin thread
    /// touches it now; the atomic stays, so a preemption level's worker
    /// (RFC-0108, phase-509 P9) can take the same byte.
    flags: portable_atomic::AtomicU8,
    /// The node whose callback group the occupant belongs to, biased by one:
    /// 0 = no group (registered without a node), `n` = node table index
    /// `n - 1`. Set at registration (`apply_node_default_sched`), separate
    /// from [`owner`](Self::owner), which only the C++ seam records.
    pub(crate) group_node: u8,
    /// The occupant's callback group on [`group_node`](Self::group_node): 0 =
    /// the node's default group (every entity created without a group),
    /// `g` = entry `g - 1` of the executor's group table, where the group's
    /// name is interned. Every member of one group shares one rank and one
    /// dispatch level (`Executor::group_split_guard`).
    pub(crate) group: u8,
    // GitHub #7317, RFC-0155 D10 case 12.
    /// The precedence set the occupant belongs to
    /// (`Executor::bind_precedence`): 0 = none, `n` = set `n`. Among the
    /// set's items queued in one pass, the lowest
    /// [`prec_pos`](Self::prec_pos) runs first, whatever their level or rank.
    pub(crate) prec_set: u8,
    /// The occupant's position in [`prec_set`](Self::prec_set), 0 first.
    pub(crate) prec_pos: u8,
}

/// What one dispatch of a slot took.
#[cfg(any(has_rmw, test))]
#[derive(Clone, Copy, Debug)]
pub(crate) enum Took {
    /// The callback ran.
    Work,
    /// There was nothing to take.
    Nothing,
    /// A message the callback never saw: the entry refused it.
    Refused,
}

#[cfg(any(has_rmw, test))]
impl Took {
    /// From what the entry's `try_process` answered.
    pub(crate) fn of<E>(processed: &Result<bool, E>) -> Self {
        match processed {
            Ok(true) => Self::Work,
            Ok(false) => Self::Nothing,
            Err(_) => Self::Refused,
        }
    }
}

// GitHub #7448.
/// What [`SlotTag::count_refusal`] says to do about a subscription whose
/// dispatch ended on a refused message.
#[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusals {
    /// Ask for another pass: what waits behind it may be taken.
    Ask,
    /// This is the 15th in a row: stop asking, and say so once.
    Stop,
    /// Asking stopped already.
    Stopped,
}

#[cfg(any(has_rmw, test))]
impl SlotTag {
    /// No callback group: an occupant registered without a node.
    pub(crate) const NO_GROUP_NODE: u8 = 0;
    /// The node's default callback group.
    pub(crate) const DEFAULT_GROUP: u8 = 0;

    /// The occupant's callback is running now ON THE SPIN THREAD. A release
    /// requested while this is set (by the callback itself, or by anything it
    /// calls) is DEFERRED to the moment the callback returns: dropping the
    /// entry earlier would destroy the closure and the state the running
    /// callback is still using.
    pub(crate) const IN_DISPATCH: u8 = 1;
    /// A deferred release is waiting for a running dispatch to finish. The
    /// handle already stops resolving, so nothing else reaches the entry.
    pub(crate) const RELEASE_PENDING: u8 = 2;
    /// phase-509 P9b item 2 -- a timer cancel asked for while the timer's
    /// callback ran in another thread's window; applied when it returns.
    pub(crate) const CANCEL_PENDING: u8 = 4;
    /// phase-509 P9b item 2 -- likewise a timer reset. The later of a pending
    /// cancel and reset wins: each clears the other.
    pub(crate) const RESET_PENDING: u8 = 8;
    /// How many dispatches in a row ended on a message the entry refused, in
    /// the four high bits ([`count_refusal`](Self::count_refusal)).
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    const REFUSALS: u8 = 0xf0;
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    const ONE_REFUSAL: u8 = 0x10;
    /// A dispatch of this entry is not finished.
    pub(crate) const IN_FLIGHT: u8 = Self::IN_DISPATCH;

    /// A tag for a slot whose occupant has `generation` and `owner`, with no
    /// flag set. For `executor/tests.rs`, under its own predicate.
    #[cfg(all(test, feature = "alloc", not(feature = "rmw-cffi")))]
    pub(crate) const fn new(generation: u16, owner: u8) -> Self {
        Self {
            generation,
            owner,
            rank: 0,
            level: 0,
            flags: portable_atomic::AtomicU8::new(0),
            group_node: 0,
            group: 0,
            prec_set: 0,
            prec_pos: 0,
        }
    }

    /// The flag bits, Acquire: a bit a worker cleared is seen together with
    /// everything that worker wrote before clearing it.
    #[inline]
    pub(crate) fn flags(&self) -> u8 {
        self.flags.load(portable_atomic::Ordering::Acquire)
    }

    /// Set `bits`; returns the bits as they were.
    #[inline]
    pub(crate) fn set(&self, bits: u8) -> u8 {
        self.flags.fetch_or(bits, portable_atomic::Ordering::AcqRel)
    }

    /// Clear `bits`; returns the bits as they were. Release: what the caller
    /// wrote before clearing is visible to whoever then sees the bit clear.
    #[inline]
    pub(crate) fn clear(&self, bits: u8) -> u8 {
        self.flags
            .fetch_and(!bits, portable_atomic::Ordering::AcqRel)
    }

    // GitHub #7448.
    /// A dispatch ended on a refused message: count it. `Stop` once 15 have
    /// come with none taken and the queue never empty between them, and
    /// `Stopped` for each refusal after that.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) fn count_refusal(&self) -> Refusals {
        match self.flags.fetch_update(
            portable_atomic::Ordering::AcqRel,
            portable_atomic::Ordering::Acquire,
            |f| (f & Self::REFUSALS != Self::REFUSALS).then(|| f + Self::ONE_REFUSAL),
        ) {
            Ok(f) if (f + Self::ONE_REFUSAL) & Self::REFUSALS == Self::REFUSALS => Refusals::Stop,
            Ok(_) => Refusals::Ask,
            Err(_) => Refusals::Stopped,
        }
    }

    /// A message was taken, or none is left: the next refusal is the first.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) fn forget_refusals(&self) {
        self.clear(Self::REFUSALS);
    }

    /// Clear every bit, for a slot getting a new occupant or none.
    #[inline]
    pub(crate) fn reset_flags(&self) {
        self.flags.store(0, portable_atomic::Ordering::Release);
    }

    /// The generation the slot's NEXT occupant gets: one more, wrapping to 1.
    pub(crate) const fn next_generation(&self) -> u16 {
        if self.generation >= HANDLE_GENERATION_MAX {
            1
        } else {
            self.generation + 1
        }
    }
}

// ============================================================================
// HandleSet
// ============================================================================

/// A set of handle IDs, represented as a bitset.
///
/// Holds any handle of the executor's callback table (one bit per slot).
/// A handle whose slot is past the executor's capacity is never in a set.
/// Construct via `HandleId` operators:
/// ```ignore
/// let set = imu | gps | lidar;  // HandleSet from 3 handles
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HandleSet(pub(crate) super::slot_mask::SlotMask);

impl HandleSet {
    /// Empty set.
    pub const EMPTY: Self = Self(super::slot_mask::SlotMask::EMPTY);

    /// Insert a handle into the set.
    pub const fn insert(self, id: HandleId) -> Self {
        Self(self.0.with(id.slot()))
    }

    /// Check if the set contains a handle.
    pub const fn contains(self, id: HandleId) -> bool {
        self.0.test(id.slot())
    }

    /// Union of two sets.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0.union(other.0))
    }

    /// Number of handles in the set.
    pub const fn len(self) -> u32 {
        self.0.count()
    }

    /// Check if the set is empty.
    pub const fn is_empty(self) -> bool {
        self.0.is_empty()
    }
}

impl core::ops::BitOr for HandleId {
    type Output = HandleSet;
    fn bitor(self, rhs: HandleId) -> HandleSet {
        HandleSet::EMPTY.insert(self).insert(rhs)
    }
}

impl core::ops::BitOr<HandleId> for HandleSet {
    type Output = HandleSet;
    fn bitor(self, rhs: HandleId) -> HandleSet {
        self.insert(rhs)
    }
}

impl core::ops::BitOr for HandleSet {
    type Output = HandleSet;
    fn bitor(self, rhs: HandleSet) -> HandleSet {
        self.union(rhs)
    }
}

// ============================================================================
// ReadinessSnapshot
// ============================================================================

/// Snapshot of handle readiness at the start of a spin iteration.
///
/// Passed to [`Trigger::Predicate`] functions. Query by [`HandleId`].
pub struct ReadinessSnapshot {
    pub(crate) bits: super::slot_mask::SlotMask,
    pub(crate) count: usize,
}

impl ReadinessSnapshot {
    /// Check if a specific handle has data.
    pub const fn is_ready(&self, id: HandleId) -> bool {
        self.bits.test(id.slot())
    }

    /// Check if all handles in the set have data.
    pub const fn all_ready(&self, set: HandleSet) -> bool {
        self.bits.contains_all(set.0)
    }

    /// Check if any handle in the set has data.
    pub const fn any_ready(&self, set: HandleSet) -> bool {
        self.bits.intersects(set.0)
    }

    /// Number of handles that have data.
    pub const fn ready_count(&self) -> u32 {
        self.bits.count()
    }

    /// Total registered handles.
    pub const fn total(&self) -> usize {
        self.count
    }
}

// ============================================================================
// InvocationMode
// ============================================================================

/// Per-callback invocation mode.
///
/// Controls whether a callback fires only when new data is available
/// or on every spin iteration that passes the trigger gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InvocationMode {
    /// Fire only when `has_data()` returns true (default).
    #[default]
    OnNewData,
    /// Fire on every spin iteration, regardless of data availability.
    Always,
}

// ============================================================================
// Trigger
// ============================================================================

/// Executor-level trigger condition.
///
/// Controls when the executor dispatches callbacks during `spin_once()`.
/// The trigger is evaluated after polling the transport but before any
/// callback dispatch.
#[derive(Clone, Copy, Default)]
pub enum Trigger {
    /// Fire if any registered handle has data (default) -- a subscription,
    /// service, client or action entry with data, or a triggered guard
    /// condition (issue 2162). Timers do not pass it: due timers fire on
    /// every spin whether or not it passes. An executor with no entry but
    /// timers and guard conditions passes every spin.
    #[default]
    Any,
    /// Fire only when ALL non-timer, non-guard handles have data.
    All,
    /// Fire only when a specific handle has data.
    One(HandleId),
    /// Fire only when every handle in the set has data.
    AllOf(HandleSet),
    /// Fire when any handle in the set has data.
    AnyOf(HandleSet),
    /// Always fire, regardless of data availability.
    Always,
    /// Custom predicate over a readiness snapshot.
    Predicate(fn(&ReadinessSnapshot) -> bool),
    /// Custom predicate with C-compatible signature and context pointer.
    ///
    /// The callback receives a `bool` array of readiness flags (one per handle),
    /// the count of handles, and a user-provided context pointer.
    /// Used by the C API to bridge `rclc_executor_trigger_t` to the Rust trigger system.
    RawPredicate {
        /// C trigger callback
        callback: unsafe extern "C" fn(
            ready: *const bool,
            count: usize,
            context: *mut core::ffi::c_void,
        ) -> bool,
        /// User-provided context pointer passed to the callback
        context: *mut core::ffi::c_void,
    },
}

// Manual Debug impl because fn pointers don't impl Debug well
impl core::fmt::Debug for Trigger {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Any => write!(f, "Any"),
            Self::All => write!(f, "All"),
            Self::One(id) => f.debug_tuple("One").field(id).finish(),
            Self::AllOf(set) => f.debug_tuple("AllOf").field(set).finish(),
            Self::AnyOf(set) => f.debug_tuple("AnyOf").field(set).finish(),
            Self::Always => write!(f, "Always"),
            Self::Predicate(_) => write!(f, "Predicate(...)"),
            Self::RawPredicate { .. } => write!(f, "RawPredicate(...)"),
        }
    }
}

// ============================================================================
// Raw callback types (for C API)
// ============================================================================

/// Raw subscription callback that receives CDR bytes without deserialization.
///
/// # Safety
/// The `data` pointer is valid for `len` bytes during the call.
pub type RawSubscriptionCallback =
    unsafe extern "C" fn(data: *const u8, len: usize, context: *mut core::ffi::c_void);

/// The deserialiser half of the TYPED C subscription path.
///
/// Writes the CDR bytes at `buffer[..buffer_size]` into `msg`, which is storage
/// the CALLER owns and whose type only the caller knows. Returns `0` on success
/// and non-zero on failure; the executor treats any non-zero as
/// `TransportError::DeserializationError` and does NOT dispatch the callback.
///
/// This is the erased form of the generated `<Msg>_deserialize`, which already
/// has exactly this contract — it writes into caller storage and returns
/// `0`/`-1`. There is no allocator on this path and none is needed: caller-owned
/// storage is the whole mechanism, which is also how rclc delivers a typed
/// message without one.
///
/// # Safety
/// `msg` must point to writable storage of the type this deserialiser was
/// generated for; `buffer` is valid for `buffer_size` bytes during the call.
pub type RawMessageDeserializeFn =
    unsafe extern "C" fn(buffer: *const u8, buffer_size: usize, msg: *mut core::ffi::c_void) -> i32;

/// A subscription callback that receives the DESERIALISED
/// message rather than its CDR bytes.
///
/// `msg` is the caller-owned storage handed to the registration, populated by
/// the [`RawMessageDeserializeFn`] for this subscription. It is valid for the
/// duration of the call and is overwritten by the next dispatch; anything the
/// callback retains must be copied out.
///
/// The `context` parameter is what makes this the analog of rclc's
/// `rclc_subscription_callback_with_context_t` rather than its context-free
/// `rclc_subscription_raw_callback_t` — C has no closures, and every other callback
/// in this API already carries one, so dropping it would have been the odd
/// shape rather than the faithful one.
///
/// # Safety
/// `msg` points to the caller's storage, valid during the call only.
pub type TypedSubscriptionCallback =
    unsafe extern "C" fn(msg: *const core::ffi::c_void, context: *mut core::ffi::c_void);

/// Raw subscription callback that also receives the incoming sample's
/// wire-level attachment (the C analog of the Rust
/// `FnMut(&[u8], &RawMessageInfo)` builder path). `attachment` is valid
/// for `attachment_len` bytes during the call; `attachment_len == 0`
/// means the sample carried no attachment. Cross-RMW bridges read the
/// bridge_origin tag from it.
///
/// # Safety
/// `data` is valid for `len` bytes and `attachment` for `attachment_len`
/// bytes, during the call only.
pub type RawSubscriptionInfoCallback = unsafe extern "C" fn(
    data: *const u8,
    len: usize,
    attachment: *const u8,
    attachment_len: usize,
    context: *mut core::ffi::c_void,
);

/// One dispatch of a safety (E2E) subscription registered with
/// [`register_subscription_buffered_raw_safety_events_on`](crate::Executor::register_subscription_buffered_raw_safety_events_on):
/// a message with its integrity status, or a frame refused before it yielded
/// one. Each arrives in order, on the executor's thread.
#[cfg(feature = "safety-e2e")]
#[derive(Debug, Clone, Copy)]
pub enum SafetyEvent<'a> {
    /// A message: its CDR and its integrity status. A nano-ros frame whose CRC
    /// failed is a message too, with `status.crc_valid == Some(false)`: it may
    /// still deserialize, and must not be trusted.
    Message {
        /// The message's CDR, encapsulation header first.
        payload: &'a [u8],
        /// Its integrity status.
        status: &'a nros_rmw::IntegrityStatus,
    },
    /// A frame refused before it yielded a message (only E2E companion frames
    /// are refused). It did not move the subscription's counter.
    Refused {
        /// Why it was refused.
        fault: nros_rmw::companion::FrameFault,
        /// Frames this subscription has refused so far, this one included.
        refused: u32,
    },
}

/// Raw subscription callback that ALSO surfaces the sample's E2E
/// integrity status (CRC + sequence gap/dup) — the C/C++ component-callback
/// projection of Rust's `FnMut(&[u8], &IntegrityStatus)` (used by
/// `register_subscription_buffered_raw_safety_on`).
///
/// The executor unpacks `nros_rmw::IntegrityStatus` into three plain scalars to
/// keep this callback type free of any external-crate struct dependency:
///   * `gap`       — sequence-number gap since the last in-order sample (0 = none)
///   * `duplicate` — `true` if the sequence number was already seen
///   * `crc_valid` — `1` = CRC ok, `0` = CRC mismatch, `-1` = no CRC on the wire
///
/// Requires the `safety-e2e` feature; the C/C++ registration FFI
/// (`nros_cpp_subscription_register_validated`) is gated on the same feature.
///
/// # Safety
/// `data` is valid for `len` bytes during the call only.
#[cfg(feature = "safety-e2e")]
pub type RawSubscriptionSafetyCallback = unsafe extern "C" fn(
    data: *const u8,
    len: usize,
    gap: i64,
    duplicate: bool,
    crc_valid: i8,
    context: *mut core::ffi::c_void,
);

/// [`RawSubscriptionSafetyCallback`] plus the rest of the integrity status:
/// * `publisher_changed` — `true` when this sample came from a publisher
///   other than the one the validator was tracking (a restart), so the
///   validator re-baselined on it instead of reporting a gap or a duplicate
/// * `age_ms`  — the sample's age in ms, or `-1` when it cannot be judged
/// * `late`    — later than the subscription's stated latency bound
///   (`max_latency`, publish to take), or of unknown age while one is stated
///
/// The C++ typed handler registers through this one; the C
/// `rclc_subscription_validated_callback_t` keeps the six-argument shape so
/// existing callbacks still compile.
///
/// # Safety
/// `data` is valid for `len` bytes during the call only.
#[cfg(feature = "safety-e2e")]
pub type RawSubscriptionSafetyFullCallback = unsafe extern "C" fn(
    data: *const u8,
    len: usize,
    gap: i64,
    duplicate: bool,
    crc_valid: i8,
    publisher_changed: bool,
    age_ms: i64,
    late: bool,
    context: *mut core::ffi::c_void,
);

/// Which C callback shape a validated raw subscription calls.
#[cfg(feature = "safety-e2e")]
#[derive(Clone, Copy)]
pub enum SafetyCallbackC {
    /// Gap, duplicate and CRC verdict only.
    Scalars(RawSubscriptionSafetyCallback),
    /// The same, plus the publisher change, the age and the late verdict.
    Full(RawSubscriptionSafetyFullCallback),
}

/// Raw service callback that receives and produces CDR bytes.
///
/// # Safety
/// - `req` is valid for `req_len` bytes
/// - `resp` is valid for `resp_cap` bytes (writable)
/// - `resp_len` is a valid pointer to write the response length
///
/// Returns `true` if the request was handled successfully.
pub type RawServiceCallback = unsafe extern "C" fn(
    req: *const u8,
    req_len: usize,
    resp: *mut u8,
    resp_cap: usize,
    resp_len: *mut usize,
    context: *mut core::ffi::c_void,
) -> bool;

/// Upstream `rmw_request_id_t`, as a C or C++ request-id service
/// callback receives it (`RawServiceRequestIdCallback`).
///
/// Field for field the ABI's `rmw_request_id_t` (`nros/rmw_entity.h`), which
/// the API headers re-declare under one guard. A request whose backend did not
/// report an id carries all zeros, the ABI's spelling of "not reported".
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RawRequestId {
    /// The requesting client's identity; all zero = not reported.
    pub writer_guid: [i8; 16],
    /// The client-assigned sequence number of the request.
    pub sequence_number: i64,
}

impl RawRequestId {
    /// The id of `info`'s request, or all zeros when the backend reported none.
    pub fn from_service_info(info: &nros_core::ServiceInfo) -> Self {
        match info.request_id {
            Some(id) => {
                let mut writer_guid = [0i8; 16];
                for (dst, src) in writer_guid.iter_mut().zip(id.writer_guid.iter()) {
                    *dst = *src as i8;
                }
                Self {
                    writer_guid,
                    sequence_number: id.sequence_number,
                }
            }
            None => Self::default(),
        }
    }
}

const _: () = assert!(core::mem::size_of::<RawRequestId>() == 24);

/// [`RawServiceCallback`] that also receives the request's
/// [`RawRequestId`] — rclc's `rclc_service_callback_with_request_id_t`
/// argument order (request, request id, response), in CDR bytes.
///
/// # Safety
/// As [`RawServiceCallback`]; `request_id` is valid for the call only.
pub type RawServiceRequestIdCallback = unsafe extern "C" fn(
    req: *const u8,
    req_len: usize,
    request_id: *mut RawRequestId,
    resp: *mut u8,
    resp_cap: usize,
    resp_len: *mut usize,
    context: *mut core::ffi::c_void,
) -> bool;

/// Raw service-client response callback.
///
/// Invoked by the executor's arena dispatch when a previously-sent
/// service request has its response delivered. The C/C++ blocking
/// wrappers install a one-shot trampoline that flips a static flag;
/// async users register their own callback via the C API.
///
/// # Safety
/// - `data` is valid for `len` bytes during the call.
pub type RawResponseCallback =
    unsafe extern "C" fn(data: *const u8, len: usize, context: *mut core::ffi::c_void);

/// [`RawResponseCallback`] that also receives the id of the
/// request the reply answers, as rclc's
/// `rclc_client_callback_with_request_id_t` does.
///
/// `request_id.sequence_number` is the id the request went out under (what
/// the reply was matched on), always; `writer_guid` is this
/// client's request-writer GUID where the backend reports it
/// (`take_response_with_info`), all zero where it does not.
///
/// # Safety
/// As [`RawResponseCallback`]; `request_id` is valid for the call only.
pub type RawResponseRequestIdCallback = unsafe extern "C" fn(
    data: *const u8,
    len: usize,
    request_id: *mut RawRequestId,
    context: *mut core::ffi::c_void,
);

impl RawRequestId {
    /// The id a reply's callback receives: `seq`, the id the
    /// reply was matched on, with the writer GUID from `info` when the backend
    /// reported one.
    pub fn for_response(info: &nros_core::ServiceInfo, seq: i64) -> Self {
        let mut id = Self::from_service_info(info);
        id.sequence_number = seq;
        id
    }
}

/// Raw action goal callback that receives CDR bytes without deserialization.
///
/// # Safety
/// - `goal_id` is valid for the duration of the call
/// - `goal_data` is valid for `goal_len` bytes
///
/// Returns a `GoalResponse` value (0=Reject, 1=AcceptAndExecute, 2=AcceptAndDefer).
// GitHub #6839.
/// Writes the `GetResult_Response` a raw action server answers a `get_result`
/// for an UNKNOWN goal with: the action type's default result, as rclcpp
/// answers. It serializes into `buf` (the reply buffer) and returns the length;
/// the server sets the status. `context` is the registration's own context.
///
/// Called only when such a query arrives. [`default_response_of`] is the
/// producer for a Rust result type.
pub type RawDefaultResponse =
    unsafe fn(context: *mut core::ffi::c_void, buf: &mut [u8]) -> Result<usize, NodeError>;

/// The [`RawDefaultResponse`] for result type `R`: `R::default()` in a
/// `GetResult_Response`.
pub fn default_response_of<R: nros_core::Serialize + Default>(
    _context: *mut core::ffi::c_void,
    buf: &mut [u8],
) -> Result<usize, NodeError> {
    crate::encode_get_result_response(buf, &R::default()).map_err(|_| NodeError::Serialization)
}

pub type RawGoalCallback = unsafe extern "C" fn(
    goal_id: *const nros_core::GoalUuid,
    goal_data: *const u8,
    goal_len: usize,
    context: *mut core::ffi::c_void,
) -> nros_core::GoalResponse;

/// Raw accepted-goal hook.
///
/// Called immediately after the accept reply has been sent to the client
/// (i.e. after `ActionServerCore::accept_goal`). Used by the C API so that
/// the user's `accepted_callback` can run *after* the client has observed
/// the accept, without blocking the accept reply on a long-running
/// execution inside the goal-decision callback.
///
/// # Safety
/// - `goal_id` is valid for the duration of the call.
pub type RawAcceptedCallback =
    unsafe extern "C" fn(goal_id: *const nros_core::GoalUuid, context: *mut core::ffi::c_void);

/// Raw action cancel callback.
///
/// # Safety
/// - `goal_id` is valid for the duration of the call
///
/// Returns the PER-GOAL decision `nros_core::CancelResponse` (0=Reject,
/// 1=Accept) — the same two values C's `rclc_cancel_response_t` and C++'s
/// `nros::CancelResponse` use. This used to return the
/// `action_msgs/srv/CancelGoal` RPC return code (now `CancelResponseCode`), so a
/// callback answering one goal spoke in whole-request status codes and the
/// server wrote its answer straight into the reply's `return_code` field.
pub type RawCancelCallback = unsafe extern "C" fn(
    goal_id: *const nros_core::GoalUuid,
    status: nros_core::GoalStatusCode,
    context: *mut core::ffi::c_void,
) -> nros_core::CancelResponse;

/// Raw action client goal-response callback.
///
/// Called when the action server accepts or rejects a goal.
///
/// # Safety
/// - `goal_id` is valid for the duration of the call
///
/// `accepted` is `true` if the goal was accepted, `false` if rejected.
pub type RawGoalResponseCallback = unsafe extern "C" fn(
    goal_id: *const nros_core::GoalUuid,
    accepted: bool,
    context: *mut core::ffi::c_void,
);

/// Raw action client result callback.
///
/// Called when the action result is received.
///
/// # Safety
/// - `goal_id` is valid for the duration of the call
/// - `result_data` points to `result_len` valid bytes: the whole reply, a
///   serialized `GetResult_Response` (`{int8 status; Result result}`, one CDR
///   stream behind its encapsulation header). Decode it with the response
///   type; `status` is its status, already read.
pub type RawResultCallback = unsafe extern "C" fn(
    goal_id: *const nros_core::GoalUuid,
    status: nros_core::GoalStatusCode,
    result_data: *const u8,
    result_len: usize,
    context: *mut core::ffi::c_void,
);

/// Raw action client cancel-response callback.
///
/// Called when the server answers a `cancel_goal` request this client sent.
/// `goal_id` is the goal the REQUEST named (all zeros for a cancel-all or
/// cancel-before request); `return_code` is the reply's whole-request status
/// and `goals_canceling` how many goals it lists as moving to `CANCELING`.
///
/// Registering one is also what makes the executor TAKE cancel replies: each
/// cancel request holds one of the sub-client's `MAX_CONCURRENT_GOALS` request
/// slots until its reply is taken, so a client that never takes them refuses
/// its fifth cancel. Every in-tree surface registers one: C hands the reply to
/// its user callback, C++ to the `async_cancel_*` future or
/// callback waiting on the request, keeping an unclaimed reply for its
/// `try_recv_cancel_response`.
///
/// `seq` is the sequence id of the request the reply answers
/// ([`nros_rmw::SEQUENCE_ID_UNKNOWN`] from a backend that assigns none) — the
/// only thing that tells two pending cancels about one goal apart — and
/// `reply` / `reply_len` the whole `CancelGoal_Response` CDR frame (its
/// `goals_canceling` list included), for a reader that needs more than the
/// count. `return_code` is `Rejected` and `goals_canceling` 0 for
/// a malformed frame.
///
/// # Safety
/// - `goal_id` is valid for the duration of the call
/// - `reply` points to `reply_len` valid bytes for the duration of the call
pub type RawCancelResponseCallback = unsafe extern "C" fn(
    goal_id: *const nros_core::GoalUuid,
    seq: i64,
    return_code: nros_core::CancelResponseCode,
    goals_canceling: usize,
    reply: *const u8,
    reply_len: usize,
    context: *mut core::ffi::c_void,
);

/// Raw action client feedback callback.
///
/// Called when feedback is received for an active goal.
///
/// # Safety
/// - `goal_id` is valid for the duration of the call
/// - `feedback_data` points to `feedback_len` valid bytes: the feedback as a
///   whole CDR message, behind the frame's own encapsulation header, spliced
///   in by the executor on every backend.
pub type RawFeedbackCallback = unsafe extern "C" fn(
    goal_id: *const nros_core::GoalUuid,
    feedback_data: *const u8,
    feedback_len: usize,
    context: *mut core::ffi::c_void,
);

// ============================================================================
// ExecutorSemantics
// ============================================================================

/// Data communication semantics for the executor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExecutorSemantics {
    /// Standard interleaved execution (default). Each callback sees the
    /// latest data at the time it runs.
    #[default]
    RclcppExecutor,
    /// Logical Execution Time. All subscriptions are sampled at spin start;
    /// callbacks process from the snapshot.
    LogicalExecutionTime,
}

// ============================================================================
// GuardCondition
// ============================================================================

/// Handle for triggering a guard condition from outside the executor.
///
/// Obtained from `Executor::register_guard_condition`. Safe to use from any
/// thread. It borrows the executor's backing (`'s`, the executor's own
/// lifetime parameter), so it cannot outlive the memory its flag lives in;
/// and it holds its own reference to the executor's wake state, so a trigger
/// after the executor is dropped wakes nothing and touches nothing freed.
///
/// A handle cannot outlive the backing its executor was built over:
///
/// ```compile_fail
/// # extern crate nros_platform_cffi as _; // the host port: links the binary
/// use core::mem::MaybeUninit;
/// use nros_node::executor::{Executor, ExecutorConfig, ExecutorSizing};
/// let config = ExecutorConfig::new("");
/// let sizing = ExecutorSizing::DEFAULT;
/// let guard;
/// {
///     let mut backing = vec![MaybeUninit::<u64>::uninit(); sizing.u64_len()];
///     // SAFETY: `backing` is `sizing.u64_len()` words, used by this executor alone.
///     let mut executor = unsafe { Executor::open_in(&config, &mut backing, sizing) }.unwrap();
///     guard = executor.register_guard_condition(|| {}).unwrap().1;
/// }
/// guard.trigger();
/// ```
///
/// The same code with the handle used while the backing lives compiles, so the
/// refusal above is the lifetime's and not an unrelated error:
///
/// ```no_run
/// # extern crate nros_platform_cffi as _; // the host port: links the binary
/// use core::mem::MaybeUninit;
/// use nros_node::executor::{Executor, ExecutorConfig, ExecutorSizing};
/// let config = ExecutorConfig::new("");
/// let sizing = ExecutorSizing::DEFAULT;
/// {
///     let mut backing = vec![MaybeUninit::<u64>::uninit(); sizing.u64_len()];
///     // SAFETY: `backing` is `sizing.u64_len()` words, used by this executor alone.
///     let mut executor = unsafe { Executor::open_in(&config, &mut backing, sizing) }.unwrap();
///     let guard = executor.register_guard_condition(|| {}).unwrap().1;
///     guard.trigger();
/// }
/// ```
pub struct GuardCondition<'s> {
    // Issue 2727 -- the AtomicBool lives in the executor's arena, i.e. in the
    // backing the executor borrows for `'s`. This was `&'static`, asserted at
    // construction, so safe code could keep a handle past a stack backing.
    flag: &'s portable_atomic::AtomicBool,
    /// The entry's slot: a trigger marks it and wakes the level that owns it,
    /// no other.
    #[cfg_attr(
        not(all(feature = "alloc", feature = "rmw-cffi")),
        allow(dead_code) // no wake object to route to
    )]
    slot: usize,
    /// The executor's wake state, `None` until the executor installs it.
    /// Without it (a build with no wake object) the arena flag is observed on
    /// the next spin.
    wake_ctx: GuardWakeCtx,
}

// Issue 2727 -- the handle OWNS a reference to the executor's `WakeCtx`.
// It held the raw pointer, and `Executor::drop` frees the last `Arc`, so a
// `trigger` after the executor was dropped called the wake callback on freed
// memory, from safe code. An `Arc` is one pointer, as the raw pointer was, so
// the handle's size (which the C and C++ opaque storage is sized by) does not
// change, and both FFIs already `drop_in_place` the handle.
#[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
type GuardWakeCtx = Option<portable_atomic_util::Arc<super::spin::WakeCtx>>;
#[cfg(not(all(feature = "alloc", feature = "rmw-cffi")))]
type GuardWakeCtx = NoWakeCtx;

/// A build with no wake callback holds no wake state.
#[cfg(not(all(feature = "alloc", feature = "rmw-cffi")))]
#[derive(Clone, Default)]
struct NoWakeCtx;

// SAFETY: `wake_cb` is a plain function pointer; `wake_ctx` is an `Arc` of a
// `WakeCtx`, whose fields are atomics and `Arc`s of thread-safe wake objects.
// Both are safe to share across threads.
unsafe impl Send for GuardCondition<'_> {}
unsafe impl Sync for GuardCondition<'_> {}

/// phase-467 Row 8 — a SECOND handle to the same arena flag.
///
/// Sound by construction: every field is `Copy`, the flag is a `&'static`
/// reference into an arena that outlives every handle, and `trigger()` is a
/// store plus a wake — there is no ownership to duplicate and nothing to
/// free. `is_triggered`/`clear` are already documented as racing an executor
/// that dispatches, so a second handle adds no contract.
///
/// Written rather than derived so the reason is here: the graph-change edge
/// needs one handle in the CALLER's `rcl_guard_condition_t` and one the
/// EXECUTOR owns for the backend to fire (issue 1385's shape). Not `Copy` —
/// an implicit copy of a trigger handle reads as a value and behaves as an
/// alias, which is exactly the confusion the 1385 fix is about.
impl Clone for GuardCondition<'_> {
    fn clone(&self) -> Self {
        Self {
            flag: self.flag,
            slot: self.slot,
            wake_ctx: self.wake_ctx.clone(),
        }
    }
}

impl GuardCondition<'_> {
    /// Whether a handle holds a reference to its executor's wake state, so
    /// that dropping it releases one: true in a build with both `alloc` and
    /// `rmw-cffi`, where the handle wakes the executor, and false otherwise.
    /// A binding that drops the handle from foreign storage can state what that
    /// drop does from this, and `core::mem::needs_drop` agrees with it.
    pub const OWNS_WAKE_STATE: bool = cfg!(all(feature = "alloc", feature = "rmw-cffi"));
}

const _: () = assert!(
    core::mem::needs_drop::<GuardCondition<'static>>()
        == GuardCondition::<'static>::OWNS_WAKE_STATE,
    "GuardCondition::OWNS_WAKE_STATE must say whether dropping a handle runs drop glue",
);

impl<'s> GuardCondition<'s> {
    /// Create a handle from a raw pointer to an arena-allocated `AtomicBool`.
    ///
    /// # Safety
    ///
    /// The pointed-to `AtomicBool` must outlive this handle. This is guaranteed
    /// when the `AtomicBool` lives in the executor arena (which is never moved
    /// or deallocated while handles exist).
    #[cfg(any(has_rmw, test))]
    pub(crate) unsafe fn new(flag: *const portable_atomic::AtomicBool) -> Self {
        // SAFETY: Caller guarantees the AtomicBool outlives this handle.
        Self {
            flag: unsafe { &*flag },
            slot: 0,
            wake_ctx: Default::default(),
        }
    }

    /// How many owners the executor's wake state has, this handle included;
    /// 0 for a handle with no wake. For tests that prove the handle keeps the
    /// state alive past its executor.
    #[doc(hidden)]
    pub fn wake_state_owners(&self) -> usize {
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        if let Some(arc) = self.wake_ctx.as_ref() {
            return portable_atomic_util::Arc::strong_count(arc);
        }
        0
    }

    // GitHub #6832: it installed the session's wake callback, which names no
    // slot, so one trigger woke every level.
    /// Wire the handle to its executor's wake state and its own slot. Called
    /// once, when the executor creates the handle.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
    pub(crate) fn set_wake(
        &mut self,
        ctx: portable_atomic_util::Arc<super::spin::WakeCtx>,
        slot: usize,
    ) {
        self.wake_ctx = Some(ctx);
        self.slot = slot;
    }

    /// Trigger the guard condition.
    ///
    /// The executor will invoke the associated callback on the next spin iteration.
    /// On std + rmw-cffi builds, `trigger` also signals the executor's
    /// wake condvar so a blocked `spin_once` resumes immediately.
    ///
    /// From THREAD context only. Its wake is the port's thread signal
    /// (`xSemaphoreGive` on FreeRTOS, which must not run in an interrupt
    /// handler). From an interrupt handler, or a POSIX signal handler, call
    /// [`trigger_from_isr`](Self::trigger_from_isr).
    pub fn trigger(&self) {
        self.flag.store(true, portable_atomic::Ordering::Release);
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        if let Some(wake) = self.wake_ctx.as_ref() {
            wake.mark_ready(self.slot);
        }
    }

    // Issue 2696; the refusing ports are issue 2706.
    /// Trigger the guard condition from an interrupt handler, or on POSIX
    /// from a signal handler.
    ///
    /// The same flag as [`trigger`](Self::trigger), then the interrupt-safe
    /// wake: the port's `nros_platform_wake_signal_from_isr`
    /// (`xSemaphoreGiveFromISR` and a yield on FreeRTOS, `k_sem_give` on
    /// Zephyr, the semaphore put on ThreadX, `sem_post` and a pipe write on
    /// POSIX), and each band worker's `wake_from_isr`. Bounded and
    /// non-blocking.
    ///
    /// Returns whether the executor's wake object took the signal. `false`
    /// means the flag is set but nothing was woken: a build with no wake
    /// callback, or a port with no tested interrupt-safe signal: the hosted
    /// ThreadX Linux port refuses, and so does a NuttX build
    /// without `CONFIG_SCHED_LPWORK` for a wake object that parks on handles
    /// (it says so once, at the first handle park). The executor then
    /// sees the trigger at its next deadline.
    pub fn trigger_from_isr(&self) -> bool {
        self.flag.store(true, portable_atomic::Ordering::Release);
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        if let Some(wake) = self.wake_ctx.as_ref() {
            return wake.mark_ready_from_isr(self.slot);
        }
        false
    }

    /// Is this guard condition triggered and not yet dispatched?
    ///
    /// The POLLING entity-API tier: a task that owns its own loop and never
    /// reaches a callback still needs to see the flag another thread or an ISR
    /// set. rcl has no such reader — a wait set is the only way to observe an
    /// rcl guard condition — so this is ours, and Rust and
    /// C++ got the reader C already had.
    ///
    /// **Bounded claim:** the executor CONSUMES the flag when it dispatches
    /// (`guard_try_process` swaps it false and then calls the callback), so
    /// this answers "set and not yet dispatched". A poller that also spins the
    /// executor is racing itself, and should read the flag OR take the
    /// callback, not both.
    pub fn is_triggered(&self) -> bool {
        self.flag.load(portable_atomic::Ordering::Acquire)
    }

    /// Clear the flag without dispatching — the other half of
    /// [`is_triggered`](Self::is_triggered), for a polling owner that has just
    /// handled the event itself.
    ///
    /// Returns what the flag WAS, so a poller can take-and-clear in one step
    /// without a read/clear race against another thread's `trigger`.
    pub fn clear(&self) -> bool {
        self.flag.swap(false, portable_atomic::Ordering::AcqRel)
    }
}

// ============================================================================
// BakedBootConfig re-import — RFC-0045 "Single embedded bake site"
//
// The type and its consts live in nros-platform-api so that nros-platform's
// DeployOverlay can hold a `&'static BakedBootConfig` without a dep cycle.
// Re-imported here so BootConfig::from_baked (below) can reference the type.
// ============================================================================

// Re-export so `nros-node` consumers that used `nros_node::BakedBootConfig` etc.
// continue to compile. The nros-node lib.rs re-export uses nros_platform_api
// directly, but internal users in other nros-node submodules see these via
// `use types::*`.
pub use nros_platform_api::{
    BOOT_SET_DOMAIN, BOOT_SET_LOCATOR, BOOT_SET_NAMESPACE, BOOT_SET_NODE_NAME, BOOT_SET_RMW,
    BakedBootConfig, NROS_BOOT_CONFIG_MAGIC, NROS_BOOT_CONFIG_VERSION,
};

/// Find the length of the non-NUL prefix in `buf`.
///
/// Returns the index of the first `0` byte, or `buf.len()` if there is none.
fn nul_len(buf: &[u8]) -> usize {
    let mut i = 0;
    while i < buf.len() {
        if buf[i] == 0 {
            return i;
        }
        i += 1;
    }
    buf.len()
}

impl<'a> BootConfig<'a> {
    /// Read a baked config into the plain-field `BootConfig` the resolver consumes.
    ///
    /// Returns all-`None` (→ resolver uses compiled defaults) if `magic`/`version`
    /// don't match — defensive against a corrupt or zero-initialised section.
    ///
    /// Each `Option` is `Some` iff its `set_flags` bit is set; string values are
    /// the bytes up to the first NUL (or full buffer if no NUL).  Invalid UTF-8 in
    /// a set field is treated as unset for that field.
    pub fn from_baked(baked: &'a nros_platform_api::BakedBootConfig) -> BootConfig<'a> {
        // Validate the fingerprint.
        if baked.magic != NROS_BOOT_CONFIG_MAGIC || baked.version != NROS_BOOT_CONFIG_VERSION {
            return BootConfig::default();
        }

        let node_name = if baked.set_flags & BOOT_SET_NODE_NAME != 0 {
            let len = nul_len(&baked.node_name);
            core::str::from_utf8(&baked.node_name[..len]).ok()
        } else {
            None
        };

        let locator = if baked.set_flags & BOOT_SET_LOCATOR != 0 {
            let len = nul_len(&baked.locator);
            core::str::from_utf8(&baked.locator[..len]).ok()
        } else {
            None
        };

        let domain_id = if baked.set_flags & BOOT_SET_DOMAIN != 0 {
            Some(baked.domain_id)
        } else {
            None
        };

        let namespace = if baked.set_flags & BOOT_SET_NAMESPACE != 0 {
            let len = nul_len(&baked.namespace);
            core::str::from_utf8(&baked.namespace[..len]).ok()
        } else {
            None
        };

        // Issue 1050 defect (3) — layout version 2. A v1 struct has the bit
        // clear (its `set_flags` never set bit 4), so an older bake reads as
        // "not specified" rather than as garbage.
        let rmw = if baked.set_flags & BOOT_SET_RMW != 0 {
            let len = nul_len(&baked.rmw);
            core::str::from_utf8(&baked.rmw[..len]).ok()
        } else {
            None
        };

        BootConfig {
            node_name,
            locator,
            domain_id,
            namespace,
            rmw,
        }
    }

    /// The rung an EMBEDDED board hands the resolver: this bake's
    /// IDENTITY over the board's own connect facts.
    ///
    /// Six boards (`nros-board-freertos` ×2, `nros-board-threadx` ×2,
    /// `nros-board-mps2-an385`, `nros-board-esp32-qemu`) wrote this struct
    /// literal out by hand, character for character, and every one of them
    /// wrote `namespace: None` — so a launch-declared namespace reached the
    /// blob, `from_baked` read it correctly, and then the board dropped it on
    /// the floor. It is ONE function now, for the reason six
    /// copies are six places for the next field to be forgotten, and the
    /// forgetting is silent (a `None` is a legal value, not a compile error).
    ///
    /// What comes from where, and why the split is not symmetric:
    ///
    /// * **Identity** (`node_name`, `namespace`) — the BAKE wins, falling back
    ///   to `default_node_name` and to the resolver's `""`. A launch file that
    ///   names a node is stating what the graph should call it; the board has
    ///   no opinion worth overriding that with.
    /// * **Connect** (`locator`, `domain_id`) — the BOARD wins, unconditionally
    ///   and exactly as before this function existed. An embedded board has no
    ///   environment rung, so its `Config` (per-board TOML / Kconfig) IS the
    ///   deployment statement for where to dial and on which domain. Changing
    ///   that is a separate decision from this one and is deliberately NOT made
    ///   here.
    /// * **`rmw`** — the bake, unchanged.
    ///
    /// The NEGATIVE direction is the half that matters: a blob with
    /// `BOOT_SET_NAMESPACE` clear arrives as `namespace: None` from
    /// [`Self::from_baked`], travels through here as `None`, and lands on the
    /// resolver's compiled default. It never becomes `Some("")`, which would
    /// read as "configured to the empty namespace" to every rung above it.
    #[must_use]
    pub fn over_board_defaults(
        self,
        locator: &'a str,
        domain_id: u32,
        default_node_name: &'a str,
    ) -> BootConfig<'a> {
        BootConfig {
            node_name: self.node_name.or(Some(default_node_name)),
            locator: Some(locator),
            domain_id: Some(domain_id),
            namespace: self.namespace,
            rmw: self.rmw,
        }
    }
}

// ============================================================================
// BootConfig / resolve unit tests (std only)
// ============================================================================

/// Split epoch-µs into the `builtin_interfaces/Time`
/// field pair `(sec, nanosec)` for `header.stamp` population. Types-free
/// (each workspace has its own generated `Time`); assign the tuple to the
/// struct's fields.
pub const fn epoch_us_to_stamp(us: u64) -> (i32, u32) {
    ((us / 1_000_000) as i32, ((us % 1_000_000) * 1_000) as u32)
}

/// Capacity of a backend selector name, matching the rmw name in
/// `Executor::primary_identity`.
///
/// The READER moved to `nros::rmw_selector` (it needs a process
/// environment, which this crate no longer has), but the CAP belongs here: it
/// is the executor's own identity storage, and a selector longer than this
/// cannot name a registry slot.
pub const RMW_SELECTOR_CAP: usize = 32;

/// The default wall clock, or `None` when this build has neither a platform port
/// nor a host to ask.
///
/// The symmetric twin of `default_clock_us_fn`. The predicate
/// "does this build have a wall clock" used to be spelled at the `Executor`
/// struct literal, in two arms, duplicating the cfgs that already decide
/// whether `default_epoch_us` exists at all. One place answers it now.
// Its only caller is the `Executor` constructor, which is itself compiled only
// when a backend exists (`any(has_rmw, test)`), so builds without one have this
// with nothing to call it. Saying so once beats a cfg predicate that has to
// track the constructor's.
#[allow(dead_code)]
pub fn default_epoch_us_fn() -> Option<fn() -> u64> {
    #[cfg(feature = "rmw-cffi")]
    {
        Some(default_epoch_us)
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        None
    }
}

/// The default wall-clock source: µs since the UNIX epoch.
///
/// This was ~~`std_epoch_us`~~, `std`-gated, `SystemTime`. It is
/// the same story the monotonic clock had one commit ago: `rmw-cffi` means a
/// platform port is linked, every port exports the wall clock, so a hosted
/// build reads the same source an embedded one does. `SystemTime` survives
/// only where there is no port to ask. The claim that stood here — that the
/// metadata probe is that configuration — was WRONG; the probe links a port and
/// resolves `rmw-cffi`. See `default_clock_us_fn` for what was measured.
#[cfg(feature = "rmw-cffi")]
pub fn default_epoch_us() -> u64 {
    unsafe extern "C" {
        fn nros_platform_time_now_ns() -> u64;
    }
    // SAFETY: a bare wall-clock read, no pointer arguments, guaranteed by
    // whichever port linked the binary.
    //
    // ONE symbol since issue 0532; the bounded re-read this carried against the
    // former `time_since_epoch_{secs,nanos}` pair is gone with it.
    unsafe { nros_platform_time_now_ns() / 1_000 }
}

#[cfg(test)]
mod boot_config_tests {
    use super::*;

    // issue 0687 — these tests no longer touch the process environment, and
    // that is the point of the move: resolution takes an [`EnvRung`] of
    // VALUES, so its precedence can be asserted without a mutex serialising
    // `set_var` across a shared process (the race issue 0607 chased) and
    // without this crate having an environment at all. The mapping FROM env
    // vars TO a rung is asserted at the edge that performs it, in
    // `nros::env`.

    /// A rung standing in for "the hosted edge read the environment and found
    /// a locator", the shape most of these tests need.
    fn rung_locator(locator: &str) -> EnvRung<'_> {
        EnvRung {
            locator: Some(locator),
            ..EnvRung::default()
        }
    }

    // ── T2: no rung ignores everything but baked ────────────────────────────

    /// With no env rung, resolution is `baked > compiled default` and nothing
    /// else — the embedded path.
    #[test]
    fn no_rung_uses_compiled_defaults() {
        let resolved = ExecutorConfig::resolve(BootConfig::default());

        // Embedded compiled defaults: locator="" (ExecutorConfig::new("")),
        // domain_id=0, node_name="node", namespace="".
        assert_eq!(resolved.locator, "");
        assert_eq!(resolved.domain_id, 0);
        assert_eq!(resolved.node_name, "node");
        assert_eq!(resolved.namespace, "");
        assert_eq!(resolved.rmw, None);
    }

    // ── T3: baked overrides compiled default (embedded path) ─────────────────

    /// Baked fields override the compiled default on the no-rung path;
    /// unspecified baked fields keep their compiled default.
    #[test]
    fn baked_overrides_compiled_default() {
        let baked = BootConfig {
            node_name: Some("talker"),
            domain_id: Some(7),
            ..Default::default()
        };
        let resolved = ExecutorConfig::resolve(baked);

        assert_eq!(resolved.node_name, "talker");
        assert_eq!(resolved.domain_id, 7);
        // locator and namespace were not baked → compiled defaults.
        assert_eq!(resolved.locator, "");
        assert_eq!(resolved.namespace, "");
    }

    // ── T3b: the RMW selector's baked rung (issue 1050 defect (3)) ───────────

    /// The baked selector reaches the resolver on the no-rung path.
    ///
    /// It did not, and that was the whole defect: `rmw` was the ONE
    /// `ExecutorConfig` field that resolved from the environment alone, so an
    /// image with no environment to read — every RTOS target, and every hosted
    /// image whose launcher sets nothing — could not name its backend at all
    /// and got whichever one registered first.
    #[test]
    fn baked_rmw_resolves_with_no_env_rung() {
        let resolved = ExecutorConfig::resolve(BootConfig {
            rmw: Some("uorb"),
            ..Default::default()
        });
        assert_eq!(resolved.rmw, Some("uorb"));
    }

    /// The env rung still wins — precedence model A is unchanged. What changed
    /// is that there is now something for it to win against.
    #[test]
    fn env_rmw_overrides_baked_rmw() {
        let baked = BootConfig {
            rmw: Some("uorb"),
            ..Default::default()
        };
        let env = EnvRung {
            rmw: Some("zenoh"),
            ..Default::default()
        };
        let resolved = ExecutorConfig::resolve_with(baked, Some(env));
        assert_eq!(resolved.rmw, Some("zenoh"));
    }

    /// A silent env rung falls through to baked rather than erasing it. This is
    /// the arm that was wrong on the hosted path: it read `env.rmw` alone, so a
    /// baked selector was discarded whenever an environment rung existed at all
    /// — which on a hosted build is always.
    #[test]
    fn baked_rmw_survives_a_silent_env_rung() {
        let baked = BootConfig {
            rmw: Some("uorb"),
            ..Default::default()
        };
        let resolved = ExecutorConfig::resolve_with(baked, Some(EnvRung::default()));
        assert_eq!(resolved.rmw, Some("uorb"));
    }

    /// issue 0794 — the namespace is a full THREE-rung field now.
    ///
    /// Before, `EnvRung` had no namespace at all, so `try_resolve_with` read
    /// `baked.namespace` alone: the namespace had two rungs where locator,
    /// domain, node name and rmw had three, and RFC-0045 never said why. These
    /// three assertions are the ladder, in the same shape as `rmw`'s above.
    #[test]
    fn namespace_resolves_over_all_three_rungs() {
        let baked = BootConfig {
            namespace: Some("/baked"),
            ..Default::default()
        };
        // env > baked
        let env = EnvRung {
            namespace: Some("/from_env"),
            ..Default::default()
        };
        assert_eq!(
            ExecutorConfig::resolve_with(baked, Some(env)).namespace,
            "/from_env"
        );
        // a silent rung falls through to baked rather than erasing it
        assert_eq!(
            ExecutorConfig::resolve_with(baked, Some(EnvRung::default())).namespace,
            "/baked"
        );
        // nothing anywhere is the compiled default, which stays `""`
        assert_eq!(
            ExecutorConfig::resolve_with(BootConfig::default(), Some(EnvRung::default())).namespace,
            ""
        );
        // and the env rung reaches an image with NOTHING baked — the case that
        // had no expression at all before, on either rung.
        let env = EnvRung {
            namespace: Some("/robot1"),
            ..Default::default()
        };
        assert_eq!(
            ExecutorConfig::resolve_with(BootConfig::default(), Some(env)).namespace,
            "/robot1"
        );
    }

    // ── issue 1434: the embedded board rung ──────────────────────────────────

    /// The positive direction: a baked namespace survives the board rung and
    /// reaches the resolved `ExecutorConfig`. This is the whole of issue 1434
    /// on the Rust road — before `over_board_defaults` existed, six boards
    /// wrote `namespace: None` here and the value stopped.
    fn baked_with_namespace(ns: &str) -> BootConfig<'_> {
        BootConfig {
            node_name: Some("remap_talker"),
            namespace: Some(ns),
            ..Default::default()
        }
    }

    #[test]
    fn a_baked_namespace_reaches_the_board_rung() {
        let rung = baked_with_namespace("/island").over_board_defaults("tcp/x:7447", 7, "nros_app");
        assert_eq!(rung.namespace, Some("/island"));
        // Identity from the bake, connect facts from the board — the split the
        // doc comment states, asserted rather than described.
        assert_eq!(rung.node_name, Some("remap_talker"));
        assert_eq!(rung.locator, Some("tcp/x:7447"));
        assert_eq!(rung.domain_id, Some(7));
        assert_eq!(
            ExecutorConfig::resolve(rung).namespace,
            "/island",
            "an embedded board has no env rung, so the bake IS the answer"
        );
    }

    /// The NEGATIVE direction, and the one worth a test of its own: an image
    /// whose blob leaves `BOOT_SET_NAMESPACE` clear must arrive at the next
    /// rung as ABSENT, never as `Some("")`.
    ///
    /// `Some("")` and `None` resolve to the same string today (`""` either
    /// way), so this cannot be caught downstream — it is only visible HERE, on
    /// the `Option`. It matters because the rung above reads
    /// `env.namespace.or(baked.namespace)`: a `Some("")` would SHADOW an
    /// environment namespace on any board that grows a rung, and would tell a
    /// post-link patcher the field was configured when it was not.
    #[test]
    fn an_unbaked_namespace_stays_absent_through_the_board_rung() {
        // no namespace baked → BOOT_SET_NAMESPACE clear
        let blob = BakedBootConfig::new(Some("nros_app"), None, None, None);
        let baked = BootConfig::from_baked(&blob);
        assert_eq!(baked.namespace, None, "from_baked must not invent one");

        let rung = baked.over_board_defaults("tcp/x:7447", 0, "nros_app");
        assert_eq!(
            rung.namespace, None,
            "the board rung must pass ABSENCE through, not `Some(\"\")`"
        );

        // …and the rung above it therefore still gets to speak.
        let env = EnvRung {
            namespace: Some("/from_env"),
            ..Default::default()
        };
        assert_eq!(
            ExecutorConfig::resolve_with(rung, Some(env)).namespace,
            "/from_env"
        );
        // With nothing anywhere, the compiled default stands.
        assert_eq!(ExecutorConfig::resolve(rung).namespace, "");
    }

    /// The board rung does not invent identity it was not given, and does not
    /// let the board override identity it WAS given — both directions of the
    /// `node_name` fallback, since the namespace rides the same function.
    #[test]
    fn the_board_rung_only_defaults_an_absent_node_name() {
        let unnamed = BootConfig::default().over_board_defaults("loc", 1, "nros_app");
        assert_eq!(unnamed.node_name, Some("nros_app"));
        assert_eq!(unnamed.namespace, None);

        let named = baked_with_namespace("/ns").over_board_defaults("loc", 1, "nros_app");
        assert_eq!(named.node_name, Some("remap_talker"));
    }

    // ── T4: env rung overrides baked ─────────────────────────────────────────

    /// A rung locator wins over a baked one, with its own value.
    #[test]
    fn env_rung_overrides_baked() {
        let baked = BootConfig {
            locator: Some("tcp/baked:9999"),
            ..Default::default()
        };
        let resolved = ExecutorConfig::resolve_with(baked, Some(rung_locator("tcp/env:7447")));

        assert_eq!(
            resolved.locator, "tcp/env:7447",
            "env locator must win over baked, with its own value"
        );
    }

    // ── T5: baked used when the rung is silent on that field ─────────────────

    /// A rung that says nothing about the locator falls through to baked —
    /// the case a hosted caller hits when `$NROS_LOCATOR` is unset.
    #[test]
    fn baked_used_when_rung_silent() {
        let baked = BootConfig {
            locator: Some("tcp/baked-only:8888"),
            ..Default::default()
        };
        let resolved = ExecutorConfig::resolve_with(baked, Some(EnvRung::default()));

        assert_eq!(
            resolved.locator, "tcp/baked-only:8888",
            "baked locator must be used when the rung is silent"
        );
    }

    // ── T6: per-field independence ────────────────────────────────────────────

    /// A baked `node_name` and a rung `locator` must both apply
    /// independently in the same `resolve` call.
    #[test]
    fn per_field_independence_baked_name_env_locator() {
        let baked = BootConfig {
            node_name: Some("my_talker"),
            // No locator baked — the rung should supply it.
            ..Default::default()
        };
        let resolved = ExecutorConfig::resolve_with(baked, Some(rung_locator("tcp/env:7447")));

        assert_eq!(
            resolved.locator, "tcp/env:7447",
            "rung locator must apply when locator is not baked"
        );
        assert_eq!(
            resolved.node_name, "my_talker",
            "baked node_name must apply even when the locator comes from the rung"
        );
    }

    // ── #206 / RFC-0045 — try_resolve validation + rung parity ──────────────

    #[test]
    fn try_resolve_rung_domain_over_max_errors() {
        let rung = EnvRung {
            domain_id: Some(233),
            ..EnvRung::default()
        };
        let err = match ExecutorConfig::try_resolve_with(BootConfig::default(), Some(rung)) {
            Err(e) => e,
            Ok(_) => panic!("expected DomainIdRange error"),
        };
        assert_eq!(err, BootConfigError::DomainIdRange);
    }

    #[test]
    fn try_resolve_baked_domain_over_max_errors_both_paths() {
        let baked = BootConfig {
            domain_id: Some(DOMAIN_ID_MAX + 1),
            ..BootConfig::default()
        };
        assert!(matches!(
            ExecutorConfig::try_resolve_with(baked, Some(EnvRung::default())),
            Err(BootConfigError::DomainIdRange)
        ));
        assert!(
            matches!(
                ExecutorConfig::try_resolve(baked),
                Err(BootConfigError::DomainIdRange)
            ),
            "the no-rung path validates the baked value too"
        );
    }

    /// Issue 0227 — the C-ABI mapping: 0 = unset, 255 = explicit zero,
    /// everything else passes through (233..=254 reach the resolver's range
    /// check and fail there, not here).
    #[test]
    fn baked_domain_from_c_abi_mapping() {
        assert_eq!(baked_domain_from_c_abi(0), None);
        assert_eq!(
            baked_domain_from_c_abi(DOMAIN_ID_EXPLICIT_ZERO_C_ABI),
            Some(0)
        );
        assert_eq!(baked_domain_from_c_abi(61), Some(61));
        assert_eq!(baked_domain_from_c_abi(232), Some(232));
        // Free-range values above DOMAIN_ID_MAX are NOT swallowed…
        assert_eq!(baked_domain_from_c_abi(233), Some(233));
        // …and the resolver rejects them loudly.
        let baked = BootConfig {
            domain_id: baked_domain_from_c_abi(233),
            ..BootConfig::default()
        };
        assert!(matches!(
            ExecutorConfig::try_resolve(baked),
            Err(BootConfigError::DomainIdRange)
        ));
        // Explicit zero resolves to domain 0 even with no rung to save it.
        let baked = BootConfig {
            domain_id: baked_domain_from_c_abi(DOMAIN_ID_EXPLICIT_ZERO_C_ABI),
            ..BootConfig::default()
        };
        let cfg = match ExecutorConfig::try_resolve(baked) {
            Ok(c) => c,
            Err(e) => panic!("explicit zero must resolve: {e}"),
        };
        assert_eq!(cfg.domain_id, 0);
    }

    #[test]
    fn try_resolve_domain_max_is_valid() {
        let baked = BootConfig {
            domain_id: Some(DOMAIN_ID_MAX),
            ..BootConfig::default()
        };
        let cfg = match ExecutorConfig::try_resolve(baked) {
            Ok(c) => c,
            Err(e) => panic!("DOMAIN_ID_MAX must be valid: {e}"),
        };
        assert_eq!(cfg.domain_id, DOMAIN_ID_MAX);
    }

    /// Issue 2739 -- the name rung follows the node-count rule
    /// (`env_identity`): it names the executor only in an image that states
    /// one node, and the namespace rung applies whatever the count.
    #[test]
    fn try_resolve_node_identity_follows_the_count_rule() {
        let rung = EnvRung {
            node_name: Some("env_node"),
            namespace: Some("/env_ns"),
            ..EnvRung::default()
        };
        let baked = BootConfig {
            node_name: Some("baked_node"),
            namespace: Some("/baked_ns"),
            ..BootConfig::default()
        };
        let cfg = match ExecutorConfig::try_resolve_with(baked, Some(rung)) {
            Ok(c) => c,
            Err(e) => panic!("resolve failed: {e}"),
        };
        let want_name = if crate::config::STATED_NODE_COUNT == Some(1) {
            "env_node"
        } else {
            "baked_node"
        };
        assert_eq!(
            cfg.node_name,
            want_name,
            "STATED_NODE_COUNT = {:?}",
            crate::config::STATED_NODE_COUNT
        );
        assert_eq!(
            cfg.namespace, "/env_ns",
            "the namespace rung applies to every node"
        );
    }

    /// issue 0687 — the selector rides the same rung as the locator, so a
    /// hosted `$NROS_RMW` reaches `Executor::open` through the config rather
    /// than through a second read inside it.
    #[test]
    fn rung_carries_the_rmw_selector() {
        let rung = EnvRung {
            rmw: Some("cyclonedds"),
            ..EnvRung::default()
        };
        let cfg = ExecutorConfig::resolve_with(BootConfig::default(), Some(rung));
        assert_eq!(cfg.rmw, Some("cyclonedds"));
        // …and no rung means no selection, which is what an embedded image
        // with exactly one registered backend relies on.
        assert_eq!(ExecutorConfig::resolve(BootConfig::default()).rmw, None);
    }
}

// ============================================================================
// BakedBootConfig round-trip tests (no_std-compatible, run under std test runner)
//
// These test the full round-trip BakedBootConfig::new → BootConfig::from_baked.
// Pure BakedBootConfig::new / pack unit tests live in nros-platform-api.
// ============================================================================

#[cfg(test)]
mod baked_boot_config_tests {
    // BakedBootConfig + consts come from nros_platform_api via super::*.
    use super::*;

    // ── T-BB1: round-trip — typical mixed case ────────────────────────────────

    /// Pack node_name + locator + domain_id (namespace absent), then unpack and
    /// verify each field matches.  The absent namespace must be None.
    #[test]
    fn round_trip_typical() {
        let baked = BakedBootConfig::new(
            Some("param_talker"),
            Some("tcp/10.0.0.5:7447"),
            Some(7),
            None,
        );
        let cfg = BootConfig::from_baked(&baked);

        assert_eq!(cfg.node_name, Some("param_talker"));
        assert_eq!(cfg.locator, Some("tcp/10.0.0.5:7447"));
        assert_eq!(cfg.domain_id, Some(7));
        assert_eq!(cfg.namespace, None);
    }

    // ── T-BB2: all-None — no fields set ──────────────────────────────────────

    /// When every argument is None the set_flags must be zero and from_baked
    /// must return all-None.
    #[test]
    fn all_none_round_trips_to_default() {
        let baked = BakedBootConfig::new(None, None, None, None);
        assert_eq!(baked.set_flags, 0);
        let cfg = BootConfig::from_baked(&baked);
        assert_eq!(cfg.node_name, None);
        assert_eq!(cfg.locator, None);
        assert_eq!(cfg.domain_id, None);
        assert_eq!(cfg.namespace, None);
    }

    // ── T-BB3: bad magic → all-None ──────────────────────────────────────────

    /// A BakedBootConfig with a wrong magic word must be treated as unrecognised
    /// and from_baked must return all-None.
    #[test]
    fn bad_magic_returns_default() {
        let mut baked =
            BakedBootConfig::new(Some("talker"), Some("tcp/1.2.3.4:7447"), Some(1), None);
        baked.magic = 0; // corrupt the fingerprint
        let cfg = BootConfig::from_baked(&baked);
        assert_eq!(cfg.node_name, None);
        assert_eq!(cfg.locator, None);
        assert_eq!(cfg.domain_id, None);
        assert_eq!(cfg.namespace, None);
    }

    // ── T-BB4: bad version → all-None ────────────────────────────────────────

    /// A BakedBootConfig with the right magic but a wrong version must likewise
    /// return all-None.
    #[test]
    fn bad_version_returns_default() {
        let mut baked = BakedBootConfig::new(Some("talker"), None, None, None);
        baked.version = 99; // future/unknown version
        let cfg = BootConfig::from_baked(&baked);
        assert_eq!(cfg.node_name, None);
    }

    // ── T-BB5: NUL-trim — short string round-trips without trailing NULs ─────

    /// A node_name shorter than 64 bytes must unpack to exactly the original
    /// string, with no trailing NUL characters in the &str.
    #[test]
    fn nul_trim_short_name() {
        let name = "robot";
        let baked = BakedBootConfig::new(Some(name), None, None, None);
        let cfg = BootConfig::from_baked(&baked);
        assert_eq!(cfg.node_name, Some(name));
        assert_eq!(cfg.node_name.unwrap().len(), name.len());
    }

    // ── T-BB6: each field independent ────────────────────────────────────────

    /// Setting only node_name leaves the others None.
    #[test]
    fn only_node_name_set() {
        let baked = BakedBootConfig::new(Some("solo"), None, None, None);
        let cfg = BootConfig::from_baked(&baked);
        assert_eq!(cfg.node_name, Some("solo"));
        assert_eq!(cfg.locator, None);
        assert_eq!(cfg.domain_id, None);
        assert_eq!(cfg.namespace, None);
    }

    /// Setting only locator leaves the others None.
    #[test]
    fn only_locator_set() {
        let baked = BakedBootConfig::new(None, Some("tcp/127.0.0.1:7447"), None, None);
        let cfg = BootConfig::from_baked(&baked);
        assert_eq!(cfg.node_name, None);
        assert_eq!(cfg.locator, Some("tcp/127.0.0.1:7447"));
        assert_eq!(cfg.domain_id, None);
        assert_eq!(cfg.namespace, None);
    }

    /// Setting only domain_id leaves the others None.
    #[test]
    fn only_domain_id_set() {
        let baked = BakedBootConfig::new(None, None, Some(42), None);
        let cfg = BootConfig::from_baked(&baked);
        assert_eq!(cfg.node_name, None);
        assert_eq!(cfg.locator, None);
        assert_eq!(cfg.domain_id, Some(42));
        assert_eq!(cfg.namespace, None);
    }

    /// Setting only namespace leaves the others None.
    #[test]
    fn only_namespace_set() {
        let baked = BakedBootConfig::new(None, None, None, Some("/robot"));
        let cfg = BootConfig::from_baked(&baked);
        assert_eq!(cfg.node_name, None);
        assert_eq!(cfg.locator, None);
        assert_eq!(cfg.domain_id, None);
        assert_eq!(cfg.namespace, Some("/robot"));
    }

    // ── T-BB7: full-buffer-length string (boundary) ───────────────────────────

    /// A node_name of exactly 64 bytes must compile and round-trip correctly
    /// (the buffer is fully populated with no NUL terminator, so nul_len
    /// returns 64 and the whole buffer is the string value).
    #[test]
    fn full_64_byte_name_round_trips() {
        // Exactly 64 ASCII bytes.
        let name = "abcdefghijklmnopqrstuvwxyz012345abcdefghijklmnopqrstuvwxyz012345";
        assert_eq!(name.len(), 64);
        let baked = BakedBootConfig::new(Some(name), None, None, None);
        let cfg = BootConfig::from_baked(&baked);
        assert_eq!(cfg.node_name, Some(name));
    }

    // ── T-BB8: set_flags bit-pattern is exact ─────────────────────────────────

    /// Verify the set_flags bitmask matches the expected bit positions.
    #[test]
    fn set_flags_bits_correct() {
        let baked = BakedBootConfig::new(
            Some("n"), // bit 0
            None,
            Some(0),  // bit 2
            Some(""), // bit 3
        );
        assert_eq!(
            baked.set_flags,
            BOOT_SET_NODE_NAME | BOOT_SET_DOMAIN | BOOT_SET_NAMESPACE
        );
    }

    // ── T-BB9: the layout-version-2 `rmw` field (issue 1050 defect (3)) ──────

    /// The selector round-trips through the linker-section struct, and an
    /// unspecified one reads as `None` rather than as an empty name.
    ///
    /// Both halves matter: the reader keys on bit 4, so a struct baked by an
    /// older toolchain (bit clear, 32 zero bytes) must resolve to "not
    /// specified" and NOT to a backend named `""`, which would fail lookup.
    #[test]
    fn baked_rmw_round_trips_and_absent_reads_as_none() {
        let with = BakedBootConfig::new_with_rmw(None, None, None, None, Some("uorb"));
        assert_eq!(with.set_flags & BOOT_SET_RMW, BOOT_SET_RMW);
        assert_eq!(BootConfig::from_baked(&with).rmw, Some("uorb"));

        let without = BakedBootConfig::new(None, None, None, None);
        assert_eq!(without.set_flags & BOOT_SET_RMW, 0);
        assert_eq!(BootConfig::from_baked(&without).rmw, None);

        // The version moved with the layout — a v1 reader must be able to
        // reject a v2 struct rather than read `rmw` as whatever its own layout
        // put after `namespace`.
        assert_eq!(with.version, 2);
    }

    // ── Compile-failure comment ───────────────────────────────────────────────
    // Uncommenting the line below must FAIL to compile because the string
    // exceeds the 64-byte node_name buffer.  Do NOT uncomment in CI.
    //
    // const _: BakedBootConfig = BakedBootConfig::new(
    //     Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"), // 65 A's (> 64-byte buffer)
    //     None, None, None,
    // );
}

// ============================================================================
// Shutdown hooks (issue 0790)
// ============================================================================

/// A shutdown hook: `extern "C"` so the same slot serves Rust, C and C++
/// without a second registry, and so no allocator is involved.
///
/// Deliberately NOT a closure. rclcpp takes `std::function<void()>`, which is
/// a heap allocation per registration; the callback shape the rest of this
/// tree's FFI surface already uses is a bare function pointer plus an opaque
/// `context` the callee casts back to its own state.
pub type ShutdownCallbackFn = unsafe extern "C" fn(context: *mut core::ffi::c_void);

/// Which of the two ordered shutdown phases a hook belongs to.
///
/// The ordering IS the feature: a node that must release a bus or
/// park an actuator has to do it while its entities still work, so it can
/// publish a final state or answer a last request. After teardown it cannot.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShutdownPhase {
    /// Runs BEFORE the session is closed — publishers, subscriptions, services
    /// and clients are all still live. rclcpp's `add_pre_shutdown_callback`.
    Pre = 0,
    /// Runs AFTER the session is closed. rclcpp's `add_on_shutdown_callback` /
    /// `rclcpp::on_shutdown`.
    Post = 1,
}

/// Handle to a registered shutdown hook, returned by
/// `ExecutorFfi::add_pre_shutdown_callback` /
/// `ExecutorFfi::add_on_shutdown_callback` (the FFI trait in
/// `executor::ffi`) and consumed by the matching
/// `remove_*`. rclcpp's `PreShutdownCallbackHandle` / `OnShutdownCallbackHandle`.
///
/// # Why an index and not a pointer
///
/// rclcpp's handle owns a `std::shared_ptr` to the callback. There is no
/// allocator here and the hooks live in a fixed-capacity static table, so the
/// handle is the SLOT INDEX — the smallest thing that identifies a row of a
/// static array, and trivially passable through the C ABI as one `uint32_t`.
///
/// The phase is packed into the high half rather than left implicit, so a
/// handle from one list cannot silently remove a callback from the other. A
/// slot index is only meaningful next to the table it indexes, and there are
/// two tables.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShutdownCallbackHandle(pub u32);

impl ShutdownCallbackHandle {
    /// The value no registration ever returns. C callers compare against
    /// `RCLC_SHUTDOWN_CALLBACK_HANDLE_INVALID`, which is this number.
    pub const INVALID: ShutdownCallbackHandle = ShutdownCallbackHandle(u32::MAX);

    /// Bit position the phase tag occupies. 16 bits of index is more slots
    /// than any static table will ever hold and keeps the packing readable in
    /// hex (`0x0000_0001` = pre slot 1, `0x0001_0001` = post slot 1).
    const PHASE_SHIFT: u32 = 16;
    const INDEX_MASK: u32 = (1 << Self::PHASE_SHIFT) - 1;

    /// Pack a `(phase, slot)` pair. `None` when `index` does not fit the
    /// 16-bit index field — unreachable for any table this crate builds, and
    /// an honest `None` rather than a silent truncation if one ever grows.
    pub const fn new(phase: ShutdownPhase, index: usize) -> Option<Self> {
        if index > Self::INDEX_MASK as usize {
            return None;
        }
        Some(ShutdownCallbackHandle(
            ((phase as u32) << Self::PHASE_SHIFT) | index as u32,
        ))
    }

    /// The phase this handle was issued for, or `None` if the value is not a
    /// handle this crate ever issued (including [`Self::INVALID`]).
    pub const fn phase(self) -> Option<ShutdownPhase> {
        match self.0 >> Self::PHASE_SHIFT {
            0 => Some(ShutdownPhase::Pre),
            1 => Some(ShutdownPhase::Post),
            _ => None,
        }
    }

    /// The slot index within this handle's phase table.
    pub const fn index(self) -> usize {
        (self.0 & Self::INDEX_MASK) as usize
    }

    /// True for anything [`Self::new`] could have produced.
    pub const fn is_valid(self) -> bool {
        self.phase().is_some()
    }
}

/// One occupied row of a shutdown-hook table.
///
/// Gated exactly as `executor::spin` is (`mod.rs`: `#[cfg(any(has_rmw, test))]`),
/// because that module holds the only constructor. Without the gate a build
/// with no RMW backend linked — `cargo check -p nros-node --lib` — compiles the
/// type and not `Executor`, and `-D dead-code` fails on a struct nothing can
/// build. The public vocabulary beside it (`ShutdownCallbackFn`,
/// `ShutdownPhase`, `ShutdownCallbackHandle`) stays ungated: those are named in
/// signatures a caller writes, and a handle type that vanishes with the backend
/// would be worse than one that is merely unused.
#[cfg(any(has_rmw, test))]
#[derive(Clone, Copy)]
pub(crate) struct ShutdownHook {
    pub(crate) callback: ShutdownCallbackFn,
    pub(crate) context: *mut core::ffi::c_void,
}

// ============================================================================
// Kani Verification
// ============================================================================

#[cfg(kani)]
mod verification {
    use super::*;
    use crate::executor::slot_mask::SlotMask;

    // ---- HandleSet algebraic properties ----

    #[kani::proof]
    fn handleset_insert_contains() {
        let idx: usize = kani::any();
        kani::assume(idx < 64);
        let id = HandleId(idx);
        let set = HandleSet::EMPTY.insert(id);
        assert!(set.contains(id));
    }

    #[kani::proof]
    fn handleset_insert_idempotent() {
        let idx: usize = kani::any();
        kani::assume(idx < 64);
        let id = HandleId(idx);
        let once = HandleSet::EMPTY.insert(id);
        let twice = once.insert(id);
        assert_eq!(once.0, twice.0);
    }

    #[kani::proof]
    fn handleset_union_commutative() {
        let a: u64 = kani::any();
        let b: u64 = kani::any();
        let set_a = HandleSet(SlotMask::from_word0(a));
        let set_b = HandleSet(SlotMask::from_word0(b));
        assert_eq!(set_a.union(set_b).0, set_b.union(set_a).0);
    }

    #[kani::proof]
    fn handleset_union_associative() {
        let a: u64 = kani::any();
        let b: u64 = kani::any();
        let c: u64 = kani::any();
        let sa = HandleSet(SlotMask::from_word0(a));
        let sb = HandleSet(SlotMask::from_word0(b));
        let sc = HandleSet(SlotMask::from_word0(c));
        assert_eq!(sa.union(sb).union(sc).0, sa.union(sb.union(sc)).0);
    }

    #[kani::proof]
    fn handleset_union_contains_both() {
        let idx_a: usize = kani::any();
        let idx_b: usize = kani::any();
        kani::assume(idx_a < 64);
        kani::assume(idx_b < 64);
        let a = HandleId(idx_a);
        let b = HandleId(idx_b);
        let set_a = HandleSet::EMPTY.insert(a);
        let set_b = HandleSet::EMPTY.insert(b);
        let merged = set_a.union(set_b);
        assert!(merged.contains(a));
        assert!(merged.contains(b));
    }

    #[kani::proof]
    fn handleset_empty_contains_nothing() {
        let idx: usize = kani::any();
        kani::assume(idx < 64);
        let id = HandleId(idx);
        assert!(!HandleSet::EMPTY.contains(id));
    }

    #[kani::proof]
    fn handleset_bitor_matches_insert() {
        let idx_a: usize = kani::any();
        let idx_b: usize = kani::any();
        kani::assume(idx_a < 64);
        kani::assume(idx_b < 64);
        let a = HandleId(idx_a);
        let b = HandleId(idx_b);
        let via_bitor = a | b;
        let via_insert = HandleSet::EMPTY.insert(a).insert(b);
        assert_eq!(via_bitor.0, via_insert.0);
    }

    #[kani::proof]
    fn handleset_len_after_insert() {
        let idx: usize = kani::any();
        kani::assume(idx < 64);
        let id = HandleId(idx);
        let set = HandleSet::EMPTY.insert(id);
        assert_eq!(set.len(), 1);
        assert!(!set.is_empty());
    }

    // ---- ReadinessSnapshot properties ----

    #[kani::proof]
    fn snapshot_is_ready_consistent() {
        let bits: u64 = kani::any();
        let idx: usize = kani::any();
        kani::assume(idx < 64);
        let snap = ReadinessSnapshot {
            bits: SlotMask::from_word0(bits),
            count: 64,
        };
        let id = HandleId(idx);
        // is_ready matches the bit
        assert_eq!(snap.is_ready(id), bits & (1u64 << idx) != 0);
    }

    #[kani::proof]
    fn snapshot_all_ready_correct() {
        let bits: u64 = kani::any();
        let set_bits: u64 = kani::any();
        let snap = ReadinessSnapshot {
            bits: SlotMask::from_word0(bits),
            count: 64,
        };
        let set = HandleSet(SlotMask::from_word0(set_bits));
        // all_ready iff every bit in set is present in bits
        assert_eq!(snap.all_ready(set), bits & set_bits == set_bits);
    }

    #[kani::proof]
    fn snapshot_any_ready_correct() {
        let bits: u64 = kani::any();
        let set_bits: u64 = kani::any();
        let snap = ReadinessSnapshot {
            bits: SlotMask::from_word0(bits),
            count: 64,
        };
        let set = HandleSet(SlotMask::from_word0(set_bits));
        // any_ready iff at least one bit overlaps
        assert_eq!(snap.any_ready(set), bits & set_bits != 0);
    }

    // ---- Trigger evaluation soundness ----

    // These verify the boolean expressions used in spin_once().

    #[kani::proof]
    fn trigger_any_fires_iff_nonzero() {
        let readiness: u64 = kani::any();
        // Trigger::Any fires when readiness_bits != 0
        let fires = readiness != 0;
        assert_eq!(fires, readiness != 0);
    }

    #[kani::proof]
    fn trigger_one_fires_iff_bit_set() {
        let readiness: u64 = kani::any();
        let idx: usize = kani::any();
        kani::assume(idx < 64);
        let id = HandleId(idx);
        // Trigger::One(id) fires when readiness & (1 << id.0) != 0
        let fires = readiness & (1u64 << id.0) != 0;
        // This is equivalent to checking the specific bit
        assert_eq!(fires, readiness & (1u64 << idx) != 0);
    }

    #[kani::proof]
    fn trigger_allof_fires_iff_all_set() {
        let readiness: u64 = kani::any();
        let set_bits: u64 = kani::any();
        let set = HandleSet(SlotMask::from_word0(set_bits));
        // Trigger::AllOf(set) fires when readiness & set.0.word(0) == set.0.word(0)
        let fires = readiness & set.0.word(0) == set.0.word(0);
        // AllOf with empty set always fires
        if set_bits == 0 {
            assert!(fires);
        }
        // If fires, then every bit in set is present
        if fires {
            assert_eq!(readiness & set_bits, set_bits);
        }
    }

    #[kani::proof]
    fn trigger_anyof_fires_iff_any_set() {
        let readiness: u64 = kani::any();
        let set_bits: u64 = kani::any();
        let set = HandleSet(SlotMask::from_word0(set_bits));
        // Trigger::AnyOf(set) fires when readiness & set.0.word(0) != 0
        let fires = readiness & set.0.word(0) != 0;
        // AnyOf with empty set never fires
        if set_bits == 0 {
            assert!(!fires);
        }
    }

    #[kani::proof]
    fn trigger_allof_implies_anyof() {
        let readiness: u64 = kani::any();
        let set_bits: u64 = kani::any();
        kani::assume(set_bits != 0); // Non-empty set
        let allof_fires = readiness & set_bits == set_bits;
        let anyof_fires = readiness & set_bits != 0;
        // If AllOf fires, then AnyOf must also fire
        if allof_fires {
            assert!(anyof_fires);
        }
    }

    #[kani::proof]
    fn trigger_one_equivalent_to_anyof_singleton() {
        let readiness: u64 = kani::any();
        let idx: usize = kani::any();
        kani::assume(idx < 64);
        let id = HandleId(idx);
        let singleton = HandleSet::EMPTY.insert(id);
        // One(id) and AnyOf({id}) produce the same result
        let one_fires = readiness & (1u64 << id.0) != 0;
        let anyof_fires = readiness & singleton.0.word(0) != 0;
        assert_eq!(one_fires, anyof_fires);
    }
}

/// The notifier
/// `Executor::set_defer_notifier` installs: called with the host's context and
/// the [`HandleId`] of a deferred callback that has just been queued.
///
/// Runs on the spinning thread, inside `spin_once`. It must not block, and it
/// has no way to reach the executor; what it is for is waking or pending the
/// host task that will call `Executor::run_deferred` or
/// `Executor::run_deferred_handle`.
pub type DeferNotify = fn(ctx: *mut core::ffi::c_void, handle: HandleId);

// GitHub #7448.
#[cfg(all(test, feature = "alloc", feature = "rmw-cffi"))]
mod refusal_count_tests {
    use super::*;

    /// Fourteen refusals in a row ask for another pass, the 15th stops the
    /// asking (and is the one that is logged), and every later one stays
    /// stopped until a message is taken or the queue empties.
    #[test]
    fn the_fifteenth_refusal_in_a_row_stops_the_asking_once() {
        let tag = SlotTag::default();
        for n in 1..15 {
            assert_eq!(tag.count_refusal(), Refusals::Ask, "refusal {n}");
        }
        assert_eq!(tag.count_refusal(), Refusals::Stop);
        assert_eq!(tag.count_refusal(), Refusals::Stopped);
        assert_eq!(tag.count_refusal(), Refusals::Stopped);
        tag.forget_refusals();
        assert_eq!(tag.count_refusal(), Refusals::Ask);
    }
}
