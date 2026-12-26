// Cyclone DDS session lifecycle.
//
// `session_create` creates a Cyclone participant on the requested
// domain id. The participant entity is stashed in
// `rmw_session_t::backend_data` via a small heap-allocated state
// struct so future per-session resources (publishers, listeners)
// share the same `void*` slot.
//
// Phase 117.4 — domain config is left at Cyclone's default (the
// `CYCLONEDDS_URI` env var, if set; otherwise built-in defaults). A
// raw `ddsi_config` path mirroring autoware-safety-island's static
// peer list lands in 117.6 once pub/sub needs network tuning.

#include "internal.hpp"
#include "user_config.hpp"  // phase-206 W2 — the bringup's own Cyclone XML

#include "cyclone_config.hpp"  // phase-206 W1 — baked baseline + source composition
#include "heap_budget.hpp"     // phase-454 W6.c — RFC-0100 D11, the boot assertion
#include "cyclonedds_env.h"  // phase-581 W10 — this package's own env rows (RFC-0140 D5)

#include <dds/dds.h>

#include "graph.hpp"  // Phase 177.36 — ros_discovery_info node graph

#include <stdio.h>  // phase-454 W6.c — the heap-budget report. <stdio.h>, not
                    // <cstdio>: the riscv64-threadx minimal libcpp does not
                    // inject the C names into namespace std (phase-287, the
                    // same reason `descriptors.cpp` reaches for the C headers).
#include <stdlib.h>
#include <cstring>
#include <new>

#if defined(NROS_PLATFORM_FREERTOS)
#include <FreeRTOS.h>
#include <task.h>
#elif defined(NROS_PLATFORM_THREADX)
#include <nros/platform.h>
#elif !defined(__ZEPHYR__) && !defined(NROS_PLATFORM_THREADX)
#include <ctime> // nanosleep / timespec (POSIX spin-loop pacing)
#endif

/* Issue 2217 (RFC-0113 D4) -- whether this build attaches the participant's
 * data_available listener, and so has a wake path at all. A build with a
 * foreign wake calls the runtime's callback from Cyclone's thread; a build
 * without one forwards through the platform's foreign-wake bridge when the
 * port supplies it; a build with neither has no wake path, states no
 * readiness form, and is refused at open (D5). */
#if !defined(NROS_RMW_CYCLONEDDS_NO_FOREIGN_WAKE)
#define NROS_CYC_LISTENER 1
#elif defined(NROS_RMW_CYCLONEDDS_FOREIGN_WAKE_BRIDGE)
#define NROS_CYC_LISTENER 1
#include <nros/platform_foreign_wake.h>
#else
#define NROS_CYC_LISTENER 0
#endif

#ifdef __ZEPHYR__
#include <zephyr/kernel.h>
#include <zephyr/logging/log.h>
LOG_MODULE_DECLARE(cyclonedds, LOG_LEVEL_INF);
// Issue 1674 — a build error, not a silent busy loop. Cyclone's receive thread
// select()s over its socket waitset, and Zephyr's `zsock_select` refuses any set
// larger than CONFIG_NET_SOCKETS_POLL_MAX with -1/ENOMEM before asking a single
// socket. Cyclone retries at once, so an image under the floor delivers nothing
// and floods its console. The waitset was MEASURED at four fds on native_sim with
// multicast off and one participant; the module's Kconfig defaults the cap to 8
// for Cyclone images, and this catches a board or prj.conf that lowers it.
#if defined(CONFIG_NET_SOCKETS_POLL_MAX) && CONFIG_NET_SOCKETS_POLL_MAX < 4
// issue 1674.
#error "CONFIG_NET_SOCKETS_POLL_MAX < 4: Cyclone needs 4 select() entries. Set CONFIG_NET_SOCKETS_POLL_MAX=4 or more in prj.conf"
#endif
#define NROS_CYC_TRACE(...) LOG_INF(__VA_ARGS__)
#else
#define NROS_CYC_TRACE(...) ((void)0)
#endif

// GitHub #7351 -- generated from src/idl/std_msgs_uint8_multi_array.idl (the
// backend's own copy of the E2E companion message type); idempotent.
extern "C" void register_std_msgs_uint8_multi_array_0(void);

