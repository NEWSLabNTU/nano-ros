//! Executor-shim: parameter-service FFI over the CppContext handle.
//!
//! Mirrors `nros-c/src/parameter.rs`'s executor-backed functions but recovers the
//! executor from `CppContext*` instead of `rclc_executor_t*`. W1 emitters call these;
//! no emitter wires them yet this wave.
//!
//! User-supplied executor handles are tag-validated via
//! `cpp_ctx_checked` instead of being blind-cast to `*mut CppContext`.

// phase-426 W4 — the node-scoped entry points below are defined whatever the
// feature set is (see the block comment above them), so their signature
// vocabulary has to be too. Only the pieces that touch the STORE stay gated.
// phase-417 W4.a — `c_void` joins `c_char` UNGATED: `nros_cpp_param_write_t`
// and `nros_cpp_param_callback_t` are part of that always-present signature
// vocabulary, and a type the entry points name cannot be gated more narrowly
// than they are.
// issue 1529 -- the STORE entry points gate on `param-store`, not on
// `param-services`: a C++ image carries the store whether or not its bringup
// serves it, and only `nros_cpp_register_parameter_services` needs the
// services. `param-services` implies `param-store` (Cargo.toml).
use core::ffi::{c_char, c_void};

use crate::nros_cpp_ret_t;

#[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
use crate::NROS_CPP_RET_UNSUPPORTED;

#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
use nros_node::ParameterValue;
// phase-515 R10 stage 1b -- the node-id-keyed parameter forms.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
use nros_node::executor::ffi::ExecutorFfi as _;

#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
use crate::{
    NROS_CPP_RET_ALREADY_EXISTS, NROS_CPP_RET_ERROR, NROS_CPP_RET_FULL,
    NROS_CPP_RET_INVALID_ARGUMENT, NROS_CPP_RET_NOT_ALLOWED, NROS_CPP_RET_NOT_FOUND,
    NROS_CPP_RET_OK, cpp_ctx_checked, cstr_to_str,
};

/// Register the ROS 2 parameter services on the C++ executor's node.
///
/// After this call, `ros2 param list|get|set` can inspect and modify parameters.
///
/// # Safety
/// `executor` must be a valid, live `CppContext*` produced by `nros_cpp_init`.
#[cfg(all(feature = "param-services", feature = "rmw-cffi"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_register_parameter_services(
    executor: *mut c_void,
) -> nros_cpp_ret_t {
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(executor) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    // Issue 2304 -- the variant, not a bare NROS_CPP_RET_ERROR: the executor
    // has logged the node and service, and this maps and records the error.
    match ctx.executor.register_parameter_services() {
        Ok(()) => NROS_CPP_RET_OK,
        Err(e) => crate::node_error_to_cpp_ret(e),
    }
}

