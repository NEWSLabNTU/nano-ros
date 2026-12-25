// Cyclone DDS RMW backend — vtable assembly + register entry point.
//
// Phase 117.3: every slot points at the matching stub function in
// session.cpp / publisher.cpp / subscriber.cpp / service.cpp. Stubs
// return NROS_RMW_RET_UNSUPPORTED so the runtime sees a wired-but-
// inert backend until 117.4–117.7 fill them in.

#include <cstring>

#include "nros_rmw_cyclonedds.h"

#include "nros/rmw_ret.h"
#include "nros/rmw_vtable.h"

#include "internal.hpp"

namespace {

/* This backend's identity, in ONE place.
 *
 * It used to be two string literals in this file — the name passed to
 * `nros_rmw_cffi_register_named` and the one stamped into every gid by
 * `cyclone_get_gid_for_publisher` — with nothing checking they agreed. They did
 * agree, which is why it survived; the hazard is what a divergence COSTS.
 * `rmw_compare_gids_equal` compares the identifier STRING before the bytes
 * (`same_impl`, nros-rmw-cffi), and `nros_rmw_cffi_register_named` admits
 * several backends in one image precisely so that comparison has work to do. So
 * renaming one spelling and missing the other does not fail to build and does
 * not raise an error: two gids naming the SAME publisher start comparing
 * unequal, silently.
 *
 * One constant is the whole fix, and the `get_implementation_identifier` slot
 * hands out the same one (it gained a reader — the per-node
 * `rmw_implementation_identifier` accessors), so the name a caller is told and
 * the name its gids carry cannot drift either. */
constexpr const char* kImplementationIdentifier = "cyclonedds";

static const char* cyclone_get_implementation_identifier(void) {
    return kImplementationIdentifier;
}

/* RFC-0088 D4 / phase-421 W2 — the wire encoding, as the cross-image identity
 * STRING (the `u8` discriminant beside it is assigned per image and means
 * nothing outside one).
 *
 * Cyclone is a DDS implementation and its wire IS OMG CDR with the ROS 2
 * encapsulation header, which is the same answer `rmw_cyclonedds_cpp` gives
 * upstream — so an image bridging this backend to a host ROS 2 graph is
 * format-compatible, and the bridge can now CHECK that instead of assuming it.
 * Deliberately not folded in with `kImplementationIdentifier`: the backend's
 * name and the backend's encoding are different facts that happen to be
 * one-to-one today. */
static const char* cyclone_get_serialization_format(void) {
    return "cdr";
}

/* issue 0800 — `set_log_severity` had a slot, a runtime dispatcher and stub
 * tests since phase-376 W5, and no backend body: every image answered
 * UNSUPPORTED while Cyclone has had `dds_set_log_mask` all along. That is the
 * shape 0800 is about — a declared capability nothing implements reading as
 * covered.
 *
 * Cyclone's control is a CATEGORY BITMASK, not a level ladder, so the ladder is
 * mapped onto cumulative masks: each severity enables itself and everything
 * more urgent. DEBUG opens `DDS_LC_ALL` because every category other than
 * FATAL/ERROR/WARNING/INFO falls into trace (`ddsrt/log.h`), which is what a
 * caller asking for DEBUG wants.
 *
 * UNSET is refused rather than guessed: it means "no severity stated", and a
 * backend inventing one would be choosing a verbosity the caller did not ask
 * for. */
/* phase-393 W2 — the three cheap reads, each backed by a Cyclone primitive.
 *
 * `dds_get_matched_*` with a NULL array and 0 capacity returns the COUNT: the
 * API rejects `rds == NULL && nrds > 0`, so asking for none is how you ask how
 * many. That answers "is anyone subscribed to this topic", which is the
 * question an operator asks when nothing arrives — and until now the runtime
 * could not answer it in any language. */
static rmw_ret_t cyclone_publisher_count_matched_subscriptions(const rmw_publisher_t* publisher,
                                                               size_t* subscription_count) {
    if (publisher == nullptr || subscription_count == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    dds_return_t n =
        dds_get_matched_subscriptions(nros_rmw_cyclonedds::publisher_writer(publisher), nullptr, 0);
    if (n < 0) {
        return NROS_RMW_RET_ERROR;
    }
    *subscription_count = (size_t)n;
    return NROS_RMW_RET_OK;
}

static rmw_ret_t
cyclone_subscription_count_matched_publishers(const rmw_subscription_t* subscription,
                                              size_t* publisher_count) {
    if (subscription == nullptr || publisher_count == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    dds_return_t n = dds_get_matched_publications(
        nros_rmw_cyclonedds::subscription_reader(subscription), nullptr, 0);
    if (n < 0) {
        return NROS_RMW_RET_ERROR;
    }
    *publisher_count = (size_t)n;
    return NROS_RMW_RET_OK;
}

/* Cyclone's GUID is 16 bytes; `rmw_gid_t::data` is 24 (upstream's
 * `RMW_GID_STORAGE_SIZE`). Zero-pad the tail rather than leaving it
 * uninitialised — a gid is COMPARED, and comparing 8 bytes of stack residue
 * makes two reads of the same publisher differ. */
/* phase-381 W5 — read the graph Cyclone was already writing.
 *
 * `graph.cpp` has PUBLISHED this participant's `ros_discovery_info` since
 * phase-177.36 so stock `ros2 node list` can see us, and never read the topic
 * back — so a nano-ros node was visible in the graph and blind to it. That
 * asymmetry is what issue 0791 is about, and this closes the Cyclone half of
 * it.
 *
 * The reader is created on FIRST USE inside `graph_visit_nodes`, so a node that
 * never asks pays nothing.
 *
 * `enclave` is NULL: `ParticipantEntitiesInfo` carries none, and reporting a
 * value we do not have would be worse than saying we do not — the ABI's NULL is
 * exactly "this backend does not track one". */
static rmw_ret_t cyclone_get_node_names(const rmw_session_t* session, rmw_node_visitor_t visitor) {
    /* phase-406 W2 — the function and its context arrive together; the body
       below still reads the two names it always did. */
    rmw_node_visit_fn visit = visitor.visit;
    void* ctx = visitor.ctx;
    if (session == nullptr || visit == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    nros_rmw_cyclonedds::GraphState* g =
        nros_rmw_cyclonedds::session_graph(const_cast<rmw_session_t*>(session));
    if (g == nullptr) {
        return NROS_RMW_RET_UNSUPPORTED;
    }
    struct Ctx {
        rmw_node_visit_fn visit;
        void* ctx;
    } wrapper{visit, ctx};
    const bool ok = nros_rmw_cyclonedds::graph_visit_nodes(
        g, &wrapper, [](void* c, const char* name, const char* ns) -> bool {
            auto* w = static_cast<Ctx*>(c);
            return w->visit(w->ctx, name, ns, nullptr);
        });
    /* `false` means the graph is INACTIVE — no descriptor, no reader. That is
     * "cannot tell you", which the ABI spells UNSUPPORTED and which stays
     * distinct from an empty graph. */
    return ok ? NROS_RMW_RET_OK : NROS_RMW_RET_UNSUPPORTED;
}

static rmw_ret_t cyclone_get_gid_for_publisher(const rmw_publisher_t* publisher, rmw_gid_t* gid) {
    if (publisher == nullptr || gid == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    dds_guid_t guid;
    std::memset(&guid, 0, sizeof(guid));
    if (dds_get_guid(nros_rmw_cyclonedds::publisher_writer(publisher), &guid) != DDS_RETCODE_OK) {
        return NROS_RMW_RET_ERROR;
    }
    std::memset(gid->data, 0, RMW_GID_STORAGE_SIZE);
    static_assert(sizeof(guid.v) <= RMW_GID_STORAGE_SIZE, "cyclone GUID must fit rmw_gid_t");
    std::memcpy(gid->data, guid.v, sizeof(guid.v));
    /* The identifier is what makes two gids comparable at all (rmw_entity.h);
     * a gid without it can be compared against a foreign backend's by mistake.
     * Same constant the registration uses — see `kImplementationIdentifier`. */
    gid->implementation_identifier = kImplementationIdentifier;
    return NROS_RMW_RET_OK;
}

/* Issue 1978 — upstream (Jazzy) `rmw_get_gid_for_client`: the request
 * writer's GUID, which is what stock `rmw_cyclonedds_cpp` reports and what
 * `writer_request_id64` already keys this client's request ids on. Same body
 * as the publisher's, one entity over. */
static rmw_ret_t cyclone_get_gid_for_client(const rmw_client_t* client, rmw_gid_t* gid) {
    if (client == nullptr || gid == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    const dds_entity_t writer = nros_rmw_cyclonedds::client_request_writer(client);
    if (writer <= 0) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    dds_guid_t guid;
    std::memset(&guid, 0, sizeof(guid));
    if (dds_get_guid(writer, &guid) != DDS_RETCODE_OK) {
        return NROS_RMW_RET_ERROR;
    }
    std::memset(gid->data, 0, RMW_GID_STORAGE_SIZE);
    std::memcpy(gid->data, guid.v, sizeof(guid.v));
    gid->implementation_identifier = kImplementationIdentifier;
    return NROS_RMW_RET_OK;
}

/* Issue 1978 — upstream (Jazzy) `rmw_event_type_is_supported`. Every kind the
 * ABI names is served by the poll half (`subscription_take_event` in
 * `subscriber.cpp` serves the five subscription kinds, `publisher_take_event`
 * in `publisher.cpp` the four publisher kinds, issue 1972 included), so the answer is "every known
 * kind" and `false` for anything else. The suite's `event_type_is_supported`
 * case asks each take slot about every kind this says yes to, so the two
 * cannot drift apart silently. */
static bool cyclone_event_type_is_supported(rmw_event_type_t event_type) {
    switch (event_type) {
    case NROS_RMW_EVENT_LIVELINESS_CHANGED:
    case NROS_RMW_EVENT_REQUESTED_DEADLINE_MISSED:
    case NROS_RMW_EVENT_MESSAGE_LOST:
    case NROS_RMW_EVENT_LIVELINESS_LOST:
    case NROS_RMW_EVENT_OFFERED_DEADLINE_MISSED:
    /* Issue 1972 — the matched pair and the incompatible-type pair, served by
     * the same two take slots. */
    case NROS_RMW_EVENT_PUBLICATION_MATCHED:
    case NROS_RMW_EVENT_SUBSCRIPTION_MATCHED:
    case NROS_RMW_EVENT_PUBLISHER_INCOMPATIBLE_TYPE:
    case NROS_RMW_EVENT_SUBSCRIPTION_INCOMPATIBLE_TYPE:
        return true;
    /* GitHub #7695 -- the incompatible-QoS pair: neither take slot serves
     * them yet, so they are not supported. */
    case NROS_RMW_EVENT_OFFERED_INCOMPATIBLE_QOS:
    case NROS_RMW_EVENT_REQUESTED_INCOMPATIBLE_QOS:
        break;
    /* Issue 2758 — the int-width pin, not a kind. Listed rather than hidden
     * behind a `default:` so -Wswitch still flags a real kind added later. */
    case NROS_RMW_EVENT_FORCE_INT_WIDTH_:
        break;
    }
    return false;
}

/* Issue 1495 — the with-info take. The body is the subscriber's; this wrapper
 * adds the one field that belongs to the registration rather than to the
 * sample: which backend produced the gid, so it is compared only against gids
 * from the same one (`rmw_entity.h`). */
static rmw_ret_t cyclone_take_with_info(const rmw_subscription_t* subscription,
                                        rmw_mut_byte_span_t* message, bool* taken,
                                        rmw_message_info_t* message_info) {
    const rmw_ret_t rc = nros_rmw_cyclonedds::subscription_take_with_info(subscription, message,
                                                                          taken, message_info);
    if (rc == NROS_RMW_RET_OK && taken != nullptr && *taken) {
        message_info->publisher_gid.implementation_identifier = kImplementationIdentifier;
    }
    return rc;
}

/* phase-393 W1 — the client/service half of the QoS read-back (issue 0823).
 *
 * Same `out`-carries-the-request contract as the publisher and subscription
 * forms above. The entity each one names is not symmetric between the two
 * sides; `internal.hpp` spells the mapping out. */
static rmw_ret_t cyclone_client_request_publisher_get_actual_qos(const rmw_client_t* client,
                                                                 rmw_qos_profile_t* qos) {
    if (client == nullptr || qos == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    return nros_rmw_cyclonedds::read_entity_qos(nros_rmw_cyclonedds::client_request_writer(client),
                                                qos);
}

static rmw_ret_t cyclone_client_response_subscription_get_actual_qos(const rmw_client_t* client,
                                                                     rmw_qos_profile_t* qos) {
    if (client == nullptr || qos == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    return nros_rmw_cyclonedds::read_entity_qos(nros_rmw_cyclonedds::client_response_reader(client),
                                                qos);
}

static rmw_ret_t cyclone_service_request_subscription_get_actual_qos(const rmw_service_t* service,
                                                                     rmw_qos_profile_t* qos) {
    if (service == nullptr || qos == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    return nros_rmw_cyclonedds::read_entity_qos(
        nros_rmw_cyclonedds::service_request_reader(service), qos);
}

static rmw_ret_t cyclone_service_response_publisher_get_actual_qos(const rmw_service_t* service,
                                                                   rmw_qos_profile_t* qos) {
    if (service == nullptr || qos == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    return nros_rmw_cyclonedds::read_entity_qos(
        nros_rmw_cyclonedds::service_response_writer(service), qos);
}

/* issue 0823 — QoS is a negotiation; report what was GRANTED.
 *
 * `out` is pre-loaded with the requested profile so a field Cyclone does not
 * report stays as requested rather than reading back as zero. The runtime's
 * caller can then compare the two: equality is silence, a difference is the
 * diagnostic. */
static rmw_ret_t cyclone_publisher_get_actual_qos(const rmw_publisher_t* publisher,
                                                  rmw_qos_profile_t* qos) {
    if (publisher == nullptr || qos == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    return nros_rmw_cyclonedds::read_entity_qos(nros_rmw_cyclonedds::publisher_writer(publisher),
                                                qos);
}

static rmw_ret_t cyclone_subscription_get_actual_qos(const rmw_subscription_t* subscription,
                                                     rmw_qos_profile_t* qos) {
    if (subscription == nullptr || qos == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    return nros_rmw_cyclonedds::read_entity_qos(
        nros_rmw_cyclonedds::subscription_reader(subscription), qos);
}

/* issue 1329 — what THIS backend honours, rather than the union the cffi route
 * used to answer on every C backend's behalf.
 *
 * One bit per `nros-qos-honours:` claim in `qos.cpp`, which is where
 * `make_dds_qos` reads each field and lowers it onto a `dds_qset_*`. Two
 * deliberate absences:
 *
 *   * `AVOID_ROS_NAMESPACE_CONVENTIONS` — there is NO read site. Topic-name
 *     mangling on this backend is decided by the environment
 *     (`NROS_CYCLONEDDS_SKIP_PREFIX`), not by the profile, so a caller
 *     setting the flag was admitted by the union and then ignored. Refusing it
 *     is the honest answer until the flag reaches `topic_prefix.hpp`.
 *   * `LIVELINESS_MANUAL_BY_NODE` — `make_dds_qos` folds it onto
 *     MANUAL_BY_TOPIC in as many words, which asserts per topic where the
 *     caller asked for per node. Withdrawn tree-wide by issue 1328.
 *
 * The session is not read: Cyclone's QoS handling is compiled in, not
 * negotiated per session. */
static rmw_ret_t cyclone_supported_qos_policies(const rmw_session_t* /*session*/,
                                                uint32_t* out_mask) {
    if (out_mask == nullptr) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    *out_mask = NROS_RMW_QOS_POLICY_RELIABILITY | NROS_RMW_QOS_POLICY_DURABILITY_VOLATILE |
                NROS_RMW_QOS_POLICY_DURABILITY_TRANSIENT_LOCAL | NROS_RMW_QOS_POLICY_HISTORY |
                NROS_RMW_QOS_POLICY_DEPTH | NROS_RMW_QOS_POLICY_DEADLINE |
                NROS_RMW_QOS_POLICY_LIFESPAN | NROS_RMW_QOS_POLICY_LIVELINESS_AUTOMATIC |
                NROS_RMW_QOS_POLICY_LIVELINESS_MANUAL_BY_TOPIC |
                NROS_RMW_QOS_POLICY_LIVELINESS_LEASE;
    return NROS_RMW_RET_OK;
}

static rmw_ret_t cyclone_set_log_severity(rmw_log_severity_t severity) {
    uint32_t mask;
    switch (severity) {
    case RMW_LOG_SEVERITY_FATAL:
        mask = DDS_LC_FATAL;
        break;
    case RMW_LOG_SEVERITY_ERROR:
        mask = DDS_LC_FATAL | DDS_LC_ERROR;
        break;
    case RMW_LOG_SEVERITY_WARN:
        mask = DDS_LC_FATAL | DDS_LC_ERROR | DDS_LC_WARNING;
        break;
    case RMW_LOG_SEVERITY_INFO:
        mask = DDS_LC_FATAL | DDS_LC_ERROR | DDS_LC_WARNING | DDS_LC_INFO;
        break;
    case RMW_LOG_SEVERITY_DEBUG:
        mask = DDS_LC_ALL;
        break;
    case RMW_LOG_SEVERITY_UNSET:
    default:
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    dds_set_log_mask(mask);
    return NROS_RMW_RET_OK;
}

using namespace nros_rmw_cyclonedds;

// The `*_event_init` half of the status-event surface is NULL, and STAYS NULL.
//
// This comment used to read "left NULL until a follow-up phase wires Cyclone
// listeners through", which had it backwards and cost issue 1164 its first
// diagnosis. `*_event_init` is the ABI's promise that the BACKEND has a safe
// context and will call you (`rmw_vtable.h`); this one has none, because its
// `drive_io` is a sleep and a `dds_set_listener` trampoline fires on Cyclone's
// own worker thread. Wiring listeners would reintroduce exactly the problem
// issue 0780 fixed, plus a buffer and a lock.
//
// The surface is the OTHER half — `subscription_take_event` /
// `publisher_take_event` below — and since issue 1164 the runtime is its
// caller: `nros-rmw-cffi` records a `register_event_callback` whose backend
// has no `*_event_init`, then drains the poll slot from the entity's ordinary
// data path and fires the callback on the caller's own thread. So an
// application registers with the same `on_*` API it uses on zenoh; nothing
// about a NULL here is a missing capability.
//
// This note covers the TWO `*_event_init` constants below and nothing else.
// ~~`kAssertPublisherLiveliness`~~ used to sit under it as a third NULL, which is
// how issue 1231 got filed: manual liveliness is not an event hook, needs no
// callback context, and none of the argument above applied to it. That slot is
// wired now — see `publisher_assert_liveliness` in `publisher.cpp`.
constexpr rmw_ret_t (*kRegisterSubscriptionEvent)(const rmw_subscription_t*, rmw_event_type_t,
                                                  uint32_t, rmw_status_event_callback_t,
                                                  void*) = nullptr;
constexpr rmw_ret_t (*kRegisterPublisherEvent)(const rmw_publisher_t*, rmw_event_type_t, uint32_t,
                                               rmw_status_event_callback_t, void*) = nullptr;

const nros_rmw_vtable_t kVtable = {
    /* ---- Session lifecycle ---- */
    /*create_session*/ session_create,
    /*destroy_session*/ session_destroy,
    /*drive_io*/ session_drive_io,

    /* ---- Publisher ---- */
    /*create_publisher*/ publisher_create,
    /*destroy_publisher*/ publisher_destroy,
    /*publish*/ publisher_publish_raw,

    /* ---- Subscription ---- */
    /*create_subscription*/ subscription_create,
    /*destroy_subscription*/ subscription_destroy,
    /*take*/ subscription_take,
    /*has_data*/ subscription_has_data,

    /* ---- Service ---- */
    /*create_service*/ service_create,
    /*destroy_service*/ service_destroy,
    /*take_request*/ service_take_request,
    /*has_request*/ service_has_request,
    /*send_response*/ service_send_response,

    /* ---- Client ---- */
    /*create_client*/ client_create,
    /*destroy_client*/ client_destroy,
    /* Phase 130.8 — non-blocking send/recv split; phase-301 deleted
     * the deprecated blocking call_raw slot, so this pair is the one
     * request/reply path. */
    /*send_request*/ service_send_request_raw,
    /*take_response*/ service_take_response,

    /* ---- Status events: POLLED (see the note above kRegisterSubscriptionEvent) ---- */
    /*subscription_event_init*/ kRegisterSubscriptionEvent,
    /* Issue 0780 — the poll half of the status-event surface, IMPLEMENTED.
     * `dds_get_*_status` resets its change counters as it reads them, which is
     * take semantics already, so this needs no listener, no buffer and no
     * lock — and it avoids the thing that made the decline wrong: a listener
     * fires on Cyclone's worker thread and this backend's `drive_io` is a
     * sleep with nowhere to defer to. `*_event_init` stays NULL, and issue 1164
     * gave these two slots the caller they had been missing. */
    /*subscription_take_event*/ subscription_take_event,
    /*publisher_take_event*/ publisher_take_event,
    /*publisher_event_init*/ kRegisterPublisherEvent,
    /* Issue 1231 — MANUAL_BY_TOPIC liveliness. This was NULL under the
     * `*_event_init` comment above, which is about a callback context and
     * says nothing about this slot: asserting liveliness needs no callback.
     * It is `dds_assert_liveliness` on the writer, gated on the publisher's
     * liveliness kind; what was measured in the pinned 0.10.5 to justify both
     * halves of that is at the definition in `publisher.cpp`. */
    /*publisher_assert_liveliness*/ publisher_assert_liveliness,
    /* ---- Phase 110.0 + 104.C.6.b hooks (deferred) ---- */
    /*next_deadline_ms*/ nullptr,
    /* Phase 124.B.1 — Cyclone DDS has its own background threads
     * for sample arrival + matched-entity events; wiring the wake
     * callback into those listeners is a follow-up (lives in the
     * listener-installation path, not this static vtable). nullptr
     * today; runtime drains on deadline-bound cv-wait boundary. */
    /*set_wake_callback*/ session_set_wake_callback,

    /* Phase 124.A — zero-copy ABI. Cyclone DDS supports loan via
     * dds_loan_sample / dds_return_loan; wire-up is a follow-up
     * (track under 124.A.5). nullptr today → runtime falls back to
     * the arena staging-buffer path on this backend. */
    /*borrow_loaned_message*/ nullptr,
    /*publish_loaned_message*/ nullptr,
    /*return_loaned_message_from_publisher*/ nullptr,
    /*take_loaned_message*/ nullptr,
    /*return_loaned_message_from_subscription*/ nullptr,

    /* phase-428 W13.c — service availability, from the matched-endpoint
     * sets Cyclone keeps on every writer/reader (the DDS discovery cache
     * upstream `rmw_service_server_is_available` reads). Was nullptr since
     * phase 124.C, so `wait_for_service` on this backend spent its whole
     * budget and reported false with a server up (issue 1087). */
    /*service_server_is_available*/ nros_rmw_cyclonedds::client_server_is_available,

    /* Phase 124.D.3 — native batch take. Cyclone provides
     * `dds_take(reader, buf, info, count, maxs)` as a single-call
     * batch API; we wrap it in subscription_take_sequence with
     * CDR re-serialisation per slot. */
    /*take_sequence*/ subscription_take_sequence,

    /* Phase 124.E — continuous serialization. nullptr → runtime
     * staging-buffer fallback. */
    /*publish_streamed*/ nullptr,

    /* Phase 124.F — connectivity probe. No participant ping on
     * Cyclone; nullptr → runtime surfaces UNSUPPORTED. */
    /*ping_session*/ nullptr,

    /* Phase 231 (RFC-0038) — in-place take. Not wired on this
     * backend; nullptr → runtime uses the buffered path. */
    /*subscription_supports_in_place*/ nullptr,
    /*process_raw_in_place*/ nullptr,

    /* issue 0800 — the table now runs to the END of the struct rather than
     * stopping early and leaning on value-initialisation. Positional init
     * cannot skip: reaching `set_log_severity` (slot 73) means naming every
     * slot before it. `check-rmw-vtable-order` verifies these comments against
     * the header's field order, so a slot inserted upstream cannot silently
     * shift the ones below it. */
    /*get_implementation_identifier*/ cyclone_get_implementation_identifier,
    /*get_serialization_format*/ cyclone_get_serialization_format,
    /*feature_supported*/ nullptr,
    /*get_gid_for_publisher*/ cyclone_get_gid_for_publisher,
    /*publisher_count_matched_subscriptions*/ cyclone_publisher_count_matched_subscriptions,
    /*subscription_count_matched_publishers*/ cyclone_subscription_count_matched_publishers,
    /*publisher_get_actual_qos*/ cyclone_publisher_get_actual_qos,
    /*subscription_get_actual_qos*/ cyclone_subscription_get_actual_qos,
    /*client_request_publisher_get_actual_qos*/ cyclone_client_request_publisher_get_actual_qos,
    /*client_response_subscription_get_actual_qos*/
    cyclone_client_response_subscription_get_actual_qos,
    /*service_request_subscription_get_actual_qos*/
    cyclone_service_request_subscription_get_actual_qos,
    /*service_response_publisher_get_actual_qos*/ cyclone_service_response_publisher_get_actual_qos,
    /*publisher_wait_for_all_acked*/ nullptr,
    /*take_with_info*/ cyclone_take_with_info,
    /*take_loaned_message_with_info*/ nullptr,
    /*get_node_names*/ cyclone_get_node_names,
    /* phase-444 W3 — the other eleven-twelfths of the graph family, from the
     * DDS builtin topics (what endpoints exist, on what topic, with what type
     * and QoS) crossed with `ros_discovery_info` (which node owns each). These
     * were NULL since phase-376 W4, so Cyclone — the backend that meets real
     * ROS 2 peers — answered UNSUPPORTED to every graph question but
     * `get_node_names`. Bodies in `graph_query.cpp`. */
    /*get_topic_names_and_types*/ graph_get_topic_names_and_types,
    /*get_service_names_and_types*/ graph_get_service_names_and_types,
    /*get_publisher_names_and_types_by_node*/ graph_get_publisher_names_and_types_by_node,
    /*get_subscriber_names_and_types_by_node*/ graph_get_subscriber_names_and_types_by_node,
    /*get_service_names_and_types_by_node*/ graph_get_service_names_and_types_by_node,
    /*get_client_names_and_types_by_node*/ graph_get_client_names_and_types_by_node,
    /*get_publishers_info_by_topic*/ graph_get_publishers_info_by_topic,
    /*get_subscriptions_info_by_topic*/ graph_get_subscriptions_info_by_topic,
    /*count_publishers*/ graph_count_publishers,
    /*count_subscribers*/ graph_count_subscribers,
    /* phase-467 Row 8 — the twelfth graph slot, and the last one that was
     * NULL. The phase-467 study priced it as a threading-model change because
     * `graph.cpp` creates its reader with a `nullptr` listener; the listener
     * that matters is on the PARTICIPANT and has been since issue 0889, so
     * this is the discrimination `on_data_available` was already throwing
     * away. Body in `session.cpp`. */
    /*node_get_graph_guard_condition*/ session_node_get_graph_guard_condition,
    /* Issue 1269 — one `ros_discovery_info` NodeEntitiesInfo per node. NULL
     * here made every endpoint in the image belong to the session's one
     * record, so a four-node image showed a single `/node`. */
    /*create_node*/ node_create,
    /*destroy_node*/ node_destroy,
    /*set_log_severity*/ cyclone_set_log_severity,
    /*supported_qos_policies*/ cyclone_supported_qos_policies,
    /* phase-397 W2.b — per-entity wake (issue 1940's slots). The registration
     * rides a data_available listener on the entity's own READER, which
     * Cyclone invokes instead of the participant's, so an attributed arrival
     * wakes its owner and not the session. A NO_FOREIGN_WAKE build answers
     * UNSUPPORTED from the same functions. Bodies in `session.cpp` (the
     * helper), `subscriber.cpp` and `service.cpp`. */
    /*subscription_set_on_new_message_callback*/ subscription_set_on_new_message_callback,
    /*service_set_on_new_request_callback*/ service_set_on_new_request_callback,
    /*client_set_on_new_response_callback*/ client_set_on_new_response_callback,
    /* Issue 1978 — the Jazzy contract's four ADOPT slots. The counts read the
     * same builtin-topic readers as `count_publishers`; bodies in
     * `graph_query.cpp`. */
    /*count_clients*/ graph_count_clients,
    /*count_services*/ graph_count_services,
    /*get_gid_for_client*/ cyclone_get_gid_for_client,
    /*event_type_is_supported*/ cyclone_event_type_is_supported,
    /* Issue 2081 — the request's writer GUID, client sequence number and
     * source timestamp, as stock `rmw_cyclonedds_cpp` reports them; body in
     * `service.cpp`. */
    /*take_request_with_info*/ service_take_request_with_info,
    /* Issue 2136 — the reply's request id (header guid + publication handle,
     * header seq) and source timestamp, as stock `rmw_cyclonedds_cpp`
     * reports them for a reply; body in `service.cpp`. */
    /*take_response_with_info*/ service_take_response_with_info,
    /* Issue 2217 (RFC-0113 D4) — stated, not inferred from `set_wake_callback`
     * being filled: a NO_FOREIGN_WAKE build without the platform's bridge has
     * no wake path and is refused at open (D5). Body in `session.cpp`. */
    /*readiness_source*/ session_readiness_source,
    /* Issue 2956 -- NULL: this backend holds a writer for every publisher, so
     * the runtime never asks it for an on-demand one. */
    /*publish_on_demand*/ nullptr,
    /* No entity is the runtime's to this backend: every one reads as the
     * application's. */
    /*publisher_mark_runtime_created*/ nullptr,
    /*subscription_mark_runtime_created*/ nullptr,
    /*service_mark_runtime_created*/ nullptr,
    /*client_mark_runtime_created*/ nullptr,
    /* A wake here always stands for data: there is no link notification to
     * tell apart. */
    /*set_link_callback*/ nullptr,
};

} // namespace

#ifdef __ZEPHYR__
// Phase 11W.6 — route Cyclone DDS log messages to Zephyr's LOG
// subsystem so init-time fatal errors surface in `west build -t run`
// output. Default sink calls `fwrite(..., stderr)` which picolibc
// silently drops on native_sim; result is a bare `abort()` with no
// diagnostic. Installing a sink that hands the message to Zephyr's
// printk gives us readable failure messages.
// Phase 180.A — do NOT wrap <zephyr/logging/log.h> in extern "C": it is
// C++-safe (self-guards its own C symbols), and on Zephyr 4.x cbprintf.h
// pulls cbprintf_cxx.h (overloaded z_cbprintf_cxx_is_pchar) which a
// surrounding extern "C" turns into conflicting C functions. The manual
// wrap was harmless on 3.7 but fatal on 4.4.
#include <zephyr/logging/log.h>
LOG_MODULE_REGISTER(cyclonedds, LOG_LEVEL_INF);

#include <dds/ddsrt/log.h>

namespace {
void zephyr_log_sink(void* userdata, const dds_log_data_t* data) {
    (void)userdata;
    if (data == nullptr || data->message == nullptr) {
        return;
    }
    // `data->size` excludes the trailing NUL; Cyclone guarantees a
    // NUL is present at `message[size]`.
    LOG_INF("cyclone: %.*s", static_cast<int>(data->size), data->message);
}
} // namespace
#endif

extern "C" __attribute__((weak)) void nros_rmw_cyclonedds_register_app_descriptors(void) {}

extern "C" rmw_ret_t nros_rmw_cyclonedds_register(void) {
    nros_rmw_cyclonedds_register_app_descriptors();
#ifdef __ZEPHYR__
    dds_set_log_sink(zephyr_log_sink, nullptr);
    dds_set_trace_sink(zephyr_log_sink, nullptr);
    dds_set_log_mask(DDS_LC_ALL);

    // Phase 11W.8 — direct NSOS bind probe (placed inline; needs the
    // Zephyr socket symbols already extern-Cd via zephyr_ipv4_compat.h
    // / picolibc autoconf). Mirrors Cyclone's bind setup: AF_INET
    // UDP socket bound to 127.0.0.1:0.
    // Phase 11W.8 probe (removed) — confirmed direct zsock_bind on
    // Zephyr NSOS rejects 127.0.0.1 with errno=2 (ENOENT) but accepts
    // 0.0.0.0. Cyclone's `ddsi_ownip` rejects 0.0.0.0 as the
    // participant's advertised address. Resolution belongs to a
    // follow-up phase — either patch NSOS, or coerce Cyclone to bind
    // to 0.0.0.0 with an explicit `<NetworkInterface>` config that
    // advertises a routable address while letting the socket bind to
    // ANY.
#endif
    // Phase 169.5 — Cyclone is the sole DDS backend, registered
    // under its canonical name "cyclonedds" ONLY. Callers select via
    // `NROS_RMW=cyclonedds`; the generic
    // `"dds"` slot is not aliased per user direction (always
    // reference Cyclone by its specific name, not the generic one).
    return nros_rmw_cffi_register_named(kImplementationIdentifier, &kVtable);
}

// Self-registration via the canonical macro from <nros/rmw_vtable.h>. On a
// hosted target it is a pre-`main` `.init_array` ctor that calls
// `nros_rmw_cyclonedds_register` (phase-249 P4b.1; phase 128.B.4's runtime
// walker, ~~`nros_rmw_cffi_walk_init_section`~~, is gone) — the C/C++
// side gets full nameless dispatch (no `#ifdef NROS_RMW_CYCLONEDDS`
// chain anywhere). Static-lib link with `--whole-archive` ensures the
// entry survives stripping.
extern "C" {
static void nros_rmw_cyclonedds_section_register(void) {
    (void)nros_rmw_cyclonedds_register();
}
}
NROS_RMW_REGISTER_BACKEND(nros_rmw_cyclonedds_section_register)

#ifndef __ZEPHYR__
// `.init_array` self-registration for the native / hosted C and C++
// API path. The section walker above only fires when `nros-rmw-cffi`
// is built with `linkme-register` ON, but `nros-node` pulls it with
// `default-features = false` and its `rmw-cffi` feature does not
// re-enable `linkme-register`, so on the C-API path the walker is the
// no-op stub (returns 0) and the linkme entry is never invoked —
// `rclc_support_init` then comes up with an empty registry and returns
// `RCL_RET_INVALID_ARGUMENT` (-3). A constructor runs before `main()`
// (hence before `rclc_support_init`) regardless of the walker. The
// `--whole-archive` link keeps this object's `.init_array` slot.
// `nros_rmw_cffi_register_named` is idempotent (same-name overwrite),
// so this is harmless when the walker IS active (Rust-API builds).
//
// Gated off Zephyr: there `.init_array` constructors are not run by the
// startup path, and registration is wired explicitly via
// `nros_cpp_init` / `nros_app_register_backends` instead.
__attribute__((constructor)) static void nros_rmw_cyclonedds_ctor_register(void) {
    (void)nros_rmw_cyclonedds_register();
}
#endif
