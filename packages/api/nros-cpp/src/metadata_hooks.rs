//! The C++ ABI's half of the host metadata probe and census.
//!
//! The four executor-side HOOKS (node / timer / guard condition / parameter)
//! used to live here. They moved to `nros::census_hooks`: a census instrument whose hooks sit on
//! one language's ABI cannot attribute a Rust node or a C node that opens its
//! own node through `nros-c`, and `nros` is the crate all three node APIs sit
//! on. The `nros_cpp_*` entry points call them there — unconditionally, with
//! bodies only under `metadata-mode`, exactly as before the move.
//!
//! What stays is what is C++-ABI-specific: the dump entry point the probe TU
//! and the hosted census funnel call, and the fixture census of a component
//! that creates one of everything through this crate's own `extern "C"` entry
//! points. `check-census-hooks-complete` holds every entry point to its hook.
//!
//! This module records nothing and serializes nothing itself. No JSON, no
//! schema struct, no slot arithmetic — those live once in
//! `nros::node_metadata` (a layer constraint).

/// Write the recorded sidecar. The probe's last call.
///
/// Exported from `nros-cpp` rather than from the backend crate so the probe TU
/// links exactly one Rust staticlib (the `nros-cpp` umbrella)
/// and needs no extra link line.
///
/// Serialization is `nros::metadata_mode::to_json` — the SAME emitter the Rust
/// producer uses. Nothing here formats anything.
///
/// Returns 0 on success, -1 on a bad argument, -2 if nothing was recorded, -3
/// on a serialize/write failure. Recording NOTHING is an error, not an empty
/// sidecar: a component that declared no entities either failed to run its
/// declaration path or has none, and both are bugs the driver must surface
/// rather than bake a zero into an executor size.
///
/// # Safety
/// Every pointer must be a valid NUL-terminated string.
#[cfg(feature = "metadata-mode")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_metadata_dump(
    package: *const core::ffi::c_char,
    component: *const core::ffi::c_char,
    executable: *const core::ffi::c_char,
    language: *const core::ffi::c_char,
    out_path: *const core::ffi::c_char,
) -> i32 {
    let read = |p: *const core::ffi::c_char| -> Option<&str> {
        if p.is_null() {
            return None;
        }
        unsafe { core::ffi::CStr::from_ptr(p) }.to_str().ok()
    };
    let (Some(package), Some(component), Some(out_path)) =
        (read(package), read(component), read(out_path))
    else {
        return -1;
    };
    // Issue 2827 -- a metadata PROBE writes the staging file the CLI names
    // (`NROS_METADATA_OUT`), which the CLI stamps into place, so the sidecar's
    // path never holds this unstamped body. Run by hand, the probe writes the
    // sidecar itself. Only this entry point reads it: the entry census writes
    // where `NROS_CENSUS_OUT` says (`write_metadata`, not this).
    let out_path = nros_env::path(&nros_env::NROS_METADATA_OUT).unwrap_or(out_path);
    write_metadata(
        package,
        component,
        read(executable),
        read(language),
        out_path,
    )
}

/// The document `nros_cpp_metadata_dump` writes, to `out_path` exactly.
/// Same return codes.
#[cfg(feature = "metadata-mode")]
pub(crate) fn write_metadata(
    package: &str,
    component: &str,
    executable: Option<&str>,
    language: Option<&str>,
    out_path: &str,
) -> i32 {
    let json = match render_metadata(package, component, executable, language) {
        Ok(json) => json,
        Err(rc) => return rc,
    };
    // phase-359 W10 stage C — the file is written through the C library
    // (`nros::env::write_file`): a filesystem is a property of the hosted
    // process, not of the Rust standard library. (`nros`'s half of the same
    // feature requires only `alloc`: it records into a heap-allocated global
    // and hands back a `String` — the write is here, and only here.)
    if nros::env::write_file(out_path, json.as_bytes()).is_err() {
        return -3;
    }
    0
}

/// The sidecar [`write_metadata`] writes, as JSON: `Err(-2)` when nothing was
/// recorded, `Err(-3)` when it cannot be rendered.
#[cfg(feature = "metadata-mode")]
fn render_metadata(
    package: &str,
    component: &str,
    executable: Option<&str>,
    language: Option<&str>,
) -> Result<alloc::string::String, i32> {
    // The census and the probe both exit before the first spin, which is
    // where the runtime creates some of its own endpoints; create them now.
    #[cfg(feature = "rmw-cffi")]
    crate::create_recorded_runtime_endpoints();
    if nros::metadata_mode::entity_count() == 0 {
        return Err(-2);
    }
    let mut export = nros::node_metadata::SourceMetadataExport::new(package, component)
        .language(language.unwrap_or("cpp"));
    if let Some(exe) = executable {
        export = export.executable(exe);
    }
    nros::metadata_mode::to_json(&export).map_err(|_| -3)
}

/// phase-463 W1 -- the census of a fixture component that creates one of
/// everything, driven through the SAME ABI entry points a C++ constructor
/// reaches (`NROS_SUBSCRIBE`, `create_publisher`, `create_wall_timer`,
/// `create_guard_condition`, `declare_parameter<T>`): one subscription at
/// `QoS(1)`, one publisher at the default profile, one wall timer, one guard
/// condition and two parameters. The sidecar must carry exactly those facts.
///
/// This is the positive half of `check-census-hooks-complete`. The negative
/// control -- remove any one hook call and the census no longer matches -- is
/// `scripts/check-census-hooks-complete.py`, which mutates the sources in
/// memory rather than rebuilding this crate once per hook.
///
/// A `#[cfg(test)]` module in this file rather than an integration test: the
/// entry points are this crate's own `extern "C"` functions, and a test target
/// would need a `required-features` line in the manifest to compile only when
/// `metadata-mode` is on.
#[cfg(all(
    test,
    feature = "metadata-mode",
    feature = "param-services",
    feature = "rmw-cffi"
))]
mod census_fixture_tests {
    use alloc::format;
    use core::{ffi::c_void, mem::MaybeUninit};

    use crate::{
        NROS_CPP_RET_OK,
        guard_condition::nros_cpp_guard_condition_create,
        nros_cpp_fini, nros_cpp_init_rmw, nros_cpp_node_create_ex, nros_cpp_node_options_t,
        nros_cpp_node_t, nros_cpp_qos_t,
        params_shim::{nros_cpp_node_declare_param_bool, nros_cpp_node_declare_param_double},
        publisher::nros_cpp_publisher_create,
        subscription::{
            nros_cpp_subscription_create, nros_cpp_subscription_options_t,
            nros_cpp_subscription_register, nros_cpp_subscription_register_with_info,
        },
        timer::nros_cpp_timer_create,
    };

    /// The executor's caller-owned storage, aligned as the C++ side aligns it.
    #[repr(C, align(16))]
    struct ExecutorStorage([u64; crate::CPP_EXECUTOR_OPAQUE_U64S]);

    unsafe extern "C" fn noop(_context: *mut c_void) {}

    /// phase-457 W3 — a borrowed-bytes callback, which is the shape
    /// `process_raw_in_place` can serve.
    unsafe extern "C" fn raw_noop(_data: *const u8, _len: usize, _context: *mut c_void) {}

    /// And one that also wants the sample's wire ATTACHMENT, which an in-place
    /// dispatch does not carry — so this shape buffers however capable the
    /// backend is. The pair is the whole reason the registration fact cannot be
    /// an image-level answer.
    unsafe extern "C" fn raw_info_noop(
        _data: *const u8,
        _len: usize,
        _attachment: *const u8,
        _attachment_len: usize,
        _context: *mut c_void,
    ) {
    }

    /// The app-level registration hook `nros_cpp_init*` calls. On a real link
    /// path it is the GENERATED strong C stub (phase-249 P2b) that invokes the
    /// selected backend's `nros_rmw_<x>_register`; a lib test has no generated
    /// stub, so this test is the app and supplies the same body for the one
    /// backend it selects (idempotent; the hosted `.init_array` ctor has
    /// usually registered it already).
    /// cbindgen:ignore
    // cbindgen reads every `#[no_mangle] extern "C"` in the crate, `cfg(test)`
    // or not, and would write a test-only symbol into `nros_cpp_ffi.h`.
    #[unsafe(no_mangle)]
    extern "C" fn nros_app_register_backends() {
        let _ = nros_rmw_metadata::nros_rmw_metadata_register();
    }

    /// The C++ `::rclcpp::QoS(depth)` spelling, as `to_qos_settings` reads it:
    /// keep-last, reliable, volatile, no liveliness -- the profile a
    /// `NROS_SUBSCRIBE(..., ::rclcpp::QoS(1))` call site sends across.
    fn qos_depth(depth: i32) -> nros_cpp_qos_t {
        nros_cpp_qos_t {
            reliability: crate::nros_cpp_qos_reliability_t::NROS_CPP_QOS_RELIABLE,
            durability: crate::nros_cpp_qos_durability_t::NROS_CPP_QOS_VOLATILE,
            history: crate::nros_cpp_qos_history_t::NROS_CPP_QOS_KEEP_LAST,
            liveliness_kind: crate::nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_NONE,
            depth,
            deadline_ms: 0,
            lifespan_ms: 0,
            liveliness_lease_ms: 0,
            avoid_ros_namespace_conventions: 0,
            tx_express: 0,
        }
    }