/// `node` publishes no `/parameter_events`: rclcpp's
/// `NodeOptions::start_parameter_event_publisher(false)`, the C++ binding of
/// `Executor::disable_parameter_events_on` (which C's
/// `notify_changed_over_dds = false` also reaches).
///
/// Called by the `rclcpp::Node(name, options)` constructors when the option is
/// off. The opt-out sticks: a later `start_parameter_services` (or the
/// reconcile that serves every node) does not switch the events on for this
/// node. Returns `NROS_CPP_RET_UNSUPPORTED` on a build without parameter
/// services, where no node publishes the topic anyway.
///
/// # Safety
/// `node` must be null or point to a live `nros_cpp_node_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_disable_parameter_events(
    node: *const crate::nros_cpp_node_t,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-services", feature = "rmw-cffi"))]
    {
        let Some((mut ctx, id)) = (unsafe { node_param_target(node) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        ctx.executor.disable_parameter_events_on(id);
        NROS_CPP_RET_OK
    }
    #[cfg(not(all(feature = "param-services", feature = "rmw-cffi")))]
    {
        let _ = node;
        crate::NROS_CPP_RET_UNSUPPORTED
    }
}

/// Seed a launch parameter, given as a string, on the node the executor will
/// build NEXT.
///
/// The generated entry calls this for each launch `<param>` of a
/// node BEFORE it constructs that node (an rclcpp-shape
/// constructor reads its `declare_parameter` initials immediately), so the
/// node has no handle yet. `node` is the index the executor's `node_builder`
/// will give it: its position among the nodes its setup function builds on
/// this executor. An index that is not the next one is REFUSED with
/// `NROS_CPP_RET_INVALID_ARGUMENT` and a log line naming the parameter and
/// both indices. An earlier component that built two nodes, or none, would
/// otherwise move every later node's values onto a neighbour. Before 1272 the
/// call carried no node and every seed landed on the executor's primary node.
///
/// The value's type is still INFERRED from the string (bool, integer, double,
/// then string, and `[a, b]` as an array: `seed_launch_text`, the same reading
/// `nros::main!` uses). Carrying the declared type from the launch contract
/// instead would change only that one call.
///
/// # Safety
/// `executor` must be a valid, live `CppContext*`. `name` and `value` must be
/// valid null-terminated UTF-8 strings.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_declare_param(
    executor: *mut c_void,
    node: u8,
    name: *const c_char,
    value: *const c_char,
) -> nros_cpp_ret_t {
    if name.is_null() || value.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(executor) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let name_str = match unsafe { cstr_to_str(name) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    let val_str = match unsafe { cstr_to_str(value) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    // The seed predicts a NodeId that does not exist yet; it is right only if
    // every node built before this one took exactly one table row.
    let next = ctx.executor.nodes().len();
    if usize::from(node) != next {
        nros_log::log_error!(
            nros_log::get_logger("nros_cpp"),
            "launch parameter '{name_str}' names node index {node}, but the next node \
             this executor builds is index {next}: refusing to seed it on another node"
        );
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    seed_launch_text(
        &mut ctx,
        nros_node::executor::NodeId::from_raw(node),
        name_str,
        val_str,
    )
}

/// Seed a launch parameter, given as a string, on the node the executor will
/// build NEXT, naming that node rather than counting it.
///
/// The call the generated entry makes (C and C++ packs). The
/// shim resolves the node itself: the index is the executor's own next node
/// (`nodes().len()` at this call), not a number the build counted. Under
/// one executor per core, every level's setup registers on the
/// SAME executor, one after another, so a build-time index restarted per sched task
/// (what [`nros_cpp_declare_param`] is handed) names node 0 in every level:
/// the second level's seed was refused and its setup failed. A build-time
/// count across sched tasks would hold only for a runner that sets the levels up in
/// table order on one executor, and only while every earlier component built
/// exactly one node; resolving here holds for any runner, any setup order,
/// and a component that builds two nodes.
///
/// `node_name` labels the seed. Seeds for one node arrive back to back,
/// directly before it is built, so a seed for ANOTHER node that
/// lands on the index the previous one was seeded for means that node was
/// never built: REFUSED with `NROS_CPP_RET_INVALID_ARGUMENT` and a log line
/// naming both nodes, rather than handing the earlier node's values to the
/// later one. The label is not compared with the name
/// the node is built under: an rclcpp-shape component may build its node
/// under the class's own literal when the launch file names none.
///
/// The value's type is INFERRED from the string, as for
/// [`nros_cpp_declare_param`].
///
/// # Safety
/// `executor` must be a valid, live `CppContext*`. `node_name`, `name` and
/// `value` must be valid null-terminated UTF-8 strings.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_declare_node_param(
    executor: *mut c_void,
    node_name: *const c_char,
    name: *const c_char,
    value: *const c_char,
) -> nros_cpp_ret_t {
    if node_name.is_null() || name.is_null() || value.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(executor) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let (Some(node_str), Some(name_str), Some(val_str)) = (unsafe {
        (
            cstr_to_str(node_name),
            cstr_to_str(name),
            cstr_to_str(value),
        )
    }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let Ok(next) = u8::try_from(ctx.executor.nodes().len()) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if let Some((seeded, at)) = ctx.seed_next.get()
        && at == next
        && seeded != node_str
    {
        nros_log::log_error!(
            nros_log::get_logger("nros_cpp"),
            "launch parameter '{name_str}' of node '{node_str}' would land on node index \
             {next}, which node '{seeded}' was seeded for and never built: refusing it"
        );
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    if !ctx.seed_next.set(node_str, next) {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    seed_launch_text(
        &mut ctx,
        nros_node::executor::NodeId::from_raw(next),
        name_str,
        val_str,
    )
}

/// Type one launch parameter's baked text and seed it on `node` -- issue 2638.
///
/// The text is read by `ParameterValue::assign_launch_text`, the reader of the
/// convention the build writes (`nros_orchestration_ir::launch_param_text`):
/// scalars infer as before (bool, integer, double, then string), a quoted text
/// is a string, and `[a, b]` is an ARRAY typed by its elements. A list used to
/// arrive as one comma-joined string.
///
/// `[]` seeds NOTHING and answers OK: ROS gives an empty sequence no value
/// (rcl allocates one on its first element), so the declaration's own default
/// stands, as it would under `ros2 launch`. A list ROS refuses (mixed element
/// types) or one that does not fit the store is REFUSED with
/// `NROS_CPP_RET_INVALID_ARGUMENT` / `NROS_CPP_RET_FULL` and a log line naming
/// the parameter -- never seeded as a string.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
fn seed_launch_text(
    ctx: &mut crate::CppContext,
    node: nros_node::executor::NodeId,
    name: &str,
    text: &str,
) -> nros_cpp_ret_t {
    use nros_node::LaunchTextError as E;
    // phase-446 seam: a declared type replaces this inference.
    let mut pv = ParameterValue::NotSet;
    if let Err(e) = pv.assign_launch_text(text) {
        let logger = nros_log::get_logger("nros_cpp");
        return match e {
            E::EmptyList => {
                nros_log::log_info!(
                    logger,
                    "launch parameter '{name}' is an empty list, which ROS gives no value: \
                     the declared default stands"
                );
                NROS_CPP_RET_OK
            }
            E::DoesNotFit => {
                nros_log::log_error!(
                    logger,
                    "launch parameter '{name}' = `{text}` does not fit the parameter store \
                     (string or array capacity): refusing it"
                );
                NROS_CPP_RET_FULL
            }
            E::MixedList | E::Malformed => {
                nros_log::log_error!(
                    logger,
                    "launch parameter '{name}' = `{text}` is not a list of one element type \
                     ({e:?}; ROS refuses it too): refusing it"
                );
                NROS_CPP_RET_INVALID_ARGUMENT
            }
        };
    }
    // Issue 2969 -- declared AS a launch seed, so the node's own first
    // declaration of the name adopts it by the store's one rule.
    if ctx.executor.seed_launch_parameter_on_ref(node, name, &pv) {
        NROS_CPP_RET_OK
    } else {
        seed_refused(ctx, node, name)
    }
}

/// A launch seed the store refused: `NROS_CPP_RET_ERROR` as before for a name
/// already there, and otherwise the refusal REPORTED, answering
/// `NROS_CPP_RET_FULL` when the store had no free slot. The generated entry
/// returns the code, so the boot stops; the report is what says why.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
fn seed_refused(
    ctx: &crate::CppContext,
    id: nros_node::executor::NodeId,
    name: &str,
) -> nros_cpp_ret_t {
    if ctx.executor.get_parameter_on(id, name).is_some() {
        NROS_CPP_RET_ERROR
    } else if ctx.executor.report_parameter_refused(id, name) {
        NROS_CPP_RET_FULL
    } else {
        NROS_CPP_RET_ERROR
    }
}

/// Get an integer parameter by name from the C++ executor's parameter store.
///
/// Writes to `*out_value` on success. Returns `NROS_CPP_RET_OK` if found,
/// `NROS_CPP_RET_NOT_FOUND` if absent or wrong type, `NROS_CPP_RET_INVALID_ARGUMENT`
/// for null pointers.
///
/// # Safety
/// `executor` must be a valid, live `CppContext*`. `name` must be valid null-terminated
/// UTF-8. `out_value` must be valid and writable.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_get_param_integer(
    executor: *mut c_void,
    name: *const c_char,
    out_value: *mut i64,
) -> nros_cpp_ret_t {
    if out_value.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    #[allow(unused_mut)] // `&mut` only without `param-store`
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(executor) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let name_str = match unsafe { cstr_to_str(name) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    match ctx
        .executor
        .get_parameter_on(nros_node::executor::NodeId::PRIMARY, name_str)
        .and_then(|v| v.as_integer())
    {
        Some(v) => {
            unsafe { *out_value = v }
            NROS_CPP_RET_OK
        }
        None => NROS_CPP_RET_NOT_FOUND,
    }
}

/// Get a double parameter by name from the C++ executor's parameter store.
///
/// # Safety
/// `executor` must be a valid, live `CppContext*`. `name` must be valid null-terminated
/// UTF-8. `out_value` must be valid and writable.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_get_param_double(
    executor: *mut c_void,
    name: *const c_char,
    out_value: *mut f64,
) -> nros_cpp_ret_t {
    if out_value.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    #[allow(unused_mut)] // `&mut` only without `param-store`
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(executor) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let name_str = match unsafe { cstr_to_str(name) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    match ctx
        .executor
        .get_parameter_on(nros_node::executor::NodeId::PRIMARY, name_str)
        .and_then(|v| v.as_double())
    {
        Some(v) => {
            unsafe { *out_value = v }
            NROS_CPP_RET_OK
        }
        None => NROS_CPP_RET_NOT_FOUND,
    }
}

/// Get a boolean parameter by name from the C++ executor's parameter store.
///
/// The missing bool getter: without it, seeded bool
/// launch params were not ctor-adoptable (the C++ facades' launch-seed helpers
/// fell through to the compiled default for `bool`). Those helpers are gone
/// now — with one store there is nothing to copy across — but
/// this getter stays: it is the executor-scoped read the C API and the
/// generated entry still use.
///
/// # Safety
/// `executor` must be a valid, live `CppContext*`. `name` must be valid null-terminated
/// UTF-8. `out_value` must be valid and writable.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_get_param_bool(
    executor: *mut c_void,
    name: *const c_char,
    out_value: *mut bool,
) -> nros_cpp_ret_t {
    if out_value.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    #[allow(unused_mut)] // `&mut` only without `param-store`
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(executor) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let name_str = match unsafe { cstr_to_str(name) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    match ctx
        .executor
        .get_parameter_on(nros_node::executor::NodeId::PRIMARY, name_str)
        .and_then(|v| v.as_bool())
    {
        Some(v) => {
            unsafe { *out_value = v }
            NROS_CPP_RET_OK
        }
        None => NROS_CPP_RET_NOT_FOUND,
    }
}

/// Get a string parameter by name from the C++ executor's parameter store.
///
/// Copies the value into `out_buf` (null-terminated). Returns `NROS_CPP_RET_FULL`
/// if the buffer is too small (string is truncated + null-terminated), or
/// `NROS_CPP_RET_NOT_FOUND` if the param is absent or wrong type.
///
/// # Safety
/// `executor` must be a valid, live `CppContext*`. `name` must be valid null-terminated
/// UTF-8. `out_buf` must be valid for `buf_len` bytes.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_get_param_string(
    executor: *mut c_void,
    name: *const c_char,
    out_buf: *mut c_char,
    buf_len: usize,
) -> nros_cpp_ret_t {
    if out_buf.is_null() || buf_len == 0 {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    #[allow(unused_mut)] // `&mut` only without `param-store`
    let Some(mut ctx) = (unsafe { cpp_ctx_checked(executor) }) else {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    };
    let name_str = match unsafe { cstr_to_str(name) } {
        Some(s) => s,
        None => return NROS_CPP_RET_INVALID_ARGUMENT,
    };
    let val = match ctx
        .executor
        .get_parameter_on(nros_node::executor::NodeId::PRIMARY, name_str)
        .and_then(|v| v.as_string())
    {
        Some(s) => s,
        None => return NROS_CPP_RET_NOT_FOUND,
    };
    let bytes = val.as_bytes();
    let copy_len = bytes.len().min(buf_len - 1);
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr() as *const c_char, out_buf, copy_len);
        *out_buf.add(copy_len) = 0;
    }
    if bytes.len() >= buf_len {
        NROS_CPP_RET_FULL
    } else {
        NROS_CPP_RET_OK
    }
}

// ============================================================================
// phase-426 W4 — the NODE-scoped parameter FFI
// ============================================================================
//
// Three stores existed for one concept: the executor's `nros_params` table
// (which the six `rcl_interfaces/srv/*` servers read), `rclcpp::Node`'s inline
// `ParameterServer<NROS_RCLCPP_MAX_PARAMS>`, and `nros::ComponentNode`'s own.
// A parameter declared through either C++ facade was invisible to `ros2 param
// get`, because the services read the first one and the facades wrote the other
// two. That is not a missing feature; it is a second implementation of one,
// which RFC-0019/0020 forbids. W4 deletes the two C++ members and points both
// facades HERE.
//
// WHY THESE TAKE A NODE HANDLE and the older `nros_cpp_*_param_*` above take a
// bare executor: phase-426 W1 keyed the store by NODE, because upstream's
// parameters belong to a node and an image composes several nodes onto one
// executor (RFC-0047). `nros_cpp_node_t` already carries the identity
// (`node_id`, biased by one since issue 0312), so the handle a C++ node already
// holds is the whole key. The executor-scoped functions stay: the GENERATED
// ENTRY seeds launch parameters through `nros_cpp_declare_param` before each
// component constructor runs, i.e. before that node has a table row, so it has
// no handle to pass.
//
// WHAT THAT MEANS FOR LAUNCH SEEDS (issue 1272): the seed names its node by
// the INDEX the executor will give it, and the shim refuses an index that is
// not the next one. The node's constructor then finds the seeded name already
// present under its own key and adopts it (issue 0745's contract), so two
// nodes that set the same name each read their own value. Before 1272 the
// seed carried no node and all of them landed on `NodeId::PRIMARY`: node 0
// adopted every node's values and a second node's identical name was refused.
//
// THEY ARE DEFINED UNCONDITIONALLY, unlike their executor-scoped neighbours,
// and that is a link-time decision. The C++ facades are on `rclcpp::Node` and
// `nros::ComponentNode`, which every C++ image compiles whether or not its
// bringup declares `param_services`; gating the methods on
// `NROS_SYSTEM_PARAM_SERVICES` would make a ported rclcpp node fail to compile
// on an image that never asked for services, and gating the SYMBOLS would make
// it fail to link. So the entry points always exist and answer
// `NROS_CPP_RET_UNSUPPORTED` when the store was not compiled in — a code the
// facades surface (`ComponentNode` makes it boot-fatal through `set_error`),
// never a silent default.
//
// issue 1529 -- "not compiled in" now means "no `param-store`", which is a
// narrower set than "no `param_services` declared": the Zephyr module builds
// every C++ image with the store, so a bringup with `features = []` declares
// and reads its parameters (and applies its launch seeds) against the same
// store, with no queryable and no `ros2 param`. The UNSUPPORTED arm stays for
// a build that names neither feature.

/// Resolve a C++ node handle to its executor context and its executor `NodeId`.
///
/// `None` for a null handle, a handle whose executor pointer is not one of ours
/// (the issue 0436 tag check), or a handle carrying no registered node — a
/// zero-initialised `rclcpp::Node` that was never opened. Guessing
/// `NodeId::PRIMARY` for the last case would write another node's parameters.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
unsafe fn node_param_target<'a>(
    node: *const crate::nros_cpp_node_t,
) -> Option<(crate::CtxRef<'a>, nros_node::executor::NodeId)> {
    if node.is_null() {
        return None;
    }
    let node = unsafe { &*node };
    let ctx = unsafe { cpp_ctx_checked(node.executor) }?;
    let id = crate::node_id_opt(node)?;
    Some((ctx, id))
}

/// Declare `value` on `node`, reporting whether the name was already there.
///
/// `NROS_CPP_RET_ALREADY_EXISTS` is not a failure at the facade: rclcpp's
/// contract is that `declare_parameter` ADOPTS an existing value (a launch
/// seed) rather than rejecting it, so the C++ side reads back on that code.
/// `declare` alone cannot say why it refused — it returns a bare `bool` for
/// both "taken" and "full" (`rust:ParameterServer::declare` has the gap
/// ledgered) — so the distinction is made here, once, instead of in each
/// facade.
/// Publish the `/parameter_events` the last store call queued — what the C
/// API does after every parameter call (`nros-c/src/parameter.rs`).
///
/// phase-488 node 2: the C++ shim never did, so the change log
/// (`PARAMETER_EVENT_LOG_LEN`, 8) only drained on the next spin, and Nav2's
/// velocity smoother, which declares ~20 parameters in one `on_configure`,
/// lost 6 events. With no publisher (services not started) the queued events
/// are discarded, as the C path's are.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
fn flush_events(ctx: &mut crate::CppContext) {
    #[cfg(feature = "param-services")]
    ctx.executor.flush_parameter_events();
    #[cfg(not(feature = "param-services"))]
    let _ = ctx;
}

/// `set_parameter_on`, its verdict as an FFI code, then [`flush_events`].
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
fn set_on_node(
    ctx: &mut crate::CppContext,
    id: nros_node::executor::NodeId,
    name: &str,
    value: &ParameterValue,
) -> nros_cpp_ret_t {
    // Issue 2104 -- borrowed down to the slot, as `declare_on_node` is.
    let r = set_result_to_ret(ctx.executor.set_parameter_on_ref(id, name, value));
    flush_events(ctx);
    r
}

#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
fn declare_on_node(
    ctx: &mut crate::CppContext,
    id: nros_node::executor::NodeId,
    name: &str,
    value: &ParameterValue,
) -> nros_cpp_ret_t {
    // Issue 2969 -- a launch seed is adopted by the store's one rule. Both
    // verdicts answer ALREADY_EXISTS, as a seed did before: the header reads
    // the value back as the declared type, and reports a type mismatch
    // (naming the launch value) when that read fails. Adopting clears the
    // seed's mark, so a later declaration is the node's own duplicate.
    match ctx
        .executor
        .adopt_launch_seed_on(id, name, value.param_type(), None)
    {
        Some(Ok(()) | Err(nros::DeclarationError::LaunchValueTypeMismatch)) => {
            return NROS_CPP_RET_ALREADY_EXISTS;
        }
        Some(Err(_)) => return NROS_CPP_RET_INVALID_ARGUMENT,
        None => {}
    }
    if ctx.executor.declare_parameter_on_ref(id, name, value) {
        flush_events(ctx);
        NROS_CPP_RET_OK
    } else if ctx.executor.get_parameter_on(id, name).is_some() {
        NROS_CPP_RET_ALREADY_EXISTS
    } else if ctx.executor.report_parameter_refused(id, name) {
        // GitHub #4018 -- reported here, in the one seam every C++ declare
        // reaches, so the facade's `set_error` has a line naming the knob.
        NROS_CPP_RET_FULL
    } else {
        NROS_CPP_RET_ERROR
    }
}

/// Map a wire-facing set verdict onto the C++ FFI codes.
///
/// The verdicts come from [`ParameterServer::apply`], which is the ONE place
/// that decides whether a set may happen — read-only, type, range, and issue
/// 1151's refusal of an undeclared name. Mapping them here rather than
/// collapsing them to `ERROR` is what lets a C++ caller tell "you cannot write
/// that parameter" from "that parameter does not exist".
///
/// [`ParameterServer::apply`]: nros_node::executor::ffi::ParameterServerOps::apply
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
fn set_result_to_ret(result: Result<(), nros_node::ParameterError>) -> nros_cpp_ret_t {
    use nros_node::ParameterError as E;
    match result {
        Ok(()) => NROS_CPP_RET_OK,
        Err(E::NotFound | E::Undeclared) => NROS_CPP_RET_NOT_FOUND,
        Err(E::ReadOnly) => NROS_CPP_RET_NOT_ALLOWED,
        Err(E::TypeMismatch | E::OutOfRange | E::InvalidRange | E::StringConversion) => {
            NROS_CPP_RET_INVALID_ARGUMENT
        }
        Err(E::StorageFull) => NROS_CPP_RET_FULL,
        // phase-417 W4.a — an on-set-parameters callback refused it.
        // `NOT_ALLOWED`, beside `ReadOnly`, because that is what it means to a
        // caller: the value was fine and the node said no.
        Err(E::Rejected) => NROS_CPP_RET_NOT_ALLOWED,
    }
}

/// Every node-scoped entry point below opens with the same four steps —
/// resolve the handle, resolve the name, run the body, or answer
/// `INVALID_ARGUMENT` / `UNSUPPORTED`. Writing them out nineteen times is how
/// one of them ends up checking three of the four; writing them as a macro
/// would hide the `extern "C"` signatures from cbindgen, which cannot expand
/// macros (the same reason `nros-c`'s `paste!`-generated array FFI has to be
/// re-declared by hand in `parameter.hpp`). So the signature stays literal and
/// only the PROLOGUE is shared.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
macro_rules! node_param_prologue {
    ($node:expr, $name:expr) => {{
        let Some((ctx, id)) = (unsafe { node_param_target($node) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        let Some(name) = (unsafe { cstr_to_str($name) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        (ctx, id, name)
    }};
}

/// The name a census hook records a declaration under, or `None` when nothing
/// is recording.
///
/// Issue 1679 -- every `nros_cpp_node_declare_param_*` calls
/// `census_hooks::on_param_declare` BEFORE its `param-store` cfg split, so a
/// C++ image whose bringup does not declare `param_services` (and so has no
/// store: every declare answers `UNSUPPORTED`) still records the declarations
/// its code makes. The census describes the code, not the build's feature set
/// -- the rule `nros::node_runtime` already states for a Rust node. Before
/// this the call sat inside the store arm, and such an image's census listed
/// no parameters at all.
///
/// Without `metadata-mode` this answers `None` and the hook calls are dead
/// code, so a firmware build reads neither the name nor the value.
///
/// # Safety
/// `name` must be null or a valid null-terminated string.
#[inline]
unsafe fn census_name<'a>(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
) -> Option<&'a str> {
    #[cfg(feature = "metadata-mode")]
    {
        // A null node is refused by every arm below; it is not a declaration.
        if node.is_null() {
            return None;
        }
        unsafe { crate::cstr_to_str(name) }
    }
    #[cfg(not(feature = "metadata-mode"))]
    {
        let _ = (node, name);
        None
    }
}

/// Declare a `bool` parameter on this node, in the executor's store.
///
/// # Safety
/// `node` must be null or point to an `nros_cpp_node_t` opened by
/// `nros_cpp_node_create*`. `name` must be a valid null-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_declare_param_bool(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    value: bool,
) -> nros_cpp_ret_t {
    // issue 1679 -- the census hook, BEFORE the store's cfg split: a
    // declaration is recorded whatever this build compiled the store for.
    // Issue 2070 -- ONE value serves the hook and the store: each one built
    // is ~8 KiB of this frame.
    let v = nros::ParameterValue::from_bool(value);
    if let Some(n) = unsafe { census_name(node, name) } {
        nros::census_hooks::on_param_declare(n, &v);
    }
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        declare_on_node(&mut ctx, id, name, &v)
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, v);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Declare an integer parameter on this node. See
/// [`nros_cpp_node_declare_param_bool`].
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_declare_param_integer(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    value: i64,
) -> nros_cpp_ret_t {
    // issue 1679 -- the census hook, BEFORE the store's cfg split: a
    // declaration is recorded whatever this build compiled the store for.
    // Issue 2070 -- ONE value serves the hook and the store: each one built
    // is ~8 KiB of this frame.
    let v = nros::ParameterValue::from_integer(value);
    if let Some(n) = unsafe { census_name(node, name) } {
        nros::census_hooks::on_param_declare(n, &v);
    }
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        declare_on_node(&mut ctx, id, name, &v)
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, v);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Declare a double parameter on this node. See
/// [`nros_cpp_node_declare_param_bool`].
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_declare_param_double(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    value: f64,
) -> nros_cpp_ret_t {
    // issue 1679 -- the census hook, BEFORE the store's cfg split: a
    // declaration is recorded whatever this build compiled the store for.
    // Issue 2070 -- ONE value serves the hook and the store: each one built
    // is ~8 KiB of this frame.
    let v = nros::ParameterValue::from_double(value);
    if let Some(n) = unsafe { census_name(node, name) } {
        nros::census_hooks::on_param_declare(n, &v);
    }
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        declare_on_node(&mut ctx, id, name, &v)
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, v);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Declare a string parameter on this node. A value longer than the store's
/// `MAX_STRING_VALUE_LEN` is REFUSED (`NROS_CPP_RET_FULL`), never truncated —
/// a silently shortened frame id is a wrong value, not a smaller one.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`]; `value` must also be a valid
/// null-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_declare_param_string(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    value: *const c_char,
) -> nros_cpp_ret_t {
    // issue 1679 -- the census hook, BEFORE the store's cfg split: a
    // declaration is recorded whatever this build compiled the store for.
    // Issue 2070 -- ONE value serves the hook and the store.
    let text = unsafe { crate::cstr_to_str(value) };
    let pv = text.and_then(nros::ParameterValue::from_string);
    if let Some(n) = unsafe { census_name(node, name) }
        && let Some(v) = &pv
    {
        nros::census_hooks::on_param_declare(n, v);
    }
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        if text.is_none() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let Some(pv) = &pv else {
            return NROS_CPP_RET_FULL;
        };
        declare_on_node(&mut ctx, id, name, pv)
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, value);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Read a `bool` parameter of this node.
///
/// `NROS_CPP_RET_NOT_FOUND` when the name is undeclared for this node OR holds
/// another type — the C++ facade's `get_parameter<T>` asks a typed question and
/// a wrong-typed answer is not one.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`]; `out_value` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_param_bool(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    out_value: *mut bool,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        if out_value.is_null() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let (ctx, id, name) = node_param_prologue!(node, name);
        match ctx
            .executor
            .get_parameter_on(id, name)
            .and_then(|v| v.as_bool())
        {
            Some(v) => {
                unsafe { *out_value = v };
                NROS_CPP_RET_OK
            }
            None => NROS_CPP_RET_NOT_FOUND,
        }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, out_value);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Read an integer parameter of this node. See
/// [`nros_cpp_node_get_param_bool`].
///
/// # Safety
/// As [`nros_cpp_node_get_param_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_param_integer(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    out_value: *mut i64,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        if out_value.is_null() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let (ctx, id, name) = node_param_prologue!(node, name);
        match ctx
            .executor
            .get_parameter_on(id, name)
            .and_then(|v| v.as_integer())
        {
            Some(v) => {
                unsafe { *out_value = v };
                NROS_CPP_RET_OK
            }
            None => NROS_CPP_RET_NOT_FOUND,
        }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, out_value);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Read a double parameter of this node. See
