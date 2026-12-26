//! Build script for nros-node
//!
//! Reads NROS_* environment variables and generates `nros_node_config.rs`
//! with compile-time configurable constants for executor and subscription sizing.
//!
//! Exports values via `links = "nros_node"` so dependents (nros-c, nros-cpp)
//! can read them as `DEP_NROS_NODE_*` environment variables.

use std::{env, path::Path};

// Issue 1340 — the descriptor-driven subscription pricing lives in its own file
// so `tests/arena_model_in_place.rs` can include the SAME code; see its header.
#[path = "build/sub_arena.rs"]
mod sub_arena;
use sub_arena::{
    SubEndpoint, buffered_region, descriptor_subscriptions, subs_arena_from_descriptor,
};

// Issue 1971 -- where the arena floor applies, in its own file so
// `tests/arena_floor.rs` checks the rule this build runs.
#[path = "build/arena_floor.rs"]
mod arena_floor;
use arena_floor::{ARENA_FLOOR, arena_for_demand, sched_task_arena};

// Issue 1982 -- extra sessions sized from the backends the image registers,
// in its own file so `tests/extra_sessions.rs` checks the rule this build runs.
#[path = "build/extra_sessions.rs"]
mod extra_sessions;

/// `size_of::<usize>()` for the `SpscRing`'s per-slot length array, at its
/// 64-bit width — the value used when nothing tells this build the target's.
///
/// A 32-bit target spends 4, so this over-states there by `(depth + 1) * 4`,
/// which is the one direction that cannot under-size an arena. That is why it is
/// the FALLBACK rather than the answer: see [`ring_len_bytes`], and RFC-0100 D1
/// for why a build script cannot work the real number out for itself.
const RING_LEN_BYTES_DEFAULT: usize = 8;

/// The per-slot length word, in TARGET bytes — phase-454 W4, RFC-0100 D1/D4.
///
/// **This is the one number in this file that a build script structurally cannot
/// answer.** Build scripts run for the host (phase-118-E): `size_of::<usize>()`
/// here measures the machine doing the compiling, not the board being compiled
/// for, and the entity/bound facts that reach this script through the
/// environment carry no target ABI at all. So the constant above has been an
/// admitted over-statement, in a comment, for as long as it has existed.
///
/// The sizing descriptor carries it, from the BOARD
/// (`build/nros/sizing/<entry>.toml`, `[target] pointer_bytes`). The rebuild
/// edge is on that file's CONTENT — never on the variable that names it, which
/// is issue 0491 — and `load_for_build_script` emits it.
///
/// Three outcomes, and the middle one is the point:
///
/// * **no descriptor** — nobody ran `nros sync` for this image, so nothing
///   changes: `RING_LEN_BYTES_DEFAULT`, byte-identical to every build before
///   this wave;
/// * **a descriptor that REFUSES `[target]`** — the fallback, and LOUD. RFC-0100
///   D6: *"Worst case when refused, always the safe direction and always loud —
///   the build prints what declaring would save."* The safe direction here is
///   the over-statement;
/// * **a descriptor that does not parse, or names a schema this reader does not
///   know** — a hard build error. A descriptor EXISTS, so defaulting would size
///   from numbers a user believes they supplied.
fn ring_len_bytes(desc: Option<&nros_sizing_descriptor::SizingDescriptor>) -> usize {
    let Some(desc) = desc else {
        return RING_LEN_BYTES_DEFAULT;
    };
    let (v, why) = desc
        .target
        .pointer_bytes()
        .or_report("target.pointer_bytes", RING_LEN_BYTES_DEFAULT);
    if let Some(why) = why {
        println!(
            "cargo::warning=nros-node: {why}; the receive-ring length word is priced at \
             {RING_LEN_BYTES_DEFAULT} bytes (64-bit), which over-states a 32-bit target rather \
             than under-sizing it"
        );
    }
    v
}

/// The descriptor this build was pointed at, or `None`.
///
/// A parse or schema failure PANICS, which is a build error naming the file.
/// That is the negative control for the whole transport: corrupt a field and the
/// consumer refuses, rather than silently keeping its own literal.
fn sizing_descriptor() -> Option<nros_sizing_descriptor::SizingDescriptor> {
    match nros_sizing_descriptor::from_build_env() {
        Ok(d) => d,
        Err(e) if e.is_missing() => {
            // The variable named a path and nothing is there. Loud, because
            // somebody pointed this build at a descriptor.
            panic!("{e}");
        }
        Err(e) => panic!("{e}"),
    }
}

/// Issue 1577 — may a descriptor's `in_place` row be priced at no receive
/// region in THIS build?
///
/// Read from `nros-rmw`'s `links` metadata, which the BACKEND crates set: an
/// in-place backend enables `nros-rmw/in-place-dispatch` (zenoh, XRCE), a
/// buffering one `nros-rmw/buffered-dispatch` (Cyclone, the metadata recorder).
/// A crate sees only its own features in its build script, and the backends
/// depend on `nros-rmw`, not on this crate — `links` metadata is how Cargo hands
/// a fact to a direct dependent.
///
/// `true` only when in-place is CLAIMED and buffered is not. Features unify, so
/// a buffering backend anywhere in the graph vetoes; and a backend with no Rust
/// crate declares nothing, so silence (or a missing variable) answers `false`.
/// Being wrong in that direction costs a receive region the executor does not
/// use; the other direction costs the registration.
fn in_place_dispatch_trusted() -> bool {
    let declared = |key: &str| {
        println!("cargo:rerun-if-env-changed={key}");
        matches!(env::var(key).as_deref(), Ok("1"))
    };
    declared("DEP_NROS_RMW_IN_PLACE_DISPATCH") && !declared("DEP_NROS_RMW_BUFFERED_DISPATCH")
}

/// Issue 1577 — the entity counts the arena's per-kind model needs, in the
/// order subscriptions, timers, service servers, action clients, action
/// servers, service clients, guard conditions (the last two since issue 0810).
///
/// Each is the descriptor's `[image] *_entities` fact where it is STATED, and
/// the cmake road's `NROS_ENTITY_COUNT_*` carrier otherwise — one derivation
/// (`EntityInventory::derive`'s `per_kind`) on two roads. Where both arrive
/// they should agree; if they do not, the LARGER is used and the build says
/// so, because the model sums these and a short count is `BufferTooSmall` at
/// registration while a long one is headroom. A refused or absent fact is
/// "not known", never zero, so it falls through to the carrier and, failing
/// that, keeps the model off.
fn declared_entity_counts(
    desc: Option<&nros_sizing_descriptor::SizingDescriptor>,
) -> [Option<usize>; 7] {
    use nros_sizing_descriptor::Image;
    type CountFact = fn(&Image) -> nros_sizing_descriptor::Fact<usize>;
    let rows: [(&str, CountFact); 7] = [
        (
            "NROS_ENTITY_COUNT_SUBSCRIPTION",
            Image::subscription_entities,
        ),
        ("NROS_ENTITY_COUNT_TIMER", Image::timer_entities),
        (
            "NROS_ENTITY_COUNT_SERVICE_SERVER",
            Image::service_server_entities,
        ),
        (
            "NROS_ENTITY_COUNT_ACTION_CLIENT",
            Image::action_client_entities,
        ),
        (
            "NROS_ENTITY_COUNT_ACTION_SERVER",
            Image::action_server_entities,
        ),
        // Issue 0810 — both claim an arena entry; the five-kind model priced
        // them at zero, i.e. it was SHORT by every one an image declared.
        (
            "NROS_ENTITY_COUNT_SERVICE_CLIENT",
            Image::service_client_entities,
        ),
        (
            "NROS_ENTITY_COUNT_GUARD_CONDITION",
            Image::guard_condition_entities,
        ),
    ];
    rows.map(|(env, field)| {
        let from_desc = desc.and_then(|d| field(&d.image).stated().copied());
        let from_env = env_opt_usize(env);
        match (from_desc, from_env) {
            (Some(d), Some(e)) if d != e => {
                println!(
                    // issue 1577.
                    "cargo::warning=nros-node: the sizing descriptor states {d} for what \
                     `{env}` says is {e}; sizing the arena for {}",
                    d.max(e)
                );
                Some(d.max(e))
            }
            (d, e) => d.or(e),
        }
    })
}

/// The QoS history depth an undeclared subscription actually gets:
/// `QoSProfile::QOS_PROFILE_DEFAULT.depth`, i.e. `rmw_qos_profile_default`'s
/// KEEP_LAST(10). Issue 1190 — modelling this as 1 (the triple-buffer case) is
/// what under-sized the arena by 8,560 bytes per subscription.
///
/// READ, not restated — issue 1256 / phase-454 W1.
///
/// This was `= 10` for four phases behind a comment saying a build script
/// cannot read a const out of the crate it is building. That sentence is true
/// and the conclusion drawn from it was not: the const does not live in the
/// crate being built. It lives in `nros-rmw`, and a `[build-dependencies]`
/// entry is how a build script reaches another crate's consts. The number is
/// now the SSoT's own, so it cannot drift from it at all — where before it
/// could drift until somebody ran `the_modelled_qos_depth_is_the_runtime_default`
/// in `executor/arena.rs`, which is a unit test and therefore not on the push
/// lane.
///
/// That test stays. It asserts a DIFFERENT thing now — that the value this
/// build emitted is the value the runtime resolves — and it is the negative
/// control proving this const really is the table's: point it elsewhere and
/// the test goes red.
const PUBSUB_QOS_DEPTH: usize = nros_rmw::QoSProfile::QOS_PROFILE_DEFAULT.depth as usize;

/// The subscription half of the arena, priced per ENDPOINT at the depth that
/// endpoint DECLARED -- issue 1227, finishing phase-403 step 2's wiring.
///
/// `NROS_ENTITY_DECLARED_DEPTHS` carries `type|topic=depth` triples and
/// `NROS_ENTITY_UNDECLARED_DEPTH_COUNT` says how many endpoints could have
/// stated one and did not. Both reached cmake and stopped there; this is the
/// consumer they were emitted for.
///
/// Two rules, both from `NanoRosEntityInventory.cmake`'s own header:
///
///   * "A consumer that sizes from depth must REFUSE while
///     [UNDECLARED_DEPTH_COUNT] is non-zero" -- so a partial declaration falls
///     back to the worst case rather than summing a too-small arena. Absence is
///     not zero.
///   * a derived value is a DEFAULT, applied only where nothing else stated a
///     number.
///
/// Measured on the reference island (11 subscriptions, rx 1,496): 207,096 bytes
/// of arena when every endpoint is billed the ROS default depth of 10, against
/// 71,664 when the eleven `QoS(1)` declarations its code already makes are
/// carried through. The image did not fit at the first number and does at the
/// second, and nothing about the running code changed -- only whether the build
/// was told what it registers.
///
/// issue 1255 -- and each subscription is now priced at ITS OWN TYPE'S bound,
/// not at the image-wide maximum over every subscribed type.
///
/// The triple already carries the type; the parse used to throw it away
/// (`.map(|(_, d)| d)`). `NROS_SUBSCRIBED_TYPE_BOUNDS` is the other half --
/// `type=bytes` pairs published by the message-bound inventory's JOIN, which is
/// the one place that has both a per-type `_RX` and the set this image
/// subscribes to (`cmake/NanoRosMessageBounds.cmake`). This lane does the join
/// on the two, which is the only place both halves are in one scope.
///
/// **Absence is not zero, at either level.** A type the table does not price
/// keeps `rx_recv_size`, today's image-wide bound -- which is what every
/// subscription was billed before this, so a missing table reproduces the old
/// number byte for byte and a partially-populated one is exact where it can be
/// and unchanged where it cannot.
///
/// phase-454 W5 -- and the SIZING DESCRIPTOR is now the road these three facts
/// travel, when the image has one. The env carriers below are the fallback W9
/// retires; see [`subs_arena_from_descriptor`] for what the file answers that
/// they structurally cannot.
fn subs_arena(
    subs: usize,
    pubsub_entry_at_default: usize,
    rx_recv_size: usize,
    entry_struct: usize,
    ring_len_bytes: usize,
    topics: Option<&[String]>,
) -> usize {
    // The SUBSCRIPTION-scoped count, not the broad one. `carries_qos_depth`
    // admits publishers and services, and says of a publisher that its depth
    // "sizes no receive buffer, so nothing reads it yet" -- so the broad count
    // is non-zero on an image whose subscriptions all declare (18 against 11 on
    // the reference island), and refusing on it would keep that image on the
    // worst case for endpoints this term does not price.
    let undeclared = env_opt_usize("NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION");
    let depths = env_opt_string("NROS_ENTITY_DECLARED_DEPTHS").unwrap_or_default();
    let bounds = subscribed_type_bounds();
    let declared: Vec<(&str, usize)> = depths
        // cmake hands a list over as `;`-separated; be liberal about `,` too.
        .split([';', ','])
        // The depth follows the LAST `=`, so a topic containing one does not
        // shift the field -- the same rule the retired ~~`_nros_qos_depth_env`~~
        // stated in `cmake/NanoRosEntityFacts.cmake`.
        .filter_map(|t| t.rsplit_once('='))
        .filter_map(|(head, d)| {
            let (ty, topic) = head.split_once('|').unwrap_or((head, ""));
            // Issue 1970 -- a SCHED TASK's arena counts only the subscriptions its
            // members register, picked out by topic.
            if let Some(topics) = topics
                && !topics.iter().any(|t| t == topic.trim())
            {
                return None;
            }
            d.trim().parse::<usize>().ok().map(|d| (ty.trim(), d))
        })
        .collect();

    // Refuse to size from a partial picture. Either every endpoint that could
    // declare did, and the count matches what we parsed, or we keep the worst
    // case that every existing image is already built against.
    if undeclared != Some(0) || declared.len() != subs {
        return subs * pubsub_entry_at_default;
    }
    declared
        .iter()
        .map(|&(ty, d)| {
            let slot = type_bound(&bounds, ty).unwrap_or(rx_recv_size);
            buffered_region(d, slot, ring_len_bytes) + entry_struct
        })
        .sum()
}

/// The slot the DEFAULT pub/sub term is priced at — the other half of issue
/// 1319, on the arm that does NOT sum per endpoint.
///
/// `arena_model::PUBSUB_ENTRY` stands for "one subscription slot" wherever the
/// per-endpoint sum is unavailable: the fully-undeclared budget over `max_cbs`
/// slots, the partial-declaration fallback, and the const `executor::arena`
/// asserts against. Since issue 1255 it has been priced at `rx_recv_size`, the
/// image-wide SUBSCRIBED class — which carries exactly the same 1,848-byte gap
/// on a schemaless registration, and for the same reason.
///
/// So: the subscribed class STANDS, unless this image's descriptor says a
/// subscription of its can claim the closure buffer — or cannot say which path
/// it takes, which prices the same way. With no descriptor nothing says either,
/// and the number is what it was.
fn default_sub_slot_bytes(
    rows: Option<&[SubEndpoint]>,
    rx_recv_size: usize,
    rx_buf_size: usize,
) -> usize {
    match rows {
        Some(rows) if rows.iter().any(|r| r.may_claim_closure) => rx_buf_size,
        _ => rx_recv_size,
    }
}

/// `type=bytes` pairs from `NROS_SUBSCRIBED_TYPE_BOUNDS`, in the order cmake
/// wrote them.
///
/// A `Vec` and not a map: this is a handful of entries per image and the build
/// script has no dependency to spend on one. The lookup below is linear on
/// purpose.
fn subscribed_type_bounds() -> Vec<(String, usize)> {
    env_opt_string("NROS_SUBSCRIBED_TYPE_BOUNDS")
        .unwrap_or_default()
        .split([';', ','])
        .filter_map(|pair| pair.rsplit_once('='))
        .filter_map(|(ty, bytes)| {
            bytes
                .trim()
                .parse::<usize>()
                .ok()
                // A bound of 0 is not an answer. It would price a subscription's
                // whole receive region at nothing, which is the one direction
                // that cannot be recovered at run time.
                .filter(|&b| b > 0)
                .map(|b| (ty.trim().to_string(), b))
        })
        .collect()
}

/// The bound for one subscribed type, or `None` when the table does not price
/// it -- which the caller reads as "keep the image-wide bound", never as zero.
fn type_bound(bounds: &[(String, usize)], ty: &str) -> Option<usize> {
    bounds
        .iter()
        .find(|(name, _)| name == ty)
        .map(|&(_, bytes)| bytes)
}