    fn array_between<'a>(json: &'a str, key: &str) -> &'a str {
        let start = json
            .find(key)
            .unwrap_or_else(|| panic!("{key} missing in {json}"));
        let rows = &json[start..];
        &rows[..rows.find(']').expect("array end")]
    }

    #[test]
    fn fixture_component_census_carries_every_fact() {
        nros::metadata_mode::reset();

        let mut storage = MaybeUninit::<ExecutorStorage>::uninit();
        let exec = storage.as_mut_ptr().cast::<c_void>();
        let rc = unsafe {
            nros_cpp_init_rmw(
                c"metadata".as_ptr(),
                core::ptr::null(),
                0,
                c"census_fixture".as_ptr(),
                c"/".as_ptr(),
                exec,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK, "the metadata backend must open");

        let opts = nros_cpp_node_options_t::default();
        let mut node = MaybeUninit::<nros_cpp_node_t>::uninit();
        let rc = unsafe {
            nros_cpp_node_create_ex(exec, c"census_fixture".as_ptr(), &opts, node.as_mut_ptr())
        };
        assert_eq!(rc, NROS_CPP_RET_OK);
        let node = node.as_mut_ptr().cast_const();

        // One subscription at QoS(1).
        let mut sub = MaybeUninit::<nros::internals::RmwSubscriber>::uninit();
        let rc = unsafe {
            nros_cpp_subscription_create(
                node,
                c"/control/command/control_cmd".as_ptr(),
                c"autoware_control_msgs::msg::dds_::Control_".as_ptr(),
                c"".as_ptr(),
                qos_depth(1),
                sub.as_mut_ptr().cast::<c_void>(),
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK);

        // One publisher at the default profile (depth 10).
        // `nros_cpp_publisher_create` writes a `CppPublisher`, one pointer
        // more than the bare handle.
        let mut publisher = MaybeUninit::<crate::publisher::CppPublisher>::uninit();
        let rc = unsafe {
            nros_cpp_publisher_create(
                node,
                c"/system/emergency/control_cmd".as_ptr(),
                c"autoware_control_msgs::msg::dds_::Control_".as_ptr(),
                c"".as_ptr(),
                qos_depth(10),
                publisher.as_mut_ptr().cast::<c_void>(),
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK);

        // One wall timer.
        let mut handle_id = 0usize;
        let rc = unsafe {
            nros_cpp_timer_create(exec, 33, Some(noop), core::ptr::null_mut(), &mut handle_id)
        };
        assert_eq!(rc, NROS_CPP_RET_OK);

        // One guard condition.
        let mut guard = MaybeUninit::<nros_node::GuardCondition>::uninit();
        let rc = unsafe {
            nros_cpp_guard_condition_create(
                exec,
                Some(noop),
                core::ptr::null_mut(),
                guard.as_mut_ptr().cast::<c_void>(),
                core::ptr::null_mut(),
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK);

        // Two parameters.
        let rc = unsafe { nros_cpp_node_declare_param_double(node, c"rate".as_ptr(), 30.0) };
        assert_eq!(rc, NROS_CPP_RET_OK);
        let rc =
            unsafe { nros_cpp_node_declare_param_bool(node, c"use_pull_over".as_ptr(), false) };
        assert_eq!(rc, NROS_CPP_RET_OK);

        // phase-457 W3 — the two REGISTRATION shapes, so the sidecar carries what
        // each call site answered about in-place dispatch.
        //
        // Through the arena-registering ABI (`nros_cpp_subscription_register*`),
        // not the poll-style create above, and that is the point: the fact is
        // reported from `Executor::open_subscription`, which the create path never
        // reaches. Same backend, same image, one capable shape and one not.
        let sub_opts = nros_cpp_subscription_options_t::default();
        let mut raw_handle = 0usize;
        let rc = unsafe {
            nros_cpp_subscription_register(
                node,
                c"/in_place_capable".as_ptr(),
                c"std_msgs::msg::dds_::String_".as_ptr(),
                c"".as_ptr(),
                qos_depth(1),
                raw_noop,
                core::ptr::null_mut(),
                &mut raw_handle,
                &sub_opts,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK);
        let mut info_handle = 0usize;
        let rc = unsafe {
            nros_cpp_subscription_register_with_info(
                node,
                c"/buffers_anyway".as_ptr(),
                c"std_msgs::msg::dds_::String_".as_ptr(),
                c"".as_ptr(),
                qos_depth(1),
                raw_info_noop,
                core::ptr::null_mut(),
                &mut info_handle,
                &sub_opts,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK);

        let export =
            nros::node_metadata::SourceMetadataExport::new("fixture_pkg", "census_fixture")
                .executable("census_fixture")
                .language("cpp");
        let json = nros::metadata_mode::to_json(&export).expect("serialize");
        let rc = unsafe { nros_cpp_fini(exec) };
        assert_eq!(rc, NROS_CPP_RET_OK);

        // READ, not restated. The schema is ADDITIVE, so what this asserts is the
        // CURRENT version, not the number whichever wave last touched the file
        // happened to write — phase-457 W3 moved it to 3 and a literal here is
        // what noticed.
        assert!(
            json.contains(&format!(
                "\"version\":{}",
                nros::node_metadata::SOURCE_METADATA_SCHEMA_VERSION
            )),
            "the current schema version: {json}"
        );

        let subs = array_between(&json, "\"subscribers\":");
        assert_eq!(
            subs.matches("\"id\":").count(),
            3,
            "one poll-style subscription plus the two REGISTERED shapes: {subs}"
        );
        assert!(subs.contains("/control/command/control_cmd"), "{subs}");
        assert!(
            subs.contains("\"depth\":1,"),
            "the QoS the code passed, not a default: {subs}"
        );
        // phase-457 W3 — each registration's own answer reached its OWN row.
        //
        // The end-to-end: the C++ ABI registers, the executor's one consulting
        // site reports what the CALL SITE answered, the recorder joins it onto the
        // row the backend created at `create_subscription`, and the emitter writes
        // it. Rows are split on the array's own row separator so a needle cannot
        // wander into a neighbour.
        let row = |topic: &str| {
            subs.split(",{\"id\":")
                .find(|r| r.contains(topic))
                .unwrap_or_else(|| panic!("no row for {topic} in {subs}"))
        };
        assert!(
            row("/in_place_capable").contains("\"in_place\":true"),
            "a borrowed-bytes registration reports that it CAN dispatch in \
             place: {}",
            row("/in_place_capable")
        );
        assert!(
            row("/buffers_anyway").contains("\"in_place\":false"),
            "and one that wants the wire attachment reports that it cannot -- \
             SAME backend, same image, different row, which is why issue 1340's \
             saving cannot be taken from an image-level fact: {}",
            row("/buffers_anyway")
        );
        // Issue 1648 -- and which BUFFERED row each claimed. Both registered
        // with default options, i.e. no type hint, so both claim the closure
        // buffer: the C/C++ row issue 1319 found taking `RX_BUF` exactly like a
        // Rust generic one, which the language alone would have called
        // `typed_bound`.
        for topic in ["/in_place_capable", "/buffers_anyway"] {
            assert!(
                row(topic).contains("\"buffered\":\"unbounded\""),
                "a hint-less C++ registration claims RX_BUF: {}",
                row(topic)
            );
        }
        // GitHub #7001 -- the polling create states its own fact, because
        // nothing registers it: a take copies, so never in place, and a create
        // with no stated bound has the image-default slot.
        assert!(
            row("/control/command/control_cmd").contains("\"in_place\":false"),
            "a polling subscription reports that it is not dispatched in place: {}",
            row("/control/command/control_cmd")
        );
        assert!(
            row("/control/command/control_cmd").contains("\"buffered\":\"unbounded\""),
            "and, created with no bound, the unbounded row: {}",
            row("/control/command/control_cmd")
        );

        // Every endpoint here is the application's, so no row names a
        // creator: the key is written only for the runtime's own.
        assert!(
            !json.contains("\"creator\""),
            "no runtime endpoint in this census: {json}"
        );

        let pubs = array_between(&json, "\"publishers\":");
        assert_eq!(pubs.matches("\"id\":").count(), 1, "one publisher: {pubs}");
        assert!(
            pubs.contains("\"depth\":10,"),
            "the default profile: {pubs}"
        );

        let timers = array_between(&json, "\"timers\":");
        assert!(
            timers.contains("\"kind\":\"wall\",\"period_ms\":33,"),
            "one wall timer at the code's period: {timers}"
        );
        assert!(
            timers.contains("\"kind\":\"guard_condition\""),
            "one guard condition, under its own kind: {timers}"
        );
        assert_eq!(
            timers.matches("\"kind\":").count(),
            2,
            "two slot rows: {timers}"
        );

        let params = array_between(&json, "\"parameters\":");
        assert!(
            params.contains("\"name\":\"rate\",\"type\":\"double\",\"default\":30.0,"),
            "the declared type and code default: {params}"
        );
        assert!(
            params.contains("\"name\":\"use_pull_over\",\"type\":\"bool\",\"default\":false,"),
            "{params}"
        );
        assert_eq!(
            params.matches("\"name\":").count(),
            2,
            "two parameters: {params}"
        );

        // Nothing else: a hook that records twice is as wrong as one that
        // records nothing.
        //
        // phase-457 W3 — 6 -> 8: the two REGISTERED subscriptions are entities in
        // their own right (each creates a backend subscriber, which is what the
        // recording RMW records), and the registration fact rides those rows
        // rather than adding any. A count that moved by more than two would mean
        // the observation had started recording as well as annotating.
        assert_eq!(nros::metadata_mode::entity_count(), 8);
        nros::metadata_mode::reset();
    }

    /// phase-492 W4 — a C component hosted here is handed the C API's handles
    /// over THIS executor, not a copy: what the host registers, the C face
    /// sees, and the C face's `fini` leaves the host's executor running.
    #[test]
    fn a_c_component_gets_the_hosts_executor_and_node() {
        nros::metadata_mode::reset();
        let mut storage = MaybeUninit::<ExecutorStorage>::uninit();
        let exec = storage.as_mut_ptr().cast::<c_void>();
        let rc = unsafe {
            nros_cpp_init_rmw(
                c"metadata".as_ptr(),
                core::ptr::null(),
                0,
                c"c_host".as_ptr(),
                c"/".as_ptr(),
                exec,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK);
        let mut opts = nros_cpp_node_options_t::default();
        let ns = b"/island";
        opts.namespace[..ns.len()].copy_from_slice(ns);
        opts.namespace_len = ns.len();
        let mut node = MaybeUninit::<nros_cpp_node_t>::uninit();
        let rc = unsafe {
            nros_cpp_node_create_ex(exec, c"c_talker".as_ptr(), &opts, node.as_mut_ptr())
        };
        assert_eq!(rc, NROS_CPP_RET_OK);

        let mut c_node = nros_c::rcl_get_zero_initialized_node();
        let mut c_exec: *mut c_void = core::ptr::null_mut();
        let rc = unsafe {
            crate::nros_cpp_node_bind_c(
                node.as_ptr(),
                (&raw mut c_node).cast::<c_void>(),
                &mut c_exec,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK);
        let c_exec = c_exec.cast::<nros_c::rclc_executor_t>();
        assert!(unsafe { nros_c::rclc_executor_is_valid(c_exec) });
        assert_eq!(&c_node.name[..c_node.name_len], b"c_talker");
        assert_eq!(&c_node.namespace[..c_node.namespace_len], b"/island");
        assert!(core::ptr::eq(c_node.executor, c_exec));

        // One executor: a registration through the host moves the arena the
        // C face reports.
        let before = unsafe { nros_c::rclc_executor_get_arena_used(c_exec) };
        let mut handle_id = 0usize;
        let rc = unsafe {
            nros_cpp_timer_create(exec, 100, Some(noop), core::ptr::null_mut(), &mut handle_id)
        };
        assert_eq!(rc, NROS_CPP_RET_OK);
        assert!(unsafe { nros_c::rclc_executor_get_arena_used(c_exec) } > before);

        // The C face does not own it: its fini drops nothing, and the host's
        // teardown is still the one that closes the executor.
        assert_eq!(
            unsafe { nros_c::rclc_executor_fini(c_exec) },
            nros_c::RCL_RET_OK
        );
        assert_eq!(unsafe { nros_cpp_fini(exec) }, NROS_CPP_RET_OK);
    }
}

/// Issue 1679 -- a C++ image built WITHOUT the parameter store still records
/// every parameter its code declares.
///
/// The configuration the census of a bringup without `param_services` runs in:
/// `metadata-mode` on, `param-store` off, so every `nros_cpp_node_declare_param_*`
/// answers `UNSUPPORTED`. The hook used to sit inside the store's cfg arm, and
/// a census of such an image listed no parameters while its code declared
/// them. Compiled only in that feature set, by `just check
/// census-hooks-complete`'s second cargo invocation.
#[cfg(all(
    test,
    feature = "metadata-mode",
    feature = "rmw-cffi",
    not(feature = "param-store")
))]
mod census_without_store_tests {
    use alloc::format;
    use core::{ffi::c_void, mem::MaybeUninit};

    use crate::{
        NROS_CPP_RET_OK, NROS_CPP_RET_UNSUPPORTED, nros_cpp_fini, nros_cpp_init_rmw,
        nros_cpp_node_create_ex, nros_cpp_node_options_t, nros_cpp_node_t,
        params_shim::{
            nros_cpp_node_declare_param_bool, nros_cpp_node_declare_param_bool_array,
            nros_cpp_node_declare_param_double, nros_cpp_node_declare_param_double_array,
            nros_cpp_node_declare_param_integer, nros_cpp_node_declare_param_integer_array,
            nros_cpp_node_declare_param_string, nros_cpp_node_declare_param_string_array,
        },
    };

    #[repr(C, align(16))]
    struct ExecutorStorage([u64; crate::CPP_EXECUTOR_OPAQUE_U64S]);

    /// See `census_fixture_tests::nros_app_register_backends`; `lib.rs`'s
    /// `native_runners` no-op stands down in this feature set.
    /// cbindgen:ignore
    // cbindgen reads every `#[no_mangle] extern "C"` in the crate, `cfg(test)`
    // or not, and would write a test-only symbol into `nros_cpp_ffi.h`.
    #[unsafe(no_mangle)]
    extern "C" fn nros_app_register_backends() {
        let _ = nros_rmw_metadata::nros_rmw_metadata_register();
    }

    #[test]
    fn census_records_parameters_an_image_without_a_store_declares() {
        nros::metadata_mode::reset();

        let mut storage = MaybeUninit::<ExecutorStorage>::uninit();
        let exec = storage.as_mut_ptr().cast::<c_void>();
        let rc = unsafe {
            nros_cpp_init_rmw(
                c"metadata".as_ptr(),
                core::ptr::null(),
                0,
                c"census_no_store".as_ptr(),
                c"/".as_ptr(),
                exec,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK, "the metadata backend must open");
        let opts = nros_cpp_node_options_t::default();
        let mut node = MaybeUninit::<nros_cpp_node_t>::uninit();
        let rc = unsafe {
            nros_cpp_node_create_ex(exec, c"census_no_store".as_ptr(), &opts, node.as_mut_ptr())
        };
        assert_eq!(rc, NROS_CPP_RET_OK);
        let node = node.as_mut_ptr().cast_const();

        // Every declare variant. Each answers UNSUPPORTED -- there is no store
        // -- which is what makes this the case the hook must not depend on.
        let d = [1.0f64, 2.0];
        let i = [3i64, 4];
        let b = [true, false];
        let strs = [c"stop".as_ptr(), c"comfortable".as_ptr()];
        let rcs = unsafe {
            [
                nros_cpp_node_declare_param_bool(node, c"p_bool".as_ptr(), true),
                nros_cpp_node_declare_param_integer(node, c"p_int".as_ptr(), 7),
                nros_cpp_node_declare_param_double(node, c"p_double".as_ptr(), 0.5),
                nros_cpp_node_declare_param_string(node, c"p_string".as_ptr(), c"base".as_ptr()),
                nros_cpp_node_declare_param_double_array(
                    node,
                    c"p_double_array".as_ptr(),
                    d.as_ptr(),
                    d.len(),
                ),
                nros_cpp_node_declare_param_integer_array(
                    node,
                    c"p_integer_array".as_ptr(),
                    i.as_ptr(),
                    i.len(),
                ),
                nros_cpp_node_declare_param_bool_array(
                    node,
                    c"p_bool_array".as_ptr(),
                    b.as_ptr(),
                    b.len(),
                ),
                nros_cpp_node_declare_param_string_array(
                    node,
                    c"p_string_array".as_ptr(),
                    strs.as_ptr(),
                    strs.len(),
                ),
            ]
        };
        assert!(
            rcs.iter().all(|&rc| rc == NROS_CPP_RET_UNSUPPORTED),
            "this feature set has no store, so every declare must say so: {rcs:?}"
        );

        let export =
            nros::node_metadata::SourceMetadataExport::new("fixture_pkg", "census_no_store")
                .executable("census_no_store")
                .language("cpp");
        let json = nros::metadata_mode::to_json(&export).expect("serialize");
        let rc = unsafe { nros_cpp_fini(exec) };
        assert_eq!(rc, NROS_CPP_RET_OK);

        let params = &json[json.find("\"parameters\":").expect("parameters array")..];
        for name in [
            "p_bool",
            "p_int",
            "p_double",
            "p_string",
            "p_double_array",
            "p_integer_array",
            "p_bool_array",
            "p_string_array",
        ] {
            assert!(
                params.contains(&format!("\"name\":\"{name}\"")),
                "the census must record `{name}` although no store exists: {params}"
            );
        }
        nros::metadata_mode::reset();
    }
}

// GitHub #6955.
/// String-array parameters through the C++ FFI, on a real executor store,
/// and the census row a declaration leaves.
///
/// The metadata backend is the one RMW a lib test can open, so these live in
/// the lane that builds it (`just check census-hooks-complete`, filter
/// `census`). Each test opens its own executor; the recorder is
/// process-global, which is why that lane runs one test at a time.
#[cfg(all(
    test,
    feature = "metadata-mode",
    feature = "param-services",
    feature = "rmw-cffi"
))]
mod census_string_array_params {
    use alloc::{string::String, vec::Vec};
    use core::{
        ffi::{c_char, c_void},
        mem::MaybeUninit,
        ptr,
    };

    use crate::{
        NROS_CPP_RET_FULL, NROS_CPP_RET_INVALID_ARGUMENT, NROS_CPP_RET_NOT_FOUND, NROS_CPP_RET_OK,
        nros_cpp_fini, nros_cpp_init_rmw, nros_cpp_node_create_ex, nros_cpp_node_options_t,
        nros_cpp_node_t,
        params_shim::{
            nros_cpp_node_declare_param_double_array, nros_cpp_node_declare_param_string_array,
            nros_cpp_node_get_param_string_array, nros_cpp_node_set_param_string_array,
        },
    };

    #[repr(C, align(16))]
    struct ExecutorStorage([u64; crate::CPP_EXECUTOR_OPAQUE_U64S]);

    /// One executor and one node on the metadata backend, closed on drop.
    struct Fixture {
        storage: alloc::boxed::Box<MaybeUninit<ExecutorStorage>>,
        node: alloc::boxed::Box<MaybeUninit<nros_cpp_node_t>>,
    }

    impl Fixture {
        fn open(name: &core::ffi::CStr) -> Self {
            nros::metadata_mode::reset();
            let mut f = Fixture {
                storage: alloc::boxed::Box::new(MaybeUninit::uninit()),
                node: alloc::boxed::Box::new(MaybeUninit::uninit()),
            };
            let rc = unsafe {
                nros_cpp_init_rmw(
                    c"metadata".as_ptr(),
                    ptr::null(),
                    0,
                    name.as_ptr(),
                    c"/".as_ptr(),
                    f.exec(),
                )
            };
            assert_eq!(rc, NROS_CPP_RET_OK, "the metadata backend must open");
            let opts = nros_cpp_node_options_t::default();
            let rc = unsafe {
                nros_cpp_node_create_ex(f.exec(), name.as_ptr(), &opts, f.node.as_mut_ptr())
            };
            assert_eq!(rc, NROS_CPP_RET_OK);
            f
        }

        fn exec(&mut self) -> *mut c_void {
            self.storage.as_mut_ptr().cast::<c_void>()
        }

        fn node(&self) -> *const nros_cpp_node_t {
            self.node.as_ptr()
        }

        fn declare(&self, name: &core::ffi::CStr, values: &[*const c_char]) -> i32 {
            unsafe {
                nros_cpp_node_declare_param_string_array(
                    self.node(),
                    name.as_ptr(),
                    values.as_ptr(),
                    values.len(),
                )
            }
        }

        fn set(&self, name: &core::ffi::CStr, values: &[*const c_char]) -> i32 {
            unsafe {
                nros_cpp_node_set_param_string_array(
                    self.node(),
                    name.as_ptr(),
                    values.as_ptr(),
                    values.len(),
                )
            }
        }

        /// The length probe, then one sized copy, unpacked.
        fn get(&self, name: &core::ffi::CStr) -> Result<Vec<String>, i32> {
            let (mut count, mut bytes) = (usize::MAX, usize::MAX);
            let rc = unsafe {
                nros_cpp_node_get_param_string_array(
                    self.node(),
                    name.as_ptr(),
                    ptr::null_mut(),
                    0,
                    &mut count,
                    &mut bytes,
                )
            };
            if rc != NROS_CPP_RET_OK && rc != NROS_CPP_RET_FULL {
                return Err(rc);
            }
            let mut buf = alloc::vec![0x55u8; bytes];
            let rc = unsafe {
                nros_cpp_node_get_param_string_array(
                    self.node(),
                    name.as_ptr(),
                    buf.as_mut_ptr().cast::<c_char>(),
                    buf.len(),
                    &mut count,
                    &mut bytes,
                )
            };
            if rc != NROS_CPP_RET_OK {
                return Err(rc);
            }
            assert_eq!(bytes, buf.len());
            // Every element ends in its NUL, so splitting on NUL leaves one
            // empty piece past the last terminator.
            let mut out: Vec<String> = buf
                .split(|&b| b == 0)
                .map(|s| String::from_utf8(s.to_vec()).expect("utf-8"))
                .collect();
            assert_eq!(out.pop().as_deref(), Some(""), "the buffer ends in a NUL");
            assert_eq!(out.len(), count, "the packed buffer holds `count` elements");
            Ok(out)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let rc = unsafe { nros_cpp_fini(self.exec()) };
            assert_eq!(rc, NROS_CPP_RET_OK);
            nros::metadata_mode::reset();
        }
    }

    /// The store's element-count bound, ASKED FOR: it is a build knob, so a
    /// literal here would assert this build's knob, not the property.
    fn store_element_cap() -> usize {
        (1..4096)
            .find(|&n| nros::ParameterValue::from_string_array((0..n).map(|_| "w")).is_none())
            .map(|n| n - 1)
            .expect("the store refuses some element count")
    }

    /// The store's per-element length bound, asked for likewise.
    fn store_element_len() -> usize {
        let long = "w".repeat(1 << 16);
        (1..long.len())
            .find(|&n| nros::ParameterValue::from_string_array([&long[..n]]).is_none())
            .map(|n| n - 1)
            .expect("the store refuses some element length")
    }

    #[test]
    fn census_a_string_array_declares_reads_back_and_is_recorded() {
        let f = Fixture::open(c"census_strings");
        let plugins = [c"stop".as_ptr(), c"".as_ptr(), c"comfortable".as_ptr()];
        assert_eq!(f.declare(c"plugins", &plugins), NROS_CPP_RET_OK);
        assert_eq!(
            f.get(c"plugins").expect("declared"),
            ["stop", "", "comfortable"],
            "every element, the empty one included, in order"
        );

        let export =
            nros::node_metadata::SourceMetadataExport::new("fixture_pkg", "census_strings")
                .executable("census_strings")
                .language("cpp");
        let json = nros::metadata_mode::to_json(&export).expect("serialize");
        assert!(
            json.contains("\"name\":\"plugins\",\"type\":\"string_array\""),
            "the census records the declaration as a string array: {json}"
        );
    }

    #[test]
    fn census_the_length_probe_answers_both_counts_and_writes_nothing() {
        let f = Fixture::open(c"census_probe");
        let v = [c"ab".as_ptr(), c"c".as_ptr()];
        assert_eq!(f.declare(c"p", &v), NROS_CPP_RET_OK);

        let mut buf = [0x55 as c_char; 4];
        let (mut count, mut bytes) = (0usize, 0usize);
        let rc = unsafe {
            nros_cpp_node_get_param_string_array(
                f.node(),
                c"p".as_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut count,
                &mut bytes,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_FULL, "\"ab\\0c\\0\" is 5 bytes, not 4");
        assert_eq!((count, bytes), (2, 5));
        assert!(
            buf.iter().all(|&b| b == 0x55),
            "a refused read writes nothing"
        );

        let mut exact = [0x55 as c_char; 5];
        let rc = unsafe {
            nros_cpp_node_get_param_string_array(
                f.node(),
                c"p".as_ptr(),
                exact.as_mut_ptr(),
                exact.len(),
                &mut count,
                &mut bytes,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK, "exactly the packed size fits");
        // GitHub #7012 -- `c_char` is `i8` on x86_64 and `u8` on aarch64, so a
        // cast to `u8` is needed on one and an unnecessary cast on the other.
        // The byte's own representation is the same on both.
        assert_eq!(
            exact.map(|b| u8::from_ne_bytes(b.to_ne_bytes())),
            *b"ab\0c\0"
        );
    }

    #[test]
    fn census_a_string_array_past_either_bound_is_refused_not_truncated() {
        let f = Fixture::open(c"census_bounds");
        let cap = store_element_cap();
        let len = store_element_len();

        // Exactly at both bounds: accepted.
        let mut longest = "w".repeat(len);
        longest.push('\0');
        let at_len = [longest.as_ptr().cast::<c_char>()];
        assert_eq!(f.declare(c"at_len", &at_len), NROS_CPP_RET_OK);
        assert_eq!(f.get(c"at_len").unwrap()[0].len(), len);
        let at_cap: Vec<*const c_char> = (0..cap).map(|_| c"w".as_ptr()).collect();
        assert_eq!(f.declare(c"at_cap", &at_cap), NROS_CPP_RET_OK);
        assert_eq!(f.get(c"at_cap").unwrap().len(), cap);

        // One past either: FULL, and nothing declared.
        let mut over = "w".repeat(len + 1);
        over.push('\0');
        let over_len = [over.as_ptr().cast::<c_char>()];
        assert_eq!(f.declare(c"over_len", &over_len), NROS_CPP_RET_FULL);
        let over_cap: Vec<*const c_char> = (0..=cap).map(|_| c"w".as_ptr()).collect();
        assert_eq!(f.declare(c"over_cap", &over_cap), NROS_CPP_RET_FULL);
        assert_eq!(f.get(c"over_len"), Err(NROS_CPP_RET_NOT_FOUND));
        assert_eq!(f.get(c"over_cap"), Err(NROS_CPP_RET_NOT_FOUND));

        // A set past either bound is refused too, and the value is kept.
        assert_eq!(f.set(c"at_cap", &over_cap), NROS_CPP_RET_FULL);
        assert_eq!(f.set(c"at_cap", &over_len), NROS_CPP_RET_FULL);
        assert_eq!(f.get(c"at_cap").unwrap().len(), cap);
    }

    #[test]
    fn census_a_null_or_non_utf8_element_is_an_invalid_argument() {
        let f = Fixture::open(c"census_invalid");
        let with_null = [c"a".as_ptr(), ptr::null()];
        assert_eq!(f.declare(c"p", &with_null), NROS_CPP_RET_INVALID_ARGUMENT);
        let bad = [0xffu8, 0xfe, 0];
        let non_utf8 = [bad.as_ptr().cast::<c_char>()];
        assert_eq!(f.declare(c"p", &non_utf8), NROS_CPP_RET_INVALID_ARGUMENT);
        // A null array with a non-zero length is a caller bug, not an empty
        // array.
        let rc = unsafe {
            nros_cpp_node_declare_param_string_array(f.node(), c"p".as_ptr(), ptr::null(), 2)
        };
        assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
        assert_eq!(f.get(c"p"), Err(NROS_CPP_RET_NOT_FOUND));

        assert_eq!(f.declare(c"p", &[c"a".as_ptr()]), NROS_CPP_RET_OK);
        assert_eq!(f.set(c"p", &with_null), NROS_CPP_RET_INVALID_ARGUMENT);
        assert_eq!(f.get(c"p").unwrap(), ["a"], "a refused set keeps the value");

        // The out-counts are required.
        let mut count = 0usize;
        let rc = unsafe {
            nros_cpp_node_get_param_string_array(
                f.node(),
                c"p".as_ptr(),
                ptr::null_mut(),
                0,
                &mut count,
                ptr::null_mut(),
            )
        };
        assert_eq!(rc, NROS_CPP_RET_INVALID_ARGUMENT);
    }

    #[test]
    fn census_a_set_replaces_the_whole_string_array() {
        let f = Fixture::open(c"census_set");
        assert_eq!(
            f.declare(c"modes", &[c"a".as_ptr(), c"b".as_ptr(), c"c".as_ptr()]),
            NROS_CPP_RET_OK
        );
        assert_eq!(f.set(c"modes", &[c"z".as_ptr()]), NROS_CPP_RET_OK);
        assert_eq!(f.get(c"modes").unwrap(), ["z"]);
        assert_eq!(
            f.set(c"undeclared", &[c"z".as_ptr()]),
            NROS_CPP_RET_NOT_FOUND,
            "a set does not declare"
        );
    }

    #[test]
    fn census_another_type_or_an_absent_name_is_not_a_string_array() {
        let f = Fixture::open(c"census_types");
        let d = [1.0f64, 2.0];
        let rc = unsafe {
            nros_cpp_node_declare_param_double_array(f.node(), c"w".as_ptr(), d.as_ptr(), d.len())
        };
        assert_eq!(rc, NROS_CPP_RET_OK);
        assert_eq!(f.get(c"w"), Err(NROS_CPP_RET_NOT_FOUND));
        assert_eq!(f.get(c"absent"), Err(NROS_CPP_RET_NOT_FOUND));
    }

    #[test]
    fn census_an_empty_string_array_round_trips() {
        let f = Fixture::open(c"census_empty");
        // An empty `std::vector` may hand over a null `data()`.
        let rc = unsafe {
            nros_cpp_node_declare_param_string_array(f.node(), c"none".as_ptr(), ptr::null(), 0)
        };
        assert_eq!(rc, NROS_CPP_RET_OK);
        let (mut count, mut bytes) = (9usize, 9usize);
        let rc = unsafe {
            nros_cpp_node_get_param_string_array(
                f.node(),
                c"none".as_ptr(),
                ptr::null_mut(),
                0,
                &mut count,
                &mut bytes,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK, "an empty value fits capacity 0");
        assert_eq!((count, bytes), (0, 0));
        assert_eq!(f.get(c"none").unwrap(), Vec::<String>::new());
    }
}

/// Issue 1419 / issue 1556 item 1 -- the census hooks moved to `nros`, so they
/// reach the two node APIs that are NOT this crate's ABI.
///
/// Before the move, a C node that opens its own node through `nros-c`
/// (`rclc_executor_node_init`, `rclc_node_init_default`) reached the recording
/// backend with no node attribution and its timers, guard conditions and
/// parameters not at all; a Rust node's `register()` (the `nros::main!` install
/// path, `ExecutorSink`) reached none of the hooks. Each test drives the REAL
/// entry points of its API against the recording backend and asserts the facts
/// land on the node that declared them.
///
/// Lives here rather than in `nros-c` / `nros` because this is the one lane
/// that builds `metadata-mode` with the recording backend linked
/// (`just check census-hooks-complete`), and both APIs are reachable from it:
/// `nros-cpp` bundles `nros-c`, and `nros` is a direct dependency.
#[cfg(all(
    test,
    feature = "metadata-mode",
    feature = "param-services",
    feature = "rmw-cffi"
))]
mod census_hooks_reach_every_api {
    use core::ffi::c_void;

    /// The JSON of ONE node: from its `source_default_name` to the next node's
    /// (or the end). Entities are nested inside their node, so a fact found
    /// here is a fact attributed to that node.
    fn node_section<'a>(json: &'a str, name: &str) -> &'a str {
        let needle = alloc::format!("\"source_default_name\":\"{name}\"");
        let start = json
            .find(&needle)
            .unwrap_or_else(|| panic!("no node `{name}` in {json}"));
        let rest = &json[start + needle.len()..];
        match rest.find("\"source_default_name\":") {
            Some(end) => &json[start..start + needle.len() + end],
            None => &json[start..],
        }
    }

    unsafe extern "C" fn timer_noop(_t: *mut nros_c::rcl_timer_t, _since_last_call: i64) {}
    unsafe extern "C" fn guard_noop(_c: *mut c_void) {}

    /// A C node opened through `nros-c`'s own node entry point: its timer,
    /// guard condition and parameter are census rows ON THAT NODE.
    ///
    /// Red before the move (measured): the node is absent from `nodes[]`, so
    /// `node_section` panics -- the recorder never heard of it, and every
    /// executor-side entity after it was dropped for want of a current node.
    #[test]
    fn a_c_node_opened_through_nros_c_is_attributed() {
        use nros_c::*;
        nros::metadata_mode::reset();
        let _ = nros_rmw_metadata::nros_rmw_metadata_register();

        let mut support = alloc::boxed::Box::new(rclc_support_get_zero_initialized());
        let rc = unsafe {
            rclc_support_init_rmw(
                &mut *support,
                core::ptr::null(),
                0,
                c"census_c".as_ptr(),
                c"metadata".as_ptr(),
            )
        };
        assert_eq!(rc, RCL_RET_OK, "the metadata backend must open");

        let mut executor = alloc::boxed::Box::new(rclc_executor_get_zero_initialized_executor());
        let rc = unsafe {
            rclc_executor_init(&mut *executor, &mut support.context, 8, core::ptr::null())
        };
        assert_eq!(rc, RCL_RET_OK);

        let mut node = alloc::boxed::Box::new(rcl_get_zero_initialized_node());
        let rc = unsafe {
            rclc_executor_node_init(
                &mut *executor,
                &mut *node,
                c"c_census_node".as_ptr(),
                core::ptr::null(),
            )
        };
        assert_eq!(rc, RCL_RET_OK);

        let mut timer = alloc::boxed::Box::new(rcl_get_zero_initialized_timer());
        let rc = unsafe {
            rclc_timer_init_default(
                &mut *timer,
                core::ptr::null_mut(),
                50_000_000,
                Some(timer_noop),
            )
        };
        assert_eq!(rc, RCL_RET_OK);
        let rc = unsafe { rclc_executor_add_timer(&mut *executor, &mut *timer) };
        assert_eq!(rc, RCL_RET_OK);

        let mut guard = alloc::boxed::Box::new(rcl_get_zero_initialized_guard_condition());
        let rc = unsafe {
            rclc_node_create_guard_condition(
                &mut *node,
                &mut *guard,
                Some(guard_noop),
                core::ptr::null_mut(),
            )
        };
        assert_eq!(rc, RCL_RET_OK);

        // phase-491 — the C parameter surface is rclc's server handle now.
        let mut params: alloc::boxed::Box<rclc_parameter_server_t> =
            alloc::boxed::Box::new(unsafe { core::mem::zeroed() });
        let rc = unsafe { rclc_parameter_server_init_default(&mut *params, &mut *node) };
        assert_eq!(rc, RCL_RET_OK);
        let rc = unsafe { rclc_parameter_declare_double(&mut *params, c"gain".as_ptr(), 1.5) };
        assert_eq!(rc, RCL_RET_OK);

        let export =
            nros::node_metadata::SourceMetadataExport::new("c_pkg", "c_census_node").language("c");
        let json = nros::metadata_mode::to_json(&export).expect("serialize");
        let section = node_section(&json, "c_census_node");
        assert!(
            section.contains("\"kind\":\"wall\",\"period_ms\":50,"),
            "the C wall timer, at the code's period, on the C node: {section}"
        );
        assert!(
            section.contains("\"kind\":\"guard_condition\""),
            "the C guard condition, under its own kind: {section}"
        );
        assert!(
            section.contains("\"name\":\"gain\",\"type\":\"double\",\"default\":1.5,"),
            "the C parameter, as declared: {section}"
        );
        nros::metadata_mode::reset();
    }

    /// The legacy rclc-style node (`rclc_node_init_default` ->
    /// `rclc_node_init_ex`), which is what every `nros_app_main` application
    /// (the twelve NuttX C leaves of issue 1556) opens.
    #[test]
    fn an_rclc_node_opens_the_census_cursor() {
        use nros_c::*;
        nros::metadata_mode::reset();
        let _ = nros_rmw_metadata::nros_rmw_metadata_register();

        let mut support = alloc::boxed::Box::new(rclc_support_get_zero_initialized());
        let rc = unsafe {
            rclc_support_init_rmw(
                &mut *support,
                core::ptr::null(),
                7,
                c"census_rclc".as_ptr(),
                c"metadata".as_ptr(),
            )
        };
        assert_eq!(rc, RCL_RET_OK);
        let mut node = alloc::boxed::Box::new(rcl_get_zero_initialized_node());
        let rc = unsafe {
            rclc_node_init_default(
                &mut *node,
                c"rclc_node".as_ptr(),
                c"/robot".as_ptr(),
                &*support,
            )
        };
        assert_eq!(rc, RCL_RET_OK);

        let export = nros::node_metadata::SourceMetadataExport::new("c_pkg", "rclc_node");
        let json = nros::metadata_mode::to_json(&export).expect("serialize");
        let section = node_section(&json, "rclc_node");
        assert!(
            section.contains("\"namespace\":\"/robot\""),
            "the namespace the code asked for: {section}"
        );
        nros::metadata_mode::reset();
    }

    /// A C timer registered before ANY node -- legal (`rclc_timer_init_default` takes
    /// no node; `nros-c`'s `timer_clock_source.c` does it). The
    /// slot is counted under the executor scope instead of panicking the
    /// process, which is what a bare `record` with no current node would do in
    /// every native image that links the recorder.
    #[test]
    fn a_node_less_c_timer_is_counted_under_the_executor_scope() {
        use nros_c::*;
        nros::metadata_mode::reset();
        let _ = nros_rmw_metadata::nros_rmw_metadata_register();

        let mut support = alloc::boxed::Box::new(rclc_support_get_zero_initialized());
        let rc = unsafe {
            rclc_support_init_rmw(
                &mut *support,
                core::ptr::null(),
                0,
                c"census_scope".as_ptr(),
                c"metadata".as_ptr(),
            )
        };
        assert_eq!(rc, RCL_RET_OK);
        let mut executor = alloc::boxed::Box::new(rclc_executor_get_zero_initialized_executor());
        assert_eq!(
            unsafe {
                rclc_executor_init(&mut *executor, &mut support.context, 4, core::ptr::null())
            },
            RCL_RET_OK
        );
        let mut timer = alloc::boxed::Box::new(rcl_get_zero_initialized_timer());
        let rc = unsafe {
            rclc_timer_init_default(
                &mut *timer,
                core::ptr::null_mut(),
                10_000_000,
                Some(timer_noop),
            )
        };
        assert_eq!(rc, RCL_RET_OK);
        assert_eq!(
            unsafe { rclc_executor_add_timer(&mut *executor, &mut *timer) },
            RCL_RET_OK
        );

        let json = nros::metadata_mode::to_json(&nros::node_metadata::SourceMetadataExport::new(
            "c_pkg", "scope",
        ))
        .expect("serialize");
        let section = node_section(&json, nros::census_hooks::EXECUTOR_SCOPE);
        assert!(
            section.contains("\"period_ms\":10,"),
            "the node-less timer, counted: {section}"
        );
        nros::metadata_mode::reset();
    }

    /// A Rust component, through the SAME install path a `nros::main!` entry
    /// takes (`ExecutorNodeRuntime::register_node` -> `ExecutorSink`): its node,
    /// its timer and its parameter are census rows on its node.
    ///
    /// Red before the move (measured): `nodes[]` has no `rust_census_node` --
    /// `ExecutorSink` called no hook, so the recorder had no node and the timer
    /// and parameter were never recorded.
    #[test]
    fn a_rust_component_registered_through_the_runtime_is_attributed() {
        struct CensusComp;
        impl nros::Component for CensusComp {
            const NAME: &'static str = "rust_census_node";
            fn register(ctx: &mut nros::NodeContext<'_>) -> nros::NodeResult<()> {
                use nros::DeclarativeNode as _;
                let mut node = ctx.create_node(nros::NodeOptions::new("rust_census_node"))?;
                let _t = node.create_timer_for_callback_name(
                    "on_tick",
                    nros::TimerDuration::from_millis(25),
                )?;
                let _p = node.declare_parameter_for_name_with_default(
                    "limit",
                    nros::node_metadata::ParameterDefault::Integer(7),
                )?;
                Ok(())
            }
        }
        impl nros::ExecutableNode for CensusComp {
            type State = ();
            // phase-521 W6 — no `tick`, so the entry may park past 10 ms.
            const HAS_TICK: bool = false;
            fn init() -> Self::State {}
            fn on_callback(
                _state: &mut Self::State,
                _callback: nros::Callback<'_>,
                _ctx: &mut nros::CallbackCtx<'_>,
            ) {
            }
        }

        nros::metadata_mode::reset();
        let _ = nros_rmw_metadata::nros_rmw_metadata_register();
        let config = nros::ExecutorConfig::new("").rmw("metadata");
        let executor = nros::Executor::open(&config).expect("the metadata backend must open");
        let mut runtime = nros::node_runtime::ExecutorNodeRuntime::from_executor(executor);
        runtime
            .register_node::<CensusComp>()
            .expect("register through the runtime");

        let export = nros::node_metadata::SourceMetadataExport::new("rust_pkg", "rust_census_node")
            .language("rust");
        let json = nros::metadata_mode::to_json(&export).expect("serialize");
        let section = node_section(&json, "rust_census_node");
        assert!(
            section.contains("\"kind\":\"wall\",\"period_ms\":25,"),
            "the Rust timer, at the code's period, on the Rust node: {section}"
        );
        assert!(
            section.contains("\"name\":\"limit\",\"type\":\"integer\",\"default\":7,"),
            "the Rust parameter, as declared: {section}"
        );
        nros::metadata_mode::reset();
    }
}