/// [`nros_cpp_node_get_param_bool`].
///
/// # Safety
/// As [`nros_cpp_node_get_param_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_param_double(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    out_value: *mut f64,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        if out_value.is_null() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let (ctx, id, name) = node_param_prologue!(node, name);
        match ctx
            .executor
            .get_parameter_on(id, name)
            .and_then(|v| v.as_double())
        {
            Some(v) => {
                unsafe { *out_value = v };
                NROS_CPP_RET_OK
            }
            None => NROS_CPP_RET_NOT_FOUND,
        }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, out_value);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Read a string parameter of this node into `out_buf`, null-terminated.
///
/// `NROS_CPP_RET_FULL` when the value did not fit: the buffer holds the
/// truncated prefix, so a caller that ignores the code still holds a valid
/// C string.
///
/// # Safety
/// As [`nros_cpp_node_get_param_bool`]; `out_buf` must be valid for `buf_len`
/// bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_param_string(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    out_buf: *mut c_char,
    buf_len: usize,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        if out_buf.is_null() || buf_len == 0 {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let (ctx, id, name) = node_param_prologue!(node, name);
        let Some(val) = ctx
            .executor
            .get_parameter_on(id, name)
            .and_then(|v| v.as_string())
        else {
            return NROS_CPP_RET_NOT_FOUND;
        };
        let bytes = val.as_bytes();
        let copy_len = bytes.len().min(buf_len - 1);
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr() as *const c_char, out_buf, copy_len);
            *out_buf.add(copy_len) = 0;
        }
        if bytes.len() >= buf_len {
            NROS_CPP_RET_FULL
        } else {
            NROS_CPP_RET_OK
        }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, out_buf, buf_len);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Set an already-declared `bool` parameter of this node.
///
/// Routes through `Executor::set_parameter_on`, i.e. through
/// `ParameterServer::apply` — the same read-only / type / range rules a remote
/// `ros2 param set` gets. A C++ facade that wrote the slot directly would be a
/// second answer to "may this set happen".
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_set_param_bool(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    value: bool,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        set_on_node(&mut ctx, id, name, &ParameterValue::from_bool(value))
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, value);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Set an already-declared integer parameter of this node. See
/// [`nros_cpp_node_set_param_bool`].
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_set_param_integer(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    value: i64,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        set_on_node(&mut ctx, id, name, &ParameterValue::from_integer(value))
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, value);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Set an already-declared double parameter of this node. See
/// [`nros_cpp_node_set_param_bool`].
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_set_param_double(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    value: f64,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        set_on_node(&mut ctx, id, name, &ParameterValue::from_double(value))
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, value);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Set an already-declared string parameter of this node. See
/// [`nros_cpp_node_set_param_bool`].
///
/// # Safety
/// As [`nros_cpp_node_declare_param_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_set_param_string(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    value: *const c_char,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        let Some(value) = (unsafe { cstr_to_str(value) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        // Issue 2104 -- bound once and lent: `let Some(pv) = f() else` moves
        // the value out of its `Option`, a second ~8 KiB copy in this frame.
        let pv = ParameterValue::from_string(value);
        let Some(pv) = &pv else {
            return NROS_CPP_RET_FULL;
        };
        set_on_node(&mut ctx, id, name, pv)
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, value);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Is `name` declared for this node?
///
/// A `bool`, not a `nros_cpp_ret_t`: `has_parameter` is upstream's spelling and
/// answers a yes/no question. "No store compiled in" is therefore
/// indistinguishable from "not declared", which is the right collapse — in both
/// cases the node does not have that parameter.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_has_param(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
) -> bool {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let Some((mut ctx_ref, id)) = (unsafe { node_param_target(node) }) else {
            return false;
        };
        let ctx: &mut crate::CppContext = &mut ctx_ref;
        let Some(name) = (unsafe { cstr_to_str(name) }) else {
            return false;
        };
        // Issue 3020 -- DECLARED, not merely stored: a launch seed the node has
        // not declared yet answers false, as rclcpp's does for an undeclared
        // override, so `has_parameter(p) ? get : declare` still declares.
        ctx.executor.has_declared_parameter_on(id, name)
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name);
        false
    }
}

// --- array parameters -------------------------------------------------------
//
// `nros::ComponentNode::declare_parameter<std::vector<T>>` (hosted) is the only
// caller, and it is why these exist at all: deleting the C++ store without them
// would have turned a working `std::vector<double>` weight matrix into a
// silently-defaulted one. Four element types, matching the store's own
// (`BoolArray` / `IntegerArray` / `DoubleArray` / `StringArray`); GitHub #6955
// added the string array, which an unmodified Autoware node declares as
// `std::vector<std::string>`. Its elements cross as NUL-terminated pointers in
// and one packed NUL-separated buffer out.
//
// Values are COPIED into the store, unlike `nros-c`'s `rclc_parameter_*_array`,
// which records a borrowed pointer the caller must keep alive. That difference
// is the whole reason the C++ store needed its own ~~`seq_pool_`~~ — with the Rust
// store owning the elements, the pool goes too.