fn main() {
    // Hand this crate's resolved features to its direct dependents as `links`
    // metadata (`DEP_<LINKS>_FEATURES`). `nros`'s build script passes them on
    // to the size probe, which has to build this crate with the features the
    // linked build unified, not only those its consumer named.
    {
        let mut features: Vec<String> = std::env::vars()
            .filter(|(_, v)| v == "1")
            .filter_map(|(k, _)| {
                k.strip_prefix("CARGO_FEATURE_")
                    .map(str::to_ascii_lowercase)
            })
            .collect();
        features.sort();
        println!("cargo:features={}", features.join(","));
    }

    let out_dir = env::var("OUT_DIR").unwrap();

    // phase-581 W6 (RFC-0140 D4, Appendix A.4) -- a statement's own name never
    // carries it at build time: an exported NROS_DOMAIN_ID stops the build
    // naming `[system] domain_id`, and NROS_LOCATOR / NROS_NODE_NAME (run-time
    // variables) earn a note. Here because every image, Rust, C or C++, builds
    // this crate.
    nros_zephyr_build::refuse_retired_statement_env();

    // phase-454 W4 (RFC-0100 D4) -- the ONE artifact this build's target facts
    // come from. Read by PATH, with a `rerun-if-changed` edge on its CONTENT.
    // `None` when nobody ran `nros sync` for this image, which leaves every
    // number below exactly where it was.
    let sizing = sizing_descriptor();
    let ring_len_bytes = ring_len_bytes(sizing.as_ref());

    println!("cargo:rustc-check-cfg=cfg(has_rmw)");
    // Emitted from the `needs-type-descriptors` capability feature (no dep
    // edge). Gates the descriptor-registration
    // schema-passing body + the `M: Message` super-bound for builds
    // where a descriptor-needing backend (Cyclone DDS) is linked. The
    // backend itself is brought into the link graph by the umbrella's
    // own `dep:nros-rmw-cyclonedds-sys`; the agnostic core only flips
    // this presence cfg.
    println!("cargo:rustc-check-cfg=cfg(rmw_needs_type_descriptors)");

    // The boot self-report (`src/boot_report.rs`) is OPT-IN, so an image that
    // does not ask for it is byte-identical to one built before it existed.
    // Set NROS_BOOT_REPORT=1 (Zephyr: CONFIG_NROS_BOOT_REPORT=y) to enable.
    //
    // Read through the knob ladder (env, then `$DOTCONFIG`), never `env::var`
    // alone (issue 0460's class). The C lane gets `NROS_BOOT_REPORT=1` baked
    // into its cargo command by `nros_cargo_build.cmake`; zephyr-lang-rust's
    // `rust_cargo_application` builds the RUST lane's command itself and passes
    // none of those variables, only `DOTCONFIG`. So on a pure-Rust Zephyr image
    // `CONFIG_NROS_BOOT_REPORT=y` compiled the C half's writes against the
    // empty Rust bodies below: the record never existed, and the symbol a
    // debugger (or `nros_tests::zephyr`'s heap gate) reads was absent.
    println!("cargo:rustc-check-cfg=cfg(nros_boot_report)");
    let boot_report = nros_zephyr_build::knob("NROS_BOOT_REPORT")
        .stated_switch()
        .unwrap_or(false);
    if boot_report {
        println!("cargo:rustc-cfg=nros_boot_report");
    }

    // Issue 1036 — arena exhaustion reaches the platform's FATAL HOOK where the
    // image asked for it: the arena's twin of
    // `CONFIG_NROS_HEAP_EXHAUSTION_IS_FATAL` (issue 1425), with the same
    // default — ON exactly when the boot report is, because an image that asked
    // for the record expects to be read after it stops, and one that did not is
    // a development image where `BufferTooSmall`-and-log is what it has always
    // had. `NROS_ARENA_EXHAUSTION_IS_FATAL=0` turns it off explicitly.
    println!("cargo:rustc-check-cfg=cfg(nros_arena_exhaustion_fatal)");
    // GitHub #7365: through the knob's ladder and the one spelling table, so
    // `false` and `off` are off.
    let arena_fatal = nros_zephyr_build::knob("NROS_ARENA_EXHAUSTION_IS_FATAL")
        .stated_switch()
        .unwrap_or(boot_report);
    if arena_fatal {
        println!("cargo:rustc-cfg=nros_arena_exhaustion_fatal");
    }

    // GitHub #6820 -- the measurement switch `executor.measure_whole_tail`:
    // the executor holds its lock across a pass's whole tail, and states it
    // does (`executor::pass_tail`).
    println!("cargo:rustc-check-cfg=cfg(nros_measure_whole_tail)");
    // Read through the knob ladder and the registry's one spelling table, as
    // the analysis reads it, so `false` or `off` is off on both.
    if nros_zephyr_build::knob("NROS_EXECUTOR_MEASURE_WHOLE_TAIL")
        .stated_switch()
        .unwrap_or(false)
    {
        println!("cargo:rustc-cfg=nros_measure_whole_tail");
    }

    // Emit `has_rmw` when an RMW seam is compiled in.
    //
    // phase-347 W1 — this used to test four features:
    // `CARGO_FEATURE_RMW_{ZENOH,XRCE,CFFI,UORB}`. **Three of them do not
    // exist.** This crate declares exactly one `rmw-*` selection feature,
    // `rmw-cffi`; there is no `rmw-zenoh`, `rmw-xrce` or `rmw-uorb` on
    // `nros-node`, so cargo could never set those env vars and the three
    // disjuncts were dead — vestiges of the pre-phase-248 shape, before the
    // umbrella converged on the cffi vtable.
    //
    // Deleting them is not a behaviour change; it is the removal of three
    // backend NAMES from a core package (RFC-0071: core receives capabilities,
    // it does not detect backends). `rmw-cffi` is already the capability —
    // "an RMW vtable seam is present" — wearing a four-backend disguise.
    //
    // The comment here also claimed `has_rmw` was set "when compiling for
    // tests (unit tests use MockSession)". No such branch existed, in this
    // revision or any other reachable from it; the claim was removed rather
    // than implemented, because unit tests that need a session already select
    // `rmw-cffi` through dev-dependencies.
    if env::var("CARGO_FEATURE_RMW_CFFI").is_ok() {
        println!("cargo:rustc-cfg=has_rmw");
    }

    // phase-347 W4 — signalled by the CAPABILITY feature
    // `needs-type-descriptors`, which the lowering enables when the selected
    // backend declares `type-descriptors` in its `nros-rmw.toml`. It was
    // `__cyclonedds-link`: a core feature named after one backend, flipping a
    // seam that was already capability-shaped. No DEP_CYCLONEDDS_* `links=`
    // probe anymore: the agnostic core has no Cargo dep on the Cyclone
    // crates, so there is no direct edge for cargo's `DEP_*` env-var
    // hand-off. The descriptor registration is a generic vtable seam
    // (`nros_rmw::register_type_descriptor`); the Cyclone backend
    // installs its registrar at init from its own crate.
    if env::var("CARGO_FEATURE_NEEDS_TYPE_DESCRIPTORS").is_ok() {
        println!("cargo:rustc-cfg=rmw_needs_type_descriptors");
    }

    // --- Primary user-facing knobs ---
    // issue 1199 — the executor callback budget cmake derived for this image,
    // on the DECLARED road. Mirrors `DERIVED_ENV_KEYS` on the cargo-leaf road.
    let max_cbs = env_usize_described(
        "NROS_EXECUTOR_MAX_CBS",
        described_image_count(
            sizing.as_ref(),
            "callback_slots",
            nros_sizing_descriptor::Image::callback_slots,
        ),
        4,
    );
    // issue 1198 -- scheduling-context slots. Slot 0 is the reserved default
    // Fifo context; the schedule creates the rest, and the image's own
    // inventory derives how many (1 + the larger of its authored sched task count and
    // its node count). The literal 8 is what stands when nothing derived, and
    // it was every image's answer until phase-448 W6. Too small is a
    // `NodeError::NoSchedContextSlot` at `create_sched_context`, which names
    // this knob, not a link error.
    let max_sc = env_usize_described(
        "NROS_EXECUTOR_MAX_SC",
        described_image_count(
            sizing.as_ref(),
            "sched_context_count",
            nros_sizing_descriptor::Image::sched_context_count,
        ),
        8,
    );
    // phase-496 W1 / issue 1471 -- the contract-monitor tables, TWO knobs
    // because they are two tables: rate/latency rows (one per contracted
    // publisher, `monitor_rows`) and age rows (one per contracted subscriber,
    // `age_rows`). The image's own inventory counts both from the contract it
    // bakes, so an image with 14 rate rows and no age rows sizes 14 and 0
    // rather than paying for a table it does not have. 8 stands when nothing
    // derived, which is what every image carried before this knob existed.
    // Too small is a REFUSAL at install that names the knob
    // (`monitor::MonitorTableFull`, and a compile-time assert in the generated
    // Rust entry), never a truncation: the spin loop inspects only the first N.
    let max_monitors = env_usize_described(
        "NROS_EXECUTOR_MAX_MONITORS",
        described_image_count(
            sizing.as_ref(),
            "monitor_rows",
            nros_sizing_descriptor::Image::monitor_rows,
        ),
        8,
    );
    let max_age_monitors = env_usize_described(
        "NROS_EXECUTOR_MAX_AGE_MONITORS",
        described_image_count(
            sizing.as_ref(),
            "age_monitor_rows",
            nros_sizing_descriptor::Image::age_monitor_rows,
        ),
        8,
    );
    // Phase 214.C.3 — default coordinated with
    // `packages/rmw/zenoh/nros-rmw-zenoh/build.rs::ZPICO_SUBSCRIBER_BUFFER_SIZE`
    // (also 1024). If you change one, change the other — they share the
    // wire-format expectation. Both can be overridden independently via
    // their respective env vars.
    // issue 1233 — the DECLARED take buffer. Published on the CLOSURE basis
    // always, unlike the payload classes, because `RX_BUF` is one global size
    // for every entity and `DEFAULT_TX_BUF` aliases it — "narrowing this one is
    // the under-derivation", as its producer says.
    //
    // issue 1595 / phase-486 W9 -- the descriptor's `[types]
    // max_wire_bound_bytes` is that closure maximum (RFC-0100 Amendment 1), and
    // since W9 an image with no wiring states it too, so the
    // ~~`NROS_DECLARED_SUBSCRIPTION_BUFFER_SIZE`~~ carrier cmake used to send
    // retired. A refused or absent fact (some type in the closure carried no
    // bound) leaves the crate default; a stated rung still wins.
    let rx_buf_size = env_usize_described(
        "NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES",
        described_closure_bound(sizing.as_ref()),
        1024,
    );
    // GitHub #7862 -- the PUBLISH stage, its own fact: the largest wire bound
    // over the image's publisher rows (1024 B floor when a published type is
    // unbounded), never the subscription buffer. An image whose large data is
    // inbound has a 32-64 KiB receive buffer and small publishers, and a stage
    // that size would take the publishing task's whole stack.
    let publish_stage_bytes = env_usize_described(
        "NROS_EXECUTOR_PUBLISH_STAGE_BYTES",
        sizing
            .as_ref()
            .and_then(|d| nros_sizing_descriptor::publish_stage_bound(d, 1024)),
        1024,
    );
    // phase-446 F3 -- the parameter-service buffer. A rung that STATES a size
    // (env, Kconfig, the board's executor rung) wins. Otherwise the contract's
    // declared parameters bound it -- finished in `parameter_services.rs`
    // against nros-params' resolved capacities -- and with no declaration the
    // 4096 default stands. Probed with a sentinel no rung can produce, as
    // `env_usize_described` does, so the ladder keeps ONE implementation.
    let param_svc_probe = env_usize("NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES", usize::MAX);
    let param_svc_stated = param_svc_probe != usize::MAX;
    let param_svc_buf = if param_svc_stated {
        param_svc_probe
    } else {
        4096
    };
    let param_svc_shapes = declared_param_service_shapes(sizing.as_ref());
    // phase-461 W2 / issue 1352 -- the parameter family's own INBOX, the ring
    // a request lands in before the executor-side pair above ever sees it.
    // Same ladder, same sentinel probe, one rung further down the path: a
    // stated size wins, otherwise the contract's declared parameters bound it
    // (`param_service_inbox_bytes`, beside the serializers), and with no
    // declaration the executor-side fallback stands.
    //
    // The DEPTH is 1 and not the transport's 4: one parameter client sends one
    // request and waits for its reply (`ros2 param`, rclcpp's
    // `SyncParametersClient`), and the six services of a node are polled
    // serially in one spin, so a slot is drained within one spin period. It is
    // a default on a knob, not a ceiling -- an image that serves a parameter
    // dashboard states 2.
    //
    // issue 1485 -- "not stated" is the probe, and ONLY the probe. The Kconfig
    // row's `-1` sentinel forwards nothing and does not parse as a `usize`
    // anywhere on the ladder, so it lands here as the probe. A literal 0 is
    // REFUSED rather than taken: it was this knob's derive sentinel until
    // issue 1485, so a 0 in a board file means somebody asked for the
    // derivation, and taking it as a size is a slot nothing fits in.
    let param_inbox_bytes = match env_usize("NROS_PARAMS_SERVICE_INBOX_BYTES", usize::MAX) {
        usize::MAX => "None".to_string(),
        0 => panic!("{PARAM_INBOX_ZERO_REFUSAL}"),
        n => format!("Some({n})"),
    };
    let param_inbox_depth = env_usize("NROS_PARAMS_SERVICE_INBOX_DEPTH", 1);
    // phase-454 W10 — the per-endpoint declared depths, for the REGISTRATION
    // check. Same carrier `subs_arena` sizes from, different guard: see
    // `declared_qos_rows`.
    // issue 1608 -- and every declared PUBLISHER, from the descriptor alone.
    // Computed first: the binding below shadows the function's name.
    let declared_publisher_qos_rows = declared_qos_rows(
        sizing.as_ref(),
        nros_sizing_descriptor::EndpointKind::Publisher,
    );
    let declared_qos_rows = declared_qos_rows(
        sizing.as_ref(),
        nros_sizing_descriptor::EndpointKind::Subscription,
    );
    // phase-454 W10 — "this build was handed a contract's depths".
    //
    // Emitted so the declared-image half of `declared_qos`'s tests can EXIST
    // only where there is a table to test against. An in-tree unit-test build
    // reaches no contract, so a test that read `DECLARED_QOS_ROWS` directly
    // would assert the empty case and read as coverage of the lookup; this cfg
    // is what lets `just check declared-qos-registration` build the same crate
    // WITH a table and prove the check fires. A cfg rather than a runtime
    // branch because a branch nothing takes is exactly the vacuous shape.
    println!("cargo:rustc-check-cfg=cfg(nros_declared_qos_table)");
    if declared_qos_rows != "None" {
        println!("cargo:rustc-cfg=nros_declared_qos_table");
    }
    // issue 1256 -- and "...including a declared reliability or durability",
    // for the one declared-image test that needs a POLICY row. Only the
    // descriptor carries those, so this is what lets the registration lane tell
    // "the descriptor's policies arrived" from "only its depths did".
    println!("cargo:rustc-check-cfg=cfg(nros_declared_qos_policy_table)");
    if declared_qos_rows.contains("reliability: Some(")
        || declared_qos_rows.contains("durability: Some(")
    {
        println!("cargo:rustc-cfg=nros_declared_qos_policy_table");
    }
    // issue 1608 -- "this build was handed a declared PUBLISHER", for the
    // declared-image publisher test, on the same reasoning as the two above.
    println!("cargo:rustc-check-cfg=cfg(nros_declared_publisher_qos_table)");
    if declared_publisher_qos_rows != "None" {
        println!("cargo:rustc-cfg=nros_declared_publisher_qos_table");
    }
    // phase-519 W3b -- "...including a declared arrival rate", for the
    // declared-image arrival-rate test. Only the descriptor carries it.
    println!("cargo:rustc-check-cfg=cfg(nros_declared_arrival_table)");
    if declared_qos_rows.contains("arrival_rate_mhz: Some(") {
        println!("cargo:rustc-cfg=nros_declared_arrival_table");
    }
    // Phase 104.C.2 — multi-Node-per-Executor (rclcpp `add_node`
    // pattern). Most apps run a single Node per Executor; bridge
    // nodes typically need 2 (ingress + egress). Default 4 leaves
    // headroom for multi-Node services with shared spin.
    // issue 1233 — the DECLARED node count. One per component the image
    // registers, and a short table is `NodeError::NodeTableFull`, which NAMES
    // the knob — the property phase-412 required before deriving it at all.
    // Measured (issue 1198): 1,224 B a slot on thumbv7m-none-eabi, because it
    // multiplies SEVEN tables, so a single-node talker was paying 3,672 B for
    // three node slots it can never fill.
    // Issue 2739 -- the image's node COUNT, where the descriptor STATES it. A
    // refused or absent field is `None` ("unstated"), never a guess: it decides
    // whether `$NROS_NODE_NAME` may rename a node, and only a count of one can
    // name a single node without a collision. `MAX_NODES` below is a capacity
    // and is not this: an env override or the builtin 4 is headroom.
    let stated_node_count = described_image_count(
        sizing.as_ref(),
        "node_count",
        nros_sizing_descriptor::Image::node_count,
    );
    let max_nodes = env_usize_described("NROS_EXECUTOR_MAX_NODES", stated_node_count, 4);
    // issue 0790 — shutdown-hook slots, PER PHASE: the executor keeps one table
    // this size for pre-shutdown hooks and a second for on-shutdown hooks.
    //
    // Deliberately SMALL. Issue 0460 is the precedent: a per-entity static slot
    // is a measurable cost paid by every image, including the ones that never
    // register a single hook, so the default must not assume everyone wants
    // them. Two is enough for the canonical shape (park the actuator, release
    // the bus) and costs 2 x 2 x sizeof(fn ptr + ctx ptr) = 64 bytes on a
    // 64-bit host, 32 on a 32-bit target. Raise it with
    // `NROS_EXECUTOR_MAX_SHUTDOWN_CBS` (or `CONFIG_NROS_EXECUTOR_MAX_SHUTDOWN_CBS`
    // on Zephyr) when an image genuinely has more things to park.
    let max_shutdown_cbs = env_usize("NROS_EXECUTOR_MAX_SHUTDOWN_CBS", 2);
    // phase-579 W3p (RFC-0038 D5) -- the core slot pool's two classes. A
    // count of 0 (the default) reserves nothing.
    let slot_small_slot_bytes = env_usize("NROS_SLOT_SMALL_SLOT_BYTES", 2048);
    let slot_small_count = env_usize("NROS_SLOT_SMALL_COUNT", 0);
    let slot_large_slot_bytes = env_usize("NROS_SLOT_LARGE_SLOT_BYTES", 65536);
    let slot_large_count = env_usize("NROS_SLOT_LARGE_COUNT", 0);
    // phase-474 I1 -- depth of the contract-violation ring, PER EXECUTOR, and of
    // the image-wide SWD record (`monitor::NROS_VIOLATION_RECORD`) beside it.
    // The ring keeps the LATEST this-many verdicts (it used to keep the first),
    // so the depth only bounds how much recent history a reader sees, never
    // whether a late violation is stored at all. Default 8: a slot is 24 B in
    // the ring and 28 B in the record on a 32-bit target, so 8 costs 192 B per
    // executor plus 264 B for the record, and the island's whole bring-up
    // (8 start-up verdicts, phase-474 D2) fitted it -- which arming now keeps
    // out of the ring altogether. Raise it with `NROS_EXECUTOR_MAX_VIOLATIONS`
    // (`CONFIG_NROS_EXECUTOR_MAX_VIOLATIONS`) when a burst must be kept whole.
    let max_violations = env_usize("NROS_EXECUTOR_MAX_VIOLATIONS", 8);
    // Issue 1982 -- extra-session slots per executor, capped by the backends
    // the image registers (`build/extra_sessions.rs` has the rule and why).
    // A stated `NROS_EXECUTOR_EXTRA_SESSIONS` wins (a second session on one
    // backend); `usize::MAX` is "no cap below the node slots".
    let extra_sessions_derived = extra_sessions::extra_session_cap(described_image_count(
        sizing.as_ref(),
        "backend_count",
        nros_sizing_descriptor::Image::backend_count,
    ))
    .unwrap_or(usize::MAX);
    let max_extra_sessions = match env_usize("NROS_EXECUTOR_EXTRA_SESSIONS", extra_sessions_derived)
    {
        // Spelled, not printed: the host's `usize::MAX` overflows a 32-bit
        // target's `usize` as a literal.
        usize::MAX => "usize::MAX".to_string(),
        n => n.to_string(),
    };
    // Issue 1971 (RFC-0107 step 1) -- the RUNTIME remap table's slots, per
    // executor. The launch file's rules are no longer here: the generated
    // entry hands them over as one `const` table in flash every executor reads
    // (`executor::launch_remap`). What stays in RAM is what arrives at run
    // time: `--ros-args -r` rules, and rules a hand-written caller declares.
    // A target with process arguments keeps the old 16; bare metal has no
    // argument vector, so it carves none and `declare_remap` is refused by
    // name there unless `NROS_EXECUTOR_RUNTIME_REMAPS` restores slots.
    let runtime_remaps = env_usize(
        "NROS_EXECUTOR_RUNTIME_REMAPS",
        match env::var("CARGO_CFG_TARGET_OS") {
            Ok(os) if os == "none" => 0,
            _ => 16,
        },
    );
    // phase-474 I1
    assert!(
        (1..=256).contains(&max_violations),
        "NROS_EXECUTOR_MAX_VIOLATIONS={max_violations}: must be 1..=256"
    );
    // phase-474 I1 -- the drain-and-report hook's DEFAULT (an executor can still
    // flip it, `Executor::set_violation_drain_report`). A build-time default
    // rather than a call in the generated entry for the reason issue 1635 gave
    // for the diagnostics sink: the runtime owns every board's spin loop, so
    // one default reaches the C, C++ and Rust entries at once. Off unless
    // stated (`NROS_VIOLATION_DRAIN_REPORT=1`, Zephyr
    // `CONFIG_NROS_VIOLATION_DRAIN_REPORT=y`), so no image's log changes.
    let violation_drain_report = nros_zephyr_build::knob("NROS_VIOLATION_DRAIN_REPORT")
        .stated()
        .is_some_and(|v| v != 0);
    // phase-474 I2 -- when the contract monitors ARM, by default. Read from the
    // build environment / Kconfig only: the contract has no key for it.
    // `NROS_MONITOR_ARM_ON_CALL=1` (`CONFIG_NROS_MONITOR_ARM_ON_CALL=y`) waits
    // for the application's `rclc_monitors_arm()`; `NROS_MONITOR_ARM_GRACE_MS`
    // arms anyway that long after the first spin (0 = no deadline). Neither
    // stated = armed at the first spin, which is what every image did before.
    let monitor_arm_on_call = nros_zephyr_build::knob("NROS_MONITOR_ARM_ON_CALL")
        .stated()
        .is_some_and(|v| v != 0);
    let monitor_arm_grace_ms = env_usize("NROS_MONITOR_ARM_GRACE_MS", 0);
    // phase-474 I3 -- the callback trace's image-wide defaults (only read with
    // `trace-callbacks`; an executor can override either per slot). Takes are
    // off unless stated (`NROS_TRACE_TAKES=1`, `CONFIG_NROS_TRACE_TAKES=y`);
    // timer ticks are all traced unless thinned (`NROS_TRACE_TIMER_EVERY=N`:
    // one tick in N, 0 = none).
    let trace_takes = nros_zephyr_build::knob("NROS_TRACE_TAKES")
        .stated()
        .is_some_and(|v| v != 0);
    let trace_timer_every = env_usize("NROS_TRACE_TIMER_EVERY", 1);
    // GitHub #7073 -- the portable trace ring's size in bytes (only read with
    // `trace-ring`): 16 bytes a record, rounded down to a power of two records.
    let trace_ring_bytes = env_usize("NROS_TRACE_RING_BYTES", 8192);
    // phase-474 I3
    assert!(
        trace_timer_every < u16::MAX as usize,
        "NROS_TRACE_TIMER_EVERY={trace_timer_every}: must be below 65535"
    );
    assert!(
        monitor_arm_grace_ms <= u32::MAX as usize,
        "NROS_MONITOR_ARM_GRACE_MS={monitor_arm_grace_ms}: must fit a u32"
    );
    // issue 0900 — how many of the MAX_CBS slots may hold an ACTION CLIENT,
    // the entity the arena derivation below budgets every slot at.
    //
    // Defaults to `max_cbs`, which reproduces the old `max_cbs * worst_case`
    // arithmetic byte for byte, so no existing image moves. It is a COUNT and
    // not a "which entity is heaviest" enum because Kconfig knobs are ints and
    // `nros_zephyr_build::Knob` is the one spelling that reaches the Zephyr
    // Rust lane (issue 0460); an enum would need a second reader shape for no
    // gain.
    //
    // Setting it to 0 on a pub/sub-only image is the whole point: 74,240 bytes
    // becomes 16,384 at the defaults.
    //
    // phase-392 W6 — this comment used to end "and that arena is INLINE ON THE
    // TASK STACK, not in `.bss`". False since phase-271 (issue 0110), and it is
    // the reason the saving read as a stack saving rather than a RAM one. The
    // arena is a slice borrowed from caller-supplied backing; see
    // `executor::backing` for where that backing lives on each entry path.
    //
    // Too small fails at REGISTRATION (`NodeError::BufferTooSmall`), not at
    // link — same caveat `NROS_EXECUTOR_ARENA_BYTES` carries, and the reason
    // `Executor::arena_used()` plus the first-spin advisory landed first.
    // issue 1199 — same road. Zero is the point here rather than a hazard: a
    // pub/sub-only image takes 74,240 bytes of arena down to 16,384, and the
    // `.min(max_cbs)` ceiling below is unchanged.
    let action_clients = env_usize_described(
        "NROS_EXECUTOR_ACTION_CLIENTS",
        described_image_count(
            sizing.as_ref(),
            "action_client_slots",
            nros_sizing_descriptor::Image::action_client_slots,
        ),
        max_cbs,
    )
    .min(max_cbs);

    // --- Derived arena size ---
    // Arena must hold MAX_CBS entries. Worst-case entry is an
    // ActionClient: 3 CffiServiceClients (each carries a 4096-byte
    // `pending_request` blocking-fallback buffer + ~256 of header) +
    // 1 CffiSubscriber + 3 × rx_buf (goal/result/feedback) + ~256
    // entry overhead. Subscription / service entries are strictly
    // smaller, so budget every slot at the action-client size.
    // Per entry: 3 × (4096 + 384) + 3 × rx_buf + 1536 ≈ 14976 + 3·rx_buf
    //
    // **"Subscription entries are strictly smaller" was FALSE and is the whole
    // of issue 1190.** A subscription's arena claim is
    // `size_of(entry) + buffered_region_size(qos.depth, slot)`, and that region
    // is a TRIPLE BUFFER (3 slots, no length array) only at depth <= 1. The ROS
    // default is KEEP_LAST(**10**) -- `QoSProfile::QOS_PROFILE_DEFAULT` -- where
    // the region is an `SpscRing` of `depth + 1 = 11` slots PLUS an 11-entry
    // `usize` length array. Measured live in the ROS 2 box on
    // `examples/linux/rust/listener`: 792 (the `SubBufferedRawEntry<closure>`
    // the declarative path registers) + 11 * (1024 + 8) = **12,144 bytes for one
    // ordinary subscription**, against `3 * 1024 + 512` = 3,584 modelled. The
    // image had an 8,192-byte arena and died at `Node::register` with
    // `NodeError::BufferTooSmall`.
    //
    // So every term that stands for a buffered receive region goes through
    // `buffered_region()` below, which mirrors
    // `executor::arena::buffered_region_size` exactly, at the depth the runtime
    // will actually use. `arena.rs` holds the const assertions that keep each
    // modelled term an upper bound on the entry types it stands for; those see
    // the real backend handle sizes, which a build script cannot.
    //
    // Embedded targets that never instantiate an `ActionClient` can
    // override the derived size with `NROS_EXECUTOR_ARENA_BYTES`.
    //
    // Phase 214.C.4 — magic-number breakdown for `4480` and friends:
    //   ACTION_CLIENT_SERVICE_BUF   = 4096  // pending_request blocking-fallback buf
    //   ACTION_CLIENT_HEADER_OVERHD =  384  // ~256 hdr + alignment slack
    //   ACTION_CLIENT_PER_SERVICE   = 4480  // = SERVICE_BUF + HEADER_OVERHD
    //   ACTION_CLIENT_SERVICES      =    3  // goal_send + cancel + get_result
    //   ACTION_CLIENT_SUB_OVERHEAD  = 1536  // 1 CffiSubscriber + ~256 entry slop
    const ACTION_CLIENT_PER_SERVICE: usize = 4096 + 384;
    const ACTION_CLIENT_SERVICES: usize = 3;
    const ACTION_CLIENT_FEEDBACK_SUBS: usize = 3; // goal + result + feedback rx
    const ACTION_CLIENT_SUB_OVERHEAD: usize = 1536;
    // The depth `NodeHandle::create_action_client_with_callbacks_sized` passes
    // for the feedback stream. RESTATED, like `PUBSUB_QOS_DEPTH`, and held to
    // `nros_node::executor::DEFAULT_ACTION_FEEDBACK_DEPTH` by a test.
    //
    // It is NOT in the arithmetic below, deliberately. The action-client term
    // is depth-blind in the same way the pub/sub term was, but unlike that one
    // it is still an UPPER BOUND and by a wide margin: measured on x86_64 with
    // the cffi backend, the entry is 5,312 bytes and its feedback region
    // `buffered_region(8, 1024)` = 9,288, so 14,600 against the 18,048 this
    // models. Rewriting it to `struct + buffered_region(8, rx)` would move
    // every one of the 1,524 images built at the default 74,240 -- upward by
    // 24,864 B if the fiction of a 4,096-byte `pending_request` per service
    // client is kept, downward by 10,464 B if it is not. Neither is a change
    // this issue measured a need for, and downward is the direction that
    // breaks images. So the term is left byte-identical and the PROPERTY is
    // asserted instead (`arena.rs`), which is what will notice if the margin
    // ever closes. That margin is also what hid this bug: it is why a 4-slot
    // image survived a pub/sub term short by 8,560 B per subscription.
    const ACTION_FEEDBACK_DEPTH: u16 = 8;
    const ARENA_BASE_OVERHEAD: usize = 2048;
    // The smallest arena the derivation will hand out. Issue 1190 asked whether
    // this should be at least ONE entry, and the answer is no.
    //
    // It did not hide the bug. `.max()` only ever RAISES: the listener's
    // declared sum was 5,632 and the floor made it 8,192, in the right
    // direction and still 3,952 short of the 12,144 the registration wanted.
    // What hid the bug was the action-client term's margin above, on the images
    // that budget every slot at it.
    //
    // Raising it to "one subscription entry" (14,424 at the defaults) would tax
    // every timer-only and publisher-only image 6,232 bytes for a guarantee it
    // cannot use -- 8,192 holds 128 timers. A floor is safe exactly when the
    // per-entry model is right, which is why the fix went there and why the
    // model's terms are now asserted to be upper bounds rather than trusted.
    //
    // Issue 1971 -- and so the floor applies only where the demand is UNKNOWN
    // (`ARENA_FLOOR` and the rule are in `build/arena_floor.rs`): an image or
    // a sched task whose entities are declared is sized to its model, unfloored.
    // issue 0900 — the budget for the two entry SHAPES, summed over how many
    // slots each may occupy, instead of charging every slot the larger one.
    // With `action_clients == max_cbs` (the default) the second term is zero
    // and this is byte-identical to the old formula.
    //
    // issue 1190 — the STRUCT half of a pub/sub entry, with the buffered region
    // now a separate term. 512 was short of every concrete entry this crate
    // defines: measured on x86_64 with the cffi backend,
    // `SubBufferedRawEntry<()>` is 640, `SubBufferedEntry<(), ()>` and
    // `SubBufferedRawCEntry` 656, `SubBufferedTypedCEntry` 672 and
    // `SubBufferedRawInfoCEntry` 872 -- the bulk of it the backend handle
    // (`CffiSubscription` alone is 584, two 256-byte name buffers of it). The
    // declarative runtime's callback closure carries a 128-byte `heapless`
    // callback id on top, which is how the failing image reached 792. 1024
    // covers every one of those; the const assertions in `arena.rs` hold it to
    // that per backend, since only the crate can see a handle's size.
    const PUBSUB_ENTRY_STRUCT: usize = 1024;
    // Issue 0810 — this is now ONLY the fallback's per-slot BUDGET, the price of
    // a slot whose kind nobody declared. It is kept byte-identical (it is what
    // 74,240 is made of, and every undeclared image is built against it) and it
    // is no longer what a DECLARED action client or server is priced at: those
    // have their own terms below, derived from what the entries hold and
    // asserted against `size_of` with the linked backend (`executor::arena`).
    // A test holds this above every per-kind term, which is what makes it a
    // worst case rather than a fourth guess.
    let worst_slot_entry = ACTION_CLIENT_SERVICES * ACTION_CLIENT_PER_SERVICE
        + ACTION_CLIENT_FEEDBACK_SUBS * rx_buf_size
        + ACTION_CLIENT_SUB_OVERHEAD;
    // phase-403 step 3 -- a SUBSCRIPTION's arena buffer is sized by what it
    // RECEIVES, which is not the knob this term used.
    //
    // `NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES` is also `DEFAULT_TX_BUF` and every raw
    // entity's default buffer, so it is derived over the whole LINKED closure
    // -- a type this image only publishes still has to fit. The arena's
    // receive region is not that: `register_subscription_buffered_*` sizes it
    // from the type's own bound, and the SUBSCRIBER payload class is the
    // maximum over subscribed types, so it is a tight upper bound for every
    // subscription and the closure figure is not.
    //
    // On the reference island that is 880 against 1496, and the difference is
    // 3 * 616 per subscription -- 18,480 bytes over ten of them, which is why
    // that image's hand-set 40,960 sits BELOW the modelled 52,304.
    //
    // Falls back to the closure knob when the payload class is absent, which
    // is larger and therefore the safe direction.
    //
    // WIRED since phase-403's own step: `nros_cargo_build.cmake` resolves
    // `NROS_SUBSCRIBER_BUFFER_BYTES` -- the backend-agnostic spelling, which is
    // also what the Kconfig symbol has always been called -- so this reads the
    // receive class and not the closure. (This comment said "NOT WIRED YET" and
    // named ~~`ZPICO_SUBSCRIBER_BUFFER_SIZE`~~ for two phases after the rename;
    // issue 1255's "Also stale".) The island's build shows it: `PUBSUB_REGION =
    // 9768` is 11 x 880 + 88, the 880 receive class, not the 1,496 closure.
    //
    // issue 1255 -- this is now only the FALLBACK. It is the maximum over every
    // type the image subscribes to, so it is an upper bound for each of them
    // and a tight one for exactly one; `subs_arena` prices each subscription at
    // its own type's bound and reaches this only for a type the bound table
    // does not carry.
    let rx_recv_size = env_usize("NROS_SUBSCRIBER_BUFFER_BYTES", rx_buf_size);
    // phase-454 W5 -- the per-endpoint rows, on ONE road. `None` when this
    // image has no descriptor, or when its table cannot be attributed endpoint
    // by endpoint; both keep the env carriers below, unchanged.
    let sub_rows = sizing.as_ref().and_then(|d| {
        descriptor_subscriptions(d, rx_buf_size, rx_recv_size, in_place_dispatch_trusted())
    });
    // issue 1319 -- what ONE subscription slot is priced at where the sum
    // cannot run per endpoint. The subscribed class, unless a row of this image
    // can claim the closure buffer.
    let pubsub_slot_bytes = default_sub_slot_bytes(sub_rows.as_deref(), rx_recv_size, rx_buf_size);
    // issue 1190 -- the region a subscription's QoS history actually claims, at
    // the depth the runtime will actually use. `PUBSUB_QOS_DEPTH` is a
    // RESTATEMENT of `QoSProfile::QOS_PROFILE_DEFAULT.depth`, which a build
    // script cannot read; `the_modelled_qos_depth_is_the_runtime_default` in
    // `arena.rs` holds the two together.
    //
    // It is the DEFAULT depth, not a bound over every depth, so a subscription
    // built with an explicit `QoS(N > 10)` still out-runs it and still needs
    // `NROS_EXECUTOR_ARENA_BYTES`. Carrying the declared depths here instead is
    // phase-403 step 2's remaining wiring: `NROS_ENTITY_DECLARED_DEPTHS` and
    // `NROS_ENTITY_UNDECLARED_DEPTH_COUNT` reach cmake and stop there, so this
    // lane has nothing better to read yet. Budgeting the default is not a guess
    // in the meantime -- it is exactly what a subscription created with no QoS
    // argument gets, which is what "the image declared nothing" means.
    // phase-412 W3 — the DECLARED depth when the image stated one for every
    // endpoint, `PUBSUB_QOS_DEPTH` otherwise. The comment above describes the
    // constant as what "a subscription created with no QoS argument gets",
    // which is exactly right for an image that declared nothing and exactly
    // wrong for one that declared depth 1 everywhere: `buffered_region` gives
    // the latter a 3-slot TripleBuffer and the constant bills it 11 slots.
    //
    // cmake refuses to publish this unless every SUBSCRIPTION that could state
    // a depth did (`NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION == 0`), so
    // an absent variable means "some subscription said nothing" and the default
    // stands. That guard belongs there rather than here: the count is a
    // property of the declaration, and this lane cannot see it.
    //
    // SUBSCRIPTION-scoped and not the broad count, for the two reasons
    // ~~`_nros_qos_depth_env`~~ stated (retired, issue 1655): the broad count spans kinds this number
    // does not price (issue 1227's measurement, 18 against 11), and since
    // phase-454 W2 a PUBLISHER's contract can move it -- so guarding a
    // subscription price on it would let a publisher declaration resize a
    // subscription.
    // phase-412 W3b — and this is the whole ladder, in one expression.
    //
    // `env_usize` supplies the three rungs above the builtin (an environment
    // value, `CONFIG_NROS_PUBSUB_QOS_DEPTH` from `$DOTCONFIG`, then the
    // board/platform descriptor); the DECLARED depth sits between those and the
    // literal, which is where the tree's stated precedence puts a derived
    // value: env > Kconfig/board > derived > crate default.
    //
    // WHY A KNOB EXISTS BESIDE THE DECLARATION. The declared depth needs a
    // `<stem>.contract.yaml` stating `qos.depth` for EVERY endpoint — one
    // unannotated subscription and cmake refuses, correctly, because a table
    // over the annotated subset sizes the image from part of itself. That is a
    // high bar for a saving worth 91,080 bytes on the island shape, and an
    // image whose subscriptions are all KEEP_LAST(1) should not have to author
    // a contract to say one number. This lets it say the number.
    //
    // The BUILTIN stays ROS 2's own default: `PUBSUB_QOS_DEPTH` is
    // `rmw_qos_profile_default`'s KEEP_LAST(10), which is what a subscription
    // created with no QoS argument actually gets, so an image that says nothing
    // is still sized the way ROS would size it.
    //
    // Issue 1655 -- the declared rung is the DESCRIPTOR's
    // (`nros_sizing_descriptor::max_subscription_depth`: the largest
    // subscription depth, refused unless every subscription states one). It
    // replaced the ~~`NROS_DECLARED_MAX_QOS_DEPTH`~~ carrier, which delivered the
    // same guarded MAX reduced a second time in cmake.
    let pubsub_depth = env_usize(
        "NROS_PUBSUB_QOS_DEPTH",
        sizing
            .as_ref()
            .and_then(|d| {
                nros_sizing_descriptor::max_subscription_depth(d)
                    .stated()
                    .copied()
            })
            .unwrap_or(PUBSUB_QOS_DEPTH),
    );
    // issue 1319 -- `pubsub_slot_bytes`, not `rx_recv_size`. The two are the
    // same number on every image that states no registration path, so nothing
    // moves without a descriptor saying it should.
    let pubsub_region = buffered_region(pubsub_depth, pubsub_slot_bytes, ring_len_bytes);
    let pubsub_entry = pubsub_region + PUBSUB_ENTRY_STRUCT;

    // phase-403 step 3 -- SUM OVER WHAT THE IMAGE DECLARES, when it declares.
    //
    // The arithmetic below this comment charges EVERY callback slot at the
    // pub/sub entry size. That is a worst case over `max_cbs`, and on an image
    // that declares its entities it is wrong in a measurable direction: a
    // TIMER claims 32 bytes of arena (measured, `report_arena_costs`) and the
    // undeclared branch bills it a whole pub/sub entry -- 17,568 bytes at the
    // reference island's derived rx_buf of 1,496, and 5,000 back when this
    // paragraph was written and the pub/sub term modelled three slots instead
    // of eleven (issue 1190). Which is why that image pins the knob by hand.
    //
    // So when phase-403 W9's entity inventory reaches this lane, the sum runs
    // per KIND instead. Absence is not zero: a count that is missing means
    // "nobody declared", and the whole per-kind path is skipped rather than
    // summing zeros into a too-small arena.
    //
    // TIMER_ENTRY is measured, not modelled. `report_arena_costs` reports 32
    // on x86_64; entry structs hold pointers, so this is rounded UP to a
    // pointer-generous 64 rather than pinned to the host figure -- the one
    // direction that cannot under-size a 32-bit target.
    const TIMER_ENTRY: usize = 64;
    // issue 1190 -- a service server is modelled on its OWN shape, not on the
    // pub/sub entry plus a buffer.
    //
    // It has no trailing region at all: `SrvRawEntry<REQ, REPLY>` /
    // `SrvEntry<..>` carry the request and reply buffers INLINE and reach the
    // arena through `arena_alloc`, not `arena_alloc_with_trailing`. So it costs
    // two buffers plus the handle, and it never paid the QoS-depth multiplier
    // the pub/sub term has just grown. Keeping `pubsub_entry + rx_buf` would
    // have billed a service 13,400 bytes at the defaults against the 2,592
    // `SrvRawEntry<1024, 1024>` measures on x86_64 with the cffi backend --
    // a fix in one term inflating an unrelated one.
    const SERVICE_ENTRY_BUFS: usize = 2; // request + reply
    const SERVICE_ENTRY_STRUCT: usize = 1024; // handle + callback + ctx, as above
    let service_entry = SERVICE_ENTRY_BUFS * rx_buf_size + SERVICE_ENTRY_STRUCT;

    // --- Issue 0810: what each DECLARED kind's entry holds -------------------
    //
    // The five-kind model priced an action server at the action-CLIENT size
    // (18,048 at the defaults) and service clients / guard conditions at zero.
    // Measured on x86_64 against the cffi backend (`size_of`, the type the raw
    // C/C++ registration allocates): action server 6,712, action client 5,528
    // (+ a 9,288-byte feedback region on the Rust callback path), service
    // client 1,624, guard condition 16. So declared action servers were priced
    // 2.7x over and every declared service client was priced at nothing.
    //
    // Each term below is BUFFERS + RMW HANDLES + a stated allowance, and
    // `executor::arena` asserts at compile time, with the backend this image
    // links, that every handle fits `RMW_HANDLE_BOUND` and every raw entry fits
    // its term. A typed Rust registration stores a user closure (and, for an
    // action server, MAX_GOALS typed goals and results) whose size a build
    // script cannot know; `CALLBACK_ALLOWANCE` / `ACTION_TYPED_ALLOWANCE` budget
    // it, and a registration that outgrows the arena still refuses by name
    // (`report_arena_exhausted`), never silently.
    //
    // The largest cffi handle is a subscription at 680 bytes on x86_64 (two
    // 256-byte name buffers plus the QoS blocks); 32-bit targets are smaller.
    const RMW_HANDLE_BOUND: usize = 768;
    const CALLBACK_ALLOWANCE: usize = 128;
    // `ActionServerCore::cancel_buffer` (a fixed `[u8; 256]`).
    const ACTION_CANCEL_BUF: usize = 256;
    // The server's goal / result / pending tables at MAX_CONCURRENT_GOALS (4)
    // plus its counters: 392 bytes measured, before issue 2029 added an 8-byte
    // acceptance stamp per goal (about +44 at 4 goals, with padding).
    const ACTION_SERVER_TABLES: usize = 512;
    // A typed `ActionServer<A>` keeps MAX_GOALS typed goals and results beside
    // the raw tables.
    const ACTION_TYPED_ALLOWANCE: usize = 1024;
    // The client core's counters and in-flight flags, the buffer strategy and
    // the raw path's five callback words (four callbacks since issue 2030,
    // plus the context).
    const ACTION_CLIENT_FIXED: usize = 256;
    const SERVICE_CLIENT_FIXED: usize = 64;
    const GUARD_CONDITION_FIXED: usize = 32;
    let action_server_entry = 3 * rx_buf_size
        + ACTION_CANCEL_BUF
        + 5 * RMW_HANDLE_BOUND
        + ACTION_SERVER_TABLES
        + ACTION_TYPED_ALLOWANCE
        + 2 * CALLBACK_ALLOWANCE;
    // Three service clients and the feedback subscription, three payload
    // buffers, and the feedback stream's buffered region — which only the Rust
    // callback registration claims, and which the term carries because a build
    // script cannot tell which registration an image's code makes.
    let action_client_entry = 3 * rx_buf_size
        + 4 * RMW_HANDLE_BOUND
        + ACTION_CLIENT_FIXED
        + buffered_region(ACTION_FEEDBACK_DEPTH as usize, rx_buf_size, ring_len_bytes)
        + 3 * CALLBACK_ALLOWANCE;
    let service_client_entry =
        rx_buf_size + RMW_HANDLE_BOUND + SERVICE_CLIENT_FIXED + CALLBACK_ALLOWANCE;
    let guard_condition_entry = GUARD_CONDITION_FIXED + CALLBACK_ALLOWANCE;
    // Issue 1577 — the descriptor first, the env carriers second. Only the
    // Zephyr resolver lane delivers `NROS_ENTITY_COUNT_*`, so before the counts
    // had a descriptor home every cargo and plain-cmake image reached the
    // `max_cbs` fallback below, and no descriptor row priced anything.
    let [
        declared_subs,
        declared_timers,
        declared_services,
        declared_action_clients,
        declared_action_servers,
        declared_service_clients,
        declared_guard_conditions,
    ] = declared_entity_counts(sizing.as_ref());

    // phase-412 #4 — the MODEL'S REQUIREMENT, kept apart from the arena it
    // derives. `None` when the image declared nothing (or only part of it): the
    // worst case below is then a BUDGET over `max_cbs` slots, not a claim about
    // this image, and a stated arena below a budget is the ordinary reason the
    // knob exists (the FreeRTOS sched task fixtures state 8192 against 74,240).
    //
    // `Some(n)` is the sum over what the image DECLARES, before the floor --
    // the floor is policy, not need. It is emitted as `arena_model::REQUIRED`
    // and held against the arena every arm actually carries by
    // `executor::arena_oracle`, at compile time, so a stated
    // `NROS_EXECUTOR_ARENA_BYTES` below it is a build error naming both numbers
    // instead of `NodeError::BufferTooSmall` at the first registration that
    // does not fit.
    // Issue 1970 -- the arithmetic as a function of the counts and the rows, so
    // a SCHED TASK's arena (its own members' counts, its own subscriptions' rows) is
    // priced by exactly the code that prices the image's.
    let arena_required = |counts: [Option<usize>; 7],
                          rows: Option<&[SubEndpoint]>,
                          topics: Option<&[String]>|
     -> Option<usize> {
        match counts {
            [
                Some(subs),
                Some(timers),
                Some(services),
                Some(acl),
                Some(asv),
                Some(scl),
                Some(gcs),
            ] => Some(
                // phase-454 W5 -- the descriptor first, the env carriers second.
                // ONE road wherever the file can answer (issue 1199); the second
                // is what W9 retires, and what an image with no `nros sync` keeps.
                rows.and_then(|rows| {
                    subs_arena_from_descriptor(
                        rows,
                        subs,
                        PUBSUB_ENTRY_STRUCT,
                        ring_len_bytes,
                        rx_buf_size,
                        pubsub_depth,
                    )
                })
                .unwrap_or_else(|| {
                    subs_arena(
                        subs,
                        pubsub_entry,
                        rx_recv_size,
                        PUBSUB_ENTRY_STRUCT,
                        ring_len_bytes,
                        topics,
                    )
                }) + timers * TIMER_ENTRY
                    + services * service_entry
                    + acl * action_client_entry
                    + asv * action_server_entry
                    + scl * service_client_entry
                    + gcs * guard_condition_entry
                    + ARENA_BASE_OVERHEAD,
            ),
            _ => None,
        }
    };
    // phase-556 W11 -- the runtime's `/clock` subscription, reserved once per
    // executor when this crate is built with `sim-time` and the image's
    // families carry `clock` (left unstated, assumed present, the large
    // direction every runtime-family reader takes). `use_sim_time` can go true
    // at runtime and the reconciliation registers it then, so a declared
    // arena without it is short by exactly this entry. No `[[endpoint]]` row
    // itemises it, so it is a term of its own: the entry, plus the depth-1
    // region (`QoSProfile::clock_default`) at the default receive buffer the
    // registration passes. Its callback slot is the inventory's (`max_cbs`).
    let clock_family = sizing.as_ref().is_none_or(|d| {
        d.image
            .infra_families()
            .stated()
            .is_none_or(|f| f.switches()[3])
    });
    let clock_entry = if env::var("CARGO_FEATURE_SIM_TIME").is_ok() && clock_family {
        nros_sizing_descriptor::infra::CLOCK_SUBSCRIPTIONS
            * (PUBSUB_ENTRY_STRUCT + buffered_region(1, rx_buf_size, ring_len_bytes))
    } else {
        0
    };
    let model_required = arena_required(
        [
            declared_subs,
            declared_timers,
            declared_services,
            declared_action_clients,
            declared_action_servers,
            declared_service_clients,
            declared_guard_conditions,
        ],
        sub_rows.as_deref(),
        None,
    )
    // GitHub #7437 -- and the async service clients' request buffers.
    .map(|n| {
        n + clock_entry
            + async_request_bytes(
                sizing.as_ref().map(|d| &d.image),
                declared_service_clients,
                rx_buf_size,
            )
    });
    // Nobody declared, or declared only partly: the pre-step-3 worst-case
    // arithmetic byte for byte, floored, so no undeclared image moves.
    // Declared: the model, unfloored (issue 1971).
    let derived_arena = arena_for_demand(
        model_required,
        action_clients * worst_slot_entry
            + max_cbs.saturating_sub(action_clients) * pubsub_entry
            + ARENA_BASE_OVERHEAD,
    );
    // `0` is the Kconfig SENTINEL for "derive it" (zephyr/Kconfig:
    // NROS_EXECUTOR_ARENA_BYTES, "0 = derive"), and it has to be honoured HERE,
    // where the value is consumed.
    //
    // `nros_cargo_build.cmake` already knows the sentinel and deliberately does
    // not forward a literal 0 — "forwarding a literal 0 would hand it a
    // zero-byte arena rather than the derivation". That guard became INERT when
    // issue 0460 made the knob ladder read `$DOTCONFIG` directly so knobs could
    // reach the Rust lane at all: build.rs now finds `CONFIG_..._ARENA_SIZE=0`
    // in `.config` whether or not cmake exported it, and took it literally.
    //
    // The result was a zero-byte arena on every Zephyr image built with the
    // default: the FIRST node registers, the second fails
    // `NodeError::BufferTooSmall`, and the entry panics. Kconfig's own help
    // predicted the shape — "too small fails at runtime, not at link".
    let arena_size = match env_usize("NROS_EXECUTOR_ARENA_BYTES", derived_arena) {
        0 => derived_arena,
        n => n,
    };

    // Issue 1970 -- each executor SCHED TASK's own sizing, from the descriptor's
    // `[[sched_task]]` rows. Empty (every executor sized as the image, inline, as
    // before) unless EVERY sched task composed and no rung STATES one of the sizes
    // the sched tasks would otherwise derive: a stated `MAX_CBS` / `MAX_NODES` /
    // arena is the author's number for the image's one executor, and a sched task
    // derived beside it would be smaller than what the author asked for.
    let sched_task_sizings = sched_task_sizings(
        sizing.as_ref(),
        // Issue 1971 -- a sched task's arena is its own model, unfloored.
        &|counts, rows, topics, requests| {
            sched_task_arena(arena_required(counts, rows, Some(topics)).map(|n| n + requests))
        },
        rx_buf_size,
        rx_recv_size,
        &[
            (
                "NROS_EXECUTOR_MAX_CBS",
                described_image_count(
                    sizing.as_ref(),
                    "callback_slots",
                    nros_sizing_descriptor::Image::callback_slots,
                ),
            ),
            (
                "NROS_EXECUTOR_MAX_NODES",
                described_image_count(
                    sizing.as_ref(),
                    "node_count",
                    nros_sizing_descriptor::Image::node_count,
                ),
            ),
            ("NROS_EXECUTOR_ARENA_BYTES", Some(derived_arena)),
        ],
    );
    let sched_task_sizings_src = sched_task_sizings_literal(&sched_task_sizings);

    // The emitted rustdoc below is what a user reads for these consts, so it
    // carries no design ids (issue 2551). Where each came from: MAX_SC
    // Phase 110.B; SCHED_TASK_SIZINGS issue 1970; MAX_MONITORS and
    // MAX_AGE_MONITORS phase-496 W1; ARENA_ACTION_CLIENTS issue 0900; the
    // PARAM_SERVICE_BUFFER_* pair and DECLARED_PARAM_SERVICE_SHAPES phase-446
    // F3; PARAM_SERVICE_INBOX_* phase-461 W2 (never 0: issue 1485);
    // DECLARED_QOS_ROWS phase-454 W10 (reliability and durability: issue
    // 1256); DECLARED_PUBLISHER_QOS_ROWS issue 1608; MAX_NODES Phase
    // 104.C.2; MAX_SHUTDOWN_CBS issue 0790; MAX_VIOLATIONS and
    // VIOLATION_DRAIN_REPORT phase-474 I1; the MONITOR_ARM_* pair phase-474
    // I2; TRACE_TAKES and TRACE_TIMER_EVERY phase-474 I3; RUNTIME_REMAPS
    // issue 1971; MAX_EXTRA_SESSIONS issue 1982; `arena_model` issue 1190,
    // its PUBSUB_SLOT_BYTES issue 1319, WORST_SLOT_ENTRY and
    // ACTION_CLIENT_ENTRY issue 0810, FLOOR issue 1971, REQUIRED phase-412 #4.
    let contents = format!(
        "/// Maximum number of executor callback slots \
         (set via NROS_EXECUTOR_MAX_CBS, default 4).\n\
         pub const MAX_CBS: usize = {max_cbs};\n\
         \n\
         /// Maximum number of `SchedContext` slots per executor \
         (set via NROS_EXECUTOR_MAX_SC, default 8).\n\
         pub const MAX_SC: usize = {max_sc};\n\
         \n\
         /// Each executor sched task's own sizing, from the sizing \
         descriptor's `[[sched_task]]` rows. Empty when the image is not sched-task, \
         or a sched task did not compose, or a rung states an executor size: every \
         executor is then the image's, carved inline.\n\
         pub const SCHED_TASK_SIZINGS: &[SchedTaskSizing] = {sched_task_sizings_src};\n\
         \n\
         /// Contract-monitor RATE/LATENCY rows one executor can watch \
         (set via NROS_EXECUTOR_MAX_MONITORS, derived from the contract's \
         `monitor_rows`, default 8).\n\
         pub const MAX_MONITORS: usize = {max_monitors};\n\
         \n\
         /// Contract-monitor AGE rows one executor can watch \
         (set via NROS_EXECUTOR_MAX_AGE_MONITORS, derived from the contract's \
         `age_rows`, default 8).\n\
         pub const MAX_AGE_MONITORS: usize = {max_age_monitors};\n\
         \n\
         /// Executor arena size in bytes (derived from MAX_CBS, RX_BUF_SIZE \
         and ACTION_CLIENTS).\n\
         pub const ARENA_SIZE: usize = {arena_size};\n\
         \n\
         /// How many callback slots the arena derivation budgeted at \
         ActionClient size (set via NROS_EXECUTOR_ACTION_CLIENTS, default \
         MAX_CBS).\n\
         pub const ARENA_ACTION_CLIENTS: usize = {action_clients};\n\
         \n\
         /// Default subscription receive buffer size in bytes \
         (set via NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES, default 1024).\n\
         pub const DEFAULT_RX_BUF_SIZE: usize = {rx_buf_size};\n\
         \n\
         /// The stack frame a streamed publish to a backend with no native \
         stream stages in, in bytes: the largest published type's bound \
         (set via NROS_EXECUTOR_PUBLISH_STAGE_BYTES, default 1024).\n\
         pub const PUBLISH_STAGE_BYTES: usize = {publish_stage_bytes};\n\
         \n\
         /// Parameter service request/reply buffer size in bytes \
         (set via NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES, default 4096). This is \
         the FALLBACK -- the buffer is `param_service_buffer_bytes()`, \
         which derives it from the contract when nothing states it.\n\
         pub const PARAM_SERVICE_BUFFER_SIZE: usize = {param_svc_buf};\n\
         \n\
         /// Whether a rung STATED NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES \
         (env, Kconfig, the board). A stated size wins over a derived one.\n\
         pub const PARAM_SERVICE_BUFFER_STATED: bool = {param_svc_stated};\n\
         \n\
         /// Per node, the contract's declared parameters as \
         the parameter services see them: [params, name_bytes, prefixes, \
         prefix_bytes, strings, byte_arrays, bool_arrays, word_arrays, \
         string_arrays] (NROS_DECLARED_PARAM_SERVICE_SHAPE). `None` when the \
         contract does not declare every node's parameters.\n\
         pub const DECLARED_PARAM_SERVICE_SHAPES: Option<&[[usize; 9]]> = {param_svc_shapes};\n\
         \n\
         /// The parameter-service INBOX slot size a rung \
         STATED (NROS_PARAMS_SERVICE_INBOX_BYTES), or `None` when nobody stated \
         one. A stated size wins over the size derived from the contract's \
         declared parameters (never 0, which is refused).\n\
         pub const PARAM_SERVICE_INBOX_BYTES: Option<usize> = {param_inbox_bytes};\n\
         \n\
         /// Requests one parameter-service queryable holds \
         before the newest is dropped (NROS_PARAMS_SERVICE_INBOX_DEPTH, \
         default 1). The parameter clients are sequential; 4 is the action \
         path's depth and this family used to pay it.\n\
         pub const PARAM_SERVICE_INBOX_DEPTH: usize = {param_inbox_depth};\n\
         \n\
         /// The QoS this image's system DECLARED, per \
         subscription: its history DEPTH and its RELIABILITY and \
         DURABILITY, each `None` where nobody stated it. Read by \
         `declared_qos::check` / `declared_qos::honour` at every subscription \
         registration (NROS_ENTITY_DECLARED_DEPTHS + the sizing descriptor).\n\
         ///\n\
         /// Both TYPE spellings appear per declared endpoint -- the ROS \
         `pkg/msg/Name` and the DDS-mangled `pkg::msg::dds_::Name_` -- because \
         which one a generated message class carries is a property of the \
         codegen that produced it.\n\
         ///\n\
         /// `None` is \"nobody declared\", never \"declared zero\": an image \
         with no contract sidecar checks nothing and behaves exactly as it did \
         before.\n\
         pub const DECLARED_QOS_ROWS: Option<&[crate::declared_qos::DeclaredEndpoint]> = \
         {declared_qos_rows};\n\
         \n\
         /// The same for every PUBLISHER the system declared \
         something about, from the sizing descriptor's publisher rows. Read by \
         `declared_qos::honour_publisher` at every publisher registration.\n\
         pub const DECLARED_PUBLISHER_QOS_ROWS: \
         Option<&[crate::declared_qos::DeclaredEndpoint]> = \
         {declared_publisher_qos_rows};\n\
         \n\
         /// Maximum number of Nodes attached to a single Executor \
         (set via NROS_EXECUTOR_MAX_NODES, default 4).\n\
         pub const MAX_NODES: usize = {max_nodes};\n\
         \n\
         /// How many nodes the image creates, where the sizing \
         descriptor STATES `[image] node_count`; `None` when it is absent or \
         refused. Decides whether `$NROS_NODE_NAME` renames the node \
         (`executor::env_identity`).\n\
         pub const STATED_NODE_COUNT: Option<usize> = {stated_node_count:?};\n\
         \n\
         /// Shutdown-hook slots PER PHASE -- one table this size for \
         pre-shutdown hooks and a second for on-shutdown hooks \
         (set via NROS_EXECUTOR_MAX_SHUTDOWN_CBS, default 2).\n\
         pub const MAX_SHUTDOWN_CBS: usize = {max_shutdown_cbs};\n\
         \n\
         /// Bytes in each slot of the slot pool's `small` class \
         (set via NROS_SLOT_SMALL_SLOT_BYTES, default 2048).\n\
         pub const SLOT_SMALL_SLOT_BYTES: usize = {slot_small_slot_bytes};\n\
         \n\
         /// Slots in the slot pool's `small` class \
         (set via NROS_SLOT_SMALL_COUNT, default 0: the class reserves nothing).\n\
         pub const SLOT_SMALL_COUNT: usize = {slot_small_count};\n\
         \n\
         /// Bytes in each slot of the slot pool's `large` class \
         (set via NROS_SLOT_LARGE_SLOT_BYTES, default 65536).\n\
         pub const SLOT_LARGE_SLOT_BYTES: usize = {slot_large_slot_bytes};\n\
         \n\
         /// Slots in the slot pool's `large` class \
         (set via NROS_SLOT_LARGE_COUNT, default 0: the class reserves nothing).\n\
         pub const SLOT_LARGE_COUNT: usize = {slot_large_count};\n\
         \n\
         /// Contract-violation ring depth per executor, and the SWD record's \
         slot count (set via NROS_EXECUTOR_MAX_VIOLATIONS, default 8). The ring \
         keeps the LATEST entries.\n\
         pub const MAX_VIOLATIONS: usize = {max_violations};\n\
         \n\
         /// Runtime remap-table slots per executor \
         (`--ros-args -r` and hand-declared rules; the launch's rules are the \
         flash table). Set via NROS_EXECUTOR_RUNTIME_REMAPS; default 16 on a \
         target with process arguments, 0 on bare metal.\n\
         pub const RUNTIME_REMAPS: usize = {runtime_remaps};\n\
         \n\
         /// Extra-session slots per executor, at most its node \
         slots: the image's backend count minus one (0 for a one-RMW image, \
         0 without rmw-cffi), `usize::MAX` (one per node) when no backend \
         count is stated. Set via NROS_EXECUTOR_EXTRA_SESSIONS.\n\
         pub const MAX_EXTRA_SESSIONS: usize = {max_extra_sessions};\n\
         \n\
         /// Whether a new executor starts with the drain-and-report hook on \
         (set via NROS_VIOLATION_DRAIN_REPORT, default off).\n\
         pub const VIOLATION_DRAIN_REPORT: bool = {violation_drain_report};\n\
         \n\
         /// Whether contract monitors wait for the application's arm call \
         (set via NROS_MONITOR_ARM_ON_CALL, default off = armed at the first \
         spin).\n\
         pub const MONITOR_ARM_ON_CALL: bool = {monitor_arm_on_call};\n\
         \n\
         /// Arm the contract monitors anyway this many ms after the first \
         spin, 0 = no deadline (set via NROS_MONITOR_ARM_GRACE_MS, default 0).\n\
         pub const MONITOR_ARM_GRACE_MS: u32 = {monitor_arm_grace_ms};\n\
         \n\
         /// Whether the callback trace emits a TAKE event per sample of every \
         subscription by default (set via NROS_TRACE_TAKES, default off).\n\
         pub const TRACE_TAKES: bool = {trace_takes};\n\
         \n\
         /// One timer tick in this many gets its trace start/end pair by \
         default, 0 = none (set via NROS_TRACE_TIMER_EVERY, default 1).\n\
         pub const TRACE_TIMER_EVERY: u16 = {trace_timer_every};\n\
         \n\
         /// Bytes of the portable trace ring (`trace-ring`), 16 a record, \
         rounded down to a power of two records (set via NROS_TRACE_RING_BYTES, \
         default 8192).\n\
         pub const TRACE_RING_BYTES: usize = {trace_ring_bytes};\n\
         \n\
         /// The arena derivation's MODEL, as the consts it \
         summed.\n\
         ///\n\
         /// Emitted rather than retyped: `executor::arena` asserts that each \
         term\n\
         /// is an UPPER BOUND on the entry types it stands for, and it can \
         only do\n\
         /// that against the numbers the derivation actually used. The \
         previous\n\
         /// arrangement had `the_default_derivation_is_unchanged` retyping \
         six of\n\
         /// them, which is a second copy that agrees until one side moves.\n\
         pub mod arena_model {{\n    \
             /// QoS history depth the pub/sub term budgets \
             (`QoSProfile::QOS_PROFILE_DEFAULT.depth`).\n    \
             pub const QOS_DEPTH: u32 = {pubsub_qos_depth};\n    \
             /// The depth this image's arena was actually BUDGETED for — the \
             resolved `NROS_PUBSUB_QOS_DEPTH`, which defaults to `QOS_DEPTH` \
             when nothing states one.\n    \
             pub const BUDGETED_QOS_DEPTH: u32 = {budgeted_qos_depth};\n    \
             /// The per-slot receive size the pub/sub term was \
             priced at.\n    \
             ///\n    \
             /// The image-wide SUBSCRIBED class, unless this image's sizing \
             descriptor\n    \
             /// says a subscription of its registers on a path that claims \
             the CLOSURE\n    \
             /// buffer (`DEFAULT_RX_BUF_SIZE`) -- a Rust typed registration \
             on a\n    \
             /// schemaless backend, or a C raw one with no hint. Equal to the \
             subscribed\n    \
             /// class on every image that states no registration path.\n    \
             pub const PUBSUB_SLOT_BYTES: usize = {pubsub_slot_bytes};\n    \
             /// Buffered receive region for ONE subscription at that depth.\n    \
             pub const PUBSUB_REGION: usize = {pubsub_region};\n    \
             /// Allowance for the entry STRUCT beside that region.\n    \
             pub const PUBSUB_STRUCT: usize = {pubsub_entry_struct};\n    \
             /// Whole modelled cost of one subscription slot.\n    \
             pub const PUBSUB_ENTRY: usize = {pubsub_entry};\n    \
             /// Whole modelled cost of one service-server slot.\n    \
             pub const SERVICE_ENTRY: usize = {service_entry};\n    \
             /// Whole modelled cost of one timer slot.\n    \
             pub const TIMER_ENTRY: usize = {timer_entry};\n    \
             /// The per-slot BUDGET of an UNDECLARED image \
             (`NROS_EXECUTOR_ACTION_CLIENTS` slots are priced at it). Held \
             above every per-kind term by a test.\n    \
             pub const WORST_SLOT_ENTRY: usize = {worst_slot_entry};\n    \
             /// Whole modelled cost of one DECLARED action client (its own \
             term, no longer the worst case).\n    \
             pub const ACTION_CLIENT_ENTRY: usize = {action_client_entry};\n    \
             /// Whole modelled cost of one declared action server.\n    \
             pub const ACTION_SERVER_ENTRY: usize = {action_server_entry};\n    \
             /// Whole modelled cost of one declared service client.\n    \
             pub const SERVICE_CLIENT_ENTRY: usize = {service_client_entry};\n    \
             /// Whole modelled cost of one declared guard condition.\n    \
             pub const GUARD_CONDITION_ENTRY: usize = {guard_condition_entry};\n    \
             /// Bound every RMW handle the linked backend defines must fit.\n    \
             pub const RMW_HANDLE_BOUND: usize = {rmw_handle_bound};\n    \
             /// Allowance for one user callback closure in a typed entry.\n    \
             pub const CALLBACK_ALLOWANCE: usize = {callback_allowance};\n    \
             /// QoS depth an action client's feedback stream registers with.\n    \
             pub const ACTION_FEEDBACK_DEPTH: u16 = \
             {action_feedback_depth};\n    \
             /// Per-executor overhead the derivation adds once.\n    \
             pub const BASE_OVERHEAD: usize = {arena_base_overhead};\n    \
             /// Smallest arena the derivation produces where the demand is \
             unknown (nothing declared); a declared image's arena is its \
             model, unfloored.\n    \
             pub const FLOOR: usize = {arena_floor};\n    \
             /// What the entities this image DECLARES are \
             modelled to need, before the floor. `0` when it declared \
             nothing, so the derivation budgeted a worst case and there is no \
             requirement to hold an arena to. Read by `executor::arena_oracle`.\n    \
             pub const REQUIRED: usize = {model_required};\n\
         }}\n",
        // The RESOLVED depth, not the constant: this const is what
        // `the_modelled_qos_depth_is_the_runtime_default` in `arena.rs` reads
        // back, so emitting the constant while sizing from the declaration
        // would make the assertion pass against a model the build did not use.
        // TWO depths, because `arena.rs` asks two different questions of them
        // and one answer cannot serve both.
        //
        // `QOS_DEPTH` is the RESTATEMENT of ROS 2's default, and it exists so
        // `the_modelled_qos_depth_is_the_runtime_default` can catch it drifting
        // from `QoSProfile::default().depth` — a build script cannot read that
        // const out of the crate it is building, so the number is retyped and
        // that test is what holds the two equal. It stays the BUILTIN whatever
        // this image budgeted, or the drift check starts asserting against a
        // configuration instead of against ROS.
        //
        // `BUDGETED_QOS_DEPTH` is what the arena was actually sized for.
        pubsub_qos_depth = PUBSUB_QOS_DEPTH,
        budgeted_qos_depth = pubsub_depth,
        pubsub_entry_struct = PUBSUB_ENTRY_STRUCT,
        action_feedback_depth = ACTION_FEEDBACK_DEPTH,
        arena_base_overhead = ARENA_BASE_OVERHEAD,
        arena_floor = ARENA_FLOOR,
        timer_entry = TIMER_ENTRY,
        rmw_handle_bound = RMW_HANDLE_BOUND,
        callback_allowance = CALLBACK_ALLOWANCE,
        model_required = model_required.unwrap_or(0),
    );

    // Issue 1549 -- the knobs the boot record carries WITH their rung.
    let contents = contents + &boot_record_knobs();

    std::fs::write(Path::new(&out_dir).join("nros_node_config.rs"), contents).unwrap();

    // The contract's endpoint inventory, in a file of its own: a separate
    // artifact from the declared-QoS tables above, read by nothing yet.
    emit_declared_inventory(&out_dir, sizing.as_ref());

    emit_executor_backing(&out_dir);

    // Export via `links = "nros_node"` so dependents (nros-c, nros-cpp)
    // can read these as DEP_NROS_NODE_MAX_CBS, DEP_NROS_NODE_ARENA_SIZE, etc.
    println!("cargo:max_cbs={max_cbs}");
    println!("cargo:arena_size={arena_size}");
    println!("cargo:rx_buf_size={rx_buf_size}");
    // phase-382 W3' -- the parameter store is carved from the executor
    // backing when the build implies one, so its shape is a size input of
    // `ExecutorInlineStorage` exactly as `arena_size` is. Forwarded verbatim:
    // `nros-params` owns the store and is the one reader of its inputs.
    // Watched, so a moved store re-runs this script and so its dependents.
    println!("cargo:rerun-if-env-changed=DEP_NROS_PARAMS_STORE_SHAPE");
    println!(
        "cargo:param_store_shape={}",
        env::var("DEP_NROS_PARAMS_STORE_SHAPE").unwrap_or_else(|_| {
            panic!("DEP_NROS_PARAMS_STORE_SHAPE not set -- is nros-params' `links` configured?")
        })
    );
    // GitHub #7782 -- the parameter store's two text capacities, forwarded
    // verbatim for the C++ API's per-build header (`nros-params` resolves
    // them; nothing here re-derives one).
    println!("cargo:rerun-if-env-changed=DEP_NROS_PARAMS_MAX_NAME_BYTES");
    println!(
        "cargo:param_max_name_bytes={}",
        env::var("DEP_NROS_PARAMS_MAX_NAME_BYTES").unwrap_or_else(|_| {
            panic!("DEP_NROS_PARAMS_MAX_NAME_BYTES not set -- is nros-params' `links` configured?")
        })
    );
    println!("cargo:rerun-if-env-changed=DEP_NROS_PARAMS_MAX_STRING_VALUE_BYTES");
    println!(
        "cargo:param_max_string_value_bytes={}",
        env::var("DEP_NROS_PARAMS_MAX_STRING_VALUE_BYTES").unwrap_or_else(|_| {
            panic!(
                "DEP_NROS_PARAMS_MAX_STRING_VALUE_BYTES not set -- is nros-params' `links` configured?"
            )
        })
    );
    println!("cargo:rerun-if-env-changed=DEP_NROS_PARAMS_MAX_ARRAY_LEN");
    println!(
        "cargo:param_max_array_len={}",
        env::var("DEP_NROS_PARAMS_MAX_ARRAY_LEN").unwrap_or_else(|_| {
            panic!("DEP_NROS_PARAMS_MAX_ARRAY_LEN not set -- is nros-params' `links` configured?")
        })
    );
    println!("cargo:rerun-if-env-changed=DEP_NROS_PARAMS_MAX_STRING_ARRAY_LEN");
    println!(
        "cargo:param_max_string_array_len={}",
        env::var("DEP_NROS_PARAMS_MAX_STRING_ARRAY_LEN").unwrap_or_else(|_| {
            panic!("DEP_NROS_PARAMS_MAX_STRING_ARRAY_LEN not set -- is nros-params' `links` configured?")
        })
    );
    println!("cargo:rerun-if-env-changed=DEP_NROS_PARAMS_MAX_BYTE_ARRAY_BYTES");
    println!(
        "cargo:param_max_byte_array_bytes={}",
        env::var("DEP_NROS_PARAMS_MAX_BYTE_ARRAY_BYTES").unwrap_or_else(|_| {
            panic!("DEP_NROS_PARAMS_MAX_BYTE_ARRAY_BYTES not set -- is nros-params' `links` configured?")
        })
    );
}

