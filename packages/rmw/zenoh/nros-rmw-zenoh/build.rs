use nros_sizing_descriptor::{EndpointKind, Fact, SizingDescriptor};

fn main() {
    // RFC-0071 D9 — announce this backend to dependents (see `links`).
    println!("cargo:nros_rmw_backend=zenoh");
    // RFC-0140 D5/D11 (phase-581 W13) — this package's run-time variables as
    // `nros_env` rows (`$OUT_DIR/nros_env_rows.rs`). Its knobs are resolved
    // by `zpico-sys` / `nros-zpico-build`, so only the env rows are emitted.
    nros_knob_build::emit_env(env!("CARGO_MANIFEST_DIR"));
    // phase-454 W6.a (RFC-0100 D5) — what this IMAGE declares, read by path.
    //
    // NOT watched as a variable: `load_for_build_script` puts the rebuild edge
    // on the file's CONTENT, which is the whole reason D4 chose a file. A
    // `rerun-if-env-changed` on a path name is issue 0491, and this crate is
    // one of the two that paid for it.
    let sizing = sizing_descriptor();

    // Issue 1704 — `zpico_multi_session` is set iff the C shim this crate links
    // was built with a session pool of 2 or more. The NUMBER comes from
    // `zpico-sys`'s own resolution (`DEP_ZPICO_MAX_SESSIONS`, its `links`
    // metadata), never from a second read of `ZPICO_MAX_SESSIONS` here with a
    // second copy of its default. A test that opens two sessions in one process
    // is `#[cfg_attr(not(zpico_multi_session), ignore)]`: in a single-session
    // build it is a native skip rather than a `skip!` panic every lane's nextest
    // summary printed as a FAILURE, and in `just test-zpico-multisession` it
    // must run — a pool that is 1 there selects no test, which nextest refuses.
    println!("cargo::rustc-check-cfg=cfg(zpico_multi_session)");
    let max_sessions: usize = std::env::var("DEP_ZPICO_MAX_SESSIONS")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        // issue 1704.
        .expect("zpico-sys publishes `max_sessions` on its `links` channel");
    if max_sessions >= 2 {
        println!("cargo:rustc-cfg=zpico_multi_session");
    }
    // RFC-0125 D2 (phase-563 W2) — `zpico_matched_only_wire` is set iff the
    // shim was built with matched-only wire publish, read from zpico-sys's own
    // resolution like the session pool above. Its acceptance tests are
    // `#[cfg_attr(not(zpico_matched_only_wire), ignore)]` and run in the
    // matched-only lane of `test-zpico-multisession`.
    println!("cargo::rustc-check-cfg=cfg(zpico_matched_only_wire)");
    if std::env::var("DEP_ZPICO_MATCHED_ONLY_WIRE").is_ok_and(|v| v.trim() == "1") {
        println!("cargo:rustc-cfg=zpico_matched_only_wire");
    }

    // issue 0682 — the peer-mode build input (`just test-zpico-peer`).
    println!("cargo:rerun-if-env-changed=NROS_ZENOH_MULTICAST_TRANSPORT");
    println!("cargo:rerun-if-env-changed=NROS_SUBSCRIBER_BUFFER_BYTES");
    println!("cargo:rerun-if-env-changed=NROS_ZENOH_SERVICE_BUFFER_BYTES");
    // phase-461 W1 - the per-family service inboxes (`Knob::stated` prints
    // this line too; stating it here keeps the watch list in one place with
    // its siblings).
    println!("cargo:rerun-if-env-changed=NROS_SERVICE_INBOX_BYTES");
    println!("cargo:rerun-if-env-changed=NROS_SERVICE_INBOX_DEPTH");
    println!("cargo:rerun-if-env-changed=NROS_ACTION_INBOX_BYTES");
    println!("cargo:rerun-if-env-changed=NROS_ACTION_INBOX_DEPTH");
    // phase-461 W3 -- the two families' slot sizes come from the sizing
    // descriptor (`declared_service_request_bytes`); issue 1649 retired the
    // `NROS_DECLARED_{SERVICE,ACTION}_INBOX_BYTES` carriers that used to be
    // watched here.
    // phase-461 W2b - the BUILTIN family (the ROS parameter services and the
    // REP-2002 lifecycle services). The pair is spelled as phase-461 W2
    // forwards it, so one Kconfig symbol feeds both readers rather than the
    // two families acquiring two names for one geometry.
    println!("cargo:rerun-if-env-changed=NROS_PARAMS_SERVICE_INBOX_BYTES");
    println!("cargo:rerun-if-env-changed=NROS_PARAMS_SERVICE_INBOX_DEPTH");
    // The builtin partition is drawn from the sizing descriptor (whose content
    // edge `load_for_build_script` places) or, on the Zephyr resolver road,
    // from the carrier below. Issue 1649 retired the
    // ~~`NROS_DECLARED_SERVICE_SERVERS`~~ carrier that used to be watched here.
    // issue 1485 -- the Zephyr resolver road's answer to the same question.
    println!("cargo:rerun-if-env-changed=NROS_ENTITY_APP_QUERYABLES");
    println!("cargo:rerun-if-env-changed=NROS_SERVICE_TIMEOUT_MS");
    println!("cargo:rerun-if-env-changed=NROS_ZENOH_CONNECT_TIMEOUT_MS");
    println!("cargo:rerun-if-env-changed=NROS_ZENOH_CONNECT_FOREVER");
    println!("cargo:rerun-if-env-changed=NROS_ZENOH_KEYEXPR_STRING_BYTES");
    println!("cargo:rerun-if-env-changed=NROS_ZENOH_SUBSCRIBER_RING_DEPTH");
    println!("cargo:rerun-if-env-changed=NROS_ZENOH_SUBSCRIBER_LARGE_BYTES");
    println!("cargo:rerun-if-env-changed=NROS_ZENOH_SUBSCRIBER_LARGE_THRESHOLD_BYTES");
    println!("cargo:rerun-if-env-changed=NROS_ZENOH_MAX_LARGE_SUBSCRIBERS");
    // issue 1122 — WATCH what we READ. Consuming a declared fact without
    // declaring it is what let the queryable tables go stale (the note on
    // `resolve_queryable_default` one crate over): an image that gains or
    // loses a subscription keeps its previously-sized pool until something
    // else forces a rebuild, and the sizing then reads as applied while being
    // stale.
    println!("cargo:rerun-if-env-changed=NROS_EXECUTOR_MAX_NODES");
    println!("cargo:rerun-if-env-changed=NROS_ZENOH_PUBLISHER_TX_BUFFER_BYTES");
    // phase-455 W5 / issue 1341 — the TRANSIENT_LOCAL retention pool.
    println!("cargo:rerun-if-env-changed=NROS_ZENOH_MAX_TL_PUBLISHERS");
    // (The retention pool's DECLARED demand used to arrive as the
    // ~~`NROS_DECLARED_TL_PUBLISHERS`~~ carrier on a road with no descriptor;
    // issue 1649 retired it -- every road names one.)
    println!("cargo:rerun-if-env-changed=NROS_ZENOH_TL_RETAIN_BYTES");
    // Issue 1709 -- the retention DEPTH, the third factor of that pool.
    println!("cargo:rerun-if-env-changed=NROS_ZENOH_TL_RETAIN_DEPTH");
    // issue 1498 -- the retention SLOT's declared size reached the CMake road
    // as a carrier (~~`_nros_payload_facts_env`~~) until issue 1649; every road
    // reads it off the descriptor now (`transient_local_retain_demand`).

    // Phase 214.C.3 — default coordinated with
    // `packages/core/nros-node/build.rs::NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES`
    // (also 1024). If you change one, change the other — they share the
    // wire-format expectation. Both can be overridden independently via
    // their respective env vars.
    // issue 1199 — the derived SMALL class, on the same DECLARED road as the
    // large count below. The derivation publishes it only when something
    // received actually fits under the ceiling, so an absent variable is "no
    // answer" and the crate default stands.
    //
    // issue 1595 (RFC-0100 D5) -- and the DESCRIPTOR outranks that carrier. The
    // three payload classes are computed HERE, over the descriptor's
    // subscription rows, with this crate's own ceiling (the routing threshold
    // below); the carrier is the fallback for a road that names no descriptor
    // (a multi-entry cmake configure, a Zephyr west entry -- issue 1407) or one
    // whose rows cannot be the whole subscribed set.
    let size_threshold: usize = env_usize(
        "NROS_ZENOH_SUBSCRIBER_LARGE_THRESHOLD_BYTES",
        nros_sizing_descriptor::receive_ceiling::LARGE_THRESHOLD_DEFAULT,
    );
    let described_classes = described_payload_classes(sizing.as_ref(), size_threshold);
    let sub_size: usize = env_usize_rung(
        "NROS_SUBSCRIBER_BUFFER_BYTES",
        // Published only when something received fits under the ceiling, the
        // derivation's own rule: 0 means "no small answer". The descriptor is
        // the only source since the declared carrier retired (issue 1649).
        described_classes.and_then(|c| (c.small_max > 0).then_some(c.small_max)),
        1024,
    );
    // phase-454 W6.a - the `SLOT_BYTES` factor of the service inbox
    // (RFC-0100 D2's `pool = Σ COUNT × SLOTS × SLOT_BYTES + fixed`, where COUNT
    // is `ZPICO_MAX_SESSIONS x ZPICO_MAX_QUERYABLES` and SLOTS is the ring
    // depth). The declared service surface supplies the DEFAULT; a stated
    // knob, and the Kconfig rung on Zephyr, still win.
    //
    // phase-461 W1 - `ZPICO_SERVICE_BUFFER_SIZE` / `CONFIG_NROS_ZENOH_SERVICE_BUFFER_BYTES`
    // is the one-release ALIAS of `NROS_SERVICE_INBOX_BYTES`: it resolves
    // exactly as before, and the new name outranks it when both are stated.
    //
    // phase-461 W3 - the floor is GONE. W6.a kept `.max(1024)` because the
    // builtin `[param_services]` (6) and `[lifecycle]` (5) queryables received
    // through this very pool and appear in no `[[endpoint]]` row, so sizing
    // down to the app's declarations would under-size a surface the
    // declaration structurally cannot mention. W2 moves those two families off
    // this pool and onto rings of their own, so the argument no longer holds
    // and D7's unfloored demand is restored: what is published here is the
    // DEMAND, and a consumer that needs a floor applies its own.
    let declared_request_bytes = declared_service_request_bytes(sizing.as_ref(), SERVICE_FAMILY)
        .unwrap_or(SERVICE_BUFFER_SIZE_DEFAULT);
    let svc_size: usize = env_usize("NROS_ZENOH_SERVICE_BUFFER_BYTES", declared_request_bytes);
    // phase-461 W1 - one inbox per FAMILY (issue 1352). The user-service and
    // action families each get a slot size and a ring depth; both default to
    // what the single table was (the derived-or-1024 slot at depth 4), so an
    // image that states nothing is byte-identical to the one table it had.
    // W3 prices the two families apart (`_Request` bounds per family); the
    // parameter and lifecycle families do not appear here at all -- they bring
    // their own ring (W2), sized by the crate that can price their requests.
    //
    // phase-461 W3 - the two families are priced APART, each from the request
    // types ITS OWN declared endpoints carry, on both roads that reach this
    // crate: the sizing descriptor (a cargo leaf) and the `NROS_DECLARED_*`
    // carrier the entity inventory writes (every cmake / Zephyr west image,
    // which is the road the island is on -- phase-454 W11 measured that the
    // descriptor is inert there). A stated knob still outranks both.
    //
    // Issue 1649 - the DESCRIPTOR ranks first now. W11's premise expired: every
    // road names a descriptor (the Zephyr west entry since issue 1407, the
    // multi-entry configure since RFC-0100 D12), and both answers are the same
    // join over the same rows and bound tables -- the carrier is the entity
    // inventory's, the descriptor's rows are that inventory's -- so where both
    // answer they agree (measured zero-diff), and where the descriptor refuses
    // a row the carrier is absent too. And then the carrier was retired (still
    // issue 1649): zero-diff with it dropped on the cmake road and the Zephyr
    // west road, the descriptor named -- so the descriptor is the one source.
    let service_inbox_bytes: usize = env_usize_rung(
        "NROS_SERVICE_INBOX_BYTES",
        declared_service_request_bytes(sizing.as_ref(), SERVICE_FAMILY),
        svc_size,
    );
    let service_inbox_depth: usize =
        env_usize_min("NROS_SERVICE_INBOX_DEPTH", SERVICE_INBOX_DEPTH_DEFAULT, 1);
    let action_inbox_bytes: usize = env_usize_rung(
        "NROS_ACTION_INBOX_BYTES",
        declared_service_request_bytes(sizing.as_ref(), ACTION_FAMILY),
        svc_size,
    );
    let action_inbox_depth: usize =
        env_usize_min("NROS_ACTION_INBOX_DEPTH", SERVICE_INBOX_DEPTH_DEFAULT, 1);
    let action_inbox_queryables: usize = declared_action_queryables(sizing.as_ref());
    // phase-461 W2b / issue 1352 - the BUILTIN family: the six ROS parameter
    // services of every node and the five REP-2002 lifecycle services. ONE
    // family and not two because their geometry is equal -- both carry
    // `rcl_interfaces` requests bounded by the contract's declared
    // parameters, and every lifecycle request is smaller than every parameter
    // one -- so splitting them would be two tables always holding the same
    // number.
    //
    // The SLOT is the ladder its siblings use: a stated
    // `NROS_PARAMS_SERVICE_INBOX_BYTES` wins, otherwise the contract's declared
    // parameters bound it (the descriptor's `[params]` service shape, through
    // `builtin_slot`; ~~`declared_param_request_max`~~ before), otherwise the
    // user-service slot stands, which is today's behaviour.
    //
    // The DEPTH is 1 and not the transport's 4: one parameter client sends one
    // request and waits for its reply (`ros2 param`, rclcpp's
    // `SyncParametersClient`), and a node's services are polled serially in
    // one spin, so a slot is drained within one spin period. A default on a
    // knob, not a ceiling -- an image serving a parameter dashboard states 2.
    //
    // issue 1485 -- "not stated" is a value no rung can produce, exactly as
    // `nros-node` probes the same knob, and a stated 0 is REFUSED with the same
    // words there. It used to be read with the derivation as the DEFAULT, so
    // the literal 0 the Kconfig row forwarded (its old derive sentinel) won
    // over the derivation and became the slot size.
    //
    // Issue 1352 -- the two fallbacks are NOT one. W2b fell back to `svc_size`
    // whenever the declaration could not price the family, and W3 had just
    // UNFLOORED `svc_size` to the user-service demand: an image declaring one
    // `AddTwoInts` server got a ~20 B parameter slot. And where the contract
    // DID declare the parameters but one is a string or an array, this crate
    // cannot price them (the store's caps are nros-params'), so it fell back
    // the same way while nros-node priced the very same requests correctly --
    // measured: 25 declared parameters, one of them a string, and a 25-name
    // `set_parameters` was dropped by a 1,024 B slot with no reply.
    // `builtin_slot` holds the rule: declared-and-unpriceable REFUSES, naming
    // the knob nros-node checks; undeclared keeps the pre-W3 floor.
    let stated_param_inbox = match env_usize("NROS_PARAMS_SERVICE_INBOX_BYTES", usize::MAX) {
        usize::MAX => None,
        0 => panic!("{PARAM_INBOX_ZERO_REFUSAL}"),
        n => Some(n),
    };
    let param_shape = sizing
        .as_ref()
        .and_then(|d| d.params.service_shape().into_stated());
    let builtin_slot_verdict = builtin_slot(
        stated_param_inbox,
        param_shape.as_deref(),
        svc_size,
        SERVICE_BUFFER_SIZE_DEFAULT,
    );
    let builtin_priced = builtin_slot_verdict.is_priced();
    let builtin_inbox_bytes: usize = match builtin_slot_verdict {
        BuiltinSlot::Stated(n) | BuiltinSlot::Derived(n) => n,
        BuiltinSlot::Unpriced(n) => {
            // Only an image with a descriptor has a builtin table to warn about;
            // with none, the family shares the user-service rings as before.
            // An image with a descriptor has a builtin table, and the
            // descriptor's writer reports that it is unpriced
            // (`nros_sizing_descriptor::defaults`, issue 2270) -- this build
            // script no longer repeats it.
            n
        }
        BuiltinSlot::Refused(why) => panic!("\n\n{why}\n"),
    };
    let builtin_inbox_depth: usize = env_usize_min("NROS_PARAMS_SERVICE_INBOX_DEPTH", 1, 1);
    // phase-400 W6 — the `[knobs.zenoh.limits]` rungs. `None` when no lane named
    // a platform, and the builtins below then stand.
    let rungs = nros_platform_config::platform_config::BuildRungs::from_build_env();
    let limits = rungs
        .as_ref()
        .map(|r| r.zenoh_limit_rungs())
        .unwrap_or_default();
    // issue 2007 — resolved in `nros-platform-config`, the one place the C
    // emitter in `nros-build-helpers` also asks, so the Rust const and the C
    // define cannot disagree. The 30 s default's rationale lives there too.
    // A core knob, `[knobs.service] timeout_ms` (phase-581 W5).
    let service_timeout_ms = nros_platform_config::platform_config::resolve_service_timeout_ms(
        &rungs
            .as_ref()
            .map(|r| r.service_rungs())
            .unwrap_or_default(),
    );
    // issue 2207 — the client connect budget, in zenoh-pico's units. This
    // package's two rows, resolved here (RFC-0140 D2, phase-581 W15): each
    // through the ladder, the rule in `build_connect_budget.rs`.
    let connect_timeout_ms = connect_budget::connect_timeout_ms(
        nros_zephyr_build::knob("NROS_ZENOH_CONNECT_FOREVER")
            .rung(limits.connect_forever.map(usize::from))
            .resolve(0),
        nros_zephyr_build::knob("NROS_ZENOH_CONNECT_TIMEOUT_MS")
            .rung(limits.connect_timeout_ms)
            .resolve(nros_platform_config::platform_config::BUILTIN_ZENOH_CONNECT_TIMEOUT_MS),
    );
    let keyexpr_string_size: usize = env_usize_rung(
        "NROS_ZENOH_KEYEXPR_STRING_BYTES",
        limits.keyexpr_string_bytes,
        256,
    );
    // Phase 124.D.3.c — SPSC ring depth per subscriber. Default 4
    // keeps the static-RAM bump small (4 × SUBSCRIBER_BUFFER_SIZE
    // per subscriber); raise for burst-heavy topics. Must be ≥ 1.
    //
    // phase-454 W6.a — the `SLOTS` factor of both payload pools, and the one
    // factor RFC-0100 D2 names as coming from the QoS history depth:
    //
    //   zenoh `SMALL_PAYLOADS` | subscription count | QoS depth | small bound
    //
    // It was AUTHORED until this wave. What the image declares now supplies the
    // DEFAULT, below both stated rungs: a consumer naming the env var wins, and
    // so does a board that states `[knobs.zenoh.limits] subscriber_ring_depth`,
    // because a board rung is a STATEMENT (RFC-0049) while a derived fact is
    // only ever a default (RFC-0100 D1).
    let ring_depth: usize = env_usize_min(
        "NROS_ZENOH_SUBSCRIBER_RING_DEPTH",
        limits
            .subscriber_ring_depth
            .or(declared_ring_depth(sizing.as_ref()))
            .unwrap_or(SUBSCRIBER_RING_DEPTH_DEFAULT),
        1,
    );
    // Phase 231 (RFC-0038) — size-class receive buffers. `SUBSCRIBER_BUFFER_SIZE`
    // above is the `small` class slot size; the `large` class is for big
    // messages (images, point clouds). A subscription routes to `large` when its
    // `rx_buffer_hint` exceeds the threshold. `large` is capped at a small count
    // so the big slots don't multiply across every subscriber.
    // issue 1199 — the derived LARGE class size. Published only when the large
    // COUNT is non-zero: a size for a class with no blocks would be inventing a
    // number, which is the rule `_nros_bounds_publish_payload_classes` states
    // and `DERIVED_PAYLOAD_ENV_KEYS` repeats for the leaf road.
    let large_size: usize = env_usize_rung(
        "NROS_ZENOH_SUBSCRIBER_LARGE_BYTES",
        described_classes.and_then(|c| (c.large_count > 0).then_some(c.large_max)),
        16384,
    );
    // Phase 403 W4 — the count of LARGE-class blocks, and 0 is legal.
    //
    // This carried issue 0827's floor of 1 until W4, on the stated ground that
    // "the lookup path indexes the pool unconditionally". That is true of the
    // other two floored knobs and it is NOT true here: `alloc_payload_block`
    // tests `idx >= MAX_LARGE_SUBSCRIBERS` BEFORE it indexes `LARGE_PAYLOADS`,
    // so a zero-length pool returns `None` and is never subscripted. The floor
    // was therefore charging every image `RING_DEPTH * LARGE_SIZE` bytes
    // (65,536 at the defaults) for a class it may never route a single
    // subscription into -- which is the shape of the waste 0827 exists to
    // remove, kept alive by 0827's own guard.
    //
    // Zero is a claim, not a shrug: it says this image's types all fit the
    // small class. `alloc_payload_block` refuses a hint that no class can hold,
    // so getting it wrong fails at `create_subscription` rather than dropping
    // every sample at the transport.
    //
    // issue 1122 — the DEFAULT comes from the declaration when cmake made one.
    // `nros_derive_message_bound_knobs()` derives this correctly on every lane
    // and, before 1122, only the Zephyr lane could deliver it; the number was
    // computed, written to disk and discarded everywhere else. It travelled as
    // ~~`NROS_DECLARED_LARGE_SUBSCRIBERS`~~, beside
    // ~~`NROS_DECLARED_SERVICE_SERVERS`~~, until issue 1649 moved both onto the
    // sizing descriptor, where `described_payload_classes` reads it.
    //
    // It is the DEFAULT and not the value, so rung 1 of the ladder survives: a
    // consumer who names `ZPICO_MAX_LARGE_SUBSCRIBERS` still wins. Setting the
    // knob itself in the child environment would have made the named override
    // unreachable, silently.
    let max_large: usize = env_usize_rung(
        "NROS_ZENOH_MAX_LARGE_SUBSCRIBERS",
        described_classes.map(|c| c.large_count),
        2,
    );
    // GitHub #7310 -- every subscription that STATES a bound, against the
    // classes this build resolved, by the rule `create_subscription` routes
    // with (`shim/payload_route.rs`, compiled here too). A row no class holds,
    // or more large-class rows than large blocks, would boot and then fail at
    // `create_subscription` as `rmw_ret error`, with nothing left to say which
    // class was missing. Rows that state no bound are skipped: their size is
    // not known here.
    if let Some(msg) = stated_bound_class_refusal(
        sizing.as_ref(),
        payload_route::ClassGeometry {
            small_ceiling: size_threshold.min(sub_size),
            small_size: sub_size,
            large_size,
            large_count: max_large,
        },
    ) {
        panic!("nros-rmw-zenoh: {msg}");
    }
    // Issue 1368 — the receive class against zenoh-pico's reassembly ceiling.
    // A sample larger than `max(frag, batch)` is dropped inside the transport
    // on a SUCCESS return, so the build refuses here instead. Only STATED
    // classes are checked (the same rungs as above, never the builtins), and
    // only where `zpico-sys` compiled zenoh-pico and published the ceiling it
    // baked: on Zephyr the cmake configure runs this comparison.
    if let (Ok(frag), Ok(batch)) = (
        std::env::var("DEP_ZPICO_FRAG_MAX_SIZE"),
        std::env::var("DEP_ZPICO_BATCH_UNICAST_SIZE"),
    ) {
        use nros_sizing_descriptor::receive_ceiling::{
            receive_ceiling, receive_ceiling_refusal, stated_receive, unpriced_receive_warning,
        };
        let parse = |v: String| -> usize {
            v.trim()
                .parse()
                // issue 1368.
                .expect("zpico-sys publishes the reassembly ceiling as a number")
        };
        let (frag, batch) = (parse(frag), parse(batch));
        // Issue 2853 -- the ONE receive-need computation, shared with the
        // zpico runner's hosted derivation. phase-581 W7: each knob is read
        // through `receive_knob`, so the large-class pool reads its demand.
        let stated = stated_receive(sizing.as_ref(), &|name, derived| {
            nros_zephyr_build::receive_knob(name).rung(derived).stated()
        });
        if let Some(msg) = receive_ceiling_refusal(stated.need, frag, batch) {
            panic!("nros-rmw-zenoh: {msg}");
        }
        if let Some(reason) = stated.unpriced.as_deref() {
            warn(&unpriced_receive_warning(
                reason,
                Some(receive_ceiling(frag, batch).0),
            ));
        }
    } else if let Some(reason) = nros_sizing_descriptor::receive_ceiling::stated_receive(
        sizing.as_ref(),
        &|name, derived| nros_zephyr_build::receive_knob(name).rung(derived).stated(),
    )
    .unpriced
    {
        // The Zephyr road: the configure compares the ceiling it baked; this
        // crate does not know it, so the warning names none.
        warn(&nros_sizing_descriptor::receive_ceiling::unpriced_receive_warning(&reason, None));
    }
    // Phase 268 — per-session per-node NN liveliness token cap. One zenoh
    // session hosts at most the executor's node cap of graph nodes, so this
    // tracks `nros-node`'s `NROS_EXECUTOR_MAX_NODES` (default 4); keep them in
    // sync — set the same env var for both. `.max(1)` so a session always has
    // room for its own primary node.
    // issue 1233 — the SECOND reader of this knob, and the delivery asymmetry
    // it carried. `nros-node` resolves it through a four-rung ladder that
    // consults `$DOTCONFIG`; this crate's `env_usize` has no Kconfig row for
    // the name, so on a Zephyr Rust image `CONFIG_NROS_EXECUTOR_MAX_NODES`
    // reached one crate and not the other — and the comment below already says
    // "keep them in sync", which nothing enforced.
    //
    // Taking the declared rung here closes half of that: both crates now see
    // the number cmake derived. The floor stays, because the lookup path here
    // indexes the pool unconditionally (issue 0827) while `nros-node`'s does
    // not — one derivation, two consumers, two legal minima.
    //
    // Issue 1655 -- and the descriptor's `[image] node_count` ranks above the
    // carrier: the same `derive`, on every road that names a descriptor, which
    // is the order `nros-node` reads it in too.
    let max_nodes: usize = env_usize_min(
        "NROS_EXECUTOR_MAX_NODES",
        sizing
            .as_ref()
            .and_then(|d| d.image.node_count().stated().copied())
            .unwrap_or(4),
        1,
    );
    // Issue 0813 — per-publisher TX arena capacity for the zero-copy loan path
    // (`SlotLending`). This was a bare `const` in `shim/publisher.rs`, so its
    // 1 KiB ceiling was neither raisable by a consumer nor visible to
    // `scripts/gen-pool-inventory.py`. It is the publisher-side twin of
    // `NROS_SUBSCRIBER_BUFFER_BYTES` and shares its default. The arena is
    // per-publisher, so the cost is `ZPICO_MAX_PUBLISHERS` × this — priced in
    // the inventory via the `nros-pool:` annotation beside `LendArena`.
    let publisher_tx_size: usize = env_usize("NROS_ZENOH_PUBLISHER_TX_BUFFER_BYTES", 1024);
    // phase-455 W5 / issue 1341 — the TRANSIENT_LOCAL retention pool, one slot
    // per TL publisher. See `transient_local_publisher_demand` for what the
    // descriptor can and cannot answer, and why an image that declares nothing
    // keeps a builtin rather than deriving zero.
    // issue 1498 -- the slot SIZE is derived on every road now, not only the
    // Zephyr resolver's: see `transient_local_retain_demand`.
    let tl_retain_bytes: usize = env_usize_rung(
        "NROS_ZENOH_TL_RETAIN_BYTES",
        transient_local_retain_demand(sizing.as_ref()),
        TL_RETAIN_BYTES_DEFAULT,
    );
    // Issue 1709 -- how many samples each retention slot keeps. It was a
    // constant ONE, so a publisher declaring TRANSIENT_LOCAL + KEEP_LAST(10)
    // was granted and advertised KEEP_LAST(1). Now the deepest declared
    // transient-local depth, by the same ladder as the subscriber ring one
    // knob over: a stated knob wins, a declaration supplies the default, and
    // the builtin is the one the backend always served. Floored at ONE here,
    // the consumer (D7): a transient-local publisher retaining nothing is a
    // ring `count % 0` cannot index and a late joiner it cannot serve.
    let tl_retain_depth: usize = env_usize_min(
        "NROS_ZENOH_TL_RETAIN_DEPTH",
        declared_tl_retain_depth(sizing.as_ref()).unwrap_or(TL_RETAIN_DEPTH_DEFAULT),
        1,
    );
    let tl_demand = transient_local_publisher_demand(sizing.as_ref());
    let max_tl_publishers: usize = resolve_max_tl_publishers(tl_demand);
    // phase-461 W2b - resolved HERE and not beside its two siblings above,
    // because a transient-local publisher IS a queryable and this partition
    // has to subtract it: the transient-local demand is the one input that
    // does not arrive as an env string, and asking for it twice would warn
    // twice on a refusal.
    // issue 1485 -- emitted as an `Option`, never as a sentinel. It used to be
    // `usize::MAX` for "nobody said", written as a token, and that is how the
    // absence of a DELIVERY read as the absence of a DECLARATION: the Zephyr
    // resolver road carried no application count at all, so an image whose
    // contract declares the parameter family built its builtin table empty
    // and every parameter service fell through to a user-service ring.
    let app_queryables = declared_app_queryables(sizing.as_ref(), tl_demand);
    // Issue 1352 -- a priced or stated builtin slot is only honoured if the
    // builtin TABLE exists, and it exists only when the application's own
    // queryable count is known (`BUILTIN_INBOX_PER_SESSION`, which abstains to
    // zero otherwise). Measured: a contract declaring 25 parameters, the
    // components declaring no entities, `NROS_PARAMS_SERVICE_INBOX_BYTES=4096`
    // stated -- `BUILTIN_INBOX_BYTES` was 4096 and the parameter services
    // still landed in 1,024 B user-service rings and dropped the request.
    // With no builtin table the user-service rings ARE the parameter family's
    // rings, so they must hold its priced request. The safe direction, and
    // said: declaring the components' entities builds the table and gives the
    // user rings their own size back.
    let shared_user_slot = user_slot_without_builtin_table(
        app_queryables.is_some(),
        builtin_priced,
        builtin_inbox_bytes,
        service_inbox_bytes,
    );
    let service_inbox_bytes = if shared_user_slot != service_inbox_bytes {
        warn(&format!(
            // issue 1352.
            "the parameter family's request slot is {builtin_inbox_bytes} B, but this image \
             does not say how many queryables its own components create, so there is no \
             builtin table and the parameter services share the user-service rings. Those \
             rings are raised from {service_inbox_bytes} B to {builtin_inbox_bytes} B so a \
             declared `set_parameters` still lands. Declaring each component's \
             entities in its contract builds the builtin table and gives the user rings \
             their own size back"
        ));
        shared_user_slot
    } else {
        service_inbox_bytes
    };
    let declared_app_queryables = match app_queryables {
        Some(n) => format!("Some({n})"),
        None => "None".to_string(),
    };

    let out_dir = std::env::var("OUT_DIR").unwrap();
    let path = std::path::Path::new(&out_dir).join("buffer_config.rs");
    // The emitted rustdoc is what a user reads for these consts, so it carries
    // no design ids (issue 2551). Where each came from: SERVICE_BUFFER_SIZE
    // and the user-service/action INBOX consts phase-461 W1 (the 1024 floor:
    // phase-454 W6.a); the BUILTIN_INBOX_* pair and DECLARED_APP_QUERYABLES
    // phase-461 W2b (never a sentinel: issue 1485); CONNECT_TIMEOUT_MS issue
    // 2207; SUBSCRIBER_RING_DEPTH Phase 124.D.3.c (its declared default:
    // phase-454 W6.a); the `large` size class Phase 231 (RFC-0038);
    // MAX_PER_NODE_LIVELINESS Phase 268; PUBLISHER_TX_BUFFER_SIZE issue 0813;
    // the TRANSIENT_LOCAL consts phase-455 W5 (TL_RETAIN_DEPTH: issue 1709).
    std::fs::write(
        &path,
        format!(
            "/// Subscriber buffer size (set via NROS_SUBSCRIBER_BUFFER_BYTES, default 1024).\n\
             pub const SUBSCRIBER_BUFFER_SIZE: usize = {sub_size};\n\
             /// The one-release alias of `SERVICE_INBOX_BYTES` (set via\n\
             /// NROS_ZENOH_SERVICE_BUFFER_BYTES; default is the largest declared service/action\n\
             /// bound, floored at 1024). `NROS_SERVICE_INBOX_BYTES` wins.\n\
             pub const SERVICE_BUFFER_SIZE: usize = {service_inbox_bytes};\n\
             /// The user-service family's slot size (set via\n\
             /// NROS_SERVICE_INBOX_BYTES; default is what NROS_ZENOH_SERVICE_BUFFER_BYTES resolved).\n\
             pub const SERVICE_INBOX_BYTES: usize = {service_inbox_bytes};\n\
             /// The user-service family's ring depth (set via\n\
             /// NROS_SERVICE_INBOX_DEPTH, default {SERVICE_INBOX_DEPTH_DEFAULT}).\n\
             pub const SERVICE_INBOX_DEPTH: usize = {service_inbox_depth};\n\
             /// The action family's slot size (set via NROS_ACTION_INBOX_BYTES;\n\
             /// default is the user-service family's).\n\
             pub const ACTION_INBOX_BYTES: usize = {action_inbox_bytes};\n\
             /// The action family's ring depth (set via NROS_ACTION_INBOX_DEPTH,\n\
             /// default {SERVICE_INBOX_DEPTH_DEFAULT}: the twin of ZPICO_MAX_PENDING_REPLIES).\n\
             pub const ACTION_INBOX_DEPTH: usize = {action_inbox_depth};\n\
             /// Queryables the action family declares per session: three per\n\
             /// declared action server, 0 when this image declares none (its action\n\
             /// queryables then draw user-service rings, which is the single-table behaviour).\n\
             pub const ACTION_INBOX_QUERYABLES: usize = {action_inbox_queryables};\n\
             /// The builtin family's slot size: the ROS parameter services\n\
             /// and the REP-2002 lifecycle services (set via NROS_PARAMS_SERVICE_INBOX_BYTES;\n\
             /// default is the largest request the contract's declared parameters can\n\
             /// produce, else the user-service slot).\n\
             pub const BUILTIN_INBOX_BYTES: usize = {builtin_inbox_bytes};\n\
             /// The builtin family's ring depth (set via\n\
             /// NROS_PARAMS_SERVICE_INBOX_DEPTH, default 1: these clients are sequential).\n\
             pub const BUILTIN_INBOX_DEPTH: usize = {builtin_inbox_depth};\n\
             /// Queryables this image's own DECLARATION attributes to the\n\
             /// application, per session. `None` when nothing declared them, which\n\
             /// leaves the builtin table empty and every queryable on the user-service\n\
             /// geometry it has today (never a sentinel).\n\
             pub const DECLARED_APP_QUERYABLES: Option<usize> = {declared_app_queryables};\n\
             /// Default service client RPC timeout in milliseconds\n\
             /// (set via NROS_SERVICE_TIMEOUT_MS, default 30000).\n\
             pub const SERVICE_DEFAULT_TIMEOUT_MS: u32 = {service_timeout_ms};\n\
             /// Client session connect budget in zenoh-pico's units: -1 = until a\n\
             /// router answers, 0 = one attempt, N = N ms (set via\n\
             /// NROS_ZENOH_CONNECT_TIMEOUT_MS / NROS_ZENOH_CONNECT_FOREVER, default 0).\n\
             pub const CONNECT_TIMEOUT_MS: i32 = {connect_timeout_ms};\n\
             /// Maximum key expression string size for topic/service names\n\
             /// (set via NROS_ZENOH_KEYEXPR_STRING_BYTES, default 256).\n\
             pub const KEYEXPR_STRING_SIZE: usize = {keyexpr_string_size};\n\
             /// Key expression buffer size (KEYEXPR_STRING_SIZE + 1 for null terminator).\n\
             pub const KEYEXPR_BUFFER_SIZE: usize = {keyexpr_buf_size};\n\
             /// Per-subscriber SPSC ring depth (set via\n\
             /// NROS_ZENOH_SUBSCRIBER_RING_DEPTH or the board's `subscriber_ring_depth` rung;\n\
             /// default is the largest declared subscription depth, else 4).\n\
             pub const SUBSCRIBER_RING_DEPTH: usize = {ring_depth};\n\
             /// The `large` size-class slot size\n\
             /// (set via NROS_ZENOH_SUBSCRIBER_LARGE_BYTES, default 16384).\n\
             pub const SUBSCRIBER_LARGE_SIZE: usize = {large_size};\n\
             /// An rx_buffer_hint above this routes to the `large` class\n\
             /// (set via NROS_ZENOH_SUBSCRIBER_LARGE_THRESHOLD_BYTES, default 2048).\n\
             pub const SUBSCRIBER_SIZE_THRESHOLD: usize = {size_threshold};\n\
             /// Maximum concurrent `large`-class subscribers\n\
             /// (set via NROS_ZENOH_MAX_LARGE_SUBSCRIBERS, default 2).\n\
             pub const MAX_LARGE_SUBSCRIBERS: usize = {max_large};\n\
             /// Per-session per-node NN liveliness token cap, tracking\n\
             /// `nros-node`'s NROS_EXECUTOR_MAX_NODES (default 4): one session hosts\n\
             /// at most that many graph nodes.\n\
             pub const MAX_PER_NODE_LIVELINESS: usize = {max_nodes};\n\
             /// Per-publisher TX arena capacity for the zero-copy\n\
             /// loan path (set via NROS_ZENOH_PUBLISHER_TX_BUFFER_BYTES, default 1024).\n\
             pub const PUBLISHER_TX_BUFFER_SIZE: usize = {publisher_tx_size};\n\
             /// How many TRANSIENT_LOCAL publishers this image can\n\
             /// serve at once (set via NROS_ZENOH_MAX_TL_PUBLISHERS; default is the\n\
             /// declared demand, else {TL_PUBLISHERS_DEFAULT}). Each costs one\n\
             /// retention slot here AND one slot in the C shim's queryable table.\n\
             pub const MAX_TL_PUBLISHERS: usize = {max_tl_publishers};\n\
             /// Bytes one retained TRANSIENT_LOCAL sample may hold\n\
             /// (set via NROS_ZENOH_TL_RETAIN_BYTES, default {TL_RETAIN_BYTES_DEFAULT}).\n\
             pub const TL_RETAIN_BYTES: usize = {tl_retain_bytes};\n\
             /// How many samples a TRANSIENT_LOCAL\n\
             /// publisher retains (set via NROS_ZENOH_TL_RETAIN_DEPTH; default is the\n\
             /// deepest KEEP_LAST a transient-local publisher declares, else\n\
             /// {TL_RETAIN_DEPTH_DEFAULT}). `shim/qos.rs` grants min(asked, this) and\n\
             /// advertises the grant, so a deeper request is reported, not pocketed.\n\
             pub const TL_RETAIN_DEPTH: u32 = {tl_retain_depth};\n",
            keyexpr_buf_size = keyexpr_string_size + 1,
        ),
    )
    .unwrap();
}

