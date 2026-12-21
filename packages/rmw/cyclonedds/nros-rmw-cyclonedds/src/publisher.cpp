// Publisher path — Phase 117.6 + 117.6.B + Phase 212.K.7.4.d, publish
// rewritten by issue 0970.
//
// Entity creation: registry lookup → topic (on OUR sertype) + writer + QoS.
// Data path: CDR bytes from runtime → dds_write of an `NrosCdrBlob` → wire.
//
// The bytes are no longer decoded on the way out. They used to be:
// `dds_stream_read_sample` filled a typed C struct which `dds_write` then
// re-serialized, because the topic was registered with `dds_create_topic(desc)`
// and Cyclone's own sertype only speaks typed samples. Registering our own
// sertype (issue 0970, `nros_sertype.hpp`) makes the sample a span of CDR, so
// `from_sample` copies it into a serdata and that is the whole of publish.
// The encapsulation header the caller supplies now reaches the wire verbatim
// rather than being parsed for its XCDR version and then regenerated.
//
// Phase 212.K.7.4.d retired the per-action manual ops-walking fast
// paths (~~`publish_goal_status_array`~~ + ~~`publish_fibonacci_feedback`~~).
// Those hardcoded `desc->m_ops[N]` offset reads under the assumption
// the descriptor was produced by the idlc static codegen; the K.7.4.b
// dynamic bridge emits structurally-identical-but-shifted op streams,
// so the hardcoded slot reads pointed at the wrong words and the
// server segfaulted on `memcpy(goal_id + uuid_off, ...)`. Both
// `GoalStatusArray_` and `_FeedbackMessage_` now flow through the
// same generic typed-sample path the rest of the backend uses, with
// one narrow wire-format adapter for the `_FeedbackMessage_` types
// (Rust serialises the action `goal_id` field with a `[4 u32=16]`
// length prefix as if it were a `sequence<octet>`, but the Cyclone
// IDL `Fibonacci_FeedbackMessage_ { octet goal_id[16]; … }` expects
// the 16 raw bytes inline). The receive side mirror is in
// `subscriber.cpp::insert_goal_id_len_at` (predates this commit).
//
// `src/sertype_min.hpp` used to carry the rationale for the round trip, ending
// "blocked on a future upstream API" — `dds_writer_lookup_serdatatype`. It was
// not: that API recovers a sertype you do not own, and owning ours removes the
// need for it. `service.cpp` is the last user of that builder.

#include "internal.hpp"

#include "descriptors.hpp"
#include "nros_sertype.hpp"
#include "qos.hpp"
#include "topic_prefix.hpp"

#include <dds/dds.h>
#include <dds/ddsi/ddsi_sertype.h>

#include <cstdlib>
#include <cstdint>
#include <cstring>
#include <new>