/// phase-392 W6 — emit the ONE item that has to be generated for
/// `executor::backing`: the named static itself, because
/// `#[unsafe(link_section = …)]` takes a string LITERAL and the section name is
/// a build-time input.
///
/// `NROS_EXECUTOR_BACKING_SECTION` is a SECTION NAME, not a path, so watching
/// the env value is the correct fingerprint here (issue 0491 is about paths,
/// which have several spellings for one directory; a section name has one).
///
/// The generated file is deliberately tiny and carries no arithmetic — the size
/// is `EXECUTOR_BACKING_U64S`, a `const` in the module, so a reader looking for
/// "how big is it?" never has to open `OUT_DIR`.
/// The sizing descriptor's `[[inventory]]` rows, rendered as the static table
/// `declared_inventory` reads, into `OUT_DIR/nros_declared_inventory.rs`.
///
/// `DECLARED_INVENTORY_COMPLETE` is `true` ONLY when the descriptor states an
/// inventory: the image's contract declared its endpoints, per node instance,
/// so every endpoint that may exist has a row. Nothing else sets it. In
/// particular the cmake road's `NROS_ENTITY_DECLARED_DEPTHS` carries
/// subscription depths alone -- no node, no publishers, no services -- so a
/// table built from it would read as complete while missing every other
/// endpoint; it is not read here at all.
///
/// With no inventory the file states `false` and an empty table, and
/// `cfg(nros_declared_inventory)` stays off. An image with no contract
/// therefore compiles exactly the code it did before the table existed.
fn emit_declared_inventory(out_dir: &str, desc: Option<&nros_sizing_descriptor::SizingDescriptor>) {
    use nros_sizing_descriptor::{
        Created, Durability, EndpointKind, EntrySource, History, Liveliness, Reliability,
    };
    println!("cargo:rustc-check-cfg=cfg(nros_declared_inventory)");
    let rows: &[nros_sizing_descriptor::InventoryEntry] = match desc {
        Some(d) if d.states_inventory() => &d.inventory,
        _ => &[],
    };
    let complete = !rows.is_empty();
    if complete {
        println!("cargo:rustc-cfg=nros_declared_inventory");
    }
    let opt = |v: Option<String>| v.map_or_else(|| "None".to_string(), |v| format!("Some({v})"));
    let mut items: Vec<String> = Vec::with_capacity(rows.len());
    for r in rows {
        let kind = match r.kind {
            EndpointKind::Publisher => "Publisher",
            EndpointKind::Subscription => "Subscription",
            EndpointKind::ServiceServer => "ServiceServer",
            EndpointKind::ServiceClient => "ServiceClient",
            EndpointKind::ActionServer => "ActionServer",
            EndpointKind::ActionClient => "ActionClient",
        };
        let created = match r.created {
            Created::Init => "Init",
            Created::Deferred => "Deferred",
        };
        let source = match r.source {
            EntrySource::Contract => "Contract",
        };
        let one_of = match (&r.one_of, r.select) {
            (Some(group), Some(select)) => format!(
                "Some(crate::declared_inventory::OneOf {{ group: {group:?}, select: {select} }})"
            ),
            _ => "None".to_string(),
        };
        let history = r.history().get().map(|h| {
            match h {
                History::KeepLast => "::nros_rmw::QoSHistoryPolicy::KeepLast",
                History::KeepAll => "::nros_rmw::QoSHistoryPolicy::KeepAll",
            }
            .to_string()
        });
        let reliability = r.reliability().get().map(|v| {
            match v {
                Reliability::Reliable => "::nros_rmw::QoSReliabilityPolicy::Reliable",
                Reliability::BestEffort => "::nros_rmw::QoSReliabilityPolicy::BestEffort",
            }
            .to_string()
        });
        let durability = r.durability().get().map(|v| {
            match v {
                Durability::Volatile => "::nros_rmw::QoSDurabilityPolicy::Volatile",
                Durability::TransientLocal => "::nros_rmw::QoSDurabilityPolicy::TransientLocal",
            }
            .to_string()
        });
        let liveliness = r.liveliness().get().map(|v| {
            match v {
                Liveliness::Automatic => "::nros_rmw::QoSLivelinessPolicy::Automatic",
                Liveliness::ManualByTopic => "::nros_rmw::QoSLivelinessPolicy::ManualByTopic",
            }
            .to_string()
        });
        items.push(format!(
            "crate::declared_inventory::InventoryEntry {{ node: {:?}, \
             kind: crate::declared_inventory::InventoryKind::{kind}, type_name: {:?}, \
             type_name_dds: {:?}, topic: {:?}, \
             created: crate::declared_inventory::Created::{created}, count: {}, waived: {}, \
             source: crate::declared_inventory::EntrySource::{source}, one_of: {one_of}, \
             history: {}, depth: {}, reliability: {}, durability: {}, deadline_us: {}, \
             liveliness: {}, liveliness_lease_us: {}, lifespan_us: {}, call_timeout_us: {} }}",
            r.node,
            r.type_name,
            dds_type_name(&r.type_name),
            r.topic,
            r.count,
            r.waived,
            opt(history),
            opt(r.depth().get().map(|v| v.to_string())),
            opt(reliability),
            opt(durability),
            opt(r.deadline_us().get().map(|v| v.to_string())),
            opt(liveliness),
            opt(r.liveliness_lease_us().get().map(|v| v.to_string())),
            opt(r.lifespan_us().get().map(|v| v.to_string())),
            opt(r.call_timeout_us().get().map(|v| v.to_string())),
        ));
    }
    let contents = format!(
        "// Generated by nros-node/build.rs from the sizing descriptor's `[[inventory]]`.\n\
         \n\
         /// `true` only when this image's sizing descriptor states an endpoint \
         inventory (its contract declares its endpoints, per node instance).\n\
         pub const DECLARED_INVENTORY_COMPLETE: bool = {complete};\n\
         \n\
         /// One row per endpoint each node instance declares, sorted by \
         `(node, kind, type, topic)`. Empty unless \
         [`DECLARED_INVENTORY_COMPLETE`].\n\
         pub static DECLARED_INVENTORY: &[crate::declared_inventory::InventoryEntry] = \
         &[{}];\n\
         \n\
         /// The number of rows in [`DECLARED_INVENTORY`], as a constant: it sizes \
         the per-row registration counters.\n\
         pub const DECLARED_INVENTORY_LEN: usize = {};\n",
        items.join(", "),
        items.len()
    );
    std::fs::write(
        Path::new(out_dir).join("nros_declared_inventory.rs"),
        contents,
    )
    .unwrap();
}