/// RFC-0128 D2 (phase-554 W2.b) -- the census states which nodes their OWN
/// code made lifecycle nodes, observed at the executor's lifecycle funnel.
///
/// Both directions, end to end through the C++ ABI:
///
/// * the node whose code registered a machine
///   (`nros_cpp_register_lifecycle_services_for_node`, what
///   `rclcpp_lifecycle::LifecycleNode` calls) carries `"lifecycle":true`;
/// * a plain node carries nothing, and so does a node whose machine came from
///   the LAUNCH file's path (`nros_cpp_lifecycle_register_node`, what a
///   generated entry calls for a `<lifecycle_node>`): that machine is the
///   launch file's, and stating it as the code's would manage the node under
///   every other launch file too.
#[cfg(all(
    test,
    feature = "metadata-mode",
    feature = "lifecycle-services",
    feature = "rmw-cffi"
))]
mod census_lifecycle_tests {
    use core::{ffi::c_void, mem::MaybeUninit};

    use crate::{
        NROS_CPP_RET_OK,
        lifecycle_shim::{
            nros_cpp_lifecycle_register_node, nros_cpp_register_lifecycle_services_for_node,
        },
        nros_cpp_fini, nros_cpp_init_rmw, nros_cpp_node_create_ex, nros_cpp_node_options_t,
        nros_cpp_node_t,
    };