/// Declare a double-array parameter on this node, copying `len` elements.
///
/// `NROS_CPP_RET_FULL` when `len` exceeds the store's `MAX_ARRAY_LEN`.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`]; `data` must be valid for `len`
/// elements (it may be null when `len` is 0).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_declare_param_double_array(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    data: *const f64,
    len: usize,
) -> nros_cpp_ret_t {
    // issue 1679 -- the census hook, BEFORE the store's cfg split: a
    // declaration is recorded whatever this build compiled the store for.
    // Issue 2070 -- ONE value serves the hook and the store.
    let slice = unsafe { slice_or_empty(data, len) };
    let pv = slice.and_then(nros::ParameterValue::from_double_array);
    if let Some(n) = unsafe { census_name(node, name) }
        && let Some(v) = &pv
    {
        nros::census_hooks::on_param_declare(n, v);
    }
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        if slice.is_none() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let Some(pv) = &pv else {
            return NROS_CPP_RET_FULL;
        };
        declare_on_node(&mut ctx, id, name, pv)
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, data, len);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Declare an integer-array parameter on this node. See
/// [`nros_cpp_node_declare_param_double_array`].
///
/// # Safety
/// As [`nros_cpp_node_declare_param_double_array`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_declare_param_integer_array(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    data: *const i64,
    len: usize,
) -> nros_cpp_ret_t {
    // issue 1679 -- the census hook, BEFORE the store's cfg split: a
    // declaration is recorded whatever this build compiled the store for.
    // Issue 2070 -- ONE value serves the hook and the store.
    let slice = unsafe { slice_or_empty(data, len) };
    let pv = slice.and_then(nros::ParameterValue::from_integer_array);
    if let Some(n) = unsafe { census_name(node, name) }
        && let Some(v) = &pv
    {
        nros::census_hooks::on_param_declare(n, v);
    }
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        if slice.is_none() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let Some(pv) = &pv else {
            return NROS_CPP_RET_FULL;
        };
        declare_on_node(&mut ctx, id, name, pv)
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, data, len);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Declare a bool-array parameter on this node. See
/// [`nros_cpp_node_declare_param_double_array`].
///
/// # Safety
/// As [`nros_cpp_node_declare_param_double_array`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_declare_param_bool_array(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    data: *const bool,
    len: usize,
) -> nros_cpp_ret_t {
    // issue 1679 -- the census hook, BEFORE the store's cfg split: a
    // declaration is recorded whatever this build compiled the store for.
    // Issue 2070 -- ONE value serves the hook and the store.
    let slice = unsafe { slice_or_empty(data, len) };
    let pv = slice.and_then(nros::ParameterValue::from_bool_array);
    if let Some(n) = unsafe { census_name(node, name) }
        && let Some(v) = &pv
    {
        nros::census_hooks::on_param_declare(n, v);
    }
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        if slice.is_none() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let Some(pv) = &pv else {
            return NROS_CPP_RET_FULL;
        };
        declare_on_node(&mut ctx, id, name, pv)
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, data, len);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Declare a string-array parameter on this node, copying `len` NUL-terminated
/// elements.
///
/// `NROS_CPP_RET_FULL` when there are more elements than the store's
/// `MAX_STRING_ARRAY_LEN` or one element is longer than its
/// `MAX_STRING_VALUE_LEN`; `NROS_CPP_RET_INVALID_ARGUMENT` when an element
/// pointer is null or an element is not UTF-8. Nothing is ever truncated.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`]; `data` must be valid for `len`
/// pointers (it may be null when `len` is 0), each null or a valid
/// null-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_declare_param_string_array(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    data: *const *const c_char,
    len: usize,
) -> nros_cpp_ret_t {
    // GitHub #6955 -- the census hook, BEFORE the store's cfg split, as every
    // other declare (issue 1679); ONE value serves the hook and the store,
    // filled in place (GitHub #5774).
    let mut pv = nros::ParameterValue::NotSet;
    let rc = unsafe { string_array_from_c(&mut pv, data, len) };
    if rc == crate::NROS_CPP_RET_OK
        && let Some(n) = unsafe { census_name(node, name) }
    {
        nros::census_hooks::on_param_declare(n, &pv);
    }
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        if rc != crate::NROS_CPP_RET_OK {
            return rc;
        }
        declare_on_node(&mut ctx, id, name, &pv)
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, pv, rc);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// `len` C strings as one string-array value: `INVALID_ARGUMENT` for a null
/// pointer (array or element) or a non-UTF-8 element, `FULL` past the store's
/// element-count or element-length bound.
///
/// Every element is validated BEFORE any is copied, so a
/// malformed element is reported as such even when the array would also
/// overflow, and the store never sees a partially built value. An element is
/// read to its NUL with no length cap of its own (unlike `cstr_to_str`'s
/// 4096-byte guard): a long element is a value past the store's bound, which
/// is `FULL`, not a malformed argument.
///
/// # Safety
/// `data` must be valid for `len` pointers when `len != 0`; each must be null
/// or a valid null-terminated string.
// GitHub #6955 -- the one decoder both string-array entry points share.
// GitHub #5774 -- it fills the caller's value: returning one put the list and
// the value it moved into in one frame, 16,976 B on Cortex-M.
unsafe fn string_array_from_c(
    out: &mut nros::ParameterValue,
    data: *const *const c_char,
    len: usize,
) -> nros_cpp_ret_t {
    // SAFETY: a non-null element is a NUL-terminated string by this
    // function's contract.
    let element = |p: *const c_char| {
        (!p.is_null())
            .then(|| unsafe { core::ffi::CStr::from_ptr(p) }.to_str().ok())
            .flatten()
    };
    let Some(ptrs) = (unsafe { slice_or_empty(data, len) }) else {
        return crate::NROS_CPP_RET_INVALID_ARGUMENT;
    };
    if ptrs.iter().any(|&p| element(p).is_none()) {
        return crate::NROS_CPP_RET_INVALID_ARGUMENT;
    }
    if out.assign_string_array(ptrs.iter().map(|&p| element(p).unwrap_or_default())) {
        crate::NROS_CPP_RET_OK
    } else {
        crate::NROS_CPP_RET_FULL
    }
}

/// Copy a double-array parameter of this node into `out`, writing the element
/// count to `out_len`.
///
/// `NROS_CPP_RET_FULL` when the stored array is longer than `capacity` —
/// NOTHING is written in that case and `*out_len` carries the length the caller
/// would have needed. Truncating a weight matrix produces a plausible wrong
/// answer, which is worse than none.
///
/// # Safety
/// As [`nros_cpp_node_get_param_bool`]; `out` must be valid for `capacity`
/// elements and `out_len` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_param_double_array(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    out: *mut f64,
    capacity: usize,
    out_len: *mut usize,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        if out_len.is_null() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let (ctx, id, name) = node_param_prologue!(node, name);
        let Some(src) = ctx
            .executor
            .get_parameter_on(id, name)
            .and_then(|v| v.as_double_array())
        else {
            return NROS_CPP_RET_NOT_FOUND;
        };
        unsafe { copy_array_out(src, out, capacity, out_len) }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, out, capacity, out_len);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Copy an integer-array parameter of this node. See
/// [`nros_cpp_node_get_param_double_array`].
///
/// # Safety
/// As [`nros_cpp_node_get_param_double_array`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_param_integer_array(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    out: *mut i64,
    capacity: usize,
    out_len: *mut usize,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        if out_len.is_null() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let (ctx, id, name) = node_param_prologue!(node, name);
        let Some(src) = ctx
            .executor
            .get_parameter_on(id, name)
            .and_then(|v| v.as_integer_array())
        else {
            return NROS_CPP_RET_NOT_FOUND;
        };
        unsafe { copy_array_out(src, out, capacity, out_len) }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, out, capacity, out_len);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Copy a bool-array parameter of this node. See
/// [`nros_cpp_node_get_param_double_array`].
///
/// # Safety
/// As [`nros_cpp_node_get_param_double_array`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_param_bool_array(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    out: *mut bool,
    capacity: usize,
    out_len: *mut usize,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        if out_len.is_null() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let (ctx, id, name) = node_param_prologue!(node, name);
        let Some(src) = ctx
            .executor
            .get_parameter_on(id, name)
            .and_then(|v| v.as_bool_array())
        else {
            return NROS_CPP_RET_NOT_FOUND;
        };
        unsafe { copy_array_out(src, out, capacity, out_len) }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, out, capacity, out_len);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Copy a string-array parameter of this node into `out`, PACKED: each element
/// followed by its NUL, one after the other. `*out_count` receives the element
/// count and `*out_bytes` the bytes the packed form takes, NULs included.
///
/// `NROS_CPP_RET_FULL` when `capacity` is smaller than that — NOTHING is
/// written in that case, and both counts are still set, so a caller can ask
/// with `capacity` 0 first and size one buffer for the copy. The copy is a
/// single read of the store, so the elements always belong to one value.
/// `NROS_CPP_RET_NOT_FOUND` when the name is undeclared for this node or holds
/// another type.
///
/// # Safety
/// As [`nros_cpp_node_get_param_bool`]; `out` must be valid for `capacity`
/// bytes, and `out_count` / `out_bytes` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_param_string_array(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    out: *mut c_char,
    capacity: usize,
    out_count: *mut usize,
    out_bytes: *mut usize,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        if out_count.is_null() || out_bytes.is_null() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let (ctx, id, name) = node_param_prologue!(node, name);
        let Some(ParameterValue::StringArray(src)) = ctx.executor.get_parameter_on(id, name) else {
            return NROS_CPP_RET_NOT_FOUND;
        };
        let needed: usize = src.iter().map(|s| s.len() + 1).sum();
        unsafe {
            *out_count = src.len();
            *out_bytes = needed;
        }
        if needed > capacity {
            return NROS_CPP_RET_FULL;
        }
        if needed == 0 {
            return NROS_CPP_RET_OK;
        }
        if out.is_null() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let mut at = 0usize;
        for s in src.iter() {
            // SAFETY: `at + s.len() + 1 <= needed <= capacity`, and `out` is
            // valid for `capacity` bytes by this function's contract.
            unsafe {
                core::ptr::copy_nonoverlapping(s.as_ptr().cast::<c_char>(), out.add(at), s.len());
                *out.add(at + s.len()) = 0;
            }
            at += s.len() + 1;
        }
        NROS_CPP_RET_OK
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, out, capacity, out_count, out_bytes);
        NROS_CPP_RET_UNSUPPORTED
    }
}

// --- array setters ----------------------------------------------------------
//
// phase-426 W4 -- the declare/get pair above landed without a setter, so a
// declared array parameter could be written from the WIRE (`ros2 param set`
// reaches `ParameterServer::apply` like any other value) and from nowhere in
// C++. `nros::ParameterServer<Cap>::set_parameter(name, Seq<T, N>)` could,
// which made deleting that class a capability loss rather than a move -- the
// exact shape W4's "do not delete a store before its replacement exists"
// ordering rule exists to prevent. These are the replacement.
//
// They route through `set_parameter_on`, i.e. `ParameterServer::apply`, so the
// read-only / type / range / undeclared verdicts are the ones a remote set
// gets. `declare_*_array` above does NOT: a declare is the thing that creates
// the slot.