/// Issue 1709 -- the transient-local retention depth when nothing states or
/// derives one: ONE, `rcl_action_qos_profile_status_default`'s KEEP_LAST(1),
/// which is the depth this backend served before the depth was a knob.
const TL_RETAIN_DEPTH_DEFAULT: usize = 1;

/// Issue 1709 -- the deepest KEEP_LAST any transient-local publisher declares,
/// from the descriptor's ONE spelling of that rule
/// (`nros_sizing_descriptor::transient_local_retain_depth`).
///
/// `None` keeps the builtin: no descriptor, no transient-local publisher, or a
/// refusal, which is printed -- a refused depth never shrinks a ring, it only
/// leaves it at the one sample it always held.
fn declared_tl_retain_depth(desc: Option<&SizingDescriptor>) -> Option<usize> {
    match nros_sizing_descriptor::transient_local_retain_depth(desc?) {
        Fact::Stated(0) | Fact::Absent => None,
        Fact::Stated(n) => Some(n),
        // Reported by the descriptor's writer (`nros_sizing_descriptor::
        // defaults`, issue 2270): one publisher with no stated durability
        // used to print this and two siblings from this crate alone.
        Fact::Refused(_) => None,
    }
}

/// The per-subscriber SPSC ring depth when nothing states or derives one.
///
/// Phase 124.D.3.c's number, unchanged. It is a POLICY default — a burst
/// absorber, not a QoS depth — which is why a refused derivation falls back
/// HERE rather than to `rmw_qos_profile_default`'s KEEP_LAST(10): the
/// consequence of a short ring is the reported, graph-advertised downgrade in
/// `shim/qos.rs` (`nros-qos-honours: DEPTH`), not a `BufferTooSmall`. Falling
/// back to 10 would multiply every partially-declared image's payload pools by
/// 2.5 for a policy nobody wrote.
const SUBSCRIBER_RING_DEPTH_DEFAULT: usize = 4;