    #[repr(C, align(16))]
    struct ExecutorStorage([u64; crate::CPP_EXECUTOR_OPAQUE_U64S]);

    /// The JSON of one node row, from its `id` to the next node's.
    fn node_row<'a>(json: &'a str, id: &str) -> &'a str {
        let key = alloc::format!("{{\"id\":\"{id}\"");
        let start = json
            .find(&key)
            .unwrap_or_else(|| panic!("no node row {id} in {json}"));
        let rest = &json[start + 1..];
        let end = rest.find("{\"id\":\"").unwrap_or(rest.len());
        &json[start..start + 1 + end]
    }

    #[test]
    fn census_states_lifecycle_for_exactly_the_code_managed_node() {
        nros::metadata_mode::reset();
        let _ = nros_rmw_metadata::nros_rmw_metadata_register();

        let mut storage = MaybeUninit::<ExecutorStorage>::uninit();
        let exec = storage.as_mut_ptr().cast::<c_void>();
        let rc = unsafe {
            nros_cpp_init_rmw(
                c"metadata".as_ptr(),
                core::ptr::null(),
                0,
                c"census_lifecycle".as_ptr(),
                c"/".as_ptr(),
                exec,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK, "the metadata backend must open");

        let opts = nros_cpp_node_options_t::default();
        let mut nodes = [const { MaybeUninit::<nros_cpp_node_t>::uninit() }; 3];
        for (slot, name) in
            nodes
                .iter_mut()
                .zip([c"plain_node", c"coded_node", c"launch_marked_node"])
        {
            let rc =
                unsafe { nros_cpp_node_create_ex(exec, name.as_ptr(), &opts, slot.as_mut_ptr()) };
            assert_eq!(rc, NROS_CPP_RET_OK);
        }

        // The code's path: a `LifecycleNode` bound to its node.
        let rc = unsafe { nros_cpp_register_lifecycle_services_for_node(nodes[1].as_ptr()) };
        assert_eq!(rc, NROS_CPP_RET_OK);
        // The launch file's path, autostart none.
        let rc = unsafe {
            nros_cpp_lifecycle_register_node(exec, c"/".as_ptr(), c"launch_marked_node".as_ptr(), 0)
        };
        assert_eq!(rc, NROS_CPP_RET_OK);

        let export = nros::node_metadata::SourceMetadataExport::new("pkg", "census_lifecycle")
            .language("cpp");
        let json = nros::metadata_mode::to_json(&export).expect("serialize");
        let rc = unsafe { nros_cpp_fini(exec) };
        assert_eq!(rc, NROS_CPP_RET_OK);
        nros::metadata_mode::reset();

        assert_eq!(
            json.matches("\"lifecycle\":true").count(),
            1,
            "exactly one node is code-managed: {json}"
        );
        assert!(
            node_row(&json, "coded_node").contains("\"lifecycle\":true"),
            "the node whose code registered a machine: {json}"
        );
        for plain in ["plain_node", "launch_marked_node"] {
            assert!(
                !node_row(&json, plain).contains("\"lifecycle\""),
                "`{plain}` carries no code-managed fact: {json}"
            );
        }
        // Issue 2518 -- the machine's endpoints sit on the node that OWNS
        // them, not on `launch_marked_node`, the node opened last. Before the
        // fix every `/coded_node/*` service and the `transition_event`
        // publisher landed in `launch_marked_node`'s row.
        // Rows in declaration order, keyed on each node's own row.
        let at = |id: &str| {
            json.find(&alloc::format!("{{\"id\":\"{id}\",\"declaration_slot\""))
                .unwrap_or_else(|| panic!("no node row {id}: {json}"))
        };
        let (c, l) = (at("coded_node"), at("launch_marked_node"));
        let coded = &json[c..l];
        let launch_marked = &json[l..];
        assert!(
            coded.contains("/coded_node/change_state")
                && coded.contains("/coded_node/transition_event"),
            "the coded node's own services and publisher: {json}"
        );
        assert!(
            !launch_marked.contains("/coded_node/"),
            "nothing of coded_node's on the node opened last: {json}"
        );

        // The machine's endpoints were created by the runtime, and the
        // recorder says so on each row. The mark crosses the C vtable between
        // the cffi session and the recording backend.
        for runtime in ["/coded_node/change_state", "/coded_node/transition_event"] {
            assert!(
                entity_row(&json, runtime).contains("\"creator\":\"runtime\""),
                "{runtime} is the runtime's: {json}"
            );
        }
    }

    /// One entity row of the census JSON, keyed on its id prefix (the
    /// recorder writes `<name>#<seq>`).
    fn entity_row<'a>(json: &'a str, id_prefix: &str) -> &'a str {
        let key = alloc::format!("{{\"id\":\"{id_prefix}#");
        let start = json
            .find(&key)
            .unwrap_or_else(|| panic!("no entity row {id_prefix}: {json}"));
        let rest = &json[start + 1..];
        let end = rest.find("{\"id\":\"").unwrap_or(rest.len());
        &json[start..start + 1 + end]
    }

    /// A backend whose vtable leaves the `*_mark_runtime_created` slots NULL
    /// is never told who created an entity, so every row reads as the
    /// application's: no `creator` key, even on the lifecycle endpoints the
    /// runtime made.
    #[test]
    fn a_backend_without_the_creator_slots_records_every_row_as_the_applications() {
        static NO_CREATOR_SLOTS: nros_rmw_cffi::NrosRmwVtable = nros_rmw_cffi::NrosRmwVtable {
            publisher_mark_runtime_created: None,
            subscription_mark_runtime_created: None,
            service_mark_runtime_created: None,
            client_mark_runtime_created: None,
            ..nros_rmw_cffi::RustBackendAdapter::<nros_rmw_metadata::MetadataRmw>::VTABLE
        };
        nros::metadata_mode::reset();
        // Its own name: the init's `nros_app_register_backends` re-registers
        // `metadata` with the full vtable.
        let rc = unsafe {
            nros_rmw_cffi::nros_rmw_cffi_register_named(
                c"metadata_no_creator".as_ptr(),
                &NO_CREATOR_SLOTS,
            )
        };
        assert_eq!(rc, 0, "the slot-less vtable registers");

        let mut storage = MaybeUninit::<ExecutorStorage>::uninit();
        let exec = storage.as_mut_ptr().cast::<c_void>();
        let rc = unsafe {
            nros_cpp_init_rmw(
                c"metadata_no_creator".as_ptr(),
                core::ptr::null(),
                0,
                c"census_no_slot".as_ptr(),
                c"/".as_ptr(),
                exec,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK, "the metadata backend must open");
        let opts = nros_cpp_node_options_t::default();
        let mut node = MaybeUninit::<nros_cpp_node_t>::uninit();
        let rc = unsafe {
            nros_cpp_node_create_ex(exec, c"slotless_node".as_ptr(), &opts, node.as_mut_ptr())
        };
        assert_eq!(rc, NROS_CPP_RET_OK);
        let rc = unsafe { nros_cpp_register_lifecycle_services_for_node(node.as_ptr()) };
        assert_eq!(rc, NROS_CPP_RET_OK);

        let export =
            nros::node_metadata::SourceMetadataExport::new("pkg", "census_no_slot").language("cpp");
        let json = nros::metadata_mode::to_json(&export).expect("serialize");
        let rc = unsafe { nros_cpp_fini(exec) };
        assert_eq!(rc, NROS_CPP_RET_OK);
        nros::metadata_mode::reset();

        assert!(
            entity_row(&json, "/slotless_node/change_state").contains("/slotless_node/"),
            "the lifecycle endpoints were recorded: {json}"
        );
        assert!(
            !json.contains("\"creator\""),
            "no slot, so nothing is the runtime's: {json}"
        );
    }
}