/// Set a declared double-array parameter on this node, copying `len` elements.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_double_array`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_set_param_double_array(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    data: *const f64,
    len: usize,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        let Some(slice) = (unsafe { slice_or_empty(data, len) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        // Issue 2104 -- bound once and lent: `let Some(pv) = f() else` moves
        // the value out of its `Option`, a second ~8 KiB copy in this frame.
        let pv = ParameterValue::from_double_array(slice);
        let Some(pv) = &pv else {
            return NROS_CPP_RET_FULL;
        };
        set_on_node(&mut ctx, id, name, pv)
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, data, len);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Set a declared integer-array parameter on this node. See
/// [`nros_cpp_node_set_param_double_array`].
///
/// # Safety
/// As [`nros_cpp_node_declare_param_double_array`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_set_param_integer_array(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    data: *const i64,
    len: usize,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        let Some(slice) = (unsafe { slice_or_empty(data, len) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        // Issue 2104 -- bound once and lent: `let Some(pv) = f() else` moves
        // the value out of its `Option`, a second ~8 KiB copy in this frame.
        let pv = ParameterValue::from_integer_array(slice);
        let Some(pv) = &pv else {
            return NROS_CPP_RET_FULL;
        };
        set_on_node(&mut ctx, id, name, pv)
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, data, len);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Set a declared bool-array parameter on this node. See
/// [`nros_cpp_node_set_param_double_array`].
///
/// # Safety
/// As [`nros_cpp_node_declare_param_double_array`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_set_param_bool_array(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    data: *const bool,
    len: usize,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        let Some(slice) = (unsafe { slice_or_empty(data, len) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        // Issue 2104 -- bound once and lent: `let Some(pv) = f() else` moves
        // the value out of its `Option`, a second ~8 KiB copy in this frame.
        let pv = ParameterValue::from_bool_array(slice);
        let Some(pv) = &pv else {
            return NROS_CPP_RET_FULL;
        };
        set_on_node(&mut ctx, id, name, pv)
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, data, len);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Set a declared string-array parameter on this node, copying `len`
/// NUL-terminated elements. The bounds and refusals are those of
/// [`nros_cpp_node_declare_param_string_array`].
///
/// # Safety
/// As [`nros_cpp_node_declare_param_string_array`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_set_param_string_array(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    data: *const *const c_char,
    len: usize,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        // Issue 2104 -- bound once and lent, as the numeric setters do;
        // filled in place (GitHub #5774).
        let mut pv = nros::ParameterValue::NotSet;
        match unsafe { string_array_from_c(&mut pv, data, len) } {
            crate::NROS_CPP_RET_OK => set_on_node(&mut ctx, id, name, &pv),
            code => code,
        }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, data, len);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Borrow `len` elements from `data`, tolerating a null pointer at `len == 0`.
///
/// An empty `std::vector` yields `data() == nullptr` on some implementations,
/// and `core::slice::from_raw_parts` requires a non-null, aligned pointer even
/// for a zero length — so the empty case cannot go through it.
///
/// # Safety
/// `data` must be valid for `len` elements when `len != 0`.
///
/// Issue 1679 -- ungated: the census hook ahead of every array declare's cfg
/// split names it in every build (and, without `metadata-mode`, never reaches
/// it).
unsafe fn slice_or_empty<'a, T>(data: *const T, len: usize) -> Option<&'a [T]> {
    if len == 0 {
        return Some(&[]);
    }
    if data.is_null() {
        return None;
    }
    Some(unsafe { core::slice::from_raw_parts(data, len) })
}

/// Copy `src` into `out`, or refuse if it does not fit. `*out_len` always
/// receives `src.len()`, so a `FULL` caller can size a second attempt.
///
/// # Safety
/// `out` must be valid for `capacity` elements; `out_len` must be writable.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
unsafe fn copy_array_out<T: Copy>(
    src: &[T],
    out: *mut T,
    capacity: usize,
    out_len: *mut usize,
) -> nros_cpp_ret_t {
    unsafe { *out_len = src.len() };
    if src.len() > capacity {
        return NROS_CPP_RET_FULL;
    }
    if src.is_empty() {
        return NROS_CPP_RET_OK;
    }
    if out.is_null() {
        return NROS_CPP_RET_INVALID_ARGUMENT;
    }
    unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), out, src.len()) };
    NROS_CPP_RET_OK
}

// ============================================================================
// phase-417 W4.a — descriptors, undeclare, listing and the on-set hook
// ============================================================================
//
// C++ had none of it: no descriptor type and no way to attach one, no
// `undeclare_parameter`, no type accessor, no `list_parameters`, and no
// accept/reject hook. Every entry point below forwards to the executor's
// `nros_params::ParameterServer` — the ONE store — exactly as its neighbours
// above do, and keeps no state of its own.
//
// ## How a descriptor crosses this boundary without allocating
//
// Text goes IN as a borrowed `const char*` and comes back OUT in a
// caller-owned `char*` of stated capacity. The scalars are out-params, each
// NULLable. There is no descriptor STRUCT: one would either carry pointers
// into the store (a borrow a C++ caller cannot honour) or an inline buffer,
// which would put `NROS_PARAMS_MAX_DESCRIPTION_BYTES` into the ABI and make a
// build knob a layout — and `check-cpp-capability-layout`'s rule is that a
// probe may gate a METHOD, never a `sizeof`.
//
// The one struct here, [`nros_cpp_param_write_t`], is the PROPOSED WRITE a
// hook sees, not a descriptor. It is `#[repr(C)]` and cbindgen emits it into
// `nros_cpp_ffi.h`, so it is generated rather than hand-mirrored — the
// `check-ffi-struct-mirrors` class cannot arise from it.

/// The proposed write an on-set-parameters callback sees.
///
/// rclcpp hands the callback a `std::vector<rclcpp::Parameter>`;
/// `rclcpp::Parameter` is a generated message value object we do not have
/// (`cpp:Parameter` is ledgered `declined`) and the vector needs an allocator.
/// This is the same information as one element of that vector, flattened into
/// scalars a freestanding C++ TU can read.
///
/// `string_value` is NULL unless `param_type` is the string code, and it
/// points at a buffer that lives only for the duration of the call.
///
/// A byte, bool, integer or double ARRAY arrives through the matching
/// `*_array` pointer plus `array_len`; the other pointers are
/// NULL. The elements are the proposed value the store is validating, borrowed
/// for the call only, exactly like `string_value`. A STRING array still
/// arrives as its `param_type` with every value field zeroed: the store holds
/// it as fixed-capacity strings, not as NUL-terminated pointers, so there is
/// nothing to borrow.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct nros_cpp_param_write_t {
    /// The parameter's name, null-terminated. Valid for the call only.
    pub name: *const c_char,
    /// `rcl_interfaces/msg/ParameterType` code — see `nros::param_type`.
    pub param_type: i32,
    /// The proposed value when `param_type` is the bool code.
    pub bool_value: bool,
    /// The proposed value when `param_type` is the integer code.
    pub integer_value: i64,
    /// The proposed value when `param_type` is the double code.
    pub double_value: f64,
    /// The proposed value when `param_type` is the string code; else NULL.
    pub string_value: *const c_char,
    /// The proposed elements when `param_type` is the byte-array code; else
    /// NULL. `array_len` elements, valid for the call only.
    pub byte_array: *const u8,
    /// The proposed elements when `param_type` is the bool-array code; else
    /// NULL.
    pub bool_array: *const bool,
    /// The proposed elements when `param_type` is the integer-array code;
    /// else NULL.
    pub integer_array: *const i64,
    /// The proposed elements when `param_type` is the double-array code;
    /// else NULL.
    pub double_array: *const f64,
    /// The element count behind whichever `*_array` pointer is non-NULL; 0
    /// otherwise.
    pub array_len: usize,
}

/// An accept/reject hook. `false` REFUSES the write — rclcpp's
/// `add_on_set_parameters_callback` contract.
pub type nros_cpp_param_callback_t = Option<
    unsafe extern "C" fn(write: *const nros_cpp_param_write_t, context: *mut c_void) -> bool,
>;

#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
fn param_type_code(t: nros_node::ParameterType) -> i32 {
    use nros_node::ParameterType as P;
    match t {
        P::NotSet => 0,
        P::Bool => 1,
        P::Integer => 2,
        P::Double => 3,
        P::String => 4,
        P::ByteArray => 5,
        P::BoolArray => 6,
        P::IntegerArray => 7,
        P::DoubleArray => 8,
        P::StringArray => 9,
    }
}

/// Copy `src` into a caller buffer, truncating at a UTF-8 boundary.
///
/// Descriptor PROSE truncates where a string VALUE refuses: a prefix of a
/// description is still usable, and `NROS_CPP_RET_FULL` says it is a prefix.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
unsafe fn str_out_truncating(src: &str, dst: *mut c_char, max_len: usize) -> nros_cpp_ret_t {
    if dst.is_null() || max_len == 0 {
        return NROS_CPP_RET_FULL;
    }
    let bytes = src.as_bytes();
    let mut cut = bytes.len().min(max_len - 1);
    while !src.is_char_boundary(cut) {
        cut -= 1;
    }
    for (i, &b) in bytes[..cut].iter().enumerate() {
        unsafe { *dst.add(i) = b as c_char };
    }
    unsafe { *dst.add(cut) = 0 };
    if cut < bytes.len() {
        NROS_CPP_RET_FULL
    } else {
        NROS_CPP_RET_OK
    }
}

/// Attach a description and free-text constraints to a declared parameter —
/// rclc's `rclc_add_parameter_description`, reachable from C++.
///
/// Either text may be NULL, meaning "clear it".
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`]; the texts must be null or valid
/// null-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_add_param_description(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    description: *const c_char,
    additional_constraints: *const c_char,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        let d = if description.is_null() {
            Some("")
        } else {
            unsafe { cstr_to_str(description) }
        };
        let c = if additional_constraints.is_null() {
            Some("")
        } else {
            unsafe { cstr_to_str(additional_constraints) }
        };
        let (Some(d), Some(c)) = (d, c) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        if ctx.executor.set_parameter_description_on(id, name, d, c) {
            NROS_CPP_RET_OK
        } else {
            NROS_CPP_RET_NOT_FOUND
        }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, description, additional_constraints);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Mark a declared parameter read-only — rclc's
/// `rclc_set_parameter_read_only`. Every later write is refused.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_set_param_read_only(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    read_only: bool,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        if ctx.executor.set_parameter_read_only_on(id, name, read_only) {
            NROS_CPP_RET_OK
        } else {
            NROS_CPP_RET_NOT_FOUND
        }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, read_only);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Attach an integer range — rclc's `rclc_add_parameter_constraint_integer`.
///
/// `NROS_CPP_RET_INVALID_ARGUMENT` for an ill-formed range, or one the
/// parameter's CURRENT value does not satisfy.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_add_param_constraint_integer(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    from_value: i64,
    to_value: i64,
    step: i64,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        if ctx
            .executor
            .set_parameter_integer_range_on(id, name, from_value, to_value, step)
        {
            NROS_CPP_RET_OK
        } else {
            NROS_CPP_RET_INVALID_ARGUMENT
        }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, from_value, to_value, step);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Attach a floating-point range — rclc's
/// `rclc_add_parameter_constraint_double`. See
/// [`nros_cpp_node_add_param_constraint_integer`].
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_add_param_constraint_double(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    from_value: f64,
    to_value: f64,
    step: f64,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        if ctx
            .executor
            .set_parameter_float_range_on(id, name, from_value, to_value, step)
        {
            NROS_CPP_RET_OK
        } else {
            NROS_CPP_RET_INVALID_ARGUMENT
        }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, from_value, to_value, step);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Undeclare a parameter — rclcpp's `undeclare_parameter`. The slot is freed
/// for a later declaration.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_undeclare_param(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (mut ctx, id, name) = node_param_prologue!(node, name);
        if ctx.executor.undeclare_parameter_on(id, name) {
            flush_events(&mut ctx);
            NROS_CPP_RET_OK
        } else {
            NROS_CPP_RET_NOT_FOUND
        }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// The declared TYPE of a parameter — rclcpp's `get_parameter_types`, one name
/// at a time.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`]; `out_type` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_param_type(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    out_type: *mut i32,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (ctx, id, name) = node_param_prologue!(node, name);
        if out_type.is_null() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        match ctx.executor.get_parameter_type_on(id, name) {
            Some(t) => {
                unsafe { *out_type = param_type_code(t) };
                NROS_CPP_RET_OK
            }
            None => NROS_CPP_RET_NOT_FOUND,
        }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, out_type);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Read a declared parameter's descriptor into caller-owned storage —