/// The service-request slot size when nothing states or derives one.
///
/// NOT a floor any more. phase-454 W6.a made it one because the builtin
/// parameter and lifecycle queryables shared this pool; phase-461 W2 gives
/// those two families rings of their own, so the derivation below publishes
/// the app's DEMAND unfloored (RFC-0100 D7) and this constant is what an image
/// that derives NOTHING keeps.
const SERVICE_BUFFER_SIZE_DEFAULT: usize = 1024;

/// The per-queryable request ring depth when nothing states one -- for both
/// shim families. Phase 237 follow-up's 4, chosen for the action path ("a
/// burst of queries delivered in one read-task batch") and equal to the C
/// shim's `ZPICO_MAX_PENDING_REPLIES` on purpose; phase-461 W1 makes it a knob
/// per family so the parameter family can stop paying it (issue 1352).
const SERVICE_INBOX_DEPTH_DEFAULT: usize = 4;

/// phase-461 W1 -- how many queryables this image's declared action servers
/// will register per session: three each (`send_goal`, `cancel_goal`,
/// `get_result`; the `/status` cache queryable is a transient-local publisher's
/// and takes no inbox). ZERO with no descriptor or no `action_server` row,
/// and zero is the single-table answer: the action table is then empty and an
/// action queryable draws a user-service ring in `shim/service.rs`.
///
/// Counted from the same descriptor `declared_service_request_bytes` reads,
/// so the count is exact on a leaf that states its endpoints and absent on
/// one that does not -- never a guess.
fn declared_action_queryables(desc: Option<&SizingDescriptor>) -> usize {
    desc.map_or(0, |d| {
        d.endpoints
            .iter()
            .filter(|e| matches!(e.kind, EndpointKind::ActionServer))
            .count()
            * 3
    })
}