namespace nros_rmw_cyclonedds {

namespace {

struct PubState {
    dds_entity_t topic{0};
    dds_entity_t writer{0};
    const dds_topic_descriptor_t* desc{nullptr};
    // Issue 1231 — the liveliness kind this writer was CREATED with, kept
    // because `publisher_assert_liveliness` is a no-op for every kind but the
    // manual ones, and reading it back per call would mean a `dds_get_qos`
    // allocation on a keepalive path. Same shape as the zenoh shim's
    // `liveliness_kind` field.
    bool manual_liveliness{false};
    /// Issue 1269 — the graph this writer is listed in, so destroying the
    /// publisher takes its GID back out of `ros_discovery_info`.
    GraphState* graph{nullptr};
    /// Issue 1972 — what PUBLICATION_MATCHED / `PUBLISHER_INCOMPATIBLE_TYPE`
    /// last reported (see `EventSeen`).
    EventSeen matched_seen{};
    EventSeen incompatible_seen{};
};

inline PubState* as_state(const rmw_publisher_t* p) {
    return static_cast<PubState*>(p->backend_data);
}

// The encapsulation header used to be parsed here for its XCDR version, to tell
// `dds_istream_init` how to decode the body. Nothing decodes the body any more,
// so the version is the publisher's business and not ours — the four bytes go
// out as they came in, which is also what keeps an XCDR2 producer's framing
// intact instead of flattening it to whatever we re-encoded as.

bool type_ends_with(const dds_topic_descriptor_t* desc, const char* suffix) {
    if (desc == nullptr || desc->m_typename == nullptr || suffix == nullptr) {
        return false;
    }
    const std::size_t len = std::strlen(desc->m_typename);
    const std::size_t slen = std::strlen(suffix);
    return len >= slen && std::strcmp(desc->m_typename + len - slen, suffix) == 0;
}

bool writer_matched(dds_entity_t writer) {
    dds_publication_matched_status_t status{};
    return dds_get_publication_matched_status(writer, &status) == DDS_RETCODE_OK &&
           status.current_count > 0;
}

rmw_ret_t wait_for_writer_match(dds_entity_t writer, uint64_t deadline_ms) {
    while (platform_now_ms() < deadline_ms) {
        if (writer_matched(writer)) return NROS_RMW_RET_OK;
        platform_sleep_ms(5);
    }
    return NROS_RMW_RET_TIMEOUT;
}

} // namespace

rmw_ret_t publisher_create(const rmw_node_t* node, const rmw_message_type_support_t* type_support,
                                const char* topic_name,
                                uint32_t /*domain_id*/, const rmw_qos_profile_t* qos,
                                const rmw_publisher_options_t* options,
                                rmw_publisher_t* out) {
    /* GitHub #7382 -- this backend does not send E2E companion frames, so it
     * refuses a companion publisher rather than publish the topic alone
     * (`rmw_publisher_options_t.e2e_companion`). */
    if (options != nullptr && options->e2e_companion != 0u) return NROS_RMW_RET_UNSUPPORTED;
    /* phase-406 W1 — one argument in, two locals out, so the body below is
       unchanged. A NULL type support is INVALID_ARGUMENT rather than an
       empty type: the identity is what the entity is keyed on, and one
       created without it matches nothing and reports nothing. */
    if (type_support == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    const char* type_name = type_support->type_name;
    (void)type_name;
    // Phase 376 W5/B1 — the entity is created ON ITS NODE, as upstream does.
    // The node carries the route to its session (our `context`).
    if (node == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    rmw_session_t* session = node->session;
    if (out == nullptr || session == nullptr || topic_name == nullptr || type_name == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    out->backend_data = nullptr;
    out->can_loan_messages = false;

    dds_entity_t pp = session_participant(session);
    if (pp == 0) {
        return NROS_RMW_RET_ERROR;
    }

    char eff_type[256];
    if (!action_topic_type(topic_name, type_name, eff_type, sizeof(eff_type))) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    const dds_topic_descriptor_t* desc = find_descriptor(eff_type);
    if (desc == nullptr) {
        return NROS_RMW_RET_UNSUPPORTED;
    }

    auto* state = new (std::nothrow) PubState();
    if (state == nullptr) {
        return NROS_RMW_RET_BAD_ALLOC;
    }

    // Phase 117.X.2: prepend `rt/` so we match `rmw_cyclonedds_cpp`'s
    // wire-level topic naming. Idempotent + env-opt-out via
    // NROS_CYCLONEDDS_SKIP_PREFIX=1.
    char prefixed[256];
    if (!topic_prefix::apply(topic_name, "rt", prefixed, sizeof(prefixed))) {
        delete state;
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    // Issue 0970 — our sertype, not the descriptor's, so the writer's samples
    // are CDR. The type name is the descriptor's, so SEDP is unchanged.
    struct ddsi_sertype* st = create_nros_sertype(desc);
    if (st == nullptr) {
        // Keyed type, or out of memory. Keyed is a refusal, not a fallback:
        // see `nros_sertype.hpp`.
        delete state;
        return NROS_RMW_RET_UNSUPPORTED;
    }
    dds_entity_t topic = dds_create_topic_sertype(pp, prefixed, &st, nullptr, nullptr, nullptr);
    if (topic < 0) {
        // Ownership only transfers on success.
        ddsi_sertype_unref(st);
        delete state;
        return NROS_RMW_RET_ERROR;
    }
    state->topic = topic;
    state->desc = desc;

    // Issue 1231 — MANUAL_BY_NODE folds to MANUAL_BY_TOPIC in `make_dds_qos`
    // (Cyclone has no BY_NODE), so both spellings are "manual" here. Anything
    // else — AUTOMATIC, SYSTEM_DEFAULT, a NULL profile — leaves the writer on
    // Cyclone's default AUTOMATIC, where an assertion has nothing to renew.
    state->manual_liveliness =
        qos != nullptr && (qos->liveliness_kind == NROS_RMW_LIVELINESS_MANUAL_BY_TOPIC ||
                           qos->liveliness_kind == NROS_RMW_LIVELINESS_MANUAL_BY_NODE);

    dds_qos_t* dq = (qos != nullptr) ? make_dds_qos(qos) : nullptr;
    dds_entity_t writer = dds_create_writer(pp, topic, dq, nullptr);
    if (dq != nullptr) {
        dds_delete_qos(dq);
    }
    if (writer < 0) {
        (void)dds_delete(topic);
        delete state;
        return NROS_RMW_RET_ERROR;
    }
    state->writer = writer;

    out->backend_data = state;
    // Phase 177.36 / issue 1269 — listed under the node that created it.
    state->graph = session_graph(session);
    graph_track_writer(state->graph, graph_node_of(node), writer);
    return NROS_RMW_RET_OK;
}

rmw_ret_t publisher_destroy(rmw_publisher_t* publisher) {
    if (publisher == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    PubState* state = as_state(publisher);
    // No backend state: never created, or destroyed once already. Upstream
    // calls a handle it does not recognise INVALID_ARGUMENT, and a silent
    // second destroy is exactly the bug this return type exists to surface.
    if (state == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    // Phase 376 W5 — these were `(void)`-cast. A writer or topic that Cyclone
    // refuses to delete is the leak the caller now gets to hear about; the
    // teardown still runs to completion either way, because leaving the C++
    // state behind would turn one leak into two.
    //
    // Issue 1269 — out of the graph first. Nothing ever untracked, so a
    // destroyed publisher stayed in `ros_discovery_info` for the life of the
    // session. Only while the writer is still a live entity: that implies its
    // participant is, and so the session state `graph` points into.
    if (state->graph != nullptr && state->writer > 0 && dds_get_participant(state->writer) > 0) {
        graph_untrack_writer(state->graph, state->writer);
    }
    // Issue 2181 — a writer deleted with its participant is not a failure.
    dds_return_t writer_rc = delete_owned_entity(state->writer);
    dds_return_t topic_rc = delete_owned_entity(state->topic);
    delete state;
    publisher->backend_data = nullptr;
    if (writer_rc < 0 || topic_rc < 0) return NROS_RMW_RET_ERROR;
    return NROS_RMW_RET_OK;
}

// Status events (issue 0780), publisher side. POLLED — see the long note in
// `subscriber.cpp`: `dds_get_*_status` resets the change counters as it reads
// them, which IS take semantics, and a listener would fire on Cyclone's worker
// thread with nowhere safe to hand it to.
rmw_ret_t publisher_take_event(const rmw_publisher_t* publisher, rmw_event_type_t kind,
                                    rmw_event_payload_t* out, bool* taken) {
    if (out == nullptr || taken == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    *taken = false;
    if (publisher == nullptr || publisher->backend_data == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    PubState* state = as_state(publisher);
    if (state == nullptr || state->writer <= 0) return NROS_RMW_RET_INVALID_ARGUMENT;

    switch (kind) {
        case NROS_RMW_EVENT_LIVELINESS_LOST: {
            dds_liveliness_lost_status_t st{};
            if (dds_get_liveliness_lost_status(state->writer, &st) != DDS_RETCODE_OK) {
                return NROS_RMW_RET_ERROR;
            }
            if (st.total_count_change <= 0) return NROS_RMW_RET_OK;
            out->count.total_count = st.total_count;
            out->count.total_count_change = static_cast<uint32_t>(st.total_count_change);
            *taken = true;
            return NROS_RMW_RET_OK;
        }
        case NROS_RMW_EVENT_OFFERED_DEADLINE_MISSED: {
            dds_offered_deadline_missed_status_t st{};
            if (dds_get_offered_deadline_missed_status(state->writer, &st) != DDS_RETCODE_OK) {
                return NROS_RMW_RET_ERROR;
            }
            if (st.total_count_change <= 0) return NROS_RMW_RET_OK;
            out->count.total_count = st.total_count;
            out->count.total_count_change = static_cast<uint32_t>(st.total_count_change);
            *taken = true;
            return NROS_RMW_RET_OK;
        }
        // Issue 1972 — matched subscriptions, from Cyclone's own match status
        // (QoS-compatible readers only, as upstream counts them).
        case NROS_RMW_EVENT_PUBLICATION_MATCHED: {
            dds_publication_matched_status_t st{};
            if (dds_get_publication_matched_status(state->writer, &st) != DDS_RETCODE_OK) {
                return NROS_RMW_RET_ERROR;
            }
            if (matched_report(&state->matched_seen, st.total_count, st.current_count,
                               &out->matched)) {
                *taken = true;
            }
            return NROS_RMW_RET_OK;
        }
        // Issue 1972 — readers on our topic name with another type, from the
        // builtin DCPSSubscription topic (see `graph_count_type_mismatch`).
        case NROS_RMW_EVENT_PUBLISHER_INCOMPATIBLE_TYPE: {
            const int n = count_type_mismatch(state->graph, state->writer, state->topic,
                                              state->desc, /*writers=*/false);
            if (n < 0) return NROS_RMW_RET_ERROR;
            if (incompatible_type_report(&state->incompatible_seen, static_cast<uint32_t>(n),
                                         &out->incompatible_type)) {
                *taken = true;
            }
            return NROS_RMW_RET_OK;
        }
        // Subscription-side kinds on a publisher: a caller error, reported as
        // one rather than as an eternally empty poll.
        case NROS_RMW_EVENT_LIVELINESS_CHANGED:
        case NROS_RMW_EVENT_REQUESTED_DEADLINE_MISSED:
        case NROS_RMW_EVENT_MESSAGE_LOST:
        case NROS_RMW_EVENT_SUBSCRIPTION_MATCHED:
        case NROS_RMW_EVENT_SUBSCRIPTION_INCOMPATIBLE_TYPE:
        default:
            return NROS_RMW_RET_INVALID_ARGUMENT;
    }
}

// Issue 1231 — MANUAL_BY_TOPIC liveliness, publisher side. This slot was NULL,
// under a comment that only ever explained the two `*_event_init` hooks beside
// it, so its absence read as an oversight and could not be told from a
// decision. It was an oversight: the mapping is one call.
//
// MEASURED in the pinned fork (0.10.5, `67ff7518`), not read off upstream docs:
//
//   `dds_assert_liveliness(writer)` (`ddsc/src/dds_entity.c:1558`) pins the
//   entity and, for `DDS_KIND_WRITER`, calls `write_hb_liveliness`
//   (`ddsi/src/q_transmit.c:724`). That renews `wr->lease` when the writer's
//   kind is MANUAL_BY_TOPIC (or the participant's `minl_man` lease for
//   MANUAL_BY_PARTICIPANT) and then sends a Heartbeat submessage. The lease is
//   registered at writer creation for any non-AUTOMATIC kind with a finite
//   duration (`ddsi_endpoint.c:1006`) with NO dependency on a matched reader,
//   and the housekeeping thread's expiry path runs
//   `ddsi_writer_set_notalive(wr, true)` -> `DDS_LIVELINESS_LOST_STATUS`
//   (`q_lease.c:297`, `ddsi_endpoint.c:728`). So the renewal is observable
//   locally through our own `publisher_take_event`, which is what
//   `tests/assert_liveliness.cpp` provokes rather than asserting an OK return.
//
// Two things follow, and both are why the call is gated on the kind rather
// than forwarded unconditionally:
//
//   * For AUTOMATIC / NONE / SYSTEM_DEFAULT there is no lease to renew, so the
//     call would reduce to an unsolicited Heartbeat. `rmw_vtable.h` documents
//     this slot as a no-op returning OK for those kinds and the zenoh shim
//     implements exactly that; forwarding anyway would make Cyclone the odd
//     backend AND cost wire traffic for nothing.
//   * The 0.10.5 writer branch LEAKS on its failure paths: a failed
//     `dds_entity_lock` returns with the entity still pinned, and a failed
//     `write_hb_liveliness` returns with it pinned AND locked, which wedges
//     every later operation on that writer. That is vendored code with its own
//     patch-line workflow, so the rule available here is the narrow one: only
//     make the call when it can actually do something.
//
// Not established, and deliberately not claimed: whether any nano-ros consumer
// wants MANUAL_BY_TOPIC on Cyclone. Nothing in the tree asks for it today —
// but that is an argument about demand, not about correctness, and an
// unexplained NULL was the worse record either way.
rmw_ret_t publisher_assert_liveliness(const rmw_publisher_t* publisher) {
    if (publisher == nullptr || publisher->backend_data == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    PubState* state = as_state(publisher);
    if (state == nullptr || state->writer <= 0) return NROS_RMW_RET_INVALID_ARGUMENT;
    if (!state->manual_liveliness) {
        // The ABI's documented no-op. Not an error: an application that calls
        // this unconditionally is following the rule upstream states.
        return NROS_RMW_RET_OK;
    }
    return dds_assert_liveliness(state->writer) == DDS_RETCODE_OK ? NROS_RMW_RET_OK
                                                                  : NROS_RMW_RET_ERROR;
}

rmw_ret_t publisher_publish_raw(const rmw_publisher_t* publisher,
                                     rmw_byte_span_t payload) {
    /* phase-406 W2 — by value; unpacked so the body is unchanged. */
    const uint8_t* data = payload.data;
    const size_t len = payload.len;
    if (publisher == nullptr || data == nullptr || len < 4) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    PubState* state = as_state(publisher);
    if (state == nullptr || state->desc == nullptr) {
        return NROS_RMW_RET_ERROR;
    }
    const dds_topic_descriptor_t* desc = state->desc;

    // 233.6 — the Rust runtime serialises the action `goal_id` as the fixed
    // `octet[16]` the Cyclone IDL declares (no `[4 u32=16]` sequence-style
    // prefix), matching ROS 2 `unique_identifier_msgs/UUID`. That mattered when
    // the bytes were fed to `dds_stream_read_sample` against the descriptor's
    // layout; now they are not decoded here at all, so the only thing that has
    // to agree is the publisher and its remote reader.

    // For action status (e.g. `GoalStatusArray_`) the publisher only
    // emits valid wire data once at least one reader has matched (the
    // action client's status sub). Without this gate the first
    // `dds_write` lands in an empty pub-set under VOLATILE QoS and is
    // silently dropped (Phase 171.0.a established the matched-status
    // gate for the service request path; the action status topic has
    // the same dependency).
    if (type_ends_with(desc, "::GoalStatusArray_")) {
        const uint64_t deadline = platform_now_ms() + 2000;
        if (wait_for_writer_match(state->writer, deadline) != NROS_RMW_RET_OK) {
            return NROS_RMW_RET_OK;
        }
    }

    // Issue 0970 — the sample IS the caller's bytes. `from_sample` copies them
    // into the serdata (the one copy a `dds_write` that returns before the
    // network does cannot avoid), and no scratch buffer, typed struct or
    // istream is allocated on the way.
    const NrosCdrBlob blob{data, len};
    dds_return_t r = dds_write(state->writer, &blob);

    return (r == DDS_RETCODE_OK) ? NROS_RMW_RET_OK : NROS_RMW_RET_ERROR;
}

dds_entity_t publisher_writer(const rmw_publisher_t* publisher) {
    if (publisher == nullptr || publisher->backend_data == nullptr) return 0;
    return static_cast<const PubState*>(publisher->backend_data)->writer;
}

} // namespace nros_rmw_cyclonedds