fn emit_executor_backing(out_dir: &str) {
    // Words to reserve. ABSENT means "the crate's own default sizing", which is
    // why this is `env_opt_usize` and not `env_usize` with a number: build.rs
    // cannot call `ExecutorSizing::DEFAULT.u64_len()` (it lives in the crate it
    // is building), and RETYPING that arithmetic here is the single-derivation
    // rule's exact failure mode — a second copy that agrees until a table moves.
    // So absence emits the const EXPRESSION and the crate computes it.
    //
    // **ZERO means "no static; leak from the heap as before"**, and it is the
    // documented opt-out for a memory-constrained image: on a hosted target the
    // allocator has no fixed reservation, so the static is free, but on an RTOS
    // the allocator arena IS a fixed static (`CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE`
    // on Zephyr, `configTOTAL_HEAP_SIZE` on FreeRTOS) and it is sized to hold
    // this backing already. Turning the static on there without lowering that
    // knob reserves the same bytes twice. The pairing is per-image and nobody
    // but the image's author can measure it — see phase-392 W6.
    //
    // Issue 1171 -- `zephyr/Kconfig` now declares
    // `CONFIG_NROS_EXECUTOR_BACKING_BYTES`, so a Zephyr image can STATE the
    // reservation and lower `CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE` by exactly
    // `8 * words`, which is a pairing that cannot drift when an executor knob
    // moves and is the same on every board. `-1` is the tree's DERIVE sentinel
    // and reaches this as `None` (it does not parse as a `usize`, which is how
    // every `-1 = derive` knob here falls through), so the shipped Kconfig
    // default is still "the crate's own sizing".
    //
    // Issue 1611 -- that Zephyr pairing is RETIRED: since issue 1324 a Zephyr
    // Rust image allocates from the nros heap, not picolibc's arena, so no
    // in-tree conf lowers the arena for this reservation any more.
    //
    // phase-448 W5 / issue 1145 -- the ports with NO Kconfig (NuttX, ThreadX,
    // ESP32) reach the same statement through the RFC-0049 ladder instead, as
    // `[knobs.executor] backing_bytes`. That rung matters because the
    // SUBTRAHEND has to come from the same place: on ThreadX the byte pool is
    // declared in C compiled by the board crate's own build script, and that
    // script resolves this same rung and subtracts `8 *` it. One statement, two
    // readers -- two statements of one number is the drift that issue 1171 is
    // about, and it is not fixable by a gate on a number nobody can recompute.
    //
    // The two higher rungs (env, `$DOTCONFIG`) and the board rung are read
    // apart, because they mean different things once the backing is sized per
    // unit. An env or Kconfig statement is an IMAGE's, made for the one unit it
    // builds, and the assertion in `executor::backing` holds it to that unit's
    // default. The board rung is a BOARD's, read by every unit compiled for the
    // board, and a unit's default depends on its features and its image's
    // declared entities (measured on threadx-linux with the stock interfaces
    // on: the C talker's `nros-c` unit needs 11,408 table words against a rung
    // of 11,084). No one board number covers every image a user can write, so
    // the rung is what the board's pool GIVES BACK, and the static is the
    // larger of the rung and the unit's default: a unit above the rung keeps
    // the excess in the pool as well (wasted, never short), where it used to
    // refuse to compile.
    //
    // phase-581 W5 (RFC-0140 D3 N4) -- the knob is BYTES (`executor.backing_bytes`,
    // it was `backing_u64s`, a count of 8-byte words); the static is a `u64`
    // array, so it is converted here, the one place that sizes it, and a size
    // that is not a whole number of words is refused rather than rounded.
    let to_words = |bytes: usize| {
        assert!(
            bytes.is_multiple_of(8),
            "NROS_EXECUTOR_BACKING_BYTES={bytes} is not a multiple of 8: the executor \
             backing is reserved in 8-byte words, so state a multiple of 8 (or -1 to derive)"
        );
        bytes / 8
    };
    let (front, board_rung) = env_opt_usize_laddered("NROS_EXECUTOR_BACKING_BYTES");
    let (front, board_rung) = (front.map(to_words), board_rung.map(to_words));
    let words = front.or(board_rung);
    let words_from_board = front.is_none() && words.is_some();
    println!("cargo:rustc-check-cfg=cfg(nros_executor_backing_static)");
    if words == Some(0) {
        // No item at all, and no cfg: `backing::take` is then a `None` stub and
        // the crate carries no reservation. The file still has to EXIST because
        // `include!` is unconditional at the module's top level.
        // The emitted comment's rule is phase-392 W6's.
        std::fs::write(
            Path::new(out_dir).join("nros_executor_backing.rs"),
            "// NROS_EXECUTOR_BACKING_BYTES=0 -- no static reservation; the alloc\n\
             // convenience constructors leak from the heap.\n",
        )
        .unwrap();
        return;
    }
    println!("cargo:rustc-cfg=nros_executor_backing_static");
    // phase-382 W3' -- a STATED reservation covers the executor's tables; a
    // carved parameter store is added ON TOP (`PARAMETER_STORE_U64S`, zero for
    // every image the build does not know to build one). The statement exists
    // so an allocator arena can give back exactly `8 * words` (ThreadX's byte
    // pool, `threadx_hooks.c`), and the store never came out of that subtraction:
    // it was a separate heap allocation, and carving it moves it out of the
    // allocator rather than into the paired number. So a board statement keeps
    // its meaning, and an image that declares parameters does not have to
    // restate a BOARD fact for an IMAGE one.
    let len = match words {
        Some(n) if words_from_board => format!(
            "if {n} + PARAMETER_STORE_U64S > EXECUTOR_BACKING_DEFAULT_U64S {{ \
             {n} + PARAMETER_STORE_U64S }} else {{ EXECUTOR_BACKING_DEFAULT_U64S }}"
        ),
        Some(n) => format!("{n} + PARAMETER_STORE_U64S"),
        None => "EXECUTOR_BACKING_DEFAULT_U64S".to_string(),
    };
    // phase-581 W9 -- `executor.backing_section`, a ladder row: the env
    // front-end, else the board's or platform's `[knobs.executor]`, else empty
    // (`.bss`).
    println!("cargo:rerun-if-env-changed=NROS_EXECUTOR_BACKING_SECTION");
    let section = env::var("NROS_EXECUTOR_BACKING_SECTION")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| executor_rungs().backing_section)
        .unwrap_or_default();
    let attr = if section.is_empty() {
        String::new()
    } else {
        // A section name reaches the assembler verbatim, so refuse anything that
        // could close the string literal or smuggle a directive: a mangled
        // section is a link error four layers from here, or worse, a silently
        // misplaced 74 KiB.
        assert!(
            section
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '$')),
            "NROS_EXECUTOR_BACKING_SECTION must be [A-Za-z0-9._$]+, got {section:?}"
        );
        format!("#[unsafe(link_section = \"{section}\")]\n")
    };
    // The `.bss` reservation: phase-392 W6, RFC-0002 SS 4.4b.
    let contents = format!(
        "/// GENERATED by `nros-node/build.rs` -- see `executor::backing` for what \
         this is\n\
         /// and why it is generated rather than written.\n\
         ///\n\
         /// The executor's per-entry storage, reserved ONCE in `.bss` so \
         `mem-report`\n\
         /// can price what a leaked `Box` made invisible.\n\
         pub(crate) const EXECUTOR_BACKING_U64S: usize = {len};\n\
         {attr}\
         static mut EXECUTOR_BACKING: [MaybeUninit<u64>; EXECUTOR_BACKING_U64S] =\n    \
         [MaybeUninit::uninit(); EXECUTOR_BACKING_U64S];\n"
    );
    std::fs::write(
        Path::new(out_dir).join("nros_executor_backing.rs"),
        contents,
    )
    .unwrap();
}