/// A relative or private name reaches the census AS WRITTEN, on the C and the
/// C++ road, while the wire still gets the resolved name.
///
/// Both roads resolve a name against the node before the RMW sees it, and the
/// recording backend used to file what it was handed: a relative `chatter` on
/// a node in `/ns` became `{"value":"/ns/chatter","kind":"absolute"}`, so a
/// consumer that re-resolves a written name against its own namespace and
/// remaps read an absolute name it must not touch. The Rust road records the
/// written spelling itself and is not driven here.
///
/// Each entity kind is driven through the API's real entry point, both the
/// sites that build the endpoint's info themselves and the ones that hand a
/// registration to the executor. An action is five endpoints under
/// `<action>/_action/<x>`; each keeps the written action name in front.
#[cfg(all(
    test,
    feature = "metadata-mode",
    feature = "param-services",
    feature = "rmw-cffi"
))]
mod census_written_names {
    use alloc::{boxed::Box, format, string::String};
    use core::{ffi::c_void, mem::MaybeUninit};

    /// What the sidecar writes for a written name, under `key`.
    fn written(key: &str, value: &str, kind: &str) -> String {
        format!("\"{key}\":{{\"value\":\"{value}\",\"kind\":\"{kind}\"}}")
    }

    /// Every way a resolved name could have leaked in as the recorded one.
    fn assert_no_resolved_name(json: &str) {
        assert!(
            !json.contains("\"value\":\"/ns/"),
            "a name recorded as resolved against `/ns`: {json}"
        );
    }