/// phase-461 W2b - queryables this image's own DECLARATION attributes to the
/// APPLICATION, per session, or `None` for "nobody said".
///
/// The builtin families have no count here, and deliberately so. A service
/// server IS a queryable, so `ZPICO_MAX_QUERYABLES` is already
/// `app + infra + transient-local` on a declared image
/// (`nros-zpico-build::queryable_default_from`), and the arithmetic this crate
/// can do is the SUBTRACTION: the slots the declaration did not attribute to
/// the application are the runtime's. Restating the infrastructure counts here
/// is what issue 0827 forbids and `check-infra-queryable-counts` refuses --
/// this crate does not depend on `nros-node` and can see neither the constants
/// nor whether their features are compiled in, so a number stated here is a
/// number that drifts.
///
/// `None` rather than 0 for the undeclared case, because the two
/// directions are opposite. For the TABLE's size an absent declaration means
/// "assume the infrastructure is present" -- over-reserving costs RAM and
/// under-reserving fails at boot. For the ring GEOMETRY it must mean the other
/// thing: an absent declaration must not shrink anybody's ring, so it leaves
/// the builtin table EMPTY and every queryable on the geometry it has today,
/// byte for byte.
///
/// **The same two inputs the TABLE was sized from, and no others.** Both terms
/// are read exactly as `nros-zpico-build` reads them -- the descriptor's
/// `service_server_queryables` for the application (the
/// ~~`NROS_DECLARED_SERVICE_SERVERS`~~ carrier until issue 1649; an action server's
/// three channels are three service servers on that road, which is why
/// neither side adds an action term of its own), and the transient-local
/// publishers descriptor-first with their carrier behind it. A subtraction is
/// only sound against the number it subtracts from: counting the DESCRIPTOR's
/// `service_server` rows here while the table had been sized from the env
/// carrier would let the two disagree, and the leftover would not be the
/// runtime's share.
///
/// **The Zephyr resolver road (issue 1485).** A Zephyr west entry receives
/// neither carrier above: its queryable table is `NROS_ENTITY_MAX_QUERYABLES`, which
/// `nros_resolve_knobs()` resolves from the entity inventory's
/// `NROS_DERIVED_MAX_QUERYABLES`, and that road never ran the CMake road's
/// `nros_entity_facts_env`. So the inventory publishes the application's share
/// of that SAME derivation, `NROS_ENTITY_APP_QUERYABLES` (servers, three per
/// action server, and the transient-local cache queryables -- everything in
/// the table that is not the runtime's), and the resolver forwards it beside
/// the per-kind counts. Same rule as above: the subtraction is taken against
/// the number the table was sized from. Read SECOND, because an image that
/// has the CMake road's carriers sized its table from them.
///
/// Issue 1655 -- the application's count is read DESCRIPTOR FIRST (`[image]
/// service_server_queryables`, the derivation the carrier delivers), in the
/// same order `nros-zpico-build` reads it, for the subtraction rule above.
fn declared_app_queryables(desc: Option<&SizingDescriptor>, tl: Option<usize>) -> Option<usize> {
    // Issue 1649 -- the descriptor is the cmake / cargo roads' one source; the
    // `NROS_DECLARED_{SERVICE_SERVERS,TL_PUBLISHERS}` carriers it used to fall
    // back on were retired (zero-diff with them dropped on every road).
    let described = desc.and_then(|d| d.image.service_server_queryables().stated().copied());
    match described {
        Some(app) => Some(app + tl.unwrap_or(0)),
        None => declared_usize("NROS_ENTITY_APP_QUERYABLES"),
    }
}

