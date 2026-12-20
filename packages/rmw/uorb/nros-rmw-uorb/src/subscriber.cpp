// Phase 115.K.4.2-subscriber — subscriber data plane.
//
// Wires `orb_subscribe_multi` / `orb_check` / `orb_copy` /
// `orb_unsubscribe`, plus `nros_orb_register_callback` for
// push-wake when running inside a real PX4 build (K.4.2-sub-push).
//
// Two-tier delivery:
//   - **Fast path (PX4 build):** the broker's workqueue thread
//     fires `subscriber_ready_callback` → flips
//     `SubscriberState::ready` atomically. `has_data` /
//     `take_serialized` short-circuit on the flag, skipping the
//     `orb_check` syscall on the common "no data" branch.
//   - **Slow path (host build / push-wake unavailable):**
//     `nros_orb_register_callback` returns -1, the flag stays
//     pinned to true, and `has_data` / `take_serialized` fall
//     through to `orb_check` every time. Same behaviour the
//     pre-push-wake K.4.2 build had.
//
// Storage discipline:
//   - `create_subscription` looks up the topic in the K.4.3
//     registry, calls `orb_subscribe_multi(meta, 0)`, allocates a
//     `SubscriberState` holding the subscription handle + ready
//     flag, attempts `nros_orb_register_callback`.
//   - `take_serialized` fast-checks the flag, then `orb_check`, then
//     `orb_copy`. BUFFER_TOO_SMALL when `buf_len < meta->o_size`
//     and DOES NOT drain (retry-safe).
//   - `has_data` returns the flag (or runs `orb_check` on the
//     slow path).
//   - `destroy_subscription` unregisters callback + unsubscribes +
//     frees.
//
// Issue 2403 — what holds the subscription differs by build:
//   - **PX4 glue build:** a `uORB::SubscriptionCallback` slot in
//     `px4_callback_glue.cpp`, reached by POINTER (`nros_orb_sub_*`). No file
//     descriptor is opened. On NuttX `orb_subscribe_multi` returns a real fd,
//     and an fd belongs to the task group that opened it: the subscription is
//     created by the transient `<module> start` task, which exits, while the
//     executor runs on a work-queue thread in another task group, where
//     `orb_check(fd)` is EBADF. (PX4's POSIX cdev keeps one process-wide fd
//     table, which is why SITL never showed it.)
//   - **Host test double:** the fd API (`orb_subscribe_multi` / `orb_check` /
//     `orb_copy`) plus `nros_orb_register_callback`, as before.

#include "internal.hpp"
#include "nros_rmw_uorb.h"
#include "nros_rmw_uorb_registry.h"
#include "uorb_abi.hpp"

#include "nros/rmw_entity.h"
#include "nros/rmw_ret.h"

// issue 2403 - no <atomic>: PX4 builds NuttX C++ `-nostdinc++`, so the header
// does not exist there (measured on the fmu-v6x build). Plain fields with the
// GCC/Clang `__atomic` builtins instead, which every compiler this backend
// meets provides (the host test double included).
#include <cstdlib>
#include <new>

