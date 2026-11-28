/**
 * @file component.h
 * @ingroup grp_node
 * @brief C stateful-component binding.
 *
 * The C analog of the C++ `rclcpp/detail/component.hpp`. A C component is a plain
 * `struct` (state) + a `configure` function that creates its entities with the
 * C API and binds its callbacks **by identity** (function pointer + `self`
 * context) — no string callback names, no synthesizing interpreter.
 *
 * The generated entry (codegen `emit_typed` for a `lang=="c"` node, or the
 * NuttX typed C carrier) creates the node itself — with the launch plan's
 * namespace, scheduling, remaps and QoS overrides — constructs the component
 * via its factory, and calls its `configure` with the C API's handles:
 *
 * ```c
 * typedef struct {
 *     rcl_subscription_t sub;
 *     std_msgs__msg__Int32 msg;
 *     int recv;
 * } listener_t;
 *
 * static void on_msg(const void* msgin, void* ctx) {
 *     listener_t* self = (listener_t*)ctx;
 *     const std_msgs__msg__Int32* msg = (const std_msgs__msg__Int32*)msgin;
 *     self->recv = msg->data;
 * }
 *
 * static rcl_ret_t listener_configure(rcl_node_t* node, rclc_executor_t* executor,
 *                                     listener_t* self) {
 *     self->sub = rcl_get_zero_initialized_subscription();
 *     rcl_ret_t rc = rclc_subscription_init_default(
 *         &self->sub, node, ROSIDL_GET_MSG_TYPE_SUPPORT(std_msgs, msg, Int32), "/chatter");
 *     if (rc != RCL_RET_OK) return rc;
 *     return rclc_executor_add_subscription_with_context(executor, &self->sub, &self->msg,
 *                                                        on_msg, self, ON_NEW_DATA);
 * }
 *
 * RCLC_C_COMPONENT(listener_t, listener_configure)  // emits create/configure exports
 * ```
 *
 * The handles are REAL C API objects over the host's own node
 * and executor, not copies: the C++ binding's context embeds an
 * `rclc_executor_t` and runs its executor inside it, and
 * `nros_cpp_node_bind_c` fills an executor-bound `rcl_node_t` for the node the
 * entry created. A C component therefore calls the C API only, a C++ and a C
 * component in one image share one executor and one node table, and the
 * `nros_cpp_*` FFI stays the C++ binding's.
 */

#ifndef NROS_COMPONENT_H
#define NROS_COMPONENT_H

#include <stddef.h>
#include <stdint.h>

#include "rclc/log.h"   /* rclc_log_emit, for the full-table refusal */
#include "rclc/types.h" /* rcl_ret_t, rcl_node_t, rclc_executor_t */
/* `NROS_ASSERT_DECLARED_DEPTH`, for a C component that states a
 * QoS depth at a call site. The header is self-guarding and C-only, so a C++ TU
 * that pulls this in (the cross-include syntax check does) sees nothing and
 * keeps `<rclcpp/detail/declared_qos.hpp>`. */
#include "rclc/detail/declared_qos.h"