/// The platform and board rungs of the RFC-0049 ladder for `[knobs.executor]`.
///
/// phase-400 W6. This crate deliberately has NO `platform-*` cargo feature
/// (phase-248 C2: the core executor is platform-agnostic and reaches the
/// platform through the vtable), so the build script cannot know its platform
/// from a `cfg`. `BuildRungs` learns it the way every other build-script fact
/// travels here — the lane exports a value and a POINTER, and the script reads
/// the file — and it is SHARED: this function grew its own copy of that dance
/// first, and two build scripts resolving the same rungs differently is the
/// drift `check-knob-single-reader` exists to catch one level up.
///
/// Absent pointer (a bare `cargo build` with no lane) → every rung is `None`
/// and the front-end below decides, exactly as before.
fn executor_rungs() -> nros_platform_config::platform_config::ExecutorKnobs {
    nros_platform_config::platform_config::BuildRungs::from_build_env()
        .map(|r| r.executor_rungs())
        .unwrap_or_default()
}

/// The knob a front-end env name belongs to, derived from the one table that
/// maps the other way rather than retyped.
fn knob_for_env(name: &str) -> Option<&'static str> {
    nros_platform_config::platform_config::EXECUTOR_KNOBS
        .iter()
        .copied()
        .find(|k| nros_platform_config::platform_config::executor_env_key(k) == name)
}