/// phase-461 W2b - the largest REQUEST the contract's declared parameters can
/// produce, in bytes, rounded up to a multiple of 4 so the ring's slots stay
/// word-aligned on every target the tree builds for.
///
/// `None` when this crate cannot answer, which is both an absent declaration
/// and a declaration it is not entitled to price -- see below. Issue 1352 made
/// those two different VERDICTS (`param_slot::builtin_slot`): an absent
/// declaration keeps the floor the single table always had, and a declaration
/// this crate cannot price REFUSES the build, because the fallback it used to
/// take (the unfloored user-service slot) dropped a well-formed, declared
/// request while nros-node had priced it.
///
/// # The authority is `nros-node`, and this is the half that needs no board
///
/// `nros_node::parameter_services::node_bound` is where the parameter family's
/// worst messages are priced, beside the serializers it bounds and held by the
/// test that serializes them (`the_worst_messages_fit_the_derived_bound`).
/// phase-461 W2 adds `ParamServiceBound::request_max()` over it: the largest of
/// the THREE request fields, because the other five are replies that travel the
/// other way through the executor-side buffer pair and never touch an inbox.
///
/// Three of that function's terms need the parameter STORE's capacities --
/// how long a string, an array or a byte array may be -- and those are board
/// facts `nros-params`' build script resolves. This crate has no business
/// reading them: a second resolution of one number is issue 1025 exactly.
///
/// So this ABSTAINS on any declaration whose worst request depends on them,
/// which is precisely a shape declaring a string, byte-array, bool-array,
/// word-array or string-array parameter (fields 4..9 of the nine-count token).
/// With those five zero the three request bounds are the shape alone, and the
/// arithmetic below is `node_bound`'s, term for term:
///
/// ```text
/// head          = CDR_HEADER + CDR_SEQ                      (4 + 7)
/// names         = name_bytes + params * CDR_STR             (CDR_STR = 3 + 4 + 1)
/// prefixes      = prefix_bytes + prefixes * CDR_STR
/// values        = params * CDR_VALUE_BASE                   (53, no data to add)
/// names_request = head + names
/// list_request  = head + prefixes + CDR_WORD                (CDR_WORD = 7 + 8)
/// set_request   = head + names + values
/// ```
///
/// Each request addresses ONE node's services, so the worst node decides it and
/// the maximum is taken over the rows rather than summed. On the Autoware
/// Safety Island's worst node (`8:170:1:17:0:0:0:0:0`) that is a 669 B
/// `set_parameters`, 672 B rounded -- the same number W2 derives in `nros-node`
/// from the same token, which is the check that keeps the two halves honest.
///
/// A MALFORMED token is not this crate's to refuse: `nros-node`'s build script
/// owns the grammar and panics naming it. Here it reads as "cannot answer".
///
/// The rule lives in `build_param_slot.rs` so a test can include it: a build
/// script carries no `#[cfg(test)]` that anything runs (issue 1352).
// GitHub #7310 -- the runtime's own routing rule, compiled into the build
// script so the two cannot disagree.
#[path = "src/shim/payload_route.rs"]
#[allow(dead_code)]
mod payload_route;

