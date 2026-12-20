// Subscriber path — Phase 117.6 + 117.6.B, receive rewritten by issue 0969.
//
// Entity creation: registry lookup → topic + reader + QoS.
// Data path: dds_takecdr → ddsi_serdata_to_ser into the caller's buffer.
//
// The receive path USED to deserialize the wire CDR into a typed sample and
// then re-serialize it (`dds_take` → `dds_stream_write_sample`), because
// `sertype_min.hpp` recorded the raw-CDR API as blocked on Cyclone exposing
// `dds_writer_lookup_serdatatype`. That blocker is real for the PUBLISH
// direction and does not exist here: `dds_takecdr` takes only a reader entity,
// and the reader already owns its sertype from `dds_create_topic(desc)`. The
// serdata Cyclone hands back is already holding the wire bytes;
// `ddsi_serdata_to_ser` copies them — encapsulation header included, since
// `serdata_default_get_size` counts the `CDRHeader` and `to_ser` starts at
// `&d->hdr` — straight into the caller's buffer. One copy, no typed sample, no
// ostream, no re-encode. This is the shape `rmw_cyclonedds_cpp`'s
// `rmw_take_serialized_message` has always had.
//
// Consequence worth stating, because it is a behaviour change and not only a
// cost one: the caller now sees the WIRE representation rather than one this
// backend re-encoded as XCDR1 in native byte order. That is the point — an
// XCDR2 publisher's bytes now reach `CdrReader::new_with_header`, which
// dispatches on the encapsulation id. It also means a big-endian peer is no
// longer silently normalised to little-endian on the way through. nros-serdes
// decodes little-endian unconditionally, so a BE peer was never supported
// end-to-end anyway; this backend was the only one papering over that, and it
// now behaves like the rest.

#include "internal.hpp"

#include "descriptors.hpp"
#include "nros_sertype.hpp"
#include "qos.hpp"
#include "topic_prefix.hpp"

#include <dds/dds.h>
#include <dds/ddsi/ddsi_serdata.h>
#include <dds/ddsi/ddsi_sertype.h>

#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <new>