/// phase-448 W5 — this WAS a third hand-written copy of the field list (the
/// other two were `resolve_executor`'s two `pick` closures). A knob added to
/// `ExecutorKnobs` and to `EXECUTOR_KNOBS` but missed in one copy resolves to
/// its builtin with no diagnostic, which is `check-knob-single-reader`'s
/// subject. It reads the struct's own accessor now.
fn rung_value(
    rungs: &nros_platform_config::platform_config::ExecutorKnobs,
    knob: &str,
) -> Option<usize> {
    rungs.get(knob)
}

/// A DECLARED entity count, or `None` when nobody declared one.
///
/// phase-403 step 3. Deliberately NOT `env_usize` with a default: absence and
/// zero are different answers here. `Some(0)` means "this image declares no
/// timers"; `None` means "no entity inventory reached this lane", and summing
/// a missing count as zero would produce an arena too small for entities that
/// exist. The caller therefore requires EVERY count before using the per-kind
/// sum, and otherwise keeps the pre-step-3 worst case.
///
/// Reads the same two places `env_usize` does and in the same order, so an
/// operator override still wins: the cargo env, then `$DOTCONFIG` (issue 0460
/// -- knobs reach the Zephyr Rust lane only through the dotconfig, because
/// `set(ENV{...})` at configure time does not survive into the cargo build).
fn env_opt_string(name: &str) -> Option<String> {
    println!("cargo:rerun-if-env-changed={name}");
    let v = std::env::var(name).ok()?;
    let v = v.trim().to_string();
    (!v.is_empty()).then_some(v)
}