/// GitHub #7310 -- the build-time refusal: `Some(message)` when a subscription
/// that states its bound would get no receive block at `create_subscription`.
fn stated_bound_class_refusal(
    desc: Option<&SizingDescriptor>,
    g: payload_route::ClassGeometry,
) -> Option<String> {
    let rows: Vec<_> = desc?
        .endpoints
        .iter()
        .filter(|e| e.kind == EndpointKind::Subscription)
        .filter_map(|e| e.wire_bound_bytes().stated().map(|&b| (e, b)))
        .collect();
    let bounds: Vec<usize> = rows.iter().map(|&(_, b)| b).collect();
    let knobs = "`[image.<id>.knobs.zenoh] subscriber_large_bytes` (the large block's size, \
                 NROS_ZENOH_SUBSCRIBER_LARGE_BYTES) and `[image.<id>.knobs.entity] \
                 max_large_subscribers` (how many large blocks, NROS_ZENOH_MAX_LARGE_SUBSCRIBERS)";
    match payload_route::check_stated_bounds(&bounds, g) {
        Ok(()) => None,
        Err(payload_route::ClassShortfall::NoClassHolds { index, bound }) => {
            let (e, _) = rows[index];
            Some(format!(
                "subscription {} ({}) receives samples of up to {bound} bytes, and no receive \
                 class in this image holds that: the small block is {} bytes and the large \
                 class has {} block(s) of {} bytes. It would fail to be created at boot. \
                 Raise {knobs}.",
                e.topic, e.type_name, g.small_size, g.large_count, g.large_size
            ))
        }
        Err(payload_route::ClassShortfall::TooFewLargeBlocks {
            index,
            needed,
            large_count,
        }) => {
            let (e, _) = rows[index];
            Some(format!(
                "{needed} subscription(s) need the large receive class and this image has \
                 {large_count} large block(s), so subscription {} ({}) would fail to be \
                 created at boot. Raise `[image.<id>.knobs.entity] max_large_subscribers` \
                 (NROS_ZENOH_MAX_LARGE_SUBSCRIBERS) to at least {needed}.",
                e.topic, e.type_name
            ))
        }
    }
}

#[path = "build_param_slot.rs"]
mod param_slot;

/// Issue 2207's connect budget, this package's rule (RFC-0140 D2): in its own
/// file so `tests/connect_budget_resolve.rs` can include it.
#[path = "build_connect_budget.rs"]
mod connect_budget;
use param_slot::{BuiltinSlot, builtin_slot, user_slot_without_builtin_table};

/// The descriptor this build was pointed at, or `None`.
///
/// Mirrors `nros-node/build.rs::sizing_descriptor`, deliberately: three
/// outcomes, and the middle one is D6 working.
///
/// * **no descriptor** — nobody ran `nros sync` for this image, or nothing
///   pointed this build at one. Every knob below keeps its builtin and the
///   build is byte-identical to every build before this wave;
/// * **a descriptor that refuses a field** — the builtin, plus a
///   `cargo::warning` naming the refusal. *"Worst case when refused, always the
///   safe direction and always loud"*;
/// * **a descriptor that does not parse** — a hard build error naming the file.
///   A descriptor EXISTS, so defaulting would size from numbers a user believes
///   they supplied.
fn sizing_descriptor() -> Option<SizingDescriptor> {
    match nros_sizing_descriptor::from_build_env() {
        Ok(d) => d,
        // A path was named and nothing is there, or the file is corrupt. Both
        // are loud: somebody pointed this build at a descriptor.
        Err(e) => panic!("{e}"),
    }
}

/// D6's second half: *"Worst case when refused, always the safe direction and
/// always LOUD — the build prints what declaring would save."*
///
/// No crate prefix: cargo already stamps `nros-rmw-zenoh@<ver>:` on a build
/// script's warning, and adding one prints the name twice.
/// The three payload classes from the sizing descriptor, or `None` for "this
/// rung has no answer" -- issue 1595, RFC-0100 D5.
///
/// The classification is `nros_sizing_descriptor::PayloadClasses::add`, the
/// one Rust spelling of the rule (the cargo-leaf road's join calls it too), so
/// the descriptor reader and the carrier it outranks cannot disagree about
/// which side of the ceiling a type lands on. A refusal is PRINTED and falls to
/// the carrier rung -- never to a number nobody derived (D6).
fn described_payload_classes(
    desc: Option<&SizingDescriptor>,
    ceiling: usize,
) -> Option<nros_sizing_descriptor::PayloadClasses> {
    match nros_sizing_descriptor::subscriber_payload_classes(desc?, ceiling) {
        Fact::Stated(c) => Some(c),
        Fact::Absent => None,
        // Issue 2853 -- reported once, by the receive-ceiling check
        // (`unpriced_receive_warning`), and only when no class was stated.
        Fact::Refused(_) => None,
    }
}

fn warn(msg: &str) {
    println!("cargo::warning={msg}");
}