namespace nros_rmw_cyclonedds {

namespace {

struct SubState {
    dds_entity_t topic{0};
    dds_entity_t reader{0};
    /// The type this subscription was created against. The data path no longer
    /// reads it — `dds_takecdr` needs only the reader — but it is the
    /// subscription's type identity, and issue 0970 needs it to build the
    /// sertype that replaces `dds_create_topic(desc)`.
    const dds_topic_descriptor_t* desc{nullptr};
    /// Issue 0971 — a `BUFFER_TOO_SMALL` that happened where it could not be
    /// returned.
    ///
    /// `take_sequence` is contractually a COUNT: "partial drains MUST use the
    /// count form, not error-out" (`rmw_vtable.h`). So a batch that stops
    /// because a sample did not fit the caller's slot has nowhere to put the
    /// status, and used to discard it — leaving a partial drain and a drained
    /// reader indistinguishable.
    ///
    /// It is parked here and delivered by the NEXT take instead. That is the
    /// shape `nros-verification`'s `take_post_fix` proves for the single
    /// take — check the flag first, clear it, return the error, take nothing —
    /// moved one call later, because that is where the contract leaves room.
    bool pending_too_small{false};
    /// Issue 1612 — the serdata size of the sample that set
    /// `pending_too_small`, so the take that reports the park can still say
    /// how big the dropped sample was (`rmw_entity.h`, `rmw_mut_byte_span_t`).
    size_t pending_too_small_len{0};
    /// Issue 1269 — the graph this reader is listed in (see PubState::graph).
    GraphState* graph{nullptr};
    /// Issue 1972 — what `SUBSCRIPTION_MATCHED` /
    /// `SUBSCRIPTION_INCOMPATIBLE_TYPE` last reported (see `EventSeen`).
    EventSeen matched_seen{};
    EventSeen incompatible_seen{};
    /// phase-397 W2.b — this reader's `set_on_new_message_callback`.
    EntityWake wake{};
    /// Issue 1495 — publication handle → writer GUID, for `take_with_info`.
    ///
    /// A sample carries its writer's instance HANDLE, which is local to this
    /// participant and means nothing to anyone else; the GUID is the identity
    /// `get_gid_for_publisher` reports and a peer's graph prints. The lookup
    /// (`dds_get_matched_publication_data`) allocates, so the last few answers
    /// are kept: a subscription almost always hears from a handful of
    /// writers, and a miss costs one lookup, never a wrong answer.
    struct WriterGuid {
        dds_instance_handle_t handle;
        dds_guid_t guid;
    };
    static constexpr size_t kWriterGuidCache = 4;
    WriterGuid writer_guids[kWriterGuidCache]{};
    size_t writer_guid_next{0};
};

inline SubState* as_state(const rmw_subscription_t* s) {
    return static_cast<SubState*>(s->backend_data);
}

} // namespace

/// `options` is unused apart from `e2e_companion`, which is refused below, and
/// issue 0958 is why the rest is a decision rather than an omission.
///
/// `rmw_subscription_options_t::rx_buffer_hint` tells a backend how many bytes a
/// receive buffer needs for this type, so a size-classing backend (zenoh-pico)
/// can pick a class. This backend has no receive buffer to class:
///
///   * the sample arrives in a serdata, sized by the sample and allocated by
///     `nros_sertype.cpp` at the moment it arrives;
///   * the destination is the CALLER's buffer, whose capacity arrives on every
///     `take` and is authoritative there.
///
/// Before issue 0969 there was exactly one candidate consumer: the `dds_ostream`
/// that re-serialised the typed sample grew by `realloc`, and an initial size
/// would have saved those reallocs. That ostream went with the round trip, and
/// with it the last thing a hint could have sized.
///
/// So the field is INAPPLICABLE here rather than unimplemented, and the
/// difference matters to anyone measuring: a Cyclone consumer can set the hint,
/// do everything the sizing campaign asks, and correctly observe nothing change
/// in this backend. What DOES change is the executor's arena, which nano-ros
/// sizes itself from the same bound — measure the arena, not the backend.
///
/// The ABI declares the field advisory and says a backend MAY ignore it
/// (`rmw_entity.h`). What it may not do is ignore it silently, which is the state
/// issue 0958 opened against: the parameter was discarded at a bare
/// `/*options*/` with nothing for a reader to find.
rmw_ret_t subscription_create(const rmw_node_t* node,
                              const rmw_message_type_support_t* type_support,
                              const char* topic_name, uint32_t /*domain_id*/,
                              const rmw_qos_profile_t* qos,
                              const rmw_subscription_options_t* options /* see above */,
                              rmw_subscription_t* out) {
    /* GitHub #7325 -- this backend does not verify E2E companion frames, so it
     * refuses a companion subscription rather than open it as an ordinary one
     * (`rmw_subscription_options_t.e2e_companion`). */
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

    auto* state = new (std::nothrow) SubState();
    if (state == nullptr) {
        return NROS_RMW_RET_BAD_ALLOC;
    }

    // Phase 117.X.2: prepend `rt/` to match `rmw_cyclonedds_cpp`'s
    // wire-level topic naming.
    char prefixed[256];
    if (!topic_prefix::apply(topic_name, "rt", prefixed, sizeof(prefixed))) {
        delete state;
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    // Issue 0970 — register OUR sertype rather than the descriptor's, so the
    // reader's samples are CDR rather than typed C structs. The type name is
    // the descriptor's, so what SEDP advertises is unchanged.
    struct ddsi_sertype* st = create_nros_sertype(desc);
    if (st == nullptr) {
        // Keyed type, or out of memory. Keyed is a real refusal rather than a
        // fallback: see `nros_sertype.hpp`.
        delete state;
        return NROS_RMW_RET_UNSUPPORTED;
    }
    dds_entity_t topic = dds_create_topic_sertype(pp, prefixed, &st, nullptr, nullptr, nullptr);
    if (topic < 0) {
        // Ownership only transfers on success, so this one is still ours.
        ddsi_sertype_unref(st);
        delete state;
        return NROS_RMW_RET_ERROR;
    }
    state->topic = topic;
    state->desc = desc;

    dds_qos_t* dq = (qos != nullptr) ? make_dds_qos(qos) : nullptr;
    dds_entity_t reader = dds_create_reader(pp, topic, dq, nullptr);
    if (dq != nullptr) {
        dds_delete_qos(dq);
    }
    if (reader < 0) {
        (void)dds_delete(topic);
        delete state;
        return NROS_RMW_RET_ERROR;
    }
    state->reader = reader;

    out->backend_data = state;
    // Phase 177.36 / issue 1269 — listed under the node that created it.
    state->graph = session_graph(session);
    graph_track_reader(state->graph, graph_node_of(node), reader);
    return NROS_RMW_RET_OK;
}

rmw_ret_t subscription_destroy(rmw_subscription_t* subscriber) {
    if (subscriber == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    SubState* state = as_state(subscriber);
    if (state == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    // Issue 1269 — see `publisher_destroy`: out of the graph while live.
    if (state->graph != nullptr && state->reader > 0 && dds_get_participant(state->reader) > 0) {
        graph_untrack_reader(state->graph, state->reader);
    }
    entity_wake_release(state->reader, &state->wake);
    // Issue 2181 — a reader deleted with its participant is not a failure.
    dds_return_t reader_rc = delete_owned_entity(state->reader);
    dds_return_t topic_rc = delete_owned_entity(state->topic);
    delete state;
    subscriber->backend_data = nullptr;
    if (reader_rc < 0 || topic_rc < 0) return NROS_RMW_RET_ERROR;
    return NROS_RMW_RET_OK;
}

rmw_ret_t subscription_set_on_new_message_callback(rmw_subscription_t* subscription,
                                                   rmw_event_callback_t callback,
                                                   const void* user_data) {
    if (subscription == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    SubState* state = as_state(subscription);
    if (state == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    return entity_wake_set(state->reader, &state->wake, callback, user_data);
}

/// One take, reporting the sample's `dds_sample_info_t` to `si_out` when the
/// caller wants it. `subscription_take` and `subscription_take_with_info` are
/// this function with and without that out-parameter — one body, so the two
/// entry points cannot disagree about which sample they return.
static rmw_ret_t take_one(const rmw_subscription_t* subscriber, rmw_mut_byte_span_t* out,
                          bool* out_taken, dds_sample_info_t* si_out) {
    /* phase-406 W2 — by pointer: `capacity` in, `len` out. */
    if (out == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    uint8_t* buf = out->data;
    const size_t buf_len = out->capacity;
    size_t* out_len = &out->len;
    // Phase 376 W3.b/W3.d step A — upstream `rmw_take`'s shape. The parameter
    // is `out_taken`, not upstream's `taken`: this function already has a
    // `dds_return_t taken` holding Cyclone's sample count, and the two would
    // shadow — a name collision the compiler caught, between two things that
    // both legitimately mean "taken".
    if (subscriber == nullptr || buf == nullptr || out_len == nullptr || out_taken == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    SubState* state = as_state(subscriber);
    if (state == nullptr || state->reader <= 0) {
        return NROS_RMW_RET_ERROR;
    }

    // Issue 0971 — deliver a status a previous batch could not return, before
    // taking anything. Taking nothing is the point: the caller has to be able
    // to act on it before it asks for more.
    if (state->pending_too_small) {
        state->pending_too_small = false;
        *out_len = state->pending_too_small_len; // issue 1612
        return NROS_RMW_RET_BUFFER_TOO_SMALL;
    }

    // Skip invalid samples rather than reporting "nothing taken" on the first
    // one, as `rmw_take_ser_int` does. A dispose/unregister notification used
    // to mask any valid sample queued behind it for a whole poll cycle. The
    // loop terminates because each `dds_takecdr` removes what it returns.
    struct ddsi_serdata* d = nullptr;
    dds_sample_info_t si[1];
    for (;;) {
        dds_return_t taken = dds_takecdr(state->reader, &d, 1, si, DDS_ANY_STATE);
        if (taken < 0) {
            return NROS_RMW_RET_ERROR;
        }
        if (taken == 0) {
            // Empty subscription: OK with `taken = false`, not a sentinel.
            *out_taken = false;
            return NROS_RMW_RET_OK;
        }
        if (si[0].valid_data) {
            break;
        }
        ddsi_serdata_unref(d);
        d = nullptr;
    }

    // `ddsi_serdata_size` counts the 4-byte `CDRHeader`, and `to_ser` copies
    // from `&d->hdr`, so this one call delivers header + payload in the wire's
    // own representation. No header is synthesised here any more.
    //
    // 233.6 — the action `goal_id` is a fixed `octet[16]` on both the IDL and
    // the Rust runtime side (ROS 2 `unique_identifier_msgs/UUID`), so the wire
    // bytes already match what the Rust read path expects; the old
    // ~~`insert_goal_id_len_at`~~ adapter was removed with its publisher mirror.
    const uint32_t total = ddsi_serdata_size(d);
    if (buf_len < total) {
        ddsi_serdata_unref(d);
        // Issue 1612 — the serdata knows the sample's size before any copy, so
        // the refusal can carry it: the caller names what it dropped.
        *out_len = static_cast<size_t>(total);
        return NROS_RMW_RET_BUFFER_TOO_SMALL;
    }
    ddsi_serdata_to_ser(d, 0, total, buf);
    ddsi_serdata_unref(d);

    *out_len = static_cast<size_t>(total);
    *out_taken = true;
    if (si_out != nullptr) {
        *si_out = si[0];
    }
    return NROS_RMW_RET_OK;
}

rmw_ret_t subscription_take(const rmw_subscription_t* subscriber, rmw_mut_byte_span_t* out,
                            bool* out_taken) {
    return take_one(subscriber, out, out_taken, nullptr);
}

/// Issue 1495 — the writer GUID behind a publication handle, or false.
static bool writer_guid_of(SubState* state, dds_instance_handle_t handle, dds_guid_t* out) {
    if (handle == 0) {
        return false;
    }
    for (const auto& e : state->writer_guids) {
        if (e.handle == handle) {
            *out = e.guid;
            return true;
        }
    }
    dds_builtintopic_endpoint_t* ep = dds_get_matched_publication_data(state->reader, handle);
    if (ep == nullptr) {
        // The writer is already gone (unmatched between delivery and this
        // take). Not an error: the gid is reported unknown, the sample is not.
        return false;
    }
    *out = ep->key;
    dds_builtintopic_free_endpoint(ep);
    state->writer_guids[state->writer_guid_next] = SubState::WriterGuid{handle, *out};
    state->writer_guid_next = (state->writer_guid_next + 1) % SubState::kWriterGuidCache;
    return true;
}

/// Issue 1495 — `take` plus the sample's metadata.
///
/// This is the C-backend half of the publisher-gid defect. Before it, a pure
/// C/C++ backend had no way to report metadata at all — the runtime's side
/// table is written only by the Rust adapter — so a Cyclone `message_info()`
/// callback saw `None`. `rmw_vtable.h`'s `take_with_info` slot is the channel
/// that was designed for it; the runtime now dispatches it.
///
/// What each field is, and what it is NOT:
///
/// * `publisher_gid` — the WRITER GUID, zero-padded: the same 16 bytes
///   `cyclone_get_gid_for_publisher` reports for that writer and a peer's
///   `ros2 topic info --verbose` prints for it. Deliberately not what a stock
///   Humble `rmw_cyclonedds_cpp` subscriber reports there: it copies the
///   8-byte publication HANDLE (`rmw_node.cpp`, 1.3.4), a participant-local
///   number no other participant and no gid query can match. Unknown (all
///   zero) when the writer has unmatched before the take.
/// * `source_timestamp` — the writer's stamp, ns.
/// * `received_timestamp` — 0, "not stamped": Cyclone 0.10's sample info
///   carries no reception time and a stamp taken HERE would be the take time,
///   which is a different fact.
/// * both sequence numbers — the UNSUPPORTED sentinel. 0.10's sample info has
///   none, and a counter of our own would be a reception count posing as the
///   writer's.
/// * `from_intra_process` — the writer's GUID prefix is our participant's.
///
/// The implementation identifier is set by the vtable wrapper, which owns it.
rmw_ret_t subscription_take_with_info(const rmw_subscription_t* subscriber,
                                      rmw_mut_byte_span_t* out, bool* out_taken,
                                      rmw_message_info_t* info) {
    if (info == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    dds_sample_info_t si;
    std::memset(&si, 0, sizeof(si));
    const rmw_ret_t rc = take_one(subscriber, out, out_taken, &si);
    if (rc != NROS_RMW_RET_OK || !*out_taken) {
        return rc;
    }
    std::memset(info, 0, sizeof(*info));
    info->source_timestamp = static_cast<rmw_time_point_value_t>(si.source_timestamp);
    info->received_timestamp = 0;
    info->publication_sequence_number = RMW_MESSAGE_INFO_SEQUENCE_NUMBER_UNSUPPORTED;
    info->reception_sequence_number = RMW_MESSAGE_INFO_SEQUENCE_NUMBER_UNSUPPORTED;

    SubState* state = as_state(subscriber);
    dds_guid_t writer;
    if (writer_guid_of(state, si.publication_handle, &writer)) {
        static_assert(sizeof(writer.v) <= RMW_GID_STORAGE_SIZE, "cyclone GUID must fit rmw_gid_t");
        std::memcpy(info->publisher_gid.data, writer.v, sizeof(writer.v));
        dds_guid_t ours;
        if (dds_get_guid(dds_get_participant(state->reader), &ours) == DDS_RETCODE_OK) {
            // A GUID is a 12-byte participant prefix plus a 4-byte entity id.
            info->from_intra_process = std::memcmp(ours.v, writer.v, 12) == 0;
        }
    }
    return NROS_RMW_RET_OK;
}

// Phase 124.D.3 — native batch take. Cyclone DDS `dds_takecdr` accepts
// (reader, buf, maxs, info, mask) and returns N serdatas in one call; issue
// 0969 replaced the typed `dds_take` + re-serialize body with a copy out of
// each serdata, matching `subscription_take` above.
static int32_t subscription_take_sequence_count(const rmw_subscription_t* subscriber, uint8_t* buf,
                                                size_t per_msg_cap, size_t max_msgs,
                                                size_t* out_lens) {
    if (subscriber == nullptr || buf == nullptr || out_lens == nullptr) {
        return -static_cast<int32_t>(
            NROS_RMW_RET_INVALID_ARGUMENT); // issue 0773 — statuses travel NEGATED
    }
    if (per_msg_cap == 0 || max_msgs == 0) {
        return 0;
    }
    SubState* state = as_state(subscriber);
    if (state == nullptr || state->reader <= 0) {
        return -static_cast<int32_t>(NROS_RMW_RET_ERROR); // issue 0773 — statuses travel NEGATED
    }

    // Issue 0971 — a status parked by an earlier drain goes out before any new
    // take, and this call reports nothing else. Same rule as `subscription_take`
    // above, so a caller that mixes the two entry points hears it either way.
    if (state->pending_too_small) {
        state->pending_too_small = false;
        return -static_cast<int32_t>(NROS_RMW_RET_BUFFER_TOO_SMALL); // issue 0773 — NEGATED
    }

    // Stack-cap the per-call slot budget; Cyclone happily takes
    // any N but we want to bound the stack alloc. Larger callers
    // can issue multiple sequence-take rounds.
    constexpr size_t kMaxBatch = 32;
    const size_t take_n = max_msgs > kMaxBatch ? kMaxBatch : max_msgs;

    struct ddsi_serdata* ds[kMaxBatch] = {nullptr};
    dds_sample_info_t si[kMaxBatch];

    dds_return_t taken = dds_takecdr(state->reader, ds, take_n, si, DDS_ANY_STATE);
    if (taken < 0) {
        return -static_cast<int32_t>(NROS_RMW_RET_ERROR); // issue 0773 — statuses travel NEGATED
    }
    if (taken == 0) {
        return 0;
    }

    // Issue 0971 — a sample too large for `per_msg_cap` ends the batch and IS
    // dropped, and the samples already written are still reported. Dropping it
    // is the design rather than an oversight: live zenoh does the same on its
    // single take ("drop the slot so the subscription isn't permanently stuck",
    // `shim/subscriber.rs`), and `nros-verification`'s `take_post_fix` /
    // `no_silent_truncation` fix that in place — the consumer gets the complete
    // message or an explicit error, and no subscription is left stuck holding a
    // sample nobody can take.
    //
    // What was missing is the explicit error, because this function has nowhere
    // to return one: the contract says "partial drains MUST use the count form,
    // not error-out". So the status is parked on the subscription and the next
    // take delivers it. The old body's `err = NROS_RMW_RET_BUFFER_TOO_SMALL`
    // followed by `if (err < 0)` was unreachable — every ~~`nros_rmw_ret_t`~~ is
    // non-negative, which is why the callers negate — AND would have been the
    // wrong fix if reached, trading a silent drop for a contract violation.
    size_t produced = 0;
    for (dds_return_t i = 0; i < taken; ++i) {
        if (!si[i].valid_data) {
            continue;
        }
        const uint32_t total = ddsi_serdata_size(ds[i]);
        if (per_msg_cap < total) {
            state->pending_too_small = true;
            state->pending_too_small_len = static_cast<size_t>(total); // issue 1612
            break;
        }
        ddsi_serdata_to_ser(ds[i], 0, total, buf + produced * per_msg_cap);
        out_lens[produced] = total;
        produced++;
    }

    // Release every serdata this call took — including the ones the loop above
    // skipped or never reached after a break. `dds_takecdr` refcounts rather
    // than loans, so this replaces the old single `dds_return_loan`.
    for (dds_return_t i = 0; i < taken; ++i) {
        if (ds[i] != nullptr) {
            ddsi_serdata_unref(ds[i]);
        }
    }

    return static_cast<int32_t>(produced);
}

/* Phase 376 W3.b/W3.d step A — upstream `rmw_take_sequence`'s shape over the
 * unchanged counting body above. A thin adapter for the same reason the service
 * paths got one: the body's partial-drain and loan-return logic is easy to
 * disturb, and only the reporting convention is changing. A count of 0 is a
 * legitimate OK here — an empty reader, not an error. */
rmw_ret_t subscription_take_sequence(const rmw_subscription_t* subscriber, uint8_t* buf,
                                     size_t per_msg_cap, size_t max_msgs, size_t* out_lens,
                                     size_t* taken) {
    if (taken == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    int32_t n = subscription_take_sequence_count(subscriber, buf, per_msg_cap, max_msgs, out_lens);
    if (n < 0) {
        // issue 0773 — the helper returns a COUNT (>= 0) or a negated status.
        // Testing `< 0` only works because of that negation: every
        // `rmw_ret_t` status is non-negative since phase-376 W3.d step B.
        return static_cast<rmw_ret_t>(-n);
    }
    *taken = static_cast<size_t>(n);
    return NROS_RMW_RET_OK;
}

// ---------------------------------------------------------------------------
// Status events (issue 0780)
// ---------------------------------------------------------------------------
//
// POLLED, not listened for. Cyclone offers both, and for this backend polling
// is strictly better:
//
//   * `dds_get_*_status` RESETS the `*_change` counters as it reads them,
//     which is exactly `take` semantics — the event is consumed by the read,
//     so there is nothing to buffer and nothing to bound.
//   * a listener would fire on Cyclone's own worker thread, and this backend
//     has no safe context to hand that to: its `drive_io` is a sleep. That is
//     the fact that made `take_event`'s decline wrong in the first place
//     (issue 0780) — solving it with a listener would have reintroduced the
//     very problem, plus a buffer and a lock.
//
// So `*_event_init` stays NULL here and these two slots carry the surface. A
// caller polls them the way it already polls `has_data`.

namespace {

/// DDS counts are 32-bit; `rmw_liveliness_changed_status_t` is 16-bit. Saturate
/// rather than truncate: a wrapped count reads as a plausible small number and
/// is worse than a pegged one, which is visibly "at least this many".
uint16_t sat_u16(uint32_t v) {
    return v > UINT16_MAX ? UINT16_MAX : static_cast<uint16_t>(v);
}
int16_t sat_i16(int32_t v) {
    if (v > INT16_MAX) return INT16_MAX;
    if (v < INT16_MIN) return INT16_MIN;
    return static_cast<int16_t>(v);
}
/// `rmw_count_status_t::total_count_change` is UNSIGNED; DDS's is signed. These
/// counters only ever grow, so a negative is a Cyclone-side surprise rather
/// than a value to propagate — clamp at 0 and report no event.
uint32_t sat_u32(int32_t v) {
    return v < 0 ? 0u : static_cast<uint32_t>(v);
}

} // namespace

rmw_ret_t subscription_take_event(const rmw_subscription_t* subscription, rmw_event_type_t kind,
                                  rmw_event_payload_t* out, bool* taken) {
    if (out == nullptr || taken == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    *taken = false;
    if (subscription == nullptr || subscription->backend_data == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    SubState* state = as_state(subscription);
    if (state == nullptr || state->reader <= 0) return NROS_RMW_RET_INVALID_ARGUMENT;

    switch (kind) {
    case NROS_RMW_EVENT_LIVELINESS_CHANGED: {
        dds_liveliness_changed_status_t st{};
        if (dds_get_liveliness_changed_status(state->reader, &st) != DDS_RETCODE_OK) {
            return NROS_RMW_RET_ERROR;
        }
        if (st.alive_count_change == 0 && st.not_alive_count_change == 0) {
            return NROS_RMW_RET_OK;
        }
        out->liveliness_changed.alive_count = sat_u16(st.alive_count);
        out->liveliness_changed.not_alive_count = sat_u16(st.not_alive_count);
        out->liveliness_changed.alive_count_change = sat_i16(st.alive_count_change);
        out->liveliness_changed.not_alive_count_change = sat_i16(st.not_alive_count_change);
        *taken = true;
        return NROS_RMW_RET_OK;
    }
    case NROS_RMW_EVENT_REQUESTED_DEADLINE_MISSED: {
        dds_requested_deadline_missed_status_t st{};
        if (dds_get_requested_deadline_missed_status(state->reader, &st) != DDS_RETCODE_OK) {
            return NROS_RMW_RET_ERROR;
        }
        if (st.total_count_change <= 0) return NROS_RMW_RET_OK;
        out->count.total_count = st.total_count;
        out->count.total_count_change = sat_u32(st.total_count_change);
        *taken = true;
        return NROS_RMW_RET_OK;
    }
    case NROS_RMW_EVENT_MESSAGE_LOST: {
        dds_sample_lost_status_t st{};
        if (dds_get_sample_lost_status(state->reader, &st) != DDS_RETCODE_OK) {
            return NROS_RMW_RET_ERROR;
        }
        if (st.total_count_change <= 0) return NROS_RMW_RET_OK;
        out->count.total_count = st.total_count;
        out->count.total_count_change = sat_u32(st.total_count_change);
        *taken = true;
        return NROS_RMW_RET_OK;
    }
    // Publisher-side kinds on a subscription are a caller error, not an
    // empty poll: answering `taken = false` would let the mistake run
    // forever looking like "no events".
    // Issue 1972 — matched publishers, from Cyclone's own match status.
    case NROS_RMW_EVENT_SUBSCRIPTION_MATCHED: {
        dds_subscription_matched_status_t st{};
        if (dds_get_subscription_matched_status(state->reader, &st) != DDS_RETCODE_OK) {
            return NROS_RMW_RET_ERROR;
        }
        if (matched_report(&state->matched_seen, st.total_count, st.current_count,
                           &out->matched)) {
            *taken = true;
        }
        return NROS_RMW_RET_OK;
    }
    // Issue 1972 — writers on our topic name with another type, from the
    // builtin DCPSPublication topic.
    case NROS_RMW_EVENT_SUBSCRIPTION_INCOMPATIBLE_TYPE: {
        const int n = count_type_mismatch(state->graph, state->reader, state->topic, state->desc,
                                          /*writers=*/true);
        if (n < 0) return NROS_RMW_RET_ERROR;
        if (incompatible_type_report(&state->incompatible_seen, static_cast<uint32_t>(n),
                                     &out->incompatible_type)) {
            *taken = true;
        }
        return NROS_RMW_RET_OK;
    }
    case NROS_RMW_EVENT_LIVELINESS_LOST:
    case NROS_RMW_EVENT_OFFERED_DEADLINE_MISSED:
    case NROS_RMW_EVENT_PUBLICATION_MATCHED:
    case NROS_RMW_EVENT_PUBLISHER_INCOMPATIBLE_TYPE:
    default:
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
}

rmw_ret_t subscription_has_data(rmw_subscription_t* subscriber, bool* out_has_data) {
    // Phase 376 W3.d step A — flag out, status returned.
    if (out_has_data == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    if (subscriber == nullptr || subscriber->backend_data == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    // Cyclone's DATA_AVAILABLE status is edge-like for our executor use:
    // querying it as a pre-filter can clear/suppress the subsequent take
    // path while samples remain readable. This backend is poll-only, so a
    // conservative "maybe" keeps dispatch correct; take_serialized remains the
    // authoritative non-blocking check.
    *out_has_data = true;
    return NROS_RMW_RET_OK;
}

dds_entity_t subscription_reader(const rmw_subscription_t* subscriber) {
    if (subscriber == nullptr || subscriber->backend_data == nullptr) return 0;
    return static_cast<const SubState*>(subscriber->backend_data)->reader;
}

} // namespace nros_rmw_cyclonedds