/// rclcpp's `describe_parameter`.
///
/// Any out-param may be NULL. A parameter declared with no descriptor answers
/// OK with the defaults, because that IS its description — the same answer
/// `~/describe_parameters` gives. `NROS_CPP_RET_FULL` when a text buffer was
/// too small; the text is still written, truncated and null-terminated.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`]; each non-null out-param must be
/// writable for the length given.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_describe_param(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    out_description: *mut c_char,
    description_len: usize,
    out_constraints: *mut c_char,
    constraints_len: usize,
    out_read_only: *mut bool,
    out_type: *mut i32,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (ctx, id, name) = node_param_prologue!(node, name);
        let Some(stored_type) = ctx.executor.get_parameter_type_on(id, name) else {
            return NROS_CPP_RET_NOT_FOUND;
        };
        let desc = ctx.executor.describe_parameter_on(id, name);
        let mut ret = NROS_CPP_RET_OK;
        if !out_type.is_null() {
            unsafe {
                *out_type = param_type_code(desc.map(|d| d.param_type).unwrap_or(stored_type))
            };
        }
        if !out_read_only.is_null() {
            unsafe { *out_read_only = desc.map(|d| d.read_only).unwrap_or(false) };
        }
        if !out_description.is_null()
            && unsafe {
                str_out_truncating(
                    desc.map(|d| d.description.as_str()).unwrap_or(""),
                    out_description,
                    description_len,
                )
            } == NROS_CPP_RET_FULL
        {
            ret = NROS_CPP_RET_FULL;
        }
        if !out_constraints.is_null()
            && unsafe {
                str_out_truncating(
                    desc.map(|d| d.additional_constraints.as_str())
                        .unwrap_or(""),
                    out_constraints,
                    constraints_len,
                )
            } == NROS_CPP_RET_FULL
        {
            ret = NROS_CPP_RET_FULL;
        }
        ret
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (
            node,
            name,
            out_description,
            description_len,
            out_constraints,
            constraints_len,
            out_read_only,
            out_type,
        );
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// The integer range attached to a parameter.
///
/// `NROS_CPP_RET_NOT_FOUND` when the parameter is undeclared OR carries no
/// integer range: both are the same answer to "what may I write".
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`]; each non-null out-param must be
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_param_integer_range(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    out_from: *mut i64,
    out_to: *mut i64,
    out_step: *mut i64,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (ctx, id, name) = node_param_prologue!(node, name);
        let Some(nros_node::ParameterRange::Integer(r)) = ctx
            .executor
            .describe_parameter_on(id, name)
            .map(|d| d.range)
        else {
            return NROS_CPP_RET_NOT_FOUND;
        };
        unsafe {
            if !out_from.is_null() {
                *out_from = r.min;
            }
            if !out_to.is_null() {
                *out_to = r.max;
            }
            if !out_step.is_null() {
                *out_step = r.step;
            }
        }
        NROS_CPP_RET_OK
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, out_from, out_to, out_step);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// The floating-point range attached to a parameter. See
/// [`nros_cpp_node_get_param_integer_range`].
///
/// # Safety
/// As [`nros_cpp_node_get_param_integer_range`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_get_param_double_range(
    node: *const crate::nros_cpp_node_t,
    name: *const c_char,
    out_from: *mut f64,
    out_to: *mut f64,
    out_step: *mut f64,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let (ctx, id, name) = node_param_prologue!(node, name);
        let Some(nros_node::ParameterRange::FloatingPoint(r)) = ctx
            .executor
            .describe_parameter_on(id, name)
            .map(|d| d.range)
        else {
            return NROS_CPP_RET_NOT_FOUND;
        };
        unsafe {
            if !out_from.is_null() {
                *out_from = r.min;
            }
            if !out_to.is_null() {
                *out_to = r.max;
            }
            if !out_step.is_null() {
                *out_step = r.step;
            }
        }
        NROS_CPP_RET_OK
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, name, out_from, out_to, out_step);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Enumerate this node's declared parameter names, prefix-filtered —
/// rclcpp's `list_parameters`.
///
/// Names land in a caller-owned RECTANGLE (`max_names` rows of `name_stride`
/// bytes) because a list of strings cannot cross this boundary any other way
/// without an allocator. `*out_count` always receives the TOTAL that matched,
/// so the "ask for the size, then read" shape works with `max_names` 0.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`]; `out_names` must be writable for
/// `max_names * name_stride` bytes when `max_names` is non-zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_list_params(
    node: *const crate::nros_cpp_node_t,
    prefix: *const c_char,
    out_names: *mut c_char,
    name_stride: usize,
    max_names: usize,
    out_count: *mut usize,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let Some((mut ctx_ref, id)) = (unsafe { node_param_target(node) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        let ctx: &mut crate::CppContext = &mut ctx_ref;
        let p = if prefix.is_null() {
            Some("")
        } else {
            unsafe { cstr_to_str(prefix) }
        };
        let Some(p) = p else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        if max_names > 0 && (out_names.is_null() || name_stride == 0) {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let mut total = 0usize;
        let mut ret = NROS_CPP_RET_OK;
        for name in ctx.executor.list_parameters_on(id, p) {
            if total < max_names {
                let row = unsafe { out_names.add(total * name_stride) };
                if unsafe { str_out_truncating(name, row, name_stride) } == NROS_CPP_RET_FULL {
                    ret = NROS_CPP_RET_FULL;
                }
            }
            total += 1;
        }
        if total > max_names {
            ret = NROS_CPP_RET_FULL;
        }
        if !out_count.is_null() {
            unsafe { *out_count = total };
        }
        ret
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, prefix, out_names, name_stride, max_names, out_count);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Enumerate the `-p` / `--params-file` overrides that apply to this node —
/// rclcpp's `NodeParametersInterface::get_parameter_overrides()`.
///
/// `callback` runs once per overridden name, synchronously, with the name and
/// the typed value as an on-set hook sees a write: the last override of a
/// name wins, and each text is typed as a declaration with no default types
/// it (`Executor::argv_param_overrides_on`). The pointers are valid for the
/// call only. The callback's return value is ignored. `*out_count` receives
/// the number listed.
///
/// An image built without `alloc` has no argv overrides to list,
/// so it lists none and returns OK.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`]; `callback` must be a valid
/// function pointer or NULL (count only), and `context` is passed through.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_list_param_overrides(
    node: *const crate::nros_cpp_node_t,
    callback: nros_cpp_param_callback_t,
    context: *mut c_void,
    out_count: *mut usize,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let Some((ctx_ref, id)) = (unsafe { node_param_target(node) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        let ctx: &crate::CppContext = &ctx_ref;
        #[cfg(feature = "alloc")]
        let total = ctx
            .executor
            .for_each_argv_param_override_on(id, |name, value| {
                if let Some(cb) = callback {
                    // SAFETY: the caller promised a valid function pointer.
                    let _ = with_param_write(name, value, |w| unsafe { cb(w, context) });
                }
            });
        #[cfg(not(feature = "alloc"))]
        let total = 0usize;
        #[cfg(not(feature = "alloc"))]
        let _ = (ctx, id, callback, context);
        if !out_count.is_null() {
            unsafe { *out_count = total };
        }
        NROS_CPP_RET_OK
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, callback, context, out_count);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// The Rust-side hook the store calls, which unpacks `OnSetContext` back into
/// the C++ function pointer and the user's `void*` and builds the
/// [`nros_cpp_param_write_t`] on the STACK for the synchronous call.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
fn cpp_on_set_trampoline(
    _node: nros_node::ParameterNodeKey,
    name: &str,
    _old: Option<&nros_node::ParameterValue>,
    new: Option<&nros_node::ParameterValue>,
    ctx: nros_node::OnSetContext,
) -> bool {
    // rclcpp's hook sees only the proposed value. `new` is `None` only for an
    // rclc-style delete (phase-491 W2), which a C++ node never enables.
    let Some(value) = new else {
        return true;
    };
    if ctx.b == 0 {
        return true;
    }
    type RawCb = unsafe extern "C" fn(*const nros_cpp_param_write_t, *mut c_void) -> bool;
    // SAFETY: `b` is the non-null function pointer the caller handed to
    // `nros_cpp_node_add_on_set_params_callback`, cast to `usize` on the way
    // in. Nothing else writes this slot.
    let cb: RawCb = unsafe { core::mem::transmute::<usize, RawCb>(ctx.b) };

    // SAFETY: the caller promised a valid function pointer and a context that
    // outlives the registration.
    with_param_write(name, value, |write| unsafe {
        cb(write, ctx.a as *mut c_void)
    })
}

/// `name` and `value` as the [`nros_cpp_param_write_t`] a C++ callback
/// reads, built on the STACK and handed to `f` for the duration of the call.
///
/// Shared by the on-set hook and the override listing (issue 2057), so the two
/// cannot disagree about how a value crosses the boundary.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
fn with_param_write<R>(
    name: &str,
    value: &nros_node::ParameterValue,
    f: impl FnOnce(&nros_cpp_param_write_t) -> R,
) -> R {
    // The name and any string value must be NUL-terminated for C++; the store
    // holds `&str`. Both buffers are LOCALS, which is what makes this
    // allocation-free — the callback is synchronous and the doc says the
    // pointers are valid for the call only.
    let mut name_buf = [0u8; NROS_CPP_PARAM_TEXT_BUF];
    let n = name.len().min(NROS_CPP_PARAM_TEXT_BUF - 1);
    name_buf[..n].copy_from_slice(&name.as_bytes()[..n]);

    let mut value_buf = [0u8; NROS_CPP_PARAM_TEXT_BUF];
    let string_value = match value.as_string() {
        Some(sv) => {
            let n = sv.len().min(NROS_CPP_PARAM_TEXT_BUF - 1);
            value_buf[..n].copy_from_slice(&sv.as_bytes()[..n]);
            value_buf.as_ptr().cast::<c_char>()
        }
        None => core::ptr::null(),
    };

    let write = nros_cpp_param_write_t {
        name: name_buf.as_ptr().cast::<c_char>(),
        param_type: param_type_code(value.param_type()),
        bool_value: value.as_bool().unwrap_or(false),
        integer_value: value.as_integer().unwrap_or(0),
        double_value: value.as_double().unwrap_or(0.0),
        string_value,
        byte_array: value
            .as_byte_array()
            .map_or(core::ptr::null(), <[u8]>::as_ptr),
        bool_array: value
            .as_bool_array()
            .map_or(core::ptr::null(), <[bool]>::as_ptr),
        integer_array: value
            .as_integer_array()
            .map_or(core::ptr::null(), <[i64]>::as_ptr),
        double_array: value
            .as_double_array()
            .map_or(core::ptr::null(), <[f64]>::as_ptr),
        array_len: value
            .as_byte_array()
            .map(<[u8]>::len)
            .or_else(|| value.as_bool_array().map(<[bool]>::len))
            .or_else(|| value.as_integer_array().map(<[i64]>::len))
            .or_else(|| value.as_double_array().map(<[f64]>::len))
            .unwrap_or(0),
    };
    f(&write)
}

/// The stack buffer the trampoline NUL-terminates a name or a string value
/// into.
///
/// The store's own bounds are `NROS_PARAMS_MAX_NAME_BYTES` (64) and
/// `NROS_PARAMS_MAX_STRING_VALUE_BYTES` (256) and this crate cannot see either, so this
/// is the one number that covers both. It sizes two LOCALS in one function and
/// no member anywhere, so it cannot move a layout — the same reasoning
/// `NROS_NODE_PARAM_STRING_BUF` carries one header over. A longer name or
/// value reaches the hook TRUNCATED; the hook is an accept/reject vote on a
/// VALUE the store has already type- and range-checked, and the untruncated
/// value is one `get_parameter` away.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
const NROS_CPP_PARAM_TEXT_BUF: usize = 256;

/// Register an accept/reject hook for writes to this node — rclcpp's
/// `add_on_set_parameters_callback`.
///
/// The hook runs on every write that reaches the store, local or over
/// `~/set_parameters`, and runs AFTER the store's own read-only / type / range
/// rules, so it never sees a write those already refused.
///
/// `NROS_CPP_RET_FULL` when the store's on-set slots are all taken — a
/// refusal, never a silent eviction. `out_handle` receives the token
/// [`nros_cpp_node_remove_on_set_params_callback`] takes.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`]; `callback` must be a valid
/// function pointer and `context` must outlive the registration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_add_on_set_params_callback(
    node: *const crate::nros_cpp_node_t,
    callback: nros_cpp_param_callback_t,
    context: *mut c_void,
    out_handle: *mut u16,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let Some((mut ctx_ref, id)) = (unsafe { node_param_target(node) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        let ctx: &mut crate::CppContext = &mut ctx_ref;
        let Some(cb) = callback else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        let payload = nros_node::OnSetContext::pair(context as usize, cb as usize);
        match ctx
            .executor
            .add_on_set_parameters_callback_on(id, cpp_on_set_trampoline, payload)
        {
            Some(handle) => {
                if !out_handle.is_null() {
                    unsafe { *out_handle = handle.raw() };
                }
                NROS_CPP_RET_OK
            }
            None => NROS_CPP_RET_FULL,
        }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, callback, context, out_handle);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// Unregister a hook — rclcpp's `remove_on_set_parameters_callback`.
///
/// # Safety
/// As [`nros_cpp_node_declare_param_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_remove_on_set_params_callback(
    node: *const crate::nros_cpp_node_t,
    handle: u16,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let Some((mut ctx_ref, _id)) = (unsafe { node_param_target(node) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        let ctx: &mut crate::CppContext = &mut ctx_ref;
        if ctx
            .executor
            .remove_on_set_parameters_callback(nros_node::OnSetParameterHandle::from_raw(handle))
        {
            NROS_CPP_RET_OK
        } else {
            NROS_CPP_RET_NOT_FOUND
        }
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, handle);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// All-or-nothing multi-set — rclcpp's `set_parameters_atomically`.
///
/// We SERVED `~/set_parameters_atomically` and offered it in no language, so
/// the only way to reach our own atomic set was over the wire. `writes` reuses
/// [`nros_cpp_param_write_t`], which is already a name plus a tagged value.
///
/// Nothing is written unless every element passes. A byte, bool, integer or
/// double array is read from its `*_array` pointer and `array_len`; a string
/// array is refused (`NROS_CPP_RET_INVALID_ARGUMENT`), because the struct
/// cannot carry one and silently dropping it would make an "atomic" batch
/// partial.
///
/// # Safety
/// `node` as [`nros_cpp_node_declare_param_bool`]; `writes` must point to
/// `count` initialised elements whose `name` / `string_value` are valid
/// null-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_cpp_node_set_params_atomically(
    node: *const crate::nros_cpp_node_t,
    writes: *const nros_cpp_param_write_t,
    count: usize,
) -> nros_cpp_ret_t {
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    {
        let Some((mut ctx_ref, id)) = (unsafe { node_param_target(node) }) else {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        };
        let ctx: &mut crate::CppContext = &mut ctx_ref;
        if count == 0 {
            return NROS_CPP_RET_OK;
        }
        if writes.is_null() {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        let items = unsafe { core::slice::from_raw_parts(writes, count) };
        // A name that is not readable refuses the whole batch, rather than
        // being skipped: a partial "atomic" set is the one outcome this verb
        // must not have.
        if items
            .iter()
            .any(|w| unsafe { cstr_to_str(w.name) }.is_none())
        {
            return NROS_CPP_RET_INVALID_ARGUMENT;
        }
        // Issue 2104 -- each element is written IN PLACE into the store's one
        // scratch value. Built here and handed out through an iterator, each
        // was a ~8 KiB value in the closure's frame and again in this one
        // (25 KiB on Cortex-M3).
        let verdict = ctx
            .executor
            .set_parameters_atomically_with_on(id, count, |i, slot| {
                let w = &items[i];
                let name = unsafe { cstr_to_str(w.name) }?;
                let filled = match w.param_type {
                    1 => {
                        *slot = nros_node::ParameterValue::Bool(w.bool_value);
                        true
                    }
                    2 => {
                        *slot = nros_node::ParameterValue::Integer(w.integer_value);
                        true
                    }
                    3 => {
                        *slot = nros_node::ParameterValue::Double(w.double_value);
                        true
                    }
                    4 => slot.assign_string(unsafe { cstr_to_str(w.string_value)? }),
                    5 => slot.assign_byte_array(unsafe { array_arg(w.byte_array, w.array_len)? }),
                    6 => slot.assign_bool_array(unsafe { array_arg(w.bool_array, w.array_len)? }),
                    7 => slot
                        .assign_integer_array(unsafe { array_arg(w.integer_array, w.array_len)? }),
                    8 => {
                        slot.assign_double_array(unsafe { array_arg(w.double_array, w.array_len)? })
                    }
                    _ => false,
                };
                filled.then_some(name)
            });
        let r = set_result_to_ret(verdict);
        flush_events(ctx);
        r
    }
    #[cfg(not(all(feature = "param-store", feature = "rmw-cffi")))]
    {
        let _ = (node, writes, count);
        NROS_CPP_RET_UNSUPPORTED
    }
}

/// The elements a C++ write names, or `None` for a NULL pointer with a
/// non-zero length. An empty array may arrive as NULL.
///
/// # Safety
/// A non-NULL `ptr` must point to `len` initialised elements.
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
unsafe fn array_arg<'a, T>(ptr: *const T, len: usize) -> Option<&'a [T]> {
    if len == 0 {
        return Some(&[]);
    }
    if ptr.is_null() {
        return None;
    }
    Some(unsafe { core::slice::from_raw_parts(ptr, len) })
}

#[cfg(test)]
#[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
mod tests {
    use core::ptr;

    use super::*;

    /// `ParameterValue` has no `PartialEq` (`nros-params/src/types.rs:127`
    /// derives `Debug, Clone, Default` and nothing else), so the assertions in
    /// this module were written as `assert_eq!` and NEVER COMPILED — every one
    /// of them is `binary operation == cannot be applied`.
    ///
    /// They went unnoticed because no lane builds them: the whole module is
    /// behind `param-store + rmw-cffi`, and `just test-unit` runs
    /// `cargo nextest --workspace` with NO features, so `nros-cpp`'s lib test
    /// target is compiled with the cfg OFF. A test nothing compiles is the
    /// `check-no-vacuous-tests` class one level down — it reads as coverage and
    /// asserts nothing — so phase-426 W4 fixed the assertions rather than
    /// leaving them beside new ones that do run.
    ///
    /// Comparing through this helper rather than adding a `PartialEq` derive:
    /// the derive would be public API on a type with a wildcard ledger row, and
    /// a test's convenience is not a reason to widen a surface.
    fn same_value(a: &ParameterValue, b: &ParameterValue) -> bool {
        match (a, b) {
            (ParameterValue::NotSet, ParameterValue::NotSet) => true,
            (ParameterValue::Bool(x), ParameterValue::Bool(y)) => x == y,
            (ParameterValue::Integer(x), ParameterValue::Integer(y)) => x == y,
            (ParameterValue::Double(x), ParameterValue::Double(y)) => x == y,
            (ParameterValue::String(x), ParameterValue::String(y)) => x == y,
            (ParameterValue::BoolArray(x), ParameterValue::BoolArray(y)) => x == y,
            (ParameterValue::IntegerArray(x), ParameterValue::IntegerArray(y)) => x == y,
            (ParameterValue::DoubleArray(x), ParameterValue::DoubleArray(y)) => x == y,
            (ParameterValue::StringArray(x), ParameterValue::StringArray(y)) => x == y,
            _ => false,
        }
    }

    macro_rules! assert_value_eq {
        ($a:expr, $b:expr) => {{
            let a = $a;
            let b = $b;
            assert!(same_value(&a, &b), "{:?} != {:?}", a, b);
        }};
    }

    /// Null-pointer guard: every shim fn returns INVALID_ARGUMENT for a null executor.
    #[test]
    fn null_executor_returns_invalid_argument() {
        // Gated like the function itself: `param-store` alone builds this
        // module and has no service surface to register.
        #[cfg(all(feature = "param-services", feature = "rmw-cffi"))]
        {
            let ret = unsafe { nros_cpp_register_parameter_services(ptr::null_mut()) };
            assert_eq!(ret, NROS_CPP_RET_INVALID_ARGUMENT);
        }
        let name = c"p";
        let val = c"v";
        let ret =
            unsafe { nros_cpp_declare_param(ptr::null_mut(), 0, name.as_ptr(), val.as_ptr()) };
        assert_eq!(ret, NROS_CPP_RET_INVALID_ARGUMENT);
    }

    /// Issue 2638 -- the seed reads the build's baked text: scalars infer
    /// as they always did, and a flow list is an ARRAY of its element type
    /// (it used to arrive as one comma-joined string).
    #[cfg(all(feature = "param-store", feature = "rmw-cffi"))]
    #[test]
    fn a_seed_text_types_scalars_and_lists() {
        fn read(text: &str) -> ParameterValue {
            let mut v = ParameterValue::NotSet;
            v.assign_launch_text(text).unwrap();
            v
        }
        assert_value_eq!(read("true"), ParameterValue::from_bool(true));
        assert_value_eq!(read("FALSE"), ParameterValue::from_bool(false));
        assert_value_eq!(read("-7"), ParameterValue::from_integer(-7));
        assert_value_eq!(read("2.5"), ParameterValue::from_double(2.5));
        assert_value_eq!(read("hello"), ParameterValue::from_string("hello").unwrap());
        assert_value_eq!(
            read("[40.0, 50.0, 60.0]"),
            ParameterValue::from_double_array(&[40.0, 50.0, 60.0]).unwrap()
        );
        assert_value_eq!(
            read("[1, 2]"),
            ParameterValue::from_integer_array(&[1, 2]).unwrap()
        );
        assert_value_eq!(
            read("[true, false]"),
            ParameterValue::from_bool_array(&[true, false]).unwrap()
        );
        // GitHub #6955 -- a YAML list of names (a plugin list) is a string
        // array, which the C++ facade now declares and reads.
        assert_value_eq!(
            read("[stop, comfortable]"),
            ParameterValue::from_string_array(["stop", "comfortable"]).unwrap()
        );
    }

    // --- phase-426 W4 -------------------------------------------------------

    /// A node handle that is null, or whose executor pointer is not one of ours,
    /// must never reach a store. INVALID_ARGUMENT rather than a default: writing
    /// through an untagged pointer is issue 0436's memory corruption, and
    /// GUESSING `NodeId::PRIMARY` for a handle carrying no node would write some
    /// other node's parameters.
    #[test]
    fn a_bad_node_handle_reaches_no_store() {
        let name = c"rate";
        let value = c"5";

        assert_eq!(
            unsafe { nros_cpp_node_declare_param_double(ptr::null(), name.as_ptr(), 1.0) },
            NROS_CPP_RET_INVALID_ARGUMENT
        );
        assert_eq!(
            unsafe { nros_cpp_node_set_param_integer(ptr::null(), name.as_ptr(), 1) },
            NROS_CPP_RET_INVALID_ARGUMENT
        );
        let mut out = 0i64;
        assert_eq!(
            unsafe { nros_cpp_node_get_param_integer(ptr::null(), name.as_ptr(), &mut out) },
            NROS_CPP_RET_INVALID_ARGUMENT
        );
        assert_eq!(out, 0, "a refused read must not write the out-parameter");
        assert!(!unsafe { nros_cpp_node_has_param(ptr::null(), name.as_ptr()) });

        // A zero-initialised handle: non-null, but its executor pointer is null
        // and its `node_id` field is the issue-0312 "no node registered"
        // sentinel. Both halves must refuse.
        let handle = zeroed_node_handle();
        assert_eq!(
            unsafe { nros_cpp_node_declare_param_string(&handle, name.as_ptr(), value.as_ptr()) },
            NROS_CPP_RET_INVALID_ARGUMENT
        );
        assert!(!unsafe { nros_cpp_node_has_param(&handle, name.as_ptr()) });
    }

    /// The out-pointer guards fire BEFORE the handle is dereferenced, so a null
    /// buffer is INVALID_ARGUMENT and not a wild write.
    #[test]
    fn null_out_parameters_are_refused() {
        let name = c"rate";
        assert_eq!(
            unsafe { nros_cpp_node_get_param_double(ptr::null(), name.as_ptr(), ptr::null_mut()) },
            NROS_CPP_RET_INVALID_ARGUMENT
        );
        assert_eq!(
            unsafe {
                nros_cpp_node_get_param_string(ptr::null(), name.as_ptr(), ptr::null_mut(), 8)
            },
            NROS_CPP_RET_INVALID_ARGUMENT
        );
        // A non-null buffer of length ZERO cannot hold even the terminator.
        let mut byte = 0 as c_char;
        assert_eq!(
            unsafe { nros_cpp_node_get_param_string(ptr::null(), name.as_ptr(), &mut byte, 0) },
            NROS_CPP_RET_INVALID_ARGUMENT
        );
        let mut len = 0usize;
        assert_eq!(
            unsafe {
                nros_cpp_node_get_param_double_array(
                    ptr::null(),
                    name.as_ptr(),
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                )
            },
            NROS_CPP_RET_INVALID_ARGUMENT
        );
        let _ = &mut len;
    }

    /// Every wire-facing verdict maps to a DISTINCT C++ code where the C++ side
    /// can act on the difference, and the codes are pinned by value because the
    /// facades compare against `RCLC_RET_ALREADY_EXISTS` and
    /// `ErrorCode::Unsupported` by number (issue 0229's one numbering).
    #[test]
    fn set_verdicts_map_to_actionable_codes() {
        use nros_node::ParameterError as E;
        assert_eq!(set_result_to_ret(Ok(())), NROS_CPP_RET_OK);
        // "you cannot write that" is not "it is not there": a read-only
        // parameter EXISTS, and a facade that reported NOT_FOUND for it would
        // send a porting user looking for a missing declaration.
        assert_eq!(
            set_result_to_ret(Err(E::ReadOnly)),
            NROS_CPP_RET_NOT_ALLOWED
        );
        assert_eq!(set_result_to_ret(Err(E::NotFound)), NROS_CPP_RET_NOT_FOUND);
        assert_eq!(
            set_result_to_ret(Err(E::Undeclared)),
            NROS_CPP_RET_NOT_FOUND
        );
        assert_eq!(
            set_result_to_ret(Err(E::TypeMismatch)),
            NROS_CPP_RET_INVALID_ARGUMENT
        );
        assert_eq!(
            set_result_to_ret(Err(E::OutOfRange)),
            NROS_CPP_RET_INVALID_ARGUMENT
        );
        assert_eq!(
            set_result_to_ret(Err(E::InvalidRange)),
            NROS_CPP_RET_INVALID_ARGUMENT
        );
        assert_eq!(set_result_to_ret(Err(E::StorageFull)), NROS_CPP_RET_FULL);
    }

    /// An empty `std::vector` may hand us `nullptr` with length 0, which
    /// `slice::from_raw_parts` will not accept — that case has to be answered
    /// without ever forming the slice.
    #[test]
    fn an_empty_array_may_arrive_as_a_null_pointer() {
        assert_eq!(
            unsafe { slice_or_empty(ptr::null::<f64>(), 0) },
            Some(&[][..])
        );
        // A null pointer with a NON-zero length is a caller bug, not an empty
        // array, and must be refused rather than read.
        assert!(unsafe { slice_or_empty(ptr::null::<f64>(), 3) }.is_none());
        let src = [1.0f64, 2.0, 3.0];
        assert_eq!(
            unsafe { slice_or_empty(src.as_ptr(), 3) },
            Some(&src[..]),
            "a real pointer must borrow exactly `len` elements"
        );
    }

    /// A too-small destination is REFUSED with the required length, never
    /// truncated. A truncated weight matrix is a plausible wrong answer; a
    /// refusal the caller can resize from is not.
    #[test]
    fn an_oversized_array_is_refused_with_its_length() {
        let src = [1.0f64, 2.0, 3.0];
        let mut dst = [0.0f64; 2];
        let mut len = 0usize;
        let ret = unsafe { copy_array_out(&src, dst.as_mut_ptr(), dst.len(), &mut len) };
        assert_eq!(ret, NROS_CPP_RET_FULL);
        assert_eq!(len, 3, "the caller must learn the size to retry with");
        assert_eq!(dst, [0.0, 0.0], "nothing may be written on refusal");

        let mut big = [0.0f64; 4];
        let ret = unsafe { copy_array_out(&src, big.as_mut_ptr(), big.len(), &mut len) };
        assert_eq!(ret, NROS_CPP_RET_OK);
        assert_eq!(len, 3);
        assert_eq!(big, [1.0, 2.0, 3.0, 0.0]);

        // The capacity PROBE the C++ `std::vector` reader opens with: capacity 0
        // and a null destination, which must answer the length and not write.
        let ret = unsafe { copy_array_out(&src, ptr::null_mut::<f64>(), 0, &mut len) };
        assert_eq!(ret, NROS_CPP_RET_FULL);
        assert_eq!(len, 3);

        // An EMPTY stored array through the same probe is OK, not FULL, so the
        // reader stops after one call.
        let ret = unsafe { copy_array_out(&[] as &[f64], ptr::null_mut::<f64>(), 0, &mut len) };
        assert_eq!(ret, NROS_CPP_RET_OK);
        assert_eq!(len, 0);
    }

    /// The STORE's capacity is what bounds an array value, so a slice past it
    /// is refused rather than silently shortened — the C++ `std::vector` facade
    /// turns that into `ErrorCode::Full` and a boot-fatal `set_error`, not a
    /// half-copied weight matrix.
    ///
    /// The bound is ASKED FOR rather than named: `MAX_ARRAY_LEN` is a build
    /// knob (`NROS_PARAMS_MAX_ARRAY_LEN`) and `nros-node` does not re-export it, so a
    /// test that spelled a number would be asserting this build's knob rather
    /// than the property.
    #[test]
    // 4096 elements so the probe outruns any configured `NROS_PARAMS_MAX_ARRAY_LEN`;
    // a test thread's stack holds the 32 KiB arrays comfortably.
    #[allow(clippy::large_stack_arrays)]
    fn an_array_longer_than_the_store_is_refused() {
        let buf = [0.0f64; 4096];
        let mut cap = 0usize;
        for n in 1..=buf.len() {
            if ParameterValue::from_double_array(&buf[..n]).is_some() {
                cap = n;
            } else {
                break;
            }
        }
        assert!(cap >= 1, "the store accepts no array at all");
        assert!(cap < buf.len(), "the probe never found a refusal");
        assert!(ParameterValue::from_double_array(&buf[..cap]).is_some());
        assert!(ParameterValue::from_double_array(&buf[..cap + 1]).is_none());
        // The other two element types share the bound.
        let ints = [0i64; 4096];
        assert!(ParameterValue::from_integer_array(&ints[..cap]).is_some());
        assert!(ParameterValue::from_integer_array(&ints[..cap + 1]).is_none());
        let bools = [false; 4096];
        assert!(ParameterValue::from_bool_array(&bools[..cap]).is_some());
        assert!(ParameterValue::from_bool_array(&bools[..cap + 1]).is_none());
    }

    /// `string_array_from_c` into a fresh value, as a `Result` the
    /// assertions read.
    unsafe fn decoded(
        data: *const *const c_char,
        len: usize,
    ) -> Result<ParameterValue, nros_cpp_ret_t> {
        let mut v = ParameterValue::NotSet;
        match unsafe { string_array_from_c(&mut v, data, len) } {
            NROS_CPP_RET_OK => Ok(v),
            code => Err(code),
        }
    }

    /// C strings become ONE string-array value: a malformed
    /// element is an invalid argument, a value past either store bound is
    /// FULL, and neither is ever shortened into a value that fits.
    #[test]
    fn c_strings_become_one_string_array_value_or_a_refusal() {
        let ptrs = [c"stop".as_ptr(), c"".as_ptr()];
        assert_value_eq!(
            unsafe { decoded(ptrs.as_ptr(), ptrs.len()) }.expect("fits"),
            ParameterValue::from_string_array(["stop", ""]).unwrap()
        );
        // An empty `std::vector` may hand over a null `data()`.
        assert_value_eq!(
            unsafe { decoded(ptr::null(), 0) }.expect("empty"),
            ParameterValue::from_string_array(core::iter::empty()).unwrap()
        );
        assert_eq!(
            unsafe { decoded(ptr::null(), 1) }.err(),
            Some(NROS_CPP_RET_INVALID_ARGUMENT)
        );
        let with_null = [c"a".as_ptr(), ptr::null()];
        assert_eq!(
            unsafe { decoded(with_null.as_ptr(), 2) }.err(),
            Some(NROS_CPP_RET_INVALID_ARGUMENT)
        );
        let bad = [0xc3u8, 0x28, 0];
        let non_utf8 = [bad.as_ptr().cast::<c_char>()];
        assert_eq!(
            unsafe { decoded(non_utf8.as_ptr(), 1) }.err(),
            Some(NROS_CPP_RET_INVALID_ARGUMENT)
        );

        // Past the element-length bound, asked for rather than named (it is
        // a build knob).
        let long = "w".repeat(1 << 16);
        let len = (1..long.len())
            .find(|&n| ParameterValue::from_string(&long[..n]).is_none())
            .expect("the store bounds a string")
            - 1;
        let mut over = alloc::string::String::from(&long[..=len]);
        over.push('\0');
        let over_len = [over.as_ptr().cast::<c_char>()];
        assert_eq!(
            unsafe { decoded(over_len.as_ptr(), 1) }.err(),
            Some(NROS_CPP_RET_FULL)
        );
        // Past the element-count bound.
        let many = alloc::vec![c"w".as_ptr(); 4096];
        let cap = (1..many.len())
            .find(|&n| unsafe { decoded(many.as_ptr(), n) }.is_err())
            .expect("the store bounds the element count")
            - 1;
        assert!(unsafe { decoded(many.as_ptr(), cap) }.is_ok());
        assert_eq!(
            unsafe { decoded(many.as_ptr(), cap + 1) }.err(),
            Some(NROS_CPP_RET_FULL)
        );
        // A malformed element is reported as such even when the array would
        // also overflow.
        let mut both = alloc::vec![c"w".as_ptr(); 4096];
        both[0] = ptr::null();
        assert_eq!(
            unsafe { decoded(both.as_ptr(), cap + 1) }.err(),
            Some(NROS_CPP_RET_INVALID_ARGUMENT)
        );
    }

    /// The string-array read refuses a missing out-count before it touches
    /// the node handle.
    #[test]
    fn a_string_array_read_needs_both_out_counts() {
        let (mut n, mut m) = (0usize, 0usize);
        assert_eq!(
            unsafe {
                nros_cpp_node_get_param_string_array(
                    ptr::null(),
                    c"p".as_ptr(),
                    ptr::null_mut(),
                    0,
                    &mut n,
                    ptr::null_mut(),
                )
            },
            NROS_CPP_RET_INVALID_ARGUMENT
        );
        assert_eq!(
            unsafe {
                nros_cpp_node_get_param_string_array(
                    ptr::null(),
                    c"p".as_ptr(),
                    ptr::null_mut(),
                    0,
                    &mut n,
                    &mut m,
                )
            },
            NROS_CPP_RET_INVALID_ARGUMENT,
            "and a null node is still refused"
        );
    }

    /// A zero-initialised `nros_cpp_node_t`, the shape a C++ `rclcpp::Node` has
    /// before `nros_cpp_node_create` runs.
    fn zeroed_node_handle() -> crate::nros_cpp_node_t {
        crate::nros_cpp_node_t {
            executor: ptr::null_mut(),
            name: [0u8; crate::NROS_CPP_NAME_LEN],
            namespace: [0u8; crate::NROS_CPP_NAMESPACE_LEN],
            node_id: 0,
            _reserved: [0u8; crate::NROS_CPP_NODE_RESERVED],
            qos_overrides: ptr::null(),
            qos_overrides_len: 0,
        }
    }
}