    unsafe extern "C" fn raw_noop(_data: *const u8, _len: usize, _context: *mut c_void) {}

    #[repr(C, align(16))]
    struct ExecutorStorage([u64; crate::CPP_EXECUTOR_OPAQUE_U64S]);

    #[test]
    fn census_keeps_the_cpp_written_names() {
        use crate::{
            NROS_CPP_RET_OK, nros_cpp_fini, nros_cpp_init_rmw, nros_cpp_node_create_ex,
            nros_cpp_node_options_t, nros_cpp_node_t,
        };
        nros::metadata_mode::reset();

        let mut storage = Box::new(MaybeUninit::<ExecutorStorage>::uninit());
        let exec = storage.as_mut_ptr().cast::<c_void>();
        let rc = unsafe {
            nros_cpp_init_rmw(
                c"metadata".as_ptr(),
                core::ptr::null(),
                0,
                c"cpp_ns_node".as_ptr(),
                c"/".as_ptr(),
                exec,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK, "the metadata backend must open");

        let mut opts = nros_cpp_node_options_t::default();
        opts.namespace[..3].copy_from_slice(b"/ns");
        opts.namespace_len = 3;
        let mut node = MaybeUninit::<nros_cpp_node_t>::uninit();
        let rc = unsafe {
            nros_cpp_node_create_ex(exec, c"cpp_ns_node".as_ptr(), &opts, node.as_mut_ptr())
        };
        assert_eq!(rc, NROS_CPP_RET_OK);
        let node = node.as_mut_ptr().cast_const();
        let qos = crate::nros_cpp_qos_t {
            reliability: crate::nros_cpp_qos_reliability_t::NROS_CPP_QOS_RELIABLE,
            durability: crate::nros_cpp_qos_durability_t::NROS_CPP_QOS_VOLATILE,
            history: crate::nros_cpp_qos_history_t::NROS_CPP_QOS_KEEP_LAST,
            liveliness_kind: crate::nros_cpp_qos_liveliness_t::NROS_CPP_QOS_LIVELINESS_NONE,
            depth: 10,
            deadline_ms: 0,
            lifespan_ms: 0,
            liveliness_lease_ms: 0,
            avoid_ros_namespace_conventions: 0,
            tx_express: 0,
        };

        // A publisher: the binding builds its info itself.
        let mut publisher = Box::new(MaybeUninit::<crate::publisher::CppPublisher>::uninit());
        let rc = unsafe {
            crate::publisher::nros_cpp_publisher_create(
                node,
                c"chatter".as_ptr(),
                c"std_msgs::msg::dds_::String_".as_ptr(),
                c"".as_ptr(),
                qos,
                publisher.as_mut_ptr().cast::<c_void>(),
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK);

        // A private subscription, through the executor's registration.
        let sub_opts = crate::subscription::nros_cpp_subscription_options_t::default();
        let mut sub_handle = 0usize;
        let rc = unsafe {
            crate::subscription::nros_cpp_subscription_register(
                node,
                c"~/x".as_ptr(),
                c"std_msgs::msg::dds_::String_".as_ptr(),
                c"".as_ptr(),
                qos,
                raw_noop,
                core::ptr::null_mut(),
                &mut sub_handle,
                &sub_opts,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK);

        // GitHub #7001 -- two private POLLING subscriptions, which nothing
        // registers: one whose create states its type's bound (the options
        // form, as `PollSubscription<M>` calls it for a bounded type) and one
        // that states none (an unbounded type, or the bare create).
        let bounded_opts = crate::subscription::nros_cpp_subscription_options_t {
            rx_buffer_hint: 64,
            ..Default::default()
        };
        let mut polled_bounded = Box::new(MaybeUninit::<nros::internals::RmwSubscriber>::uninit());
        let rc = unsafe {
            crate::subscription::nros_cpp_subscription_create_with_options(
                node,
                c"~/input/bounded".as_ptr(),
                c"std_msgs::msg::dds_::Int32_".as_ptr(),
                c"".as_ptr(),
                qos,
                &bounded_opts,
                polled_bounded.as_mut_ptr().cast::<c_void>(),
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK);
        let mut polled_unbounded =
            Box::new(MaybeUninit::<nros::internals::RmwSubscriber>::uninit());
        let rc = unsafe {
            crate::subscription::nros_cpp_subscription_create(
                node,
                c"~/input/unbounded".as_ptr(),
                c"std_msgs::msg::dds_::String_".as_ptr(),
                c"".as_ptr(),
                qos,
                polled_unbounded.as_mut_ptr().cast::<c_void>(),
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK);

        // A service server: info built by the binding.
        let mut service = Box::new(MaybeUninit::<nros::internals::RmwServiceServer>::uninit());
        let rc = unsafe {
            crate::service::nros_cpp_service_server_create(
                node,
                c"add".as_ptr(),
                c"example_interfaces::srv::dds_::AddTwoInts_".as_ptr(),
                c"".as_ptr(),
                qos,
                service.as_mut_ptr().cast::<c_void>(),
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK);

        // An action client: the executor creates its five endpoints.
        let mut action = Box::new(MaybeUninit::<crate::action::CppActionClient>::uninit());
        let rc = unsafe {
            crate::action::nros_cpp_action_client_create(
                node,
                c"fib".as_ptr(),
                c"example_interfaces::action::dds_::Fibonacci_".as_ptr(),
                c"".as_ptr(),
                core::ptr::null(),
                qos,
                action.as_mut_ptr().cast::<c_void>(),
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK);

        let export =
            nros::node_metadata::SourceMetadataExport::new("pkg", "cpp_ns_node").language("cpp");
        let json = nros::metadata_mode::to_json(&export).expect("serialize");
        let rc = unsafe { nros_cpp_fini(exec) };
        assert_eq!(rc, NROS_CPP_RET_OK);
        nros::metadata_mode::reset();

        for needle in [
            written("unresolved_topic", "chatter", "relative"),
            written("unresolved_topic", "~/x", "private"),
            written("unresolved_name", "add", "relative"),
            written("unresolved_name", "fib/_action/send_goal", "relative"),
        ] {
            assert!(json.contains(&needle), "{needle} missing: {json}");
        }
        assert_no_resolved_name(&json);
        // The registration's own fact still joins onto the written row.
        assert!(
            json.contains("\"in_place\":true"),
            "the registration observer found the `~/x` row: {json}"
        );
        // #7404 -- and so does its group placement. The placement names the
        // RESOLVED topic (`/ns/cpp_ns_node/x`); the row holds `~/x`, so a join
        // on the name alone found no row and the census warned instead.
        let x_row = {
            let at = json
                .find(&written("unresolved_topic", "~/x", "private"))
                .expect("~/x row");
            let row = &json[at..];
            String::from(&row[..row.find("},{\"id\":").unwrap_or(row.len())])
        };
        assert!(
            x_row.contains("\"registered_group\":{\"node\":\"/ns/cpp_ns_node\",\"group\":null}"),
            "the `~/x` row carries the default-group placement its registration reported: {x_row}"
        );
        // GitHub #7001 -- each polling row carries the fact its create stated,
        // joined by the WRITTEN private name, so the contract join can attribute
        // it through the launch's remap.
        let subs = &json[json.find("\"subscribers\":").expect("subscribers")..];
        let subs = &subs[..subs.find(']').expect("array end")];
        let row = |name: &str| {
            let needle = written("unresolved_topic", name, "private");
            String::from(
                subs.split(",{\"id\":")
                    .find(|r| r.contains(&needle))
                    .unwrap_or_else(|| panic!("no row written as {name}: {subs}")),
            )
        };
        for (name, buffered) in [
            ("~/input/bounded", "typed_bound"),
            ("~/input/unbounded", "unbounded"),
        ] {
            let r = row(name);
            assert!(
                r.contains("\"in_place\":false"),
                "a polling subscription is never dispatched in place: {r}"
            );
            assert!(
                r.contains(&format!("\"buffered\":\"{buffered}\"")),
                "{name} states the {buffered} row: {r}"
            );
        }
    }

    #[test]
    fn census_keeps_the_c_written_names() {
        use nros_c::*;
        nros::metadata_mode::reset();
        let _ = nros_rmw_metadata::nros_rmw_metadata_register();

        let mut support = Box::new(rclc_support_get_zero_initialized());
        let rc = unsafe {
            rclc_support_init_rmw(
                &mut *support,
                core::ptr::null(),
                0,
                c"census_c_ns".as_ptr(),
                c"metadata".as_ptr(),
            )
        };
        assert_eq!(rc, RCL_RET_OK, "the metadata backend must open");
        let mut executor = Box::new(rclc_executor_get_zero_initialized_executor());
        let rc = unsafe {
            rclc_executor_init(&mut *executor, &mut support.context, 8, core::ptr::null())
        };
        assert_eq!(rc, RCL_RET_OK);

        let mut options = rcl_node_get_default_options();
        options.namespace[..3].copy_from_slice(b"/ns");
        options.namespace_len = 3;
        let mut node = Box::new(rcl_get_zero_initialized_node());
        let rc = unsafe {
            rclc_executor_node_init(&mut *executor, &mut *node, c"c_ns_node".as_ptr(), &options)
        };
        assert_eq!(rc, RCL_RET_OK);

        let mut msg_type: rclc_message_type_t = unsafe { core::mem::zeroed() };
        msg_type.type_name = c"std_msgs::msg::dds_::String_".as_ptr();
        msg_type.type_hash = c"".as_ptr();
        msg_type.serialized_size_max = 64;
        msg_type.message_size = 64;

        // A publisher and a polling subscription: info built by the binding.
        let mut publisher = Box::new(rcl_get_zero_initialized_publisher());
        let rc = unsafe {
            rclc_publisher_init_default(&mut *publisher, &*node, &msg_type, c"chatter".as_ptr())
        };
        assert_eq!(rc, RCL_RET_OK);
        let mut polled = Box::new(rclc_get_zero_initialized_polling_subscription());
        let rc = unsafe {
            rclc_polling_subscription_init(&mut *polled, &*node, &msg_type, c"~/x".as_ptr())
        };
        assert_eq!(rc, RCL_RET_OK);

        // A callback subscription, created by the executor's registration.
        let mut sub = Box::new(rcl_get_zero_initialized_subscription());
        let rc = unsafe {
            rclc_subscription_init_default(&mut *sub, &*node, &msg_type, c"heard".as_ptr())
        };
        assert_eq!(rc, RCL_RET_OK);
        let rc = unsafe {
            rclc_executor_add_subscription_raw(
                &mut *executor,
                &mut *sub,
                Some(raw_noop),
                core::ptr::null_mut(),
                rclc_executor_handle_invocation_t::ON_NEW_DATA,
            )
        };
        assert_eq!(rc, RCL_RET_OK);

        // A polling service server.
        let mut svc_type: rclc_service_type_t = unsafe { core::mem::zeroed() };
        svc_type.type_name = c"example_interfaces::srv::dds_::AddTwoInts_".as_ptr();
        svc_type.type_hash = c"".as_ptr();
        let mut service = Box::new(rclc_get_zero_initialized_polling_service());
        let rc =
            unsafe { rclc_polling_service_init(&mut *service, &*node, &svc_type, c"add".as_ptr()) };
        assert_eq!(rc, RCL_RET_OK);

        // A polling action server: five endpoints under the resolved name.
        let mut act_type: rclc_action_type_t = unsafe { core::mem::zeroed() };
        act_type.type_name = c"example_interfaces::action::dds_::Fibonacci_".as_ptr();
        act_type.type_hash = c"".as_ptr();
        act_type.goal_serialized_size_max = 64;
        act_type.result_serialized_size_max = 64;
        act_type.feedback_serialized_size_max = 64;
        let mut action = Box::new(rclc_get_zero_initialized_polling_action_server());
        let rc = unsafe {
            rclc_polling_action_server_init(&mut *action, &*node, &act_type, c"fib".as_ptr())
        };
        assert_eq!(rc, RCL_RET_OK);

        let export =
            nros::node_metadata::SourceMetadataExport::new("c_pkg", "c_ns_node").language("c");
        let json = nros::metadata_mode::to_json(&export).expect("serialize");
        nros::metadata_mode::reset();

        for needle in [
            written("unresolved_topic", "chatter", "relative"),
            written("unresolved_topic", "~/x", "private"),
            written("unresolved_topic", "heard", "relative"),
            written("unresolved_name", "add", "relative"),
            written("unresolved_name", "fib/_action/send_goal", "relative"),
        ] {
            assert!(json.contains(&needle), "{needle} missing: {json}");
        }
        assert_no_resolved_name(&json);
        // GitHub #7001 -- the C polling create states its fact too: never in
        // place, and the typed-bound row, since its type gives a bound.
        let subs = &json[json.find("\"subscribers\":").expect("subscribers")..];
        let subs = &subs[..subs.find(']').expect("array end")];
        let needle = written("unresolved_topic", "~/x", "private");
        let polled = subs
            .split(",{\"id\":")
            .find(|r| r.contains(&needle))
            .unwrap_or_else(|| panic!("no `~/x` row: {subs}"));
        assert!(
            polled.contains("\"in_place\":false")
                && polled.contains("\"buffered\":\"typed_bound\""),
            "the polling `~/x` row carries in_place false and typed_bound: {polled}"
        );
        // #7404 -- the relative `heard`, registered by the executor, carries
        // the placement its registration reported (resolved `/ns/heard`).
        let heard = subs
            .split(",{\"id\":")
            .find(|r| r.contains(&written("unresolved_topic", "heard", "relative")))
            .unwrap_or_else(|| panic!("no `heard` row: {subs}"));
        assert!(
            heard.contains("\"registered_group\":{\"node\":\"/ns/c_ns_node\",\"group\":null}"),
            "the `heard` row carries its default-group placement: {heard}"
        );
    }
}

/// The census and the metadata probe write their document before the first
/// spin, and the head of that spin is where the executor creates each node's
/// `/rosout` writer. The writer goes through the document's writer
/// (`write_metadata`), which creates those endpoints first: one runtime
/// `/rosout` row for each node that has a writer, none for a node that turned
/// it off.
#[cfg(all(
    test,
    feature = "metadata-mode",
    feature = "rosout",
    feature = "rmw-cffi"
))]
mod census_runtime_endpoint_tests {
    extern crate std;

    use core::{ffi::c_void, mem::MaybeUninit};

    use crate::{
        NROS_CPP_RET_OK, nros_cpp_fini, nros_cpp_init_rmw, nros_cpp_node_create_ex,
        nros_cpp_node_options_t, nros_cpp_node_t,
    };

    #[repr(C, align(16))]
    struct ExecutorStorage([u64; crate::CPP_EXECUTOR_OPAQUE_U64S]);

    #[test]
    fn census_records_a_runtime_rosout_row_for_each_node_that_has_a_writer() {
        nros::metadata_mode::reset();
        let _ = nros_rmw_metadata::nros_rmw_metadata_register();

        let mut storage = MaybeUninit::<ExecutorStorage>::uninit();
        let exec = storage.as_mut_ptr().cast::<c_void>();
        let rc = unsafe {
            nros_cpp_init_rmw(
                c"metadata".as_ptr(),
                core::ptr::null(),
                0,
                c"census_rosout".as_ptr(),
                c"/".as_ptr(),
                exec,
            )
        };
        assert_eq!(rc, NROS_CPP_RET_OK, "the metadata backend must open");

        let opts = nros_cpp_node_options_t::default();
        let mut nodes = [const { MaybeUninit::<nros_cpp_node_t>::uninit() }; 3];
        for (slot, name) in nodes.iter_mut().zip([c"logs_a", c"quiet_b", c"logs_c"]) {
            let rc =
                unsafe { nros_cpp_node_create_ex(exec, name.as_ptr(), &opts, slot.as_mut_ptr()) };
            assert_eq!(rc, NROS_CPP_RET_OK);
        }
        // `quiet_b` turns its `/rosout` off, before anything has spun.
        {
            let quiet = crate::node_id_opt(unsafe { nodes[1].assume_init_ref() })
                .expect("quiet_b is in the node table");
            let mut ctx = unsafe { crate::cpp_ctx_checked(exec) }.expect("the open context");
            ctx.executor.disable_rosout_on(quiet);
        }

        // The JSON `write_metadata` writes, without the file: the runtime's
        // endpoints are created on this path, before rendering.
        let json = super::render_metadata("pkg", "census_rosout", None, Some("cpp"))
            .expect("the census renders");
        let rc = unsafe { nros_cpp_fini(exec) };
        assert_eq!(rc, NROS_CPP_RET_OK);
        nros::metadata_mode::reset();

        // Each node's row, from its own `id` to the next node's.
        let at = |id: &str| {
            json.find(&alloc::format!("{{\"id\":\"{id}\",\"declaration_slot\""))
                .unwrap_or_else(|| panic!("no node row {id}: {json}"))
        };
        let (a, b, c) = (at("logs_a"), at("quiet_b"), at("logs_c"));
        let rows = [
            ("logs_a", &json[a..b]),
            ("quiet_b", &json[b..c]),
            ("logs_c", &json[c..]),
        ];
        for (node, row) in rows {
            let runtime = row.matches("\"creator\":\"runtime\"").count();
            if node == "quiet_b" {
                assert!(!row.contains("/rosout"), "{node} turned it off: {json}");
                assert_eq!(runtime, 0, "{node}: {json}");
            } else {
                assert!(row.contains("\"/rosout\""), "{node}'s writer: {json}");
                assert_eq!(runtime, 1, "{node}'s one runtime row: {json}");
            }
        }
    }
}