/// The ring depth this image's subscriptions declare — RFC-0100 D2's `SLOTS`.
///
/// One knob serves every subscriber (the ring is a build-time constant baked
/// into `SmallPayloadBlock` / `LargePayloadBlock`), so the derived demand is the
/// MAXIMUM over the subscriptions: a ring shorter than a declared depth is the
/// clamp `shim/qos.rs` reports and advertises, and clamping an endpoint the
/// image asked for is exactly what this wave exists to stop.
///
/// `None` — keep the builtin — in three cases, and each is a different fact:
///
/// * **no subscription rows.** Nothing declared a depth, so there is no demand
///   to read. NOT zero: absence is not zero (D6), and a derived 0 here would
///   reach `env_usize_min`'s floor as a build panic naming a knob the user
///   never set;
/// * **any subscription's `depth` is REFUSED.** The `keep_all` trigger, and the
///   one the RFC names first: *"a KEEP_ALL queue has no static bound"*. The
///   refusal is HONOURED — no number is substituted for it, here or anywhere —
///   and the build prints what the endpoint said;
/// * **any subscription's `depth` is ABSENT.** That endpoint gets
///   `rmw_qos_profile_default`'s KEEP_LAST(10) at runtime, which the maximum
///   over the OTHERS cannot see. Deriving from a subset would under-size the
///   ring for the row that stayed silent, which is the direction that loses
///   samples.
fn declared_ring_depth(desc: Option<&SizingDescriptor>) -> Option<usize> {
    let desc = desc?;
    let subs: Vec<_> = desc
        .endpoints
        .iter()
        .filter(|e| e.kind == EndpointKind::Subscription)
        .collect();
    if subs.is_empty() {
        return None;
    }
    let mut max = 0usize;
    for s in &subs {
        match s.depth() {
            Fact::Stated(d) => max = max.max(d as usize),
            // Refused or absent: the ring keeps its builtin, and the
            // descriptor's writer reports it
            // (`nros_sizing_descriptor::max_subscription_depth`, through
            // `defaults`, issue 2270).
            Fact::Refused(_) | Fact::Absent => return None,
        }
    }
    if max == 0 {
        // A stated KEEP_LAST(0) keeps nothing, and the ring's slot index is
        // `counter % depth`. The DESCRIPTOR is right to carry it unfloored
        // (D7 — zero is a legitimate demand and the floor lives at the
        // consumer); this build script IS that consumer, and it refuses rather
        // than silently substituting 1, which is issue 0827's rule for a value
        // somebody stated.
        warn(
            "sizing descriptor states KEEP_LAST(0) on a subscription; a zero-slot receive ring \
             cannot be indexed, so the per-subscriber ring keeps its default of \
             NROS_ZENOH_SUBSCRIBER_RING_DEPTH",
        );
        return None;
    }
    Some(max)
}

/// The TRANSIENT_LOCAL retention slots this image's declarations ask for.
///
/// phase-455 W5 / issue 1341. The COUNT is not derived here — it is
/// `nros_sizing_descriptor::transient_local_publishers`, shared with
/// `nros-zpico-build`, which adds the same number to the queryable table
/// because a transient-local publisher costs one slot in each. Two derivations
/// of one number is issue 1025, and here the two pools would disagree by
/// exactly the rows one of them forgot.
///
/// This wrapper only turns the descriptor's three answers into the two a
/// consumer needs — a demand to floor, or nothing — and prints the refusal,
/// because a refusal that reaches no log is a default nobody chose (D6).
///
/// **No descriptor: the DECLARED carrier.** A multi-entry cmake configure
/// named no descriptor to cargo until RFC-0100 D12 (issue 1649 -- it names the
/// shared RUNTIME's now), and a Zephyr west entry did not until issue 1407,
/// which is the road measured below; issue 1393's field gap is closed. Before
/// this the pool then
/// kept its builtin of [`TL_PUBLISHERS_DEFAULT`] while the queryable table --
/// sized from the same rule on the same road -- counted every transient-local
/// publisher. Measured on the Autoware Safety Island (Zephyr, west): table 31,
/// pool 2, five latched publishers, and the third `create_publisher` failed at
/// boot. ~~`NROS_DECLARED_TL_PUBLISHERS`~~ was that road's carrier (the CMake
/// road composed it in `NanoRosEntityFacts.cmake`, the Zephyr resolver forwarded
/// the entity inventory's `NROS_DERIVED_TL_PUBLISHERS` under the same name)
/// until issue 1649; the descriptor is now the one source, here and in
/// `nros-zpico-build`'s table.
fn transient_local_publisher_demand(desc: Option<&SizingDescriptor>) -> Option<usize> {
    // Issue 1649 -- no descriptor, no declared demand: the
    // ~~`NROS_DECLARED_TL_PUBLISHERS`~~ carrier that answered here is retired.
    let desc = desc?;
    match nros_sizing_descriptor::transient_local_publishers(desc) {
        Fact::Stated(n) => Some(n),
        Fact::Absent => None,
        Fact::Refused(reason) => {
            // Issue 1572 -- the WORST CASE over the same rows, never the
            // builtin: the builtin is 2 whatever the image declares, and the
            // refusal is about a publisher that may be latched.
            // Reported by the descriptor's writer (issue 2270).
            let _ = reason;
            Some(nros_sizing_descriptor::transient_local_publishers_bound(desc).unwrap_or(0))
        }
    }
}

/// The bytes ONE transient-local retention slot must hold, as this image's
/// declarations state them -- or `None`, and the slot keeps its builtin.
///
/// Issue 1498. Three roads reach this crate and each had a different answer:
/// the Zephyr resolver forwarded the cmake derivation as `ZPICO_TL_RETAIN_BYTES`
/// itself, and the other two kept a flat [`TL_RETAIN_BYTES_DEFAULT`] whatever
/// was published into the slot.
///
/// * **A descriptor** (a cargo leaf): `nros_sizing_descriptor::
///   transient_local_retain_bytes`, the largest bound over its transient-local
///   publisher rows. A refusal is printed, because a refusal that reaches no
///   log is a default nobody chose (D6).
/// * **No descriptor**: nothing. The CMake road's ~~`NROS_DECLARED_TL_RETAIN_BYTES`~~
///   retired onto the descriptor (issue 1649) -- every road with a
///   transient-local publisher names one -- and the Zephyr resolver
///   forwards the derivation as the knob `ZPICO_TL_RETAIN_BYTES` itself.
fn transient_local_retain_demand(desc: Option<&SizingDescriptor>) -> Option<usize> {
    let desc = desc?;
    match nros_sizing_descriptor::transient_local_retain_bytes(desc) {
        Fact::Stated(n) => Some(n),
        Fact::Absent => None,
        // Reported by the descriptor's writer (issue 2270).
        Fact::Refused(_) => None,
    }
}

/// `ZPICO_MAX_TL_PUBLISHERS` as a CHECKED override, shaped after
/// `nros-zpico-build`'s `resolve_queryable_default`.
///
/// A stated value BELOW the declared demand is refused at BUILD time naming the
/// knob, because the alternative is `create_publisher` returning
/// `IncompatibleQos` at boot on an image whose every gate read green — which is
/// issue 1341's symptom, and the reason phase-455 W5 asked for this to be a
/// compile-stage answer rather than a runtime `-80`.
fn resolve_max_tl_publishers(demand: Option<usize>) -> usize {
    let default = demand.unwrap_or(TL_PUBLISHERS_DEFAULT);
    let requested = env_usize("NROS_ZENOH_MAX_TL_PUBLISHERS", default);
    if let Some(demand) = demand {
        if requested < demand {
            panic!(
                "NROS_ZENOH_MAX_TL_PUBLISHERS={requested} cannot serve this image's {demand} \
                 declared TRANSIENT_LOCAL publisher(s).\n  \
                 A transient-local publisher retains its last sample and answers a \
                 late-joining subscriber's history query, so it costs one retention \
                 slot here AND one slot in the zenoh queryable table \
                 (NROS_ZENOH_MAX_QUERYABLES) — an action server's \
                 `<action>/_action/status` is one of these, and every action_server \
                 row counts one whether or not it states a durability.\n  \
                 Raise NROS_ZENOH_MAX_TL_PUBLISHERS, or stop declaring the endpoint. \
                 It has no Kconfig symbol yet, so a Zephyr image sets the env \
                 var rather than a CONFIG_ line.\n  \
                 Each slot costs NROS_ZENOH_TL_RETAIN_BYTES plus the keyexpr and \
                 attachment it replies with."
            );
        }
    }
    requested
}

/// The transient-local retention slots an image that declares nothing keeps.
///
/// TWO, and the number is a policy rather than a measurement: one action server
/// is the motivating case (issue 1341) and two lets a second one — or one
/// action server beside one latched topic — build without a knob. Every image
/// that DOES declare its endpoints derives its own count, zero included, so
/// this is only ever the undeclared road's answer.
const TL_PUBLISHERS_DEFAULT: usize = 2;

/// Bytes one retained transient-local sample may hold.
///
/// Shares `NROS_SUBSCRIBER_BUFFER_BYTES`'s 1024 for the same reason the
/// publisher TX arena does (issue 0813): it is the other side of the same wire
/// expectation. A sample that does not fit is NOT retained and says so once,
/// naming `ZPICO_TL_RETAIN_BYTES` — silently retaining a truncated sample would
/// serve a late joiner garbage under a profile that promises it the last value.
const TL_RETAIN_BYTES_DEFAULT: usize = 1024;