#ifdef __cplusplus
extern "C" {
#endif

/**
 * Opaque handle of the node the generated entry created. Only the component
 * seam below sees it; a component never does.
 */
typedef struct nros_cpp_node_t nros_cpp_node_t;

/**
 * Fill `node_out` (an `rcl_node_t *`) with the C handle of
 * `node` and set `*executor_out` to the host's executor as an
 * `rclc_executor_t *`. Defined by the runtime (`nros-cpp`); called only by
 * `RCLC_C_COMPONENT`'s generated `configure`. Returns 0 on success.
 */
int32_t nros_cpp_node_bind_c(const nros_cpp_node_t* node, void* node_out, void** executor_out);

/* --- Factory / configure export macro ----------------------------------- */

#define RCLC_C_PASTE_(a, b) a##b
#define RCLC_C_PASTE(a, b) RCLC_C_PASTE_(a, b)
#define RCLC_C_STR_(a) #a
#define RCLC_C_STR(a) RCLC_C_STR_(a)

/**
 * How many nodes of ONE C component an image may run. Each instance gets its
 * own state struct and `rcl_node_t`; a launch file that names the same package
 * more times than this is refused at boot, naming the package, rather than
 * sharing one instance.
 *
 * It is DERIVED: the per-build config header states how many nodes of one
 * package the image's launch tree starts, and the table holds that many. With
 * no count (no model was seen) it is 2, the Rust component store's builtin.
 * Defining it (`-DRCLC_C_COMPONENT_MAX_INSTANCES=<n>`) on the component's
 * compile wins, but a value below the derived count is a compile error: the
 * node past it could never register.
 */
#ifndef RCLC_C_COMPONENT_MAX_INSTANCES
#if defined(RCLC_DERIVED_C_COMPONENT_INSTANCES) && RCLC_DERIVED_C_COMPONENT_INSTANCES > 0
#define RCLC_C_COMPONENT_MAX_INSTANCES RCLC_DERIVED_C_COMPONENT_INSTANCES
#else
#define RCLC_C_COMPONENT_MAX_INSTANCES 2
#endif
#elif defined(RCLC_DERIVED_C_COMPONENT_INSTANCES) &&                                               \
    RCLC_C_COMPONENT_MAX_INSTANCES < RCLC_DERIVED_C_COMPONENT_INSTANCES
#error                                                                                             \
    "RCLC_C_COMPONENT_MAX_INSTANCES is stated below the number of nodes this image's launch tree starts for one component package; raise it, or leave it unset and it is derived"
#endif
#if RCLC_C_COMPONENT_MAX_INSTANCES < 1
#error "RCLC_C_COMPONENT_MAX_INSTANCES must be >= 1"
#endif

/**
 * Emit the C-ABI factory + configure exports the generated entry calls, keyed
 * on `NROS_PKG_NAME` (the sanitized pkg id the build passes as
 * `-DNROS_PKG_NAME=<pkg>` — the same token the C++ register macro keys on):
 *
 *   void*     __nros_c_component_<pkg>_create(void);    // -> a FRESH instance, or NULL
 *   rcl_ret_t __nros_c_component_<pkg>_configure(const nros_cpp_node_t*, void*, void*);
 *
 * `StructT` is the component state struct; `configure_fn` has signature
 * `rcl_ret_t configure_fn(rcl_node_t* node, rclc_executor_t* executor, StructT* self)`.
 * Each instance's state and `rcl_node_t` live in this TU in a static table of
 * `RCLC_C_COMPONENT_MAX_INSTANCES` slots (no heap, no sizeof leak to the
 * entry), so every handle a component creates stays valid for as long as the
 * host spins. `create` hands out the next free slot, and NULL once the table is
 * full; `configure` binds the node into the slot `self` belongs to.
 */
/* What a full instance table says, built by the preprocessor so the refusal
 * path formats nothing on the stack. */
#define RCLC_C_FULL_MESSAGE(pkg)                                                                   \
    "C component `" RCLC_C_STR(pkg) "` has no free instance: one image runs at most " RCLC_C_STR(  \
        RCLC_C_COMPONENT_MAX_INSTANCES) " nodes of it. Define RCLC_C_COMPONENT_MAX_INSTANCES "     \
                                        "higher on the package's compile."

#define RCLC_C_COMPONENT(StructT, configure_fn)                                                    \
    static StructT RCLC_C_PASTE(__nros_c_insts_, NROS_PKG_NAME)[RCLC_C_COMPONENT_MAX_INSTANCES];   \
    static rcl_node_t RCLC_C_PASTE(__nros_c_nodes_,                                                \
                                   NROS_PKG_NAME)[RCLC_C_COMPONENT_MAX_INSTANCES];                 \
    static unsigned RCLC_C_PASTE(__nros_c_used_, NROS_PKG_NAME);                                   \
    void* RCLC_C_PASTE(RCLC_C_PASTE(__nros_c_component_, NROS_PKG_NAME), _create)(void) {          \
        if (RCLC_C_PASTE(__nros_c_used_, NROS_PKG_NAME) >= RCLC_C_COMPONENT_MAX_INSTANCES) {       \
            /* A literal the preprocessor builds, so this path formats nothing: no                 \
             * stack buffer, no vsnprintf on the boot task's worst stack path. */                  \
            static const char RCLC_C_PASTE(__nros_c_full_, NROS_PKG_NAME)[] =                      \
                RCLC_C_FULL_MESSAGE(NROS_PKG_NAME);                                                \
            rclc_log_emit(rclc_log_get_logger("nros"), RCLC_LOG_SEVERITY_ERROR,                    \
                          RCLC_C_PASTE(__nros_c_full_, NROS_PKG_NAME),                             \
                          sizeof(RCLC_C_PASTE(__nros_c_full_, NROS_PKG_NAME)) - 1);                \
            return NULL;                                                                           \
        }                                                                                          \
        return &RCLC_C_PASTE(__nros_c_insts_,                                                      \
                             NROS_PKG_NAME)[RCLC_C_PASTE(__nros_c_used_, NROS_PKG_NAME)++];        \
    }                                                                                              \
    rcl_ret_t RCLC_C_PASTE(RCLC_C_PASTE(__nros_c_component_, NROS_PKG_NAME),                       \
                           _configure)(const nros_cpp_node_t* node, void* executor, void* self) {  \
        rclc_executor_t* rclc_executor = NULL;                                                     \
        StructT* inst = (StructT*)self;                                                            \
        StructT* first = RCLC_C_PASTE(__nros_c_insts_, NROS_PKG_NAME);                             \
        (void)executor; /* the host's context; the node names its executor */                      \
        /* `self` is one of this table's slots, from `create`: its index names its node. */        \
        if (inst == NULL || inst < first || inst >= first + RCLC_C_COMPONENT_MAX_INSTANCES) {      \
            return RCL_RET_INVALID_ARGUMENT;                                                       \
        }                                                                                          \
        rcl_node_t* rnode = &RCLC_C_PASTE(__nros_c_nodes_, NROS_PKG_NAME)[inst - first];           \
        if (nros_cpp_node_bind_c(node, rnode, (void**)&rclc_executor) != 0) {                      \
            return RCL_RET_INVALID_ARGUMENT;                                                       \
        }                                                                                          \
        return configure_fn(rnode, rclc_executor, inst);                                           \
    }

#ifdef __cplusplus
} /* extern "C" */
#endif

#endif /* NROS_COMPONENT_H */