/// The boot record's `KnobSource` for one knob, from the rung
/// `zephyr/cmake/nros_cargo_build.cmake` recorded as `NROS_KNOB_SOURCE_<knob>`.
///
/// The numbers are `boot_report::KnobSource`'s; a build script cannot name the
/// crate it builds, so they are restated here and
/// `the_knob_source_codes_match_the_record` in `boot_report.rs` holds the two
/// together. An unknown spelling panics: it is a resolver that learned a new
/// rung and a record that cannot say it, which must not decode as "default".
fn knob_source_code(knob: &str) -> u32 {
    match env_opt_string(&format!("NROS_KNOB_SOURCE_{knob}")).as_deref() {
        None => 0,
        Some("default") => 1,
        Some("derived") => 2,
        Some("kconfig") => 3,
        Some("environment") => 4,
        // Issue 1550 -- the two Kconfig rungs a domain can come from besides
        // a plain `.conf`, which the configure tells apart by where the
        // fragment lives (`cmake/NanoRosDomainAgreement.cmake`).
        Some("snippet") => 5,
        Some("command-line") => 6,
        Some(other) => panic!(
            // issue 1549.
            "NROS_KNOB_SOURCE_{knob}={other}: not a rung the boot record knows \
             (default, derived, kconfig, environment, snippet, command-line). Add it to \
             `boot_report::KnobSource` and here together."
        ),
    }
}

/// Issue 1549 -- the knob words of the boot record: value in bits 0..7, the
/// `KnobSource` in bits 8..15. Only the cmake resolver road forwards a rung;
/// a lane that forwards none records `NotRecorded`, never a guess. The value is
/// what zenoh-pico's generated config compiles on every road (GitHub #7641).
fn boot_record_knobs() -> String {
    // GitHub #7641 -- the value zenoh-pico's generated config compiles, read
    // by the same function its writer calls. This read the environment with a
    // default of 0 while the writer compiled 1, so an image that stated
    // nothing recorded the flag off.
    let lq_value = u32::from(nros_zephyr_build::rmw_local_queryable());
    let lq = lq_value | (knob_source_code("NROS_RMW_LOCAL_QUERYABLE") << 8);
    // Issue 1550 -- the DOMAIN's value is stamped at boot from what the
    // resolver used; only its rung is a build fact.
    let domain_source = knob_source_code("NROS_DOMAIN_ID");
    // Emitted rustdoc carries no ids (issue 2551): BOOT_RMW_LOCAL_QUERYABLE
    // is issue 1549's, BOOT_DOMAIN_SOURCE issue 1550's.
    format!(
        "\n/// `Z_FEATURE_LOCAL_QUERYABLE` for the boot record: bits \
         0..7 the value, bits 8..15 the `boot_report::KnobSource`.\n\
         pub const BOOT_RMW_LOCAL_QUERYABLE: u32 = {lq};\n\
         \n/// The `boot_report::KnobSource` of the baked domain \
         (which Kconfig fragment stated `CONFIG_NROS_DOMAIN_ID`), 0 when no \
         configure recorded one.\n\
         pub const BOOT_DOMAIN_SOURCE: u32 = {domain_source};\n"
    )
}

fn env_opt_usize(name: &str) -> Option<usize> {
    nros_zephyr_build::knob(name).stated()
}

/// [`env_opt_usize`] with the board/platform rungs spliced in BELOW Kconfig.
///
/// phase-448 W5. [`env_usize`] already walks env → Kconfig → board → platform,
/// but it takes a `usize` default, and this knob's "default" is a const the
/// TARGET compiler evaluates (`ExecutorSizing::DEFAULT.u64_len()`) — a number
/// this script cannot name without retyping the derivation. So absence has to
/// stay `None`, and the ladder has to be walked separately rather than by
/// passing a sentinel that would then have to be told apart from a stated `0`,
/// which is this knob's documented opt-out.
///
/// Returned as its two halves, `(env or Kconfig, board rung)`: the backing
/// treats a board's statement differently from an image's (see
/// `emit_executor_backing`), and the ladder is `front.or(rung)`.
fn env_opt_usize_laddered(name: &str) -> (Option<usize>, Option<usize>) {
    (
        nros_zephyr_build::knob(name).stated(),
        descriptor_rung(name),
    )
}

/// One executor knob: env → Kconfig → board → platform → built-in default.
///
/// The front-end keeps winning. Migrating a knob into the ladder must not take
/// an operator's override away, which is half of this wave's own gate.
/// issue 1485 -- the refusal for a STATED `NROS_PARAMS_SERVICE_INBOX_BYTES=0`.
///
/// RFC-0065 D2: refuse, and name the remedy. `nros-rmw-zenoh/build.rs` reads
/// the same knob and refuses the same value with the same words, so a board
/// that states 0 is told one thing whichever build script runs first.
const PARAM_INBOX_ZERO_REFUSAL: &str = "NROS_PARAMS_SERVICE_INBOX_BYTES=0: 0 is not a size; -1 derives.\n  \
     It is the bytes ONE request slot of the parameter/lifecycle inbox holds, \
     and a 0-byte slot drops every request. 0 was once this knob's derive sentinel, \
     which is why a 0 may still be written somewhere.\n  \
     Delete the line (on Zephyr, CONFIG_NROS_PARAMS_SERVICE_INBOX_BYTES, whose \
     default -1 derives the size from the contract's declared parameters), \
     or state the size you mean.";

fn env_usize(name: &str, default: usize) -> usize {
    nros_zephyr_build::knob(name)
        .rung(descriptor_rung(name))
        .resolve(default)
}

/// The `[knobs.executor]` rung for one env name, or `None`.
///
/// phase-468 W4 — split out because the rung is now an INPUT to the one ladder
/// rather than a step two functions each re-walked.
///
/// It is therefore evaluated EAGERLY, where the old ladders reached it only
/// after env and Kconfig had both missed, so the name lookup comes FIRST: a
/// knob with no executor tenant answers `None` without loading a platform
/// tree. For a knob that has one the tree is loaded whatever the higher rungs
/// say — which costs nothing per build, because the `OnceLock` is shared and
/// `NROS_EXECUTOR_BACKING_BYTES` forces the load in every nros-node build
/// anyway; and where it does change something, it is phase-468 W1's refusal
/// of an unanswered `NROS_PLATFORM_NAME` firing rather than being skipped.
fn descriptor_rung(name: &str) -> Option<usize> {
    let knob = knob_for_env(name)?;
    static RUNGS: std::sync::OnceLock<nros_platform_config::platform_config::ExecutorKnobs> =
        std::sync::OnceLock::new();
    rung_value(RUNGS.get_or_init(executor_rungs), knob)
}

/// issue 1595 -- the closure bound `RX_BUF` is sized from, off the descriptor.
///
/// `Some` only for a STATED `[types] max_wire_bound_bytes`. A refusal is
/// printed (RFC-0100 D6: the fallback is always loud) and answers `None`, so
/// the crate default decides (phase-486 W9 retired the cmake carrier that used
/// to sit between them).
fn described_closure_bound(
    desc: Option<&nros_sizing_descriptor::SizingDescriptor>,
) -> Option<usize> {
    let desc = desc?;
    // A refusal is reported by whoever WROTE the descriptor, not here: the
    // `nros` CLI prints `nros_sizing_descriptor::defaults::defaults_in_use`
    // beside the file, as one line for every consumer (issue 2270, RFC-0100
    // D6 amended). This build script used to print its own `cargo:warning`,
    // and a scaffolded talker built with six of them from three crates.
    desc.types.max_wire_bound_bytes().stated().copied()
}

/// Issue 1655 — an `[image]` count off the descriptor, for the rung
/// [`env_usize_described`] puts between the stated rungs and the builtin.
///
/// `Some` only for a STATED fact; a refusal is printed and answers `None`, so
/// the `NROS_DECLARED_*` carrier (the same `derive`, delivered by cmake) and
/// then the builtin decide.
fn described_image_count(
    desc: Option<&nros_sizing_descriptor::SizingDescriptor>,
    field: &str,
    fact: fn(&nros_sizing_descriptor::Image) -> nros_sizing_descriptor::Fact<usize>,
) -> Option<usize> {
    let f = fact(&desc?.image);
    if let Some(why) = f.refusal() {
        println!(
            "cargo::warning=nros-node: the sizing descriptor refuses `[image] {field}`: {why}; \
             the declared carrier (or the builtin) decides it instead"
        );
    }
    f.stated().copied()
}

/// Issue 1649 — a knob whose DECLARED carrier retired onto the descriptor:
/// env / dotconfig / board rungs, then the descriptor's stated fact, then
/// `default`. Probed through [`env_usize`] with a sentinel no rung produces,
/// so the ladder keeps ONE implementation.
fn env_usize_described(name: &str, described: Option<usize>, default: usize) -> usize {
    let probe = usize::MAX;
    match env_usize(name, probe) {
        v if v == probe => described.unwrap_or(default),
        v => v,
    }
}