namespace nros_rmw_cyclonedds {

namespace {

struct SessionState {
    dds_entity_t domain{0};
    dds_entity_t participant{0};
    GraphState graph{};  // Phase 177.36 — ros_discovery_info publisher state
    /* Phase 124.B.1 wake path (issue 0889). Written by
     * `session_set_wake_callback` on the runtime thread, read by
     * `on_data_available` on a Cyclone worker thread. */
    void (*wake_cb)(void *){nullptr};
    void *wake_ctx{nullptr};
    dds_listener_t *listener{nullptr};
    /* phase-467 Row 8 — the graph-CHANGE edge. Same threading story as the
     * wake pair above and delivered through the SAME listener: written on the
     * runtime thread, read by `on_data_available` on a Cyclone worker thread.
     *
     * A SECOND pair rather than a reuse of the wake pair, because the two are
     * different questions: the wake says "this session has work", which every
     * reader answers, and this says "the ROS graph moved", which only the
     * graph readers do. Collapsing them would wake a graph guard condition on
     * every `/chatter` sample. */
    rmw_event_callback_t graph_cb{nullptr};
    const void *graph_user_data{nullptr};
    /* Issue 2217 -- the foreign-wake bridge slot the runtime's wake is bound
     * to on a NO_FOREIGN_WAKE build (-1: none). Written on the runtime thread,
     * read by `on_data_available` on a Cyclone worker thread. */
    int32_t foreign_slot{-1};
};

inline SessionState* as_state(rmw_session_t* s) {
    return static_cast<SessionState*>(s->backend_data);
}

SessionState* alloc_session_state() {
#if defined(NROS_PLATFORM_THREADX)
    void* mem = nros_platform_alloc(sizeof(SessionState));
    if (mem == nullptr) {
        return nullptr;
    }
    // Placement-new, so EVERY member gets its initialiser. This used to set
    // `domain` and `participant` by hand and leave the rest as whatever the
    // allocator returned — the wake pair and `listener` included, which
    // `session_destroy` reads (`listener != nullptr` -> dds_delete_listener).
    // `SessionState`'s destructor is trivial, so `free_session_state`'s plain
    // dealloc stays correct.
    return new (mem) SessionState();
#else
    return new (std::nothrow) SessionState();
#endif
}

void free_session_state(SessionState* state) {
    if (state == nullptr) {
        return;
    }
#if defined(NROS_PLATFORM_THREADX)
    nros_platform_dealloc(state);
#else
    delete state;
#endif
}

} // namespace

namespace {

/* Issue 1237 — a build that declines the wake slot reaches none of the three
 * functions below, so they are compiled out rather than left as unused
 * statics. `on_data_available` has been in that position since 1237 landed;
 * phase-467 Row 8 would have added two more beside it. */
#if NROS_CYC_LISTENER

/// Cyclone calls this from its own receive/delivery thread the moment a reader
/// has data. Handing that to the executor is the WHOLE point: without it
/// `spin_once` has no asynchronous wake and its wait degenerates to a blind
/// sleep, so the runtime polls on a timer and mostly misses (measured on the
/// an536 lane: 5,069 takes per reader for 42 deliveries, a 0.8% hit rate).
///
/// Safe to call from a foreign thread by contract: the runtime callback does a
/// flag write plus a condvar signal and nothing else. That is what separates
/// this from the STATUS-event listeners `subscriber.cpp` deliberately declines
/// — those would need a buffer, a lock, and a safe context to deliver into.
void on_data_available(dds_entity_t reader, void *arg) {
    auto *state = static_cast<SessionState *>(arg);
    if (state == nullptr) {
        return;
    }
#if defined(NROS_RMW_CYCLONEDDS_NO_FOREIGN_WAKE)
    /* Issue 2217 -- this thread may not enter the kernel (issues 1237, 1750),
     * so it posts the bridge slot and the port's forwarder calls the wake in
     * kernel context. The graph edge is not forwarded: its install answers
     * UNSUPPORTED on this build. */
    (void)reader;
    const int32_t slot = __atomic_load_n(&state->foreign_slot, __ATOMIC_ACQUIRE);
    if (slot >= 0) {
        nros_platform_foreign_wake_post(slot);
    }
    return;
#else
    /* Read once: a concurrent clear could otherwise null it between the test
     * and the call. */
    void (*cb)(void *) = state->wake_cb;
    void *ctx = state->wake_ctx;
    if (cb != nullptr) {
        cb(ctx);
    }

    /* phase-467 Row 8 — the graph-CHANGE edge, which this handler has been
     * RECEIVING since the listener went on the participant and discarding in
     * its first parameter.
     *
     * The study that priced this row read `dds_create_reader(..., nullptr)` in
     * `graph.cpp` and concluded Cyclone had no change signal at all, so the
     * row should be split and Cyclone's half filed as a threading-model
     * change. It is not: the listener is on the PARTICIPANT (see
     * `create_session_listener`), DDS propagates an unhandled event to the
     * parent, and `reader` names the reader that actually has data. So the
     * whole discriminator is the comparison below — no new thread, no new
     * context, no waitset.
     *
     * `ros_discovery_info` is the ROS graph; the two DCPS builtin readers are
     * the DDS endpoints the by-topic queries read. All three are lazily
     * created, and an entity that does not exist compares equal to nothing
     * because `graph_reader` and friends are 0 while `reader` is a live
     * handle. */
    rmw_event_callback_t gcb = state->graph_cb;
    if (gcb != nullptr &&
        (reader == state->graph.graph_reader || reader == state->graph.builtin_pub_reader ||
         reader == state->graph.builtin_sub_reader)) {
        gcb(state->graph_user_data, 1);
    }
#endif /* NROS_RMW_CYCLONEDDS_NO_FOREIGN_WAKE */
}

/* The participant-level data_available listener, shared by the wake path and
 * the graph path (phase-467 Row 8).
 *
 * It is attached ONCE, at `session_create`, before any reader exists, and it
 * stays attached until `session_destroy`. Installing a callback only
 * publishes its pair; it never touches the listener. Issue 1963 is why.
 *
 * DDS propagates an unhandled event up to the parent, so one listener on the
 * participant covers every reader that INHERITED it. Cyclone 0.10.5 decides
 * inheritance once, at the reader's creation: `dds_entity_init` merges each
 * ancestor's handlers into the reader's and marks the merged fields
 * `inherited`. A later `dds_set_listener` on the participant pushes down with
 * `dds_override_inherited_listener`, which replaces only fields already
 * marked. A reader created while the participant had no data_available
 * handler never got the mark, so a listener attached after it never reached
 * it. That was measured: install the wake after the entities, and an
 * unregistered reader's arrivals woke nothing (`tests/entity_wake.cpp`,
 * `late`). With the listener on the participant from its birth, every reader
 * inherits it, whenever either callback is installed.
 *
 * Readers set no data_available handler of their own unless an entity wake
 * is registered (`entity_wake_set`), so nothing else is overridden.
 *
 * reset_on_invoke = false: this is a level signal, not a one-shot. The
 * executor may still be draining an earlier batch when the next one lands,
 * and it must be woken again.
 *
 * The cost when nothing is installed is one call per arrival that reads two
 * null pairs and returns. A failure to allocate the listener leaves the
 * session usable and makes both installs refuse (see `has_listener`). */
dds_listener_t* create_session_listener(SessionState* state) {
    dds_listener_t* l = dds_create_listener(state);
    if (l != nullptr) {
        dds_lset_data_available_arg(l, on_data_available, state, false);
    }
    return l;
}

/* Whether an install can be honoured. Never attaches a listener late: a late
 * attach is the bug described above, and refusing is better than an install
 * that silently misses the readers that already exist. */
bool has_listener(const SessionState* state) {
    return state->listener != nullptr;
}

#endif /* NROS_CYC_LISTENER */

} // namespace

#ifndef NROS_RMW_CYCLONEDDS_NO_FOREIGN_WAKE
namespace {
/// phase-397 W2.b — an arrival on ONE entity's reader. Same thread and same
/// contract as `on_data_available`: the callback is a flag write plus a
/// signal, safe from Cyclone's delivery thread. One call per invocation, so
/// `1` — the lower bound the slot's contract allows.
void on_entity_data_available(dds_entity_t /*reader*/, void* arg) {
    auto* w = static_cast<EntityWake*>(arg);
    if (w != nullptr && w->cb != nullptr) {
        w->cb(w->user_data, 1);
    }
}
}  // namespace
#endif

rmw_ret_t entity_wake_set(dds_entity_t reader, EntityWake* w, rmw_event_callback_t cb,
                          const void* user_data) {
    if (w == nullptr || reader <= 0) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
#ifdef NROS_RMW_CYCLONEDDS_NO_FOREIGN_WAKE
    /* Issue 1237 — the reason `session_set_wake_callback` declines on this
     * build applies to an entity's callback too: it would run on Cyclone's
     * thread and signal the platform's wake primitive from there. Clearing
     * is always fine. */
    (void)user_data;
    return cb == nullptr ? NROS_RMW_RET_OK : NROS_RMW_RET_UNSUPPORTED;
#else
    /* Detach first. `dds_set_listener` waits for a callback already running
     * on this reader, so nothing reads the pair while it changes. */
    if (w->listener != nullptr) {
        if (dds_set_listener(reader, nullptr) < 0) {
            return NROS_RMW_RET_ERROR;
        }
        dds_delete_listener(w->listener);
        w->listener = nullptr;
    }
    w->cb = cb;
    w->user_data = user_data;
    if (cb == nullptr) {
        /* The reader inherits the participant's listener again, so its
         * arrivals reach the session wake as before. */
        return NROS_RMW_RET_OK;
    }
    w->listener = dds_create_listener(w);
    if (w->listener == nullptr) {
        w->cb = nullptr;
        w->user_data = nullptr;
        return NROS_RMW_RET_BAD_ALLOC;
    }
    /* reset_on_invoke = false: a level signal, as on the participant. */
    dds_lset_data_available_arg(w->listener, on_entity_data_available, w, false);
    if (dds_set_listener(reader, w->listener) < 0) {
        dds_delete_listener(w->listener);
        w->listener = nullptr;
        w->cb = nullptr;
        w->user_data = nullptr;
        return NROS_RMW_RET_ERROR;
    }
    return NROS_RMW_RET_OK;
#endif
}

dds_return_t delete_owned_entity(dds_entity_t entity) {
    if (entity <= 0) return DDS_RETCODE_OK;
    const dds_return_t rc = dds_delete(entity);
    if (rc == DDS_RETCODE_BAD_PARAMETER || rc == DDS_RETCODE_ALREADY_DELETED ||
        rc == DDS_RETCODE_PRECONDITION_NOT_MET) {
        return DDS_RETCODE_OK;
    }
    return rc;
}

void entity_wake_release(dds_entity_t reader, EntityWake* w) {
    if (w == nullptr || w->listener == nullptr) {
        return;
    }
    if (reader > 0) {
        (void)dds_set_listener(reader, nullptr);
    }
    dds_delete_listener(w->listener);
    w->listener = nullptr;
    w->cb = nullptr;
    w->user_data = nullptr;
}

rmw_ret_t session_set_wake_callback(rmw_session_t* session,
                                    void (*cb)(void*),
                                    void* ctx) {
    if (session == nullptr || session->backend_data == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
#ifdef NROS_RMW_CYCLONEDDS_NO_FOREIGN_WAKE
    /* Issue 1237 — this build's platform cannot be woken from a thread it does
     * not own, so decline the slot and let the runtime fall back to its
     * poll-only path (`spin.rs`: "Poll-only backends (NULL `set_wake_callback`
     * slot)"). `condvar_wait_until` is bounded, so the cost is wake LATENCY,
     * not liveness.
     *
     * The FreeRTOS POSIX port runs tasks as host pthreads; Cyclone is the host
     * library, so `on_data_available` arrives on a thread the port never
     * registered. Captured from the core of an ASI controller image:
     *
     *   #5  freertos_assert_failed ()
     *   #6  vPortYield ()
     *   #7  xQueueGenericSend ()
     *   #8  nros_platform_wake_signal ()
     *   #9  nros_rmw_cyclonedds::on_data_available(int, void*)
     *   #10 libddsc.so.0                      <- Cyclone's receive thread
     *
     * `vPortYield` asserts `prvIsFreeRTOSThread()`. There is no safe variant to
     * substitute: this port's `xPortSetInterruptMask()` returns 0 and its
     * `vPortDisableInterrupts()` no-ops for a foreign thread, so the FromISR
     * give would drop the assert and keep the race — a quieter bug, not a
     * fixed one. The only correct answer is not to enter the scheduler from
     * that thread at all. */
#if defined(NROS_RMW_CYCLONEDDS_FOREIGN_WAKE_BRIDGE)
    /* Issue 2217 -- so the callback is never called from Cyclone's thread.
     * It is bound to a slot of the platform's foreign-wake bridge, which this
     * thread (a kernel one) may do; `on_data_available` only posts the slot,
     * and the port's forwarder calls the callback in kernel context. */
    auto* state = as_state(session);
    const int32_t old = __atomic_exchange_n(&state->foreign_slot, -1, __ATOMIC_ACQ_REL);
    if (old >= 0) {
        nros_platform_foreign_wake_unbind(old);
    }
    if (cb == nullptr) {
        return NROS_RMW_RET_OK;
    }
    if (!has_listener(state)) {
        return NROS_RMW_RET_ERROR;
    }
    const int32_t slot = nros_platform_foreign_wake_bind(cb, ctx);
    if (slot < 0) {
        return NROS_RMW_RET_ERROR;
    }
    __atomic_store_n(&state->foreign_slot, slot, __ATOMIC_RELEASE);
    return NROS_RMW_RET_OK;
#else
    (void)cb;
    (void)ctx;
    return NROS_RMW_RET_UNSUPPORTED;
#endif
#else
    auto* state = as_state(session);

    if (cb == nullptr) {
        /* Drop the pair. The listener stays attached (see
         * `create_session_listener`); `on_data_available` reads each pair
         * once and returns on a null callback, so a handler racing this
         * observes "nothing installed", never a half-cleared pair. */
        state->wake_cb = nullptr;
        state->wake_ctx = nullptr;
        return NROS_RMW_RET_OK;
    }

    if (!has_listener(state)) {
        return NROS_RMW_RET_ERROR;
    }
    /* ctx BEFORE cb: the handler tests cb, so it never calls a new cb with
     * the old ctx. */
    state->wake_ctx = ctx;
    state->wake_cb = cb;
    return NROS_RMW_RET_OK;
#endif
}

/* phase-467 Row 8 — `rmw_node_get_graph_guard_condition` under the
 * `set_wake_callback` shape. Install (or clear, with a NULL callback) the
 * edge fired when the ROS graph this session can see changes. */
rmw_ret_t session_node_get_graph_guard_condition(rmw_session_t* session,
                                                 rmw_event_callback_t callback,
                                                 const void* user_data) {
    if (session == nullptr || session->backend_data == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
#ifdef NROS_RMW_CYCLONEDDS_NO_FOREIGN_WAKE
    /* Issue 1237, exactly as for the wake slot above and for the same reason,
     * not by analogy: the graph edge is delivered by the SAME
     * `on_data_available`, on the SAME Cyclone receive thread, and the target
     * is a guard condition whose `trigger()` ends in `nros_platform_wake_
     * signal`. That is the call that asserts in `vPortYield` on a thread the
     * FreeRTOS POSIX port never registered. Declining is the only correct
     * answer, and the caller gets UNSUPPORTED rather than a guard nothing
     * may safely fire. */
    (void)callback;
    (void)user_data;
    return NROS_RMW_RET_UNSUPPORTED;
#else
    auto* state = as_state(session);

    if (callback == nullptr) {
        state->graph_cb = nullptr;
        state->graph_user_data = nullptr;
        /* OK on a clear is the capability answer the runtime probes with:
         * this backend HAS a graph. Whether the reader can be created is the
         * install's question, below. */
        return NROS_RMW_RET_OK;
    }

    /* The readers FIRST, all three of them. Every graph reader here is
     * created lazily on the first QUERY that needs it, so a session that
     * installs a change callback and never queries would have no reader for
     * the listener to fire on — the edge would be armed and unreachable,
     * which is worse than refusing it.
     *
     * ALL THREE, and that was MEASURED rather than reasoned. With only
     * `ros_discovery_info` the edge fires on ARRIVALS and is silent on
     * DEPARTURES: a peer that dies republishes nothing, so no sample reaches
     * that reader ever again. The live cell showed exactly that — armed at 1
     * (the talker's arrival had fired), then thirty seconds of nothing after
     * the talker was killed. The departure arrives as a DISPOSE on the DDS
     * builtin topics, which is data on `builtin_pub_reader` /
     * `builtin_sub_reader` and is what `EndpointBatch::at` deliberately skips
     * when ENUMERATING (an endpoint that has gone away must not be listed).
     * Half a notification is worse than none, because it reads as a working
     * one.
     *
     * The builtin readers are not fatal if Cyclone refuses them: the
     * `ros_discovery_info` edge still covers arrivals, and refusing the whole
     * slot over it would lose a capability that works. `graph_reader` IS
     * fatal — without it there is no edge at all. */
    if (!has_listener(state)) {
        return NROS_RMW_RET_ERROR;
    }
    if (!graph_ensure_reader(&state->graph)) {
        return NROS_RMW_RET_UNSUPPORTED;
    }
    (void)graph_ensure_builtin_reader(&state->graph, state->participant, /*writers=*/true);
    (void)graph_ensure_builtin_reader(&state->graph, state->participant, /*writers=*/false);

    /* user_data BEFORE the callback, as for the wake pair. */
    state->graph_user_data = user_data;
    state->graph_cb = callback;
    return NROS_RMW_RET_OK;
#endif
}

rmw_ret_t session_create(const char* /*locator*/, uint8_t /*mode*/, uint32_t domain_id,
                            const char* node_name, const rmw_session_options_t* options,
                            rmw_session_t* out) {
    if (out == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    // phase-206 W3 — a property this backend cannot honour is REFUSED, not
    // dropped. `mode` and `localhost_only` are hints a backend without the
    // concept may ignore; a configuration PROPERTY is not, because a silently
    // dropped one is indistinguishable from one that took effect.
    //
    // RFC-0109 D6 (phase-514 W3b) — the ONE property this backend takes is
    // `config`: a whole Cyclone XML document, the RMW file of a `[[domain]]`
    // this session joins (a bridge's second domain, which the image's baked
    // `rmw/cyclonedds.xml` does not describe). It stands where that baked
    // document stands in the composition below, so the baseline still applies
    // under it and CYCLONEDDS_URI still overrides it.
    const char* session_user_config = nullptr;
    if (options != nullptr && options->property_count != 0) {
        if (options->properties == nullptr) {
            return NROS_RMW_RET_INVALID_ARGUMENT;
        }
        for (size_t i = 0; i < options->property_count; ++i) {
            const rmw_session_property_t& p = options->properties[i];
            if (p.key == nullptr || p.value == nullptr || std::strcmp(p.key, "config") != 0) {
                return NROS_RMW_RET_UNSUPPORTED;
            }
            if (session_user_config != nullptr) {
                return NROS_RMW_RET_INVALID_ARGUMENT; // two documents for one session
            }
            session_user_config = p.value;
        }
    }
    const char* user_config =
        session_user_config != nullptr ? session_user_config : kUserCycloneConfig;

    // RFC-0140 D4 — a retired spelling of one of this package's variables is
    // REFUSED, never ignored: an ignored `NROS_RMW_CYCLONEDDS_SKIP_PREFIX`
    // silently changes every topic name on the wire. The table is this
    // package's own (`cyclonedds_env.h`, generated from its nros-knobs.toml),
    // refused through <nros/env.h> (RFC-0140 D11: logged once on `nros.env`,
    // and "unset" where the target has no environment).
    if (nros_cyclonedds_env_refuse_retired() != 0) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }

    // phase-454 W6.c — RFC-0100 D11. The image's configured heap, against the
    // floor this image's own type set needs. FIRST, before a single byte is
    // allocated: the failure this replaces is Cyclone running out of ddsrt
    // heap deep inside participant or entity creation, where
    // `ddsrt_mutex_init` swallows the ENOMEM and the image dies as an
    // anonymous `abort()` twenty seconds later somewhere else entirely
    // (issues 0371 / 0496).
    //
    // A FLOOR, so this can never refuse an image that would have worked — see
    // `heap_budget.hpp`. And silent when no budget is stated: the board that
    // says nothing gets no judgement.
    if (heap_budget_is_short()) {
        fprintf(stderr,
                "nros-rmw-cyclonedds: configured heap %zu bytes is below the %zu this "
                "image is certain to need (%u registered type(s), largest schema %u "
                "kinds). Raise the board's `[knobs.memory] heap_bytes` — "
                "CycloneDDS allocates every payload and every type descriptor from this "
                "heap, and exhausting it surfaces as an anonymous abort() far from the "
                "cause.\n",
                kHeapBudgetBytes, kRequiredHeapBytes,
                (unsigned)NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES,
                (unsigned)NROS_CYCLONEDDS_MAX_KINDS);
        return NROS_RMW_RET_BAD_ALLOC;
    }

    NROS_CYC_TRACE("session_create: domain=%u entering", domain_id);
    auto* state = alloc_session_state();
    if (state == nullptr) {
        NROS_CYC_TRACE("session_create: BAD_ALLOC for SessionState");
        return NROS_RMW_RET_BAD_ALLOC;
    }

// phase-206 W2 — the guard gained `has_user_cyclone_config()`.
//
// The embedded targets create the domain because they have no other way in.
// HOSTED POSIX deliberately does not: Cyclone's own loader reads
// `CYCLONEDDS_URI`, which is exactly the ROS 2 experience, and intercepting it
// would take that away. Issue 1814 — "embedded" is ONE predicate,
// `NROS_RMW_CYCLONEDDS_EMBEDDED_TARGET` in `cyclone_config.hpp`; this guard
// used to spell its own list naming `CONFIG_BOARD_NATIVE_SIM`, so every other
// Zephyr board skipped the baseline AND the Kconfig blob.
//
// But a bringup that SHIPS `rmw/cyclonedds.xml` has stated a config for every
// target it builds, and a file that silently applies on the RTOS and not on the
// host is worse than no file: the acceptance for this work item is that the
// same bytes take effect on both. So a baked config — and only a baked config —
// makes the hosted path create the domain too. An image with no bringup config
// keeps the old hosted behaviour byte for byte.
#if defined(NROS_RMW_CYCLONEDDS_EMBEDDED_TARGET)
#  define NROS_CYC_COMPOSE_DOMAIN 1
#else
#  define NROS_CYC_COMPOSE_DOMAIN 0
#endif

if (NROS_CYC_COMPOSE_DOMAIN || user_config[0] != '\0') {
    // Phase 192.4 — honor a user-supplied CYCLONEDDS_URI (inline XML or
    // `file://` ref) so the baked embedded runtime profile (buffer/stack
    // sizes, MaxAutoParticipantIndex, the 127.0.0.1 peer) is overridable
    // without recompiling. FreeRTOS/ThreadX have no env, so `nros_env_get`
    // returns null there — and native_sim's picolibc getenv sees no host
    // environment either (issue 0367). The hosted POSIX path below creates
    // the participant directly and already honors CYCLONEDDS_URI via
    // Cyclone's own config loader.
    //
    // Issue 0367 — beside the env var sits the Kconfig knob: a non-empty
    // CONFIG_NROS_CYCLONEDDS_CONFIG_XML (declared in zephyr/Kconfig since
    // phase 117, consumed nowhere until then) is the compile-time override
    // for targets where no environment exists. Kconfig strings can't carry
    // escaped double quotes comfortably — use single-quoted XML attributes
    // (Address='127.0.0.1') in the blob.
#if defined(CONFIG_NROS_CYCLONEDDS_CONFIG_XML)
    constexpr const char* kKconfigCycloneConfig = CONFIG_NROS_CYCLONEDDS_CONFIG_XML;
#else
    constexpr const char* kKconfigCycloneConfig = "";
#endif
    // phase-206 W1 — COMPOSE the three sources; do not choose between them.
    //
    // This was a three-way ternary, so naming ANY override discarded the
    // whole baked baseline — the `<Threads>` stack sizes above all, which
    // exist because a 1 KiB ddsrt default overflows `recv` on the first real
    // ROS payload. "Point me at a different peer" silently meant "and
    // reinstate that overflow".
    //
    // Cyclone splits this string on commas and parses every token into ONE
    // config, later tokens overriding earlier ones — so handing it all three
    // in increasing precedence is both the fix and the whole of it. See
    // `cyclone_config.hpp` for the parser evidence and for the one exception
    // (`<Thread>` is a list element, so it appends rather than overrides).
    //
    // `nros_env_get` (<nros/env.h>, RFC-0140 D11), not `::getenv`: the one
    // reader, which answers NULL where the target has no environment.
    // ORDER IS PRECEDENCE, lowest first (see `cyclone_config.hpp`): the baked
    // baseline, then the Kconfig blob, then the BRINGUP's own file, then the
    // environment. The bringup outranks Kconfig because it is the thing the
    // user authored for this system; the environment outranks the bringup
    // because that is how a ROS 2 user overrides a shipped config at run time
    // without rebuilding, and taking that away would be the opposite of this
    // phase's goal.
    const char* env_uri = nros_env_get(NROS_ENV_CYCLONEDDS_URI);
    // RFC-0140 D9 (phase-581 W13) — compare and report: the variable and a
    // baked file COMPOSE (both apply, the variable's values over the file's,
    // a list element appended), which a ROS 2 user who expects the variable
    // to replace the file would not guess. Once per process, on logger
    // `nros.env` (phase-581 W15).
    if (env_uri != nullptr && env_uri[0] != '\0' && user_config[0] != '\0') {
        // One `nros_log` record, whose body must fit its 256-byte buffer (a
        // longer one is dropped, not truncated): a long value is elided, as
        // the boot line elides a long locator.
        size_t uri_len = 0;
        while (env_uri[uri_len] != '\0') {
            ++uri_len;
        }
        static char line[224];
        snprintf(line, sizeof(line),
                 "CYCLONEDDS_URI=%s composes with the image's baked rmw_config: Cyclone "
                 "applies both, the variable's values over the file's (a list element "
                 "appends)",
                 uri_len > 64 ? "(long)" : env_uri);
        (void)nros_env_warn_once(NROS_ENV_CYCLONEDDS_URI, line);
    }
    const char* frags[4] = {kEmbeddedCycloneConfig, kKconfigCycloneConfig,
                            user_config, env_uri};
    // Static, not a local: `session_create` runs on the app task, and 4 KiB of
    // stack is a real ask on an RTOS whose Cyclone threads are hand-sized just
    // above. Cyclone copies the string (`ddsrt_strdup` in `ddsi_config_init`),
    // so it need not outlive this call — and session creation is a startup
    // path reached from one thread, which is what makes a shared buffer safe.
    static char cyc_config[kCycloneConfigMax];
    if (!compose_cyclone_config(cyc_config, sizeof(cyc_config), frags, 4)) {
        // Fail loud. A truncated config is unterminated XML, and Cyclone would
        // report it as a parse error against a string the user never wrote.
        NROS_CYC_TRACE("session_create: baked + override config exceeds %u bytes",
                       static_cast<unsigned>(kCycloneConfigMax));
        free_session_state(state);
        return NROS_RMW_RET_ERROR;
    }
    dds_entity_t domain = dds_create_domain(domain_id, cyc_config);
    if (domain < 0 && domain != DDS_RETCODE_PRECONDITION_NOT_MET) {
        free_session_state(state);
        return NROS_RMW_RET_ERROR;
    }
    if (domain > 0) {
        state->domain = domain;
    }
}  // NROS_CYC_COMPOSE_DOMAIN || user_config[0] != '\0'

    /* issue 0808 — honour `localhost_only`, so the field is a real control
     * rather than a carried value nobody reads (which the issue calls an inert
     * slot in a different costume).
     *
     * Cyclone expresses it as a participant QoS property that its RTPS layer
     * reads when choosing interfaces: restricting discovery to the loopback
     * interface. A caller asking for it on a backend that cannot do it must
     * still get a session — the contract for `mode` and for this field alike is
     * IGNORE, not reject — so a failure to set the property is not fatal. */
    dds_qos_t* pp_qos = nullptr;
    if (options != nullptr && options->localhost_only != 0) {
        pp_qos = dds_create_qos();
        if (pp_qos != nullptr) {
            const char* one = "1";
            dds_qset_prop(pp_qos, "__Interface/Networking/Localhost", one);
        }
    }

#if NROS_CYC_LISTENER
    /* Issue 1963 — the listener goes on the participant as it is CREATED, so
     * every reader inherits it. See `create_session_listener`. */
    state->listener = create_session_listener(state);
#endif
    NROS_CYC_TRACE("session_create: calling dds_create_participant");
    dds_entity_t pp = dds_create_participant(domain_id, pp_qos, state->listener);
    if (pp_qos != nullptr) {
        dds_delete_qos(pp_qos);
    }
    NROS_CYC_TRACE("session_create: dds_create_participant returned %d", (int)pp);
    if (pp < 0) {
        if (state->listener != nullptr) {
            dds_delete_listener(state->listener);
        }
        if (state->domain > 0) {
            (void)dds_delete(state->domain);
        }
        free_session_state(state);
        return NROS_RMW_RET_ERROR;
    }
    state->participant = pp;
    out->backend_data = state;

    // Phase 177.36 — stand up the ros_discovery_info graph publisher so stock
    // ROS 2 sees this participant's nodes. Best-effort: if the descriptor /
    // writer can't be created the graph stays inactive and interop degrades to
    // endpoint-only (pre-177.36) behaviour.
    //
    // Issue 1269 — `node_name` is NOT registered as a node here. It is the
    // session's open-time name, and in a multi-node image it names no
    // component: publishing it is what put a phantom `/node` in
    // `ros2 node list` beside (in fact instead of) the image's real nodes.
    // Nodes arrive through `node_create`, once per distinct node; a caller that
    // never names one still gets its endpoints attributed, via
    // `graph_node_of`'s fallback.
    (void)node_name;
    // GitHub #7351 -- the companion message type, registered before any
    // subscription can ask for it. Explicit for the reason the graph type's
    // is: the call keeps the register TU in the link.
    register_std_msgs_uint8_multi_array_0();
    graph_init(&state->graph, pp);
    return NROS_RMW_RET_OK;
}

// Phase 177.36 — expose the per-session graph so the endpoint-create paths
// (publisher/subscriber/service) can register their reader/writer GIDs.
GraphState* session_graph(rmw_session_t* session) {
    if (session == nullptr || session->backend_data == nullptr) return nullptr;
    return &as_state(session)->graph;
}

int graph_node_of(const rmw_node_t* node) {
    if (node == nullptr) return -1;
    GraphState* g = session_graph(node->session);
    if (g == nullptr) return -1;
    // The runtime's path: `create_node` ran and `backend_data` is our record.
    const int idx = graph_node_index(g, node->backend_data);
    if (idx >= 0) return idx;
    // A caller that drives the vtable directly may hand an endpoint a node it
    // never declared (NULL `backend_data` is what the ABI calls a pure
    // identity carrier). The node's name and namespace are still its identity,
    // so record it by them rather than attribute the endpoint to nobody.
    return graph_add_node(g, node->name, node->namespace_);
}

/* Issue 1269 — the `create_node` slot. The runtime calls it once per distinct
 * `(name, namespace_)` (`nros-rmw-cffi`'s node table), BEFORE handing the node
 * to any `create_*`, so this is where a node becomes visible on the graph. */
rmw_ret_t node_create(rmw_session_t* session, const char* name, const char* namespace_,
                      rmw_node_t* out) {
    if (session == nullptr || out == nullptr || name == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    GraphState* g = session_graph(session);
    if (g == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    const int idx = graph_add_node(g, name, namespace_);
    if (idx == kGraphNodeInvalid) return NROS_RMW_RET_INVALID_ARGUMENT;
    // Refused, not dropped: a node the graph cannot hold is a node
    // `ros2 node list` would silently lack, which is the defect itself. The
    // table is sized to the runtime's largest node count, so reaching this
    // means a caller outside the runtime declared more nodes than it can.
    if (idx == kGraphNodeFull) return NROS_RMW_RET_BAD_ALLOC;
    out->backend_data = &g->nodes[idx];
    return NROS_RMW_RET_OK;
}

/* The `destroy_node` slot — the pair `create_node` requires (`rmw_vtable.h`:
 * a backend that fills `backend_data` in create must fill this too). Called
 * from `close()`, before `destroy_session`, so the session is still open. */
rmw_ret_t node_destroy(rmw_node_t* node) {
    if (node == nullptr || node->backend_data == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    GraphState* g = session_graph(node->session);
    if (g == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    const int idx = graph_node_index(g, node->backend_data);
    if (idx < 0) return NROS_RMW_RET_INVALID_ARGUMENT;
    graph_remove_node(g, idx);
    node->backend_data = nullptr;
    return NROS_RMW_RET_OK;
}

rmw_ret_t session_destroy(rmw_session_t* session) {
    if (session == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    SessionState* state = as_state(session);
    if (state == nullptr) {
        return NROS_RMW_RET_OK; // already closed / never opened
    }
    /* Drop both callback pairs before anything they point at goes away: the
     * contexts belong to the executor. A handler still running reads null
     * pairs and returns. */
    state->wake_cb = nullptr;
    state->wake_ctx = nullptr;
    state->graph_cb = nullptr;
    state->graph_user_data = nullptr;
#if defined(NROS_RMW_CYCLONEDDS_FOREIGN_WAKE_BRIDGE)
    {
        const int32_t slot = __atomic_exchange_n(&state->foreign_slot, -1, __ATOMIC_ACQ_REL);
        if (slot >= 0) {
            nros_platform_foreign_wake_unbind(slot);
        }
    }
#endif
    if (state->participant > 0) {
        // dds_delete on the participant cascades to every child
        // entity (writers, readers, topics) it owns, and waits for any
        // listener callback running on them, so `state` is unreferenced
        // once it returns.
        (void)dds_delete(state->participant);
    }
    if (state->listener != nullptr) {
        // Cyclone copied the handlers into each entity; this frees only the
        // object `create_session_listener` allocated.
        dds_delete_listener(state->listener);
        state->listener = nullptr;
    }
    if (state->domain > 0) {
        (void)dds_delete(state->domain);
    }
    free_session_state(state);
    session->backend_data = nullptr;
    return NROS_RMW_RET_OK;
}

/* Issue 2217 (RFC-0113 D4) -- the session's readiness form, stated rather than
 * inferred from the `set_wake_callback` slot. The slot is always filled, and a
 * NO_FOREIGN_WAKE build used to answer it UNSUPPORTED while the runtime read
 * the slot's presence as Notify, so its executor parked on a wake nothing
 * posted. Notify exactly when the participant's listener is attached (a
 * foreign wake, or the platform's bridge, and the allocation succeeded); none
 * otherwise, which the runtime refuses at open (D5). */
rmw_ret_t session_readiness_source(const rmw_session_t* session, uint8_t* out_kind,
                                   int32_t* /*out_handle*/) {
    if (session == nullptr || session->backend_data == nullptr || out_kind == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
#if NROS_CYC_LISTENER
    const auto* state = static_cast<const SessionState*>(session->backend_data);
    *out_kind = has_listener(state) ? NROS_RMW_READINESS_NOTIFY : NROS_RMW_READINESS_NONE;
#else
    *out_kind = NROS_RMW_READINESS_NONE;
#endif
    return NROS_RMW_RET_OK;
}

rmw_ret_t session_drive_io(rmw_session_t* /*session*/, int32_t timeout_ms) {
    // Cyclone owns its own RX threads internally — `drive_io` has
    // nothing to pump. The data_available listener wakes the runtime
    // directly from inside Cyclone's worker (`on_data_available`).
    //
    // Phase 11W.10 — the executor spin loop calls drive_io as its
    // "wait up to timeout_ms for events" primitive. As a poll-only
    // backend with no async-wake callback, an instant return makes
    // `spin_once` free-run: the no_std Zephyr executor credits
    // `timeout_ms` to timers every call (no clock_us_fn), so a 1 Hz
    // timer fires hundreds of times/second and the writer-history
    // cache grows until the heap is exhausted. Sleep for timeout_ms
    // so the loop paces to real time, the credited delta matches
    // wall-clock, and the thread yields to the native_sim scheduler.
    // Cyclone's own RX threads keep delivering in parallel.
    //
    // The same pacing is required on hosted POSIX. With no async-wake
    // callback the executor's `spin_once` free-runs here; an instant
    // return makes it iterate sub-microsecond, and the runtime credits
    // timers by `elapsed.as_micros()`, which truncates each sub-µs
    // iteration to 0 — so wall-clock timers never accumulate and never
    // fire. Sleeping `timeout_ms` paces the loop to real time exactly
    // like the Zephyr branch.
#if defined(__ZEPHYR__)
    if (timeout_ms > 0) {
        (void)k_msleep(timeout_ms);
    }
#elif defined(NROS_PLATFORM_FREERTOS)
    if (timeout_ms > 0) {
        vTaskDelay(pdMS_TO_TICKS(timeout_ms));
    }
#elif defined(NROS_PLATFORM_THREADX)
    if (timeout_ms > 0) {
        platform_sleep_ms(static_cast<uint32_t>(timeout_ms));
    }
#else
    if (timeout_ms > 0) {
        struct timespec ts;
        ts.tv_sec = timeout_ms / 1000;
        ts.tv_nsec = static_cast<long>(timeout_ms % 1000) * 1000000L;
        (void)nanosleep(&ts, nullptr);
    }
#endif
    return NROS_RMW_RET_OK;
}

dds_entity_t session_participant(const rmw_session_t* session) {
    if (session == nullptr || session->backend_data == nullptr) {
        return 0;
    }
    return static_cast<const SessionState*>(session->backend_data)->participant;
}

} // namespace nros_rmw_cyclonedds