/// Which inbox family [`declared_service_request_bytes`] is pricing.
///
/// The two are not one number any more (phase-461 W1 gave them separate rings
/// and separate knobs), and they are not one POPULATION either: a user service
/// server receives `pkg/srv/Name_Request`, an action server's three queryables
/// receive the SendGoal envelope. Pricing them together would give each family
/// the other's worst case -- which is the flat table this phase exists to
/// remove, one level finer.
type InboxFamily = &'static [EndpointKind];

/// The user-service family: a service server and the client that answers to it.
const SERVICE_FAMILY: InboxFamily = &[EndpointKind::ServiceServer, EndpointKind::ServiceClient];

/// The action family, whose queryables are the twin of `ZPICO_MAX_PENDING_REPLIES`.
const ACTION_FAMILY: InboxFamily = &[EndpointKind::ActionServer, EndpointKind::ActionClient];

/// The request-slot size one inbox FAMILY's declarations ask for.
///
/// RFC-0100 D2 gives the pool as `COUNT x SLOTS x SLOT_BYTES`, so `SLOT_BYTES`
/// is the largest request a queryable of this family can receive. `None` leaves
/// the caller's default standing.
///
/// # The floor is gone, and phase-461 W2 is why
///
/// phase-454 W6.a wrote this function with a `.max(SERVICE_BUFFER_SIZE_DEFAULT)`
/// and stated the reason: a zenoh service server IS a queryable, and **eleven
/// of them exist before the app declares anything** -- `[param_services]` (6)
/// and `[lifecycle]` (5), issue 0460's measurement. Those servers received
/// `rcl_interfaces/srv/*` and `lifecycle_msgs/srv/*` requests through this very
/// pool and appear in no `[[endpoint]]` row, so sizing down to what the app
/// declared would under-size a surface the declaration structurally cannot
/// mention.
///
/// W2 moves both families onto rings of their OWN, sized by nros-node -- the
/// crate that can price a parameter request, because it holds the store's
/// capacities. Nothing shares this pool with the app any more, so the floor's
/// premise is gone and D7's rule stands again: publish the DEMAND, and let a
/// consumer that needs a floor apply its own. On the island that is the
/// difference between 1,024 B and 24 B per user-service slot.
///
/// # The join, and why it used to refuse on every in-tree image
///
/// A service row's `type` is `pkg/srv/Name`, and no such type crosses a wire.
/// The bound belongs to `pkg/srv/Name_Request`, which
/// `BoundInventory::record_message` never saw -- it was called for `.msg` files
/// and for nothing else -- so `wire_bound_bytes` was REFUSED on every service
/// and action row and this function returned `None` every time. phase-461 W3
/// prices those types (`BoundInventory::record_service` / `record_action`) and
/// the CLI's `set_wire_bound` joins on them (through `rosidl_codegen`'s
/// spellings; ~~`sizing_descriptor::wire_type_of`~~ before), so the refusal below now
/// means what it says: something in the closure genuinely has no bound.
fn declared_service_request_bytes(
    desc: Option<&SizingDescriptor>,
    family: InboxFamily,
) -> Option<usize> {
    let desc = desc?;
    let svc: Vec<_> = desc
        .endpoints
        .iter()
        .filter(|e| family.contains(&e.kind))
        .collect();
    if svc.is_empty() {
        return None;
    }
    let mut max = 0usize;
    for e in &svc {
        match e.wire_bound_bytes() {
            Fact::Stated(b) => max = max.max(b),
            // ONE unpriced row refuses the whole derivation: the slot is shared
            // by every queryable of the family, so a maximum over the rows that
            // answered is not a bound on the rows that did not.
            f => {
                warn(&format!(
                    "sizing descriptor states no `wire_bound_bytes` for {} {} ({}): {}. The \
                     {} inbox slot keeps its stated or default size",
                    e.kind.tag(),
                    e.topic,
                    e.type_name,
                    f.refusal().unwrap_or("nothing derived it"),
                    if family == ACTION_FAMILY {
                        "action"
                    } else {
                        "service"
                    },
                ));
                return None;
            }
        }
    }
    Some(max)
}

/// issue 0827 — a floored knob must REFUSE a value below its floor, never
/// round it up.
///
/// These pools cannot be zero-length: the lookup paths index them
/// unconditionally, which is what the `.max(1)` this replaces was protecting.
/// But `.max(1)` protected it by SILENTLY substituting 1, so a knob of 0 built
/// a pool and reported nothing.
///
/// Phase 403 W4 — `ZPICO_MAX_LARGE_SUBSCRIBERS` was the third member and is no
/// longer floored. It never met the premise: `alloc_payload_block` bounds-checks
/// the class index BEFORE subscripting `LARGE_PAYLOADS`, so a zero-length large
/// pool returns `None` rather than indexing out of range. Its floor was
/// reserving 65,536 bytes at the defaults for a class an image whose types all
/// fit the small class never routes into. Read that as the rule this doc
/// already states, applied to itself: a floor is only honest where the lookup
/// really cannot refuse the entity kind first, and here it can.
///
/// That matters now because 0827's fix derives these knobs from the resolved
/// model: an image with no subscriptions would ask for 0, get 1, and reserve
/// 64 KiB while every config file and inventory line read as satisfied. A knob
/// that cannot honour a value has to say so at BUILD time, where the person
/// who set it is standing — the alternative is a saving that looks applied and
/// is not, which is the defect class this campaign keeps finding.
///
/// Unset stays silent: the defaults are all above the floor.
fn env_usize_min(name: &str, default: usize, min: usize) -> usize {
    let v = env_usize(name, default);
    if v < min {
        panic!(
            // issue 0827.
            "{name}={v} is below this pool's floor of {min}.\n  \
             The lookup path indexes the pool unconditionally, so a shorter one \
             is not representable — raise the value, or change the lookup to \
             refuse the entity kind first.\n  \
             This used to be silently rounded up to {min}, which reserved the \
             memory anyway while reading as though the knob had been honoured."
        );
    }
    v
}

/// issue 1485 -- the refusal for a STATED `NROS_PARAMS_SERVICE_INBOX_BYTES=0`,
/// word for word the one `nros-node/build.rs` raises for the same knob (RFC-0065
/// D2: refuse, and name the remedy), so a board that states 0 is told one thing
/// whichever build script runs first.
const PARAM_INBOX_ZERO_REFUSAL: &str = "NROS_PARAMS_SERVICE_INBOX_BYTES=0: 0 is not a size; -1 derives.\n  \
     It is the bytes ONE request slot of the parameter/lifecycle inbox holds, \
     and a 0-byte slot drops every request. 0 was once this knob's derive sentinel, \
     which is why a 0 may still be written somewhere.\n  \
     Delete the line (on Zephyr, CONFIG_NROS_PARAMS_SERVICE_INBOX_BYTES, whose \
     default -1 derives the size from the contract's declared parameters), \
     or state the size you mean.";

/// One sizing knob: env, then Kconfig via `$DOTCONFIG`, then the builtin.
///
/// phase-468 W4 — this crate used to hold its own `KCONFIG_KNOBS` table and
/// consult it here, so a knob with no row was read ENV-ONLY. That is the
/// issue-1490 trap, and issue 1233's other half: `NROS_EXECUTOR_MAX_NODES` is
/// read by `nros-node` through the derived spelling and had no row in this
/// table, so one Kconfig symbol sized one crate and not the other while the
/// comment beside it said "keep them in sync". The pairing is a property of
/// the KNOB: its symbol is its registry row's (`CONFIG_<env spelling>` for
/// every row since phase-581 W7), read by the resolver.
fn env_usize(name: &str, default: usize) -> usize {
    nros_zephyr_build::knob(name).resolve(default)
}

/// phase-400 W6 — env, then Kconfig, then the platform/board rung, then the
/// builtin.
///
/// Still a thin sibling of `env_usize` rather than a change to it, and the
/// original reasoning holds with a better mechanism behind it: the other
/// callers are knobs with no tenant, and a rung parameter they always pass
/// `None` for would say the ladder reaches further than it does. `Knob::rung`
/// is the builder step that makes "no rung" the absence of a call.
///
/// phase-581 W7 (RFC-0140 D3) -- the large-class pool is a CARRIER of the
/// entity demand (`entity.max_large_subscribers`) with no Kconfig symbol of
/// its own, so it reads the stated demand below its forwarded value
/// (`nros_zephyr_build::receive_knob`); zero is an answer there, so nothing
/// raises it.
fn env_usize_rung(name: &str, rung: Option<usize>, default: usize) -> usize {
    nros_zephyr_build::receive_knob(name)
        .rung(rung)
        .resolve(default)
}

/// issue 1122 / 1199 — a `NROS_DECLARED_*` fact cmake derived for THIS image.
///
/// `None` when cmake made no claim, which is every build that is not driven by
/// our CMake lanes (a bare `cargo build`, a Rust leaf) and every configure
/// whose message-bound join REFUSED or answered on the `closure` basis. The
/// carrier was only written under `derived` + `subscribed` (by
/// ~~`_nros_payload_facts_env`~~ in `cmake/NanoRosEntityFacts.cmake`, which
/// issue 1649 retired), so an absent variable is "no answer" and never "zero".
/// Its one remaining caller reads `NROS_ENTITY_APP_QUERYABLES`.
///
/// That distinction is the whole point: `0` is a legal and meaningful value
/// here -- it says this image's types all fit the small class -- so it cannot
/// share a spelling with "nobody told me".
fn declared_usize(name: &str) -> Option<usize> {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok())
}