/// phase-446 F3 -- `NROS_DECLARED_PARAM_SERVICE_SHAPE`, as the Rust literal
/// `DECLARED_PARAM_SERVICE_SHAPES` is written from.
///
/// Carried by the entity inventory (`ParamServiceShape::token` in
/// nros-cli-core): one node per `,`, each nine `:`-separated counts. Absent
/// or empty is `None` -- no declaration, so the configured size stands. A
/// MALFORMED value refuses the build: a mis-read shape would size the buffer
/// too small, and the first symptom would be a `ros2 param` call timing out.
///
/// phase-454 (issue 1408) -- the DESCRIPTOR states the same token, and is read
/// FIRST. `[params] service_shape` carries the string rather than nine numbers
/// per node precisely so that this parser stays the token's only reader: the
/// grammar belongs to `ParamServiceShape::token` and to this function, and a
/// third spelling in the schema crate would be issue 1025's defect. So the two
/// roads deliver BYTE-IDENTICAL text and everything below this point is
/// unchanged -- including the malformed-value refusal, which now also guards a
/// descriptor whose `service_shape` a hand edit broke.
///
/// A `Refused` or `Absent` fact falls through to the carrier, which is RFC-0100
/// D6: `Fact::stated` is the only accessor that yields a value. The carrier is
/// NOT retired here -- see `contract` in `nros-params/build.rs` for the roads
/// that still need it, and `check-knob-single-reader.py`'s KEPT ledger.
fn declared_param_service_shapes(
    desc: Option<&nros_sizing_descriptor::SizingDescriptor>,
) -> String {
    // Issue 1649 -- the descriptor's `[params] service_shape` is the ONE road.
    // The `NROS_DECLARED_PARAM_SERVICE_SHAPE` carrier the cmake configure and
    // the Zephyr resolver used to forward was retired: zero-diff with it
    // dropped on both, the descriptor named. With no descriptor the shape is
    // undeclared (`None`), exactly as an image that declares no `params:`.
    let raw = desc
        .and_then(|d| d.params.service_shape().into_stated())
        .unwrap_or_default();
    let raw = raw.trim();
    if raw.is_empty() {
        return "None".into();
    }
    let rows: Vec<String> = raw
        .split(',')
        .map(|node| {
            let fields: Option<Vec<usize>> =
                node.split(':').map(|v| v.trim().parse().ok()).collect();
            match fields {
                Some(f) if f.len() == 9 => format!(
                    "[{}]",
                    f.iter()
                        .map(usize::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                // The entity inventory is phase-446 F3.
                _ => panic!(
                    "\n\nnros-node: the sizing descriptor's `[params] service_shape` = \
                     `{raw}` is malformed at `{node}`: each node must be nine `:`-separated \
                     counts. It is written by the entity inventory; a stale or \
                     hand-edited value would size the parameter-service buffer wrongly, so the \
                     build stops here.\n"
                ),
            }
        })
        .collect();
    format!("Some(&[{}])", rows.join(", "))
}

/// phase-454 W10 -- `NROS_ENTITY_DECLARED_DEPTHS`, as the Rust literal
/// `DECLARED_QOS_ROWS` is written from.
///
/// The SAME carrier `subs_arena` above reads, and deliberately so: a second
/// name for the same fact is how a producer and a consumer of one table quietly
/// stop meeting. What differs is the GUARD. Arena sizing refuses a partial
/// picture -- it prices every subscription or none, so it needs
/// `NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION == 0`. The per-endpoint
/// CHECK has no such need: an endpoint the contract declares is checkable
/// whether or not its neighbour is, and requiring the whole image to declare
/// before any of it is checked would turn one silent endpoint into no checking
/// at all.
///
/// Both TYPE spellings are emitted per row -- the ROS `pkg/msg/Name` the
/// inventory carries and the DDS-mangled `pkg::msg::dds_::Name_` a generated
/// Rust message class reports as `TYPE_NAME`. Which one a call site's `M`
/// carries is a property of the CODEGEN that produced it, not something a
/// lookup should have to predict; the C/C++ header takes the same two-row
/// approach for the same reason.
///
/// Absent or empty is `None` -- no declaration, so nothing is checked, which is
/// every image that has not opted in. A MALFORMED row refuses the build rather
/// than being dropped: a row silently skipped is a check silently disabled, and
/// that is indistinguishable from an image whose depths all agree.
///
/// # TWO carriers, because there are two roads -- phase-454 W13
///
/// `NROS_ENTITY_DECLARED_DEPTHS` is the CMAKE road's carrier (native C/C++,
/// Zephyr west, NuttX): `entity_inventory::render_declared_depths` writes it
/// into the generated cmake fragment from the resolved SystemModel. Nothing on
/// the single-package CARGO LEAF road writes it -- `cmd::leaf_settings::write`
/// composes that road's `[env]` rows and has no per-endpoint row among them --
/// so for two waves `DECLARED_QOS_ROWS` was `None` on exactly the road
/// phase-454 W12 taught to read a contract, and the check it feeds could never
/// compare anything there.
///
/// The leaf road's carrier is the SIZING DESCRIPTOR, which is where that road
/// puts every other per-endpoint fact (RFC-0100 D4). Its
/// `[[endpoint]]` rows already carry `kind`, `type`, `topic` and `depth` --
/// `contract_join` having put the contract's depth there -- so the rows are
/// READ from it rather than re-carried through a second env knob, which is the
/// 0460/0491 shape this whole model exists to avoid.
///
/// **The descriptor is read WITHOUT `descriptor_subscriptions`' two guards, and
/// that is the same split W10 already made one layer up.** Arena sizing refuses
/// a partial picture (`basis == contract`, a KNOWN `undeclared_endpoints`, and a
/// depth on every subscription row -- issue 2041) because it prices every
/// subscription or none. A per-ENDPOINT check needs neither:
/// whether `/chatter`'s declared depth matches the depth registered on
/// `/chatter` is a question about `/chatter`, and requiring the whole image to
/// declare before any of it is checked would turn one silent endpoint into no
/// checking at all. An endpoint whose `depth` is REFUSED or absent contributes
/// no row -- absence is not zero.
///
/// The two carriers are disjoint in practice, so they are UNIONED rather than
/// ranked; a `(type, topic)` both state with DIFFERENT depths fails the build,
/// because silently preferring one of two answers is how a road ends up checked
/// against a number nobody on it wrote.
fn declared_qos_rows(
    desc: Option<&nros_sizing_descriptor::SizingDescriptor>,
    kind: nros_sizing_descriptor::EndpointKind,
) -> String {
    // The name is an ARGUMENT and not written at the `env::var` call, for the
    // reason `declared_param_service_shapes` records: a literal
    // `env::var("<forwarded knob>")` is issue 0460's shape.
    println!("cargo:rerun-if-env-changed=NROS_ENTITY_DECLARED_DEPTHS");
    // issue 1608 -- the env carrier is SUBSCRIPTION depths by definition (the
    // entity inventory writes subscriptions only), so a publisher table reads
    // the descriptor alone. No knob is added for publishers: a second carrier
    // for a fact the descriptor states is the 0460/0491 shape.
    let raw = if kind == nros_sizing_descriptor::EndpointKind::Subscription {
        declared_fact("NROS_ENTITY_DECLARED_DEPTHS").unwrap_or_default()
    } else {
        String::new()
    };
    // One row per `(type, topic)`, in the ROS type spelling, with the three
    // columns a contract can state for a subscription -- issue 1256 added the
    // two policies. The DDS-mangled twin is added at RENDER time, once, so a
    // row arriving from either carrier gets both and neither carrier has to
    // know about the mangling.
    let mut declared: Vec<DeclaredRow> = Vec::new();
    // cmake hands a list over as `;`-separated; be liberal about `,` too --
    // the Zephyr lane converts one to the other on its way through
    // `nros_cargo_build.cmake`.
    for entry in raw.split([';', ',']) {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        // `type|topic=depth`. The depth follows the LAST `=`, so a topic
        // containing one does not shift the field -- the same rule
        // ~~`_nros_qos_depth_env`~~ stated in `cmake/NanoRosEntityFacts.cmake` and
        // `subs_arena` follows above.
        // The entity inventory writes this from the contract sidecar per
        // phase-454 W10.
        let malformed = || -> ! {
            panic!(
                "\n\nnros-node: NROS_ENTITY_DECLARED_DEPTHS=`{raw}` is malformed at `{entry}`: \
                 each row must be `type|topic=depth` with a non-negative integer depth. It is \
                 written by the entity inventory from the contract sidecar; a \
                 row dropped here would disable the declared-depth check for that endpoint \
                 while every gate stayed green, so the build stops instead.\n"
            )
        };
        let Some((head, depth)) = entry.rsplit_once('=') else {
            malformed()
        };
        let Some((type_name, topic)) = head.split_once('|') else {
            malformed()
        };
        let Ok(depth) = depth.trim().parse::<u32>() else {
            malformed()
        };
        let type_name = type_name.trim();
        let topic = topic.trim();
        if type_name.is_empty() || topic.is_empty() {
            malformed()
        }
        declared.push(DeclaredRow {
            type_name: type_name.to_string(),
            topic: topic.to_string(),
            depth: Some(depth),
            reliability: None,
            durability: None,
            arrival_rate_mhz: None,
        });
    }
    // The descriptor's rows. Subscriptions only, because that is what
    // `declared_qos::check` is asked about and what `NROS_ENTITY_DECLARED_DEPTHS`
    // itself carries (a publisher's declared depth rides its own variable and
    // sizes a different thing).
    //
    // issue 1256 -- the descriptor is also the ONLY carrier of the two
    // policies, on every road that names one (the cargo leaf road, a
    // single-entry cmake configure since phase-454 W14, and a multi-entry one
    // since RFC-0100 D12 -- issue 1649). No env knob carries them and none is
    // added: a second carrier for a fact the descriptor already states is the
    // 0460/0491 shape this model exists to remove. A multi-entry configure's
    // RUNTIME descriptor REFUSES a policy its entries disagree on (D12 rule 2),
    // so such a row reaches this loop with no stated value and is skipped
    // rather than checked against one image's number -- the C/C++
    // compile-time table, which IS rendered per component, refuses the same
    // disagreement (issue 1564).
    if let Some(desc) = desc {
        for ep in desc.endpoints.iter().filter(|ep| ep.kind == kind) {
            // A refused or absent column contributes nothing. The endpoint
            // exists and nobody stated that policy, which is exactly the case
            // "absence is not zero" is about -- a default taken here would be
            // checked against as if a human had written it.
            let depth = ep.depth().get();
            let reliability = ep.reliability().stated().map(|r| match r {
                nros_sizing_descriptor::Reliability::Reliable => "Reliable",
                nros_sizing_descriptor::Reliability::BestEffort => "BestEffort",
            });
            let durability = ep.durability().stated().map(|d| match d {
                nros_sizing_descriptor::Durability::Volatile => "Volatile",
                nros_sizing_descriptor::Durability::TransientLocal => "TransientLocal",
            });
            // phase-519 W3b -- the declared arrival rate, which the
            // registration hands the backend (RFC-0074). The descriptor is its
            // only carrier, like the two policies.
            let arrival_rate_mhz = ep.arrival_rate_mhz().stated().copied();
            if depth.is_none()
                && reliability.is_none()
                && durability.is_none()
                && arrival_rate_mhz.is_none()
            {
                continue;
            }
            let Some(row) = declared
                .iter_mut()
                .find(|r| r.type_name == ep.type_name && r.topic == ep.topic)
            else {
                declared.push(DeclaredRow {
                    type_name: ep.type_name.clone(),
                    topic: ep.topic.clone(),
                    depth,
                    reliability,
                    durability,
                    arrival_rate_mhz,
                });
                continue;
            };
            if let (Some(other), Some(depth)) = (row.depth, depth)
                && other != depth
            {
                // One fact, two statements: RFC-0100 D8.
                panic!(
                    "\n\nnros-node: two carriers state a declared QoS depth for `{}` on \
                     `{}` and they disagree: NROS_ENTITY_DECLARED_DEPTHS says {other}, this \
                     image's sizing descriptor says {depth}. They are two statements about one \
                     fact, so the build stops rather than picking one -- the \
                     registration check would otherwise hold every subscription to a number \
                     nobody on this road wrote.\n",
                    row.type_name, row.topic
                );
            }
            row.depth = row.depth.or(depth);
            row.reliability = reliability;
            row.durability = durability;
            row.arrival_rate_mhz = arrival_rate_mhz;
        }
    }
    let mut rows: Vec<String> = Vec::new();
    for r in &declared {
        let opt_u32 = |v: Option<u32>| match v {
            Some(d) => format!("Some({d})"),
            None => "None".into(),
        };
        let opt_policy = |enum_name: &str, v: Option<&str>| match v {
            Some(variant) => format!("Some(::nros_rmw::{enum_name}::{variant})"),
            None => "None".into(),
        };
        let mut spellings = vec![r.type_name.clone()];
        let dds = dds_type_name(&r.type_name);
        if dds != r.type_name {
            spellings.push(dds);
        }
        for ty in spellings {
            rows.push(format!(
                "crate::declared_qos::DeclaredEndpoint {{ type_name: {ty:?}, topic: {:?}, \
                 depth: {}, reliability: {}, durability: {}, arrival_rate_mhz: {} }}",
                r.topic,
                opt_u32(r.depth),
                opt_policy("QoSReliabilityPolicy", r.reliability),
                opt_policy("QoSDurabilityPolicy", r.durability),
                opt_u32(r.arrival_rate_mhz),
            ));
        }
    }
    if rows.is_empty() {
        return "None".into();
    }
    format!("Some(&[{}])", rows.join(", "))
}

/// One declared subscription as [`declared_qos_rows`] assembles it from the two
/// carriers, before it is rendered as a `declared_qos::DeclaredEndpoint`.
/// The policies are carried as the `nros_rmw` VARIANT NAME they render to.
struct DeclaredRow {
    type_name: String,
    topic: String,
    depth: Option<u32>,
    reliability: Option<&'static str>,
    durability: Option<&'static str>,
    /// phase-519 W3b -- the declared arrival rate, millihertz.
    arrival_rate_mhz: Option<u32>,
}

/// `pkg/msg/Name` -> `pkg::msg::dds_::Name_`, the spelling a generated message
/// class carries as `TYPE_NAME`. Anything that is not a three-segment ROS name
/// is returned unchanged -- including a name already in the DDS spelling.
///
/// The same mapping `nros_cli_core::entity_inventory::dds_type_name` applies
/// when it renders the C/C++ header. Two implementations of one mapping is a
/// drift surface; this one exists because a build script cannot depend on the
/// CLI. ~~`declared_qos::rows_carry_both_spellings`~~ pinned the shape; nothing
/// pins it now.
fn dds_type_name(ros: &str) -> String {
    let parts: Vec<&str> = ros.split('/').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty()) {
        return ros.to_string();
    }
    format!("{}::{}::dds_::{}_", parts[0], parts[1], parts[2])
}

/// A declared FACT the cmake road forwards through the environment: present
/// and non-blank, or absent. The key is a parameter for the reason
/// [`declared_param_service_shapes`] gives.
fn declared_fact(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

/// Issue 1970 -- the image's arena arithmetic, handed a sched task's counts, its
/// subscriptions' descriptor rows and their topics.
/// The last argument is the bytes the sched task's async service clients hold
/// beyond their entries ([`async_request_bytes`], GitHub #7437).
type SchedTaskArena<'a> =
    dyn Fn([Option<usize>; 7], Option<&[SubEndpoint]>, &[String], usize) -> Option<usize> + 'a;

/// GitHub #7437 -- the request buffers of the service clients declared with a
/// reply callback: one receive buffer each (`DEFAULT_RX_BUF_SIZE`, rounded up
/// to 8 as `arena_alloc_with_trailing` carves it), beside the client's entry.
///
/// The count is the descriptor's `async_service_client_entities` where it is
/// stated. Where it is not (refused: a client no probe observed; absent: an
/// older descriptor, or the env road), EVERY service client is counted -- the
/// worst case, since a short arena is `BufferTooSmall` at the registration.
fn async_request_bytes(
    img: Option<&nros_sizing_descriptor::Image>,
    service_clients: Option<usize>,
    rx_buf_size: usize,
) -> usize {
    let n = img
        .and_then(|i| i.async_service_client_entities().stated().copied())
        .or(service_clients)
        .unwrap_or(0);
    n * rx_buf_size.next_multiple_of(8)
}

/// Issue 1970 -- one sched task's derived executor sizing, as `build.rs` states it.
struct SchedTaskSizingRow {
    name: String,
    cbs: usize,
    arena: usize,
    nodes: usize,
    params: Option<usize>,
}

/// Issue 1970 -- each `[[sched_task]]` row priced into an executor sizing, or none
/// at all.
///
/// All or nothing: a sched-task entry carves EVERY sched task's backing from these rows,
/// so a sched task that cannot be priced leaves the whole image on the inline
/// executor (each block the image's size, the shape before this issue) rather
/// than one sched task on each road. Each skip is a warning naming why.
///
/// `arena` is the image's own arithmetic over the sched task's counts and the rows of
/// the subscriptions its members register (the caller's closure). It is the
/// sched task's model, unfloored: a sched task's demand is derived (issue 1971).
fn sched_task_sizings(
    desc: Option<&nros_sizing_descriptor::SizingDescriptor>,
    arena: &SchedTaskArena<'_>,
    rx_buf_size: usize,
    rx_recv_size: usize,
    derived: &[(&str, Option<usize>)],
) -> Vec<SchedTaskSizingRow> {
    let Some(desc) = desc else {
        return Vec::new();
    };
    if desc.sched_tasks.is_empty() {
        return Vec::new();
    }
    // A STATED size is the author's: it outranks a derived one, for the image
    // and so for its sched tasks. A rung that delivers the image's OWN derived value
    // (the cmake entity inventory forwards `MAX_CBS` / `MAX_NODES` as env
    // carriers, equal to the descriptor's `[image]` fact) states nothing.
    for (knob, own) in derived {
        let probe = usize::MAX;
        let v = env_usize(knob, probe);
        if v != probe && v != 0 && Some(v) != *own {
            println!(
                "cargo::warning=nros-node: `{knob}` is stated ({v}), so the image's {} \
                 sched tasks keep the image's executor size each (a sched task is sized \
                 from its own members only when nothing states the size)",
                desc.sched_tasks.len()
            );
            return Vec::new();
        }
    }
    let mut out = Vec::with_capacity(desc.sched_tasks.len());
    for t in &desc.sched_tasks {
        let img = &t.image;
        let counts = [
            img.subscription_entities().stated().copied(),
            img.timer_entities().stated().copied(),
            img.service_server_entities().stated().copied(),
            img.action_client_entities().stated().copied(),
            img.action_server_entities().stated().copied(),
            img.service_client_entities().stated().copied(),
            img.guard_condition_entities().stated().copied(),
        ];
        // The sched task's rows: the image's `[[endpoint]]` table with every
        // subscription the sched task does not register taken out.
        let mut own = desc.clone();
        own.endpoints.retain(|ep| {
            ep.kind != nros_sizing_descriptor::EndpointKind::Subscription
                || t.subscription_topics.contains(&ep.topic)
        });
        let rows =
            descriptor_subscriptions(&own, rx_buf_size, rx_recv_size, in_place_dispatch_trusted());
        let (Some(arena), Some(cbs), Some(nodes)) = (
            arena(
                counts,
                rows.as_deref(),
                &t.subscription_topics,
                async_request_bytes(Some(img), counts[5], rx_buf_size),
            ),
            img.callback_slots().stated().copied(),
            img.node_count().stated().copied(),
        ) else {
            println!(
                // issue 1970.
                "cargo::warning=nros-node: sched task `{}` states too little to size its own \
                 executor (its entity counts, callback slots and node count must all \
                 compose), so every sched task keeps the image's executor size",
                t.name
            );
            return Vec::new();
        };
        out.push(SchedTaskSizingRow {
            name: t.name.clone(),
            cbs,
            arena,
            nodes,
            params: t.param_slots,
        });
    }
    out
}

/// The Rust literal `SCHED_TASK_SIZINGS` is written from.
fn sched_task_sizings_literal(rows: &[SchedTaskSizingRow]) -> String {
    if rows.is_empty() {
        return "&[]".to_string();
    }
    let items: Vec<String> = rows
        .iter()
        .map(|r| {
            format!(
                "SchedTaskSizing {{ name: {:?}, cbs: {}, arena: {}, nodes: {}, \
                 params: {:?} }}",
                r.name, r.cbs, r.arena, r.nodes, r.params
            )
        })
        .collect();
    format!("&[{}]", items.join(", "))
}