namespace nros_rmw_uorb {

namespace {

struct SubscriberState {
    const struct orb_metadata* meta;
#ifdef NROS_RMW_UORB_PX4_GLUE
    // issue 2403 — the glue's slot; valid from any task.
    void* sub;
#else
    int sub_handle;
#endif
    // `true` whenever the broker signals fresh data and after the
    // initial create (so the first poll triggers an orb_check that
    // surfaces any sample latched between subscribe + first call).
    // On the slow path (callback registration failed) we pin this
    // to `true` so take_serialized always falls through to orb_check.
    bool ready;
    // `true` if `nros_orb_register_callback` succeeded — used by
    // destroy to decide whether to unregister.
    bool callback_active;
    // phase-521 W8 (d), issue 2218 — who hears an arrival, besides `ready`:
    // the per-entity callback when the runtime registered one (phase-397: it
    // names this subscription, so only the owning sched task's executor wakes), else
    // the session's executor wake (its `backend_data`). A PX4 sched task hears
    // either through its executor's wake hook (issue 2225). Called from the
    // broker's context: atomics only.
    void* session;
    rmw_event_callback_t on_new;
    const void* on_new_ud;
};

extern "C" void subscriber_ready_callback(void* arg) {
    auto* state = static_cast<SubscriberState*>(arg);
    __atomic_store_n(&state->ready, true, __ATOMIC_RELEASE);
    rmw_event_callback_t cb = __atomic_load_n(&state->on_new, __ATOMIC_ACQUIRE);
    if (cb != nullptr) {
        cb(__atomic_load_n(&state->on_new_ud, __ATOMIC_ACQUIRE), 1);
    } else {
        session_wake(state->session);
    }
}

/* issue 2403 — the two data-plane primitives, over whichever handle this
 * build holds. Both return 0 on success. */
int sub_check(SubscriberState* state, bool* updated) {
#ifdef NROS_RMW_UORB_PX4_GLUE
    return nros_orb_sub_check(state->sub, updated);
#else
    return orb_check(state->sub_handle, updated);
#endif
}

int sub_copy(SubscriberState* state, void* buf) {
#ifdef NROS_RMW_UORB_PX4_GLUE
    return nros_orb_sub_copy(state->sub, buf);
#else
    return orb_copy(state->meta, state->sub_handle, buf);
#endif
}

} // namespace

rmw_ret_t
subscription_create(const rmw_node_t* node, const rmw_message_type_support_t* /*type_support*/,
                    const char* topic_name, uint32_t /*domain_id*/, const rmw_qos_profile_t* qos,
                    const rmw_subscription_options_t* options, rmw_subscription_t* out) {
    /* GitHub #7325 -- this backend does not verify E2E companion frames, so it
     * refuses a companion subscription rather than open it as an ordinary one
     * (`rmw_subscription_options_t.e2e_companion`). */
    if (options != nullptr && options->e2e_companion != 0u) return NROS_RMW_RET_UNSUPPORTED;

    // Phase 376 W5/B1 — the entity is created ON ITS NODE, as upstream does.
    // The node carries the route to its session (our `context`).
    if (node == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    rmw_session_t* session = node->session;
    if (session == nullptr || session->backend_data == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    if (out == nullptr || topic_name == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    // issue 1329 — see `publisher_create`; the profile used to go nowhere.
    rmw_ret_t qret = qos_admit(qos);
    if (qret != NROS_RMW_RET_OK) {
        return qret;
    }
    const struct orb_metadata* meta = nros_rmw_uorb_lookup_topic(topic_name);
    if (meta == nullptr) {
        return NROS_RMW_RET_TOPIC_NAME_INVALID;
    }
    auto* state = static_cast<SubscriberState*>(std::malloc(sizeof(SubscriberState)));
    if (state == nullptr) {
        return NROS_RMW_RET_BAD_ALLOC;
    }
    new (state) SubscriberState();
    state->meta = meta;
    state->callback_active = false;
    state->session = session->backend_data;
#ifdef NROS_RMW_UORB_PX4_GLUE
    // issue 2403 — one glue slot is both the subscription and its broker
    // callback, held by pointer, so the executor's task can use it. A NULL
    // slot (full pool, or the broker refused the callback) is refused rather
    // than polled (RFC-0113 D5: the session told the runtime it is Notify);
    // raise NROS_RMW_UORB_PX4_MAX_CALLBACKS.
    state->sub = nros_orb_sub_open(meta, /*instance=*/0, subscriber_ready_callback, state);
    if (state->sub == nullptr) {
        state->~SubscriberState();
        std::free(state);
        return NROS_RMW_RET_ERROR;
    }
    state->callback_active = true;
    // Start "ready" so the first poll surfaces a sample latched before the
    // first pass.
    __atomic_store_n(&state->ready, true, __ATOMIC_RELAXED);
#else
    int handle = orb_subscribe_multi(meta, /*instance=*/0);
    if (handle < 0) {
        state->~SubscriberState();
        std::free(state);
        return NROS_RMW_RET_ERROR;
    }
    state->sub_handle = handle;
    // K.4.2-sub-push: try push-wake. Failure leaves callback_active
    // = false; we pin `ready` to true so take_serialized degrades
    // gracefully to the slow polling path.
    int reg_rc =
        nros_orb_register_callback(meta,
                                   /*instance=*/0, handle, subscriber_ready_callback, state);
    if (reg_rc == 0) {
        state->callback_active = true;
    }
    // Callback registered: start "ready" so the first poll surfaces any
    // sample latched between subscribe and callback install. Not registered
    // (the slow path): pinned, so has_data / take never short-circuit.
    __atomic_store_n(&state->ready, true, __ATOMIC_RELAXED);
#endif
    out->backend_data = state;
    out->can_loan_messages = false;
    return NROS_RMW_RET_OK;
}

/* phase-521 W8 (d) — the per-entity arrival callback (issue 1940's slot).
 * uORB names the entity on arrival: each subscription has its own broker
 * callback, so the runtime's per-entity wake routing reaches the owning
 * executor rather than every executor over the session. */
rmw_ret_t subscription_set_on_new_message_callback(rmw_subscription_t* subscriber,
                                                   rmw_event_callback_t callback,
                                                   const void* user_data) {
    if (subscriber == nullptr || subscriber->backend_data == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    auto* state = static_cast<SubscriberState*>(subscriber->backend_data);
    __atomic_store_n(&state->on_new, nullptr, __ATOMIC_RELEASE);
    __atomic_store_n(&state->on_new_ud, user_data, __ATOMIC_RELEASE);
    __atomic_store_n(&state->on_new, callback, __ATOMIC_RELEASE);
    return NROS_RMW_RET_OK;
}

/* issue 1329 — the subscription half of the read-back; see `publisher.cpp`. */
rmw_ret_t subscription_get_actual_qos(const rmw_subscription_t* subscriber,
                                      rmw_qos_profile_t* qos) {
    if (subscriber == nullptr || subscriber->backend_data == nullptr || qos == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    auto* state = static_cast<SubscriberState*>(subscriber->backend_data);
    return qos_granted(state->meta, qos);
}

rmw_ret_t subscription_destroy(rmw_subscription_t* subscriber) {
    if (subscriber == nullptr || subscriber->backend_data == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    auto* state = static_cast<SubscriberState*>(subscriber->backend_data);
    int rc = 0;
#ifdef NROS_RMW_UORB_PX4_GLUE
    // issue 2403 — no fd to close; the slot's destructor leaves the broker.
    nros_orb_sub_close(state->sub);
#else
    if (state->callback_active && nros_orb_unregister_callback(state->sub_handle) != 0) {
        rc = -1;
    }
    if (orb_unsubscribe(state->sub_handle) != 0) {
        rc = -1;
    }
#endif
    state->~SubscriberState();
    std::free(state);
    subscriber->backend_data = nullptr;
    return rc == 0 ? NROS_RMW_RET_OK : NROS_RMW_RET_ERROR;
}

rmw_ret_t subscription_take(const rmw_subscription_t* subscriber, rmw_mut_byte_span_t* message,
                            bool* taken) {
    /* phase-406 W2 — one span in, the old three names out. */
    if (message == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    uint8_t* buf = message->data;
    size_t buf_len = message->capacity;
    size_t* out_len = &message->len;
    if (subscriber == nullptr || subscriber->backend_data == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    if (buf == nullptr && buf_len != 0) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    // Phase 376 W3.b/W3.d step A — upstream `rmw_take`'s shape.
    if (out_len == nullptr || taken == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    auto* state = static_cast<SubscriberState*>(subscriber->backend_data);
    // Fast path: on the push-wake build, `ready` flips only when
    // the broker fires our callback. Skip the orb_check syscall
    // when we know nothing is pending. On the slow path the flag
    // is pinned to `true` so we always fall through.
    if (state->callback_active && !__atomic_load_n(&state->ready, __ATOMIC_ACQUIRE)) {
        *taken = false;
        return NROS_RMW_RET_OK;
    }
    bool updated = false;
    if (sub_check(state, &updated) != 0) {
        return NROS_RMW_RET_ERROR;
    }
    if (!updated) {
        // Re-arm: nothing in the queue; reset the flag so the next
        // callback fires us back into the fast path.
        if (state->callback_active) {
            __atomic_store_n(&state->ready, false, __ATOMIC_RELEASE);
        }
        *taken = false;
        return NROS_RMW_RET_OK;
    }
    if (buf_len < state->meta->o_size) {
        // Don't drain — caller may retry with a larger buffer. Issue 1612: a
        // uORB sample is always `o_size` bytes, so the refusal names the size
        // the retry needs.
        *out_len = static_cast<size_t>(state->meta->o_size);
        return NROS_RMW_RET_BUFFER_TOO_SMALL;
    }
    if (sub_copy(state, buf) != 0) {
        return NROS_RMW_RET_ERROR;
    }
    if (state->callback_active) {
        // Sample drained; clear the flag. Next sample re-arms via
        // the broker callback.
        __atomic_store_n(&state->ready, false, __ATOMIC_RELEASE);
    }
    *out_len = static_cast<size_t>(state->meta->o_size);
    *taken = true;
    return NROS_RMW_RET_OK;
}

rmw_ret_t subscription_has_data(rmw_subscription_t* subscriber, bool* out_has_data) {
    // Phase 376 W3.d step A — flag out, status returned. A failing `orb_check`
    // used to be reported as "no data"; it is now an error.
    if (out_has_data == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    if (subscriber == nullptr || subscriber->backend_data == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    auto* state = static_cast<SubscriberState*>(subscriber->backend_data);
    // Fast path: the callback flag is the authoritative signal.
    if (state->callback_active && !__atomic_load_n(&state->ready, __ATOMIC_ACQUIRE)) {
        *out_has_data = false;
        return NROS_RMW_RET_OK;
    }
    bool updated = false;
    if (sub_check(state, &updated) != 0) {
        return NROS_RMW_RET_ERROR;
    }
    *out_has_data = updated;
    return NROS_RMW_RET_OK;
}

} // namespace nros_rmw_uorb
