/* Phase 115.K.2.3 — service server / client paths.
 *
 * Ported from the retired Rust impl's ~~`XrceSession::create_service_server`~~ /
 * ~~`XrceServiceServer::send_response`~~ / ~~`XrceServiceClient::send_request_raw`~~
 * shape. The requester / replier is created from XML so its QoS reaches
 * both endpoints (issue 2120; BIN drops it); with no QoS given, the
 * services-default profile (reliable / volatile / keep-last(10)).
 *
 * Single-slot inbox per server / client (overflow flags + drops).
 * Request/reply correlation goes through micro-XRCE-DDS-Client's
 * `SampleIdentity` (24 bytes); the runtime's int64_t `seq` is
 * unused by this backend (XRCE doesn't carry a sequence number on
 * the wire — see lib.rs:2305).
 */

#include "internal.h"

#include "nros/rmw_ret.h"

#include <stdlib.h>
#include <string.h>

#include <uxr/client/client.h>
#include <uxr/client/core/session/object_id.h>

/* Issue 1808 — one ring entry's bytes, in the family pool the slot is bound to. */
static uint8_t* xrce_request_entry_bytes(xrce_service_server_slot* slot, uint16_t idx) {
    return slot->ring_bytes + (size_t)idx * slot->entry_cap;
}

/* Issue 1808 — is `name` one of the builtin families' endpoints: the six ROS
 * parameter services or the five REP-2002 lifecycle services, as the final
 * `/`-segment of a node-qualified name. The rule and the list are zenoh's
 * (`nros-rmw-zenoh/src/shim/service.rs`, `is_builtin_service`, phase-461
 * W2b): these spellings are the WIRE's, which ROS 2 fixes, so a backend may
 * know them. A user service merely CALLED `set_parameters` with no node in
 * front of it, or `set_parameters_v2`, is not builtin. */
bool xrce_is_builtin_service(const char* name) {
    static const char* const BUILTIN[] = {
        "get_parameters",       "get_parameter_types",
        "set_parameters",       "set_parameters_atomically",
        "describe_parameters",  "list_parameters",
        "change_state",         "get_state",
        "get_available_states", "get_available_transitions",
        "get_transition_graph",
    };
    const char* slash = strrchr(name, '/');
    if (slash == NULL) return false;
    /* A non-empty node in front: something other than '/' before the last one. */
    bool node = false;
    for (const char* c = name; c < slash; ++c) {
        if (*c != '/') {
            node = true;
            break;
        }
    }
    if (!node) return false;
    for (size_t i = 0; i < sizeof(BUILTIN) / sizeof(BUILTIN[0]); ++i) {
        if (strcmp(slash + 1, BUILTIN[i]) == 0) return true;
    }
    return false;
}

/* Issue 1808 — claim a free slot in [from, to) and bind it to its family's
 * bytes. Slots below XRCE_USER_SERVICE_SERVERS are the application's. */
xrce_service_server_slot* xrce_claim_server_slot(xrce_session_state_t* st, size_t from, size_t to) {
    for (size_t i = from; i < to; ++i) {
        xrce_service_server_slot* slot = &st->service_server_slots[i];
        if (slot->active) continue;
        if (i < XRCE_USER_SERVICE_SERVERS) {
            slot->ring_bytes = &st->service_request_bytes[i][0][0];
            slot->entry_cap = XRCE_SERVICE_REQUEST_BUFFER_SIZE;
        } else {
#if XRCE_BUILTIN_SERVICE_SERVERS > 0
            slot->ring_bytes = &st->builtin_request_bytes[i - XRCE_USER_SERVICE_SERVERS][0][0];
            slot->entry_cap = XRCE_BUILTIN_SERVICE_REQUEST_BUFFER_SIZE;
#else
            continue;
#endif
        }
        return slot;
    }
    return NULL;
}

/* Single-session callbacks — registered once at session_open via
 * `uxr_set_request_callback` / `uxr_set_reply_callback`. Dispatch
 * by object_id to the matching slot in the per-session pool. */

void xrce_request_callback(uxrSession* session, uxrObjectId object_id, uint16_t request_id,
                           SampleIdentity* sample_id, struct ucdrBuffer* ub, uint16_t length,
                           void* args) {
    (void)session;
    (void)request_id;
    if (args == NULL || ub == NULL || sample_id == NULL) {
        return;
    }
    xrce_session_state_t* st = (xrce_session_state_t*)args;
    size_t len = (size_t)length;
    /* Issue 1292 — the GUID probe's replier is not a service slot. */
    if (xrce_graph_on_request(st, object_id, sample_id, ub, len)) {
        return;
    }
    for (size_t i = 0; i < XRCE_MAX_SERVICE_SERVERS; ++i) {
        xrce_service_server_slot* slot = &st->service_server_slots[i];
        if (!slot->active || slot->replier_id != object_id.id) {
            continue;
        }
        /* Phase 237 follow-up — enqueue into the request ring. Drop the newest
         * when full (preserves in-order delivery of already-buffered requests),
         * so a burst of concurrent arrivals doesn't clobber an unread request. */
        if (slot->req_count >= XRCE_SERVICE_REQUEST_RING_DEPTH) {
            return;
        }
        xrce_service_request_entry* e = &slot->req_ring[slot->req_write_idx];
        /* Issue 0819 — one staging path for every inbound payload, fragments
         * included; see `xrce_stage_inbound`. */
        e->overflow = !xrce_stage_inbound(xrce_request_entry_bytes(slot, slot->req_write_idx),
                                          slot->entry_cap, ub, len, &e->len);
        e->sample_id = *sample_id;
        e->recv_ns = xrce_wall_clock_ns(); /* issue 2135 */
        slot->req_write_idx =
            (uint16_t)((slot->req_write_idx + 1) % XRCE_SERVICE_REQUEST_RING_DEPTH);
        slot->req_count++;
        xrce_fire_on_new(st, slot->on_new, slot->on_new_user); /* issue 2109 */
        return;
    }
}

void xrce_reply_callback(uxrSession* session, uxrObjectId object_id, uint16_t request_id,
                         uint16_t reply_id, struct ucdrBuffer* ub, uint16_t length, void* args) {
    (void)session;
    /* Issue 2026 — `request_id` here is NOT the request this answers: it is the
     * id of the `uxr_buffer_request_data` read that delivered the reply
     * (`read_access.c` passes the DATA submessage's own request id). The id
     * `uxr_buffer_request` returned when the request was SENT arrives as
     * `reply_id`, decoded from the reply's `BaseObjectRequest`. */
    (void)request_id;
    if (args == NULL || ub == NULL) {
        return;
    }
    xrce_session_state_t* st = (xrce_session_state_t*)args;
    size_t len = (size_t)length;
    for (size_t i = 0; i < XRCE_MAX_SERVICE_CLIENTS; ++i) {
        xrce_service_client_slot* slot = &st->service_client_slots[i];
        if (!slot->active || slot->requester_id != object_id.id) {
            continue;
        }
        /* Issue 0778 — remember WHICH request this answers. */
        slot->reply_request_id = reply_id;
        /* Issue 0819 — one staging path for every inbound payload, fragments
         * included; see `xrce_stage_inbound`. */
        slot->overflow =
            !xrce_stage_inbound(slot->data, XRCE_SERVICE_REPLY_BUFFER_SIZE, ub, len, &slot->len);
        slot->recv_ns = xrce_wall_clock_ns(); /* issue 2136 */
        slot->has_reply = true;
        xrce_fire_on_new(st, slot->on_new, slot->on_new_user); /* issue 2109 */
        return;
    }
}

/* Issue 2109 — the service and client `set_on_new_*` slots; same contract and
 * same locking as `xrce_subscription_set_on_new_message_callback`. */
rmw_ret_t xrce_service_set_on_new_request_callback(rmw_service_t* service,
                                                   rmw_event_callback_t callback,
                                                   const void* user_data) {
    if (service == NULL || service->backend_data == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_service_server_state* ss = (xrce_service_server_state*)service->backend_data;
    if (ss->slot == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_session_lock(ss->session_state);
    ss->slot->on_new = callback;
    ss->slot->on_new_user = callback != NULL ? user_data : NULL;
    xrce_session_unlock(ss->session_state);
    return NROS_RMW_RET_OK;
}

rmw_ret_t xrce_client_set_on_new_response_callback(rmw_client_t* client,
                                                   rmw_event_callback_t callback,
                                                   const void* user_data) {
    if (client == NULL || client->backend_data == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_service_client_state* cs = (xrce_service_client_state*)client->backend_data;
    if (cs->slot == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_session_lock(cs->session_state);
    cs->slot->on_new = callback;
    cs->slot->on_new_user = callback != NULL ? user_data : NULL;
    xrce_session_unlock(cs->session_state);
    return NROS_RMW_RET_OK;
}

/* ---- Service server -------------------------------------------------- */

static rmw_ret_t xrce_service_create_locked(const rmw_node_t* node,
                                            const rmw_service_type_support_t* type_support,
                                            const char* service_name, uint32_t domain_id,
                                            const rmw_qos_profile_t* qos, rmw_service_t* out) {
    /* phase-406 W1 — one argument in, two locals out, so the body below is
       unchanged. A NULL type support is INVALID_ARGUMENT rather than an
       empty type: the identity is what the entity is keyed on, and one
       created without it matches nothing and reports nothing. */
    if (type_support == NULL) return NROS_RMW_RET_INVALID_ARGUMENT;
    const char* type_name = type_support->type_name;
    const char* type_hash = type_support->type_hash;
    (void)type_name;
    /* Phase 376 W5/B1 — the entity is created ON ITS NODE, as upstream does.
     * The node carries the route to its session (our `context`). */
    if (node == NULL) return NROS_RMW_RET_INVALID_ARGUMENT;
    rmw_session_t* session = node->session;
    (void)type_hash;
    (void)domain_id;

    if (session == NULL || out == NULL || service_name == NULL || type_name == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_session_state_t* st = (xrce_session_state_t*)session->backend_data;
    if (st == NULL) {
        return NROS_RMW_RET_ERROR;
    }

    /* Find a free slot — issue 1808: in its own family's range first. The
     * other family's range is a fallback only where its buffer is at least as
     * large, so a request is never staged into a buffer sized for smaller
     * ones. With no split (XRCE_BUILTIN_SERVICE_SERVERS == 0) every slot is in
     * the application's range, as before. */
    xrce_service_server_slot* slot = NULL;
    if (xrce_is_builtin_service(service_name)) {
        slot = xrce_claim_server_slot(st, XRCE_USER_SERVICE_SERVERS, XRCE_MAX_SERVICE_SERVERS);
        if (slot == NULL &&
            XRCE_SERVICE_REQUEST_BUFFER_SIZE >= XRCE_BUILTIN_SERVICE_REQUEST_BUFFER_SIZE) {
            slot = xrce_claim_server_slot(st, 0, XRCE_USER_SERVICE_SERVERS);
        }
    } else {
        slot = xrce_claim_server_slot(st, 0, XRCE_USER_SERVICE_SERVERS);
        if (slot == NULL &&
            XRCE_BUILTIN_SERVICE_REQUEST_BUFFER_SIZE >= XRCE_SERVICE_REQUEST_BUFFER_SIZE) {
            slot = xrce_claim_server_slot(st, XRCE_USER_SERVICE_SERVERS, XRCE_MAX_SERVICE_SERVERS);
        }
    }
    if (slot == NULL) {
        /* issue 1033 — see subscriber.c. This cap derives from
         * NROS_DERIVED_MAX_QUERYABLES, which is 0 on an image that declared no
         * served endpoint, so "the image was built with 0" is the common case
         * here and it must not read as an internal error. */
        xrce_report_capacity_exhausted("service server", service_name,
                                       (unsigned)XRCE_MAX_SERVICE_SERVERS,
                                       "NROS_XRCE_MAX_SERVICE_SERVERS");
        return NROS_RMW_RET_INVALID_CONFIG;
    }

    xrce_service_server_state* ss =
        (xrce_service_server_state*)nros_xrce_calloc(1, sizeof(xrce_service_server_state));
    if (ss == NULL) {
        return NROS_RMW_RET_BAD_ALLOC;
    }
    ss->session_state = st;
    ss->slot = slot;

    /* Issue 1292 — see publisher.c: before any CREATE is buffered. */
    xrce_graph_ensure_counter(st);

    uxrObjectId replier_oid = xrce_alloc_entity_id(st, UXR_REPLIER_ID);

    char service_buf[XRCE_DDS_NAME_BUF_SIZE];
    char req_type_buf[XRCE_DDS_NAME_BUF_SIZE];
    char reply_type_buf[XRCE_DDS_NAME_BUF_SIZE];
    char req_topic_buf[XRCE_DDS_NAME_BUF_SIZE];
    char reply_topic_buf[XRCE_DDS_NAME_BUF_SIZE];

    /* Service name: pass through as-is (the Rust impl does likewise
     * — `service_name` itself is the FastDDS service name; the rq/
     * + rr/ topic-name dance handles wire formatting). */
    size_t sn_len = strlen(service_name);
    if (sn_len + 1 > sizeof(service_buf)) sn_len = sizeof(service_buf) - 1;
    memcpy(service_buf, service_name, sn_len);
    service_buf[sn_len] = '\0';

    /* Honor the caller's QoS; fall back to the default reliable /
     * volatile / keep-last(10) profile (matches the Rust impl's
     * `QoSProfile::services_default`) when none is supplied.
     *
     * Resolved BEFORE the topic names, because issue 1329 made
     * `avoid_ros_namespace_conventions` reach the `rq/` + `rr/` prefixes too. */
    rmw_qos_profile_t default_qos = NROS_RMW_QOS_PROFILE_SERVICES_DEFAULT;
    const rmw_qos_profile_t* eff_qos = (qos != NULL) ? qos : &default_qos;
    /* nros-qos-honours: AVOID_ROS_NAMESPACE_CONVENTIONS — drops the `rq/` +
     * `rr/` prefixes (`xrce_dds_request_topic` / `xrce_dds_reply_topic`), the
     * service-side counterpart of publisher.c dropping `rt/`. */
    const int avoid_ros = eff_qos->avoid_ros_namespace_conventions != 0;
    uxrQoS_t xrce_qos = xrce_map_qos(eff_qos);

    xrce_dds_request_type(type_name, req_type_buf, sizeof(req_type_buf));
    xrce_dds_reply_type(type_name, reply_type_buf, sizeof(reply_type_buf));
    xrce_dds_request_topic(service_name, avoid_ros, req_topic_buf, sizeof(req_topic_buf));
    xrce_dds_reply_topic(service_name, avoid_ros, reply_topic_buf, sizeof(reply_topic_buf));

    /* Issue 2120 — XML, because the BIN create's QoS reaches no endpoint (see
     * `xrce_actual_qos_service`). BIN only when the XML does not fit the output
     * stream (a small MTU x history), and then the Agent's fixed profile is what
     * `*_get_actual_qos` reports. */
    char xml[XRCE_SERVICE_XML_BUF_SIZE];
    uint16_t req = UXR_INVALID_REQUEST_ID;
    if (xrce_service_qos_xml(xml, sizeof(xml), true, service_buf, req_type_buf,
                             reply_type_buf, req_topic_buf, reply_topic_buf, &xrce_qos) != 0) {
        req = uxr_buffer_create_replier_xml(&st->session, st->output_reliable, replier_oid,
                                            st->participant_oid, xml, UXR_REPLACE);
    }
    ss->qos_applied = req != UXR_INVALID_REQUEST_ID;
    ss->sent_qos = xrce_qos;
    if (req == UXR_INVALID_REQUEST_ID) {
        req = uxr_buffer_create_replier_bin(&st->session, st->output_reliable, replier_oid,
                                          st->participant_oid, service_buf, req_type_buf,
                                          reply_type_buf, req_topic_buf, reply_topic_buf, xrce_qos,
                                          UXR_REPLACE);
    }

    uint16_t requests[1] = {req};
    uint8_t statuses[1] = {0};
    rmw_ret_t cret = xrce_confirm_entities(st, service_buf, requests, statuses, 1);
    uint32_t graph_key = 0;
    bool keyed = xrce_graph_claim(st, 2, cret == NROS_RMW_RET_OK, &graph_key);
    if (cret != NROS_RMW_RET_OK) {
        nros_xrce_free(ss);
        return cret;
    }
    if (keyed) {
        /* Reply writer first, request reader second — the Agent's order. */
        xrce_graph_track(st, &ss->graph_writer, node, graph_key, XRCE_GRAPH_WRITER);
        xrce_graph_track(st, &ss->graph_reader, node, graph_key + 1u, XRCE_GRAPH_READER);
    }

    ss->avoid_ros = avoid_ros != 0; /* issue 2107 */

    /* Activate the slot — empty request ring. */
    slot->replier_id = replier_oid.id;
    slot->req_write_idx = 0;
    slot->req_read_idx = 0;
    slot->req_count = 0;
    for (int i = 0; i < XRCE_MAX_PENDING_REPLIES; ++i) {
        slot->reply_tokens[i].in_use = false;
    }
    slot->active = true;
    ss->replier_oid = replier_oid;

    /* Continuous delivery for inbound requests. */
    uxrDeliveryControl delivery = {
        .max_samples = UXR_MAX_SAMPLES_UNLIMITED,
        .max_elapsed_time = UXR_MAX_ELAPSED_TIME_UNLIMITED,
        .max_bytes_per_second = UXR_MAX_BYTES_PER_SECOND_UNLIMITED,
        .min_pace_period = 0,
    };
    (void)uxr_buffer_request_data(&st->session, st->output_reliable, replier_oid,
                                  st->input_reliable, &delivery);
    xrce_session_flush(st, XRCE_SESSION_FLUSH_TIMEOUT_MS);

    /* Issue 0847 — this entity now holds a pointer into the session state, so
     * the session may not free itself until this handle is gone. */
    xrce_session_entity_attach(st);
    out->backend_data = ss;
    return NROS_RMW_RET_OK;
}

static rmw_ret_t xrce_service_destroy_locked(rmw_service_t* server) {
    if (server == NULL || server->backend_data == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_service_server_state* ss = (xrce_service_server_state*)server->backend_data;
    xrce_session_state_t* st = ss->session_state;

    if (ss->slot != NULL) {
        ss->slot->active = false;
        ss->slot->req_count = 0;
        ss->slot->on_new = NULL; /* issue 2109 — destroy clears it */
        ss->slot->on_new_user = NULL;
    }
    /* Issue 0847 — a CLOSED session has already deleted the uxr session and shut
     * the transport, so the agent dropped this entity with it. Reading
     * `st->session` here is the use-after-free itself, so the check comes first.
     * Skipping is not a failure: this is the supported teardown order. */
    rmw_ret_t ret = NROS_RMW_RET_OK;
    if (!xrce_session_is_closed(st)) {
        /* Phase 376 W5 — see xrce_publisher_destroy: fire-and-forget by design,
         * so a buffering failure is the only verdict this frame can have. */
        uint16_t req = uxr_buffer_delete_entity(&st->session, st->output_reliable, ss->replier_oid);
        xrce_session_flush(st, 0);
        ret = req == UXR_INVALID_REQUEST_ID ? NROS_RMW_RET_ERROR : NROS_RMW_RET_OK;
    }

    xrce_graph_untrack(st, &ss->graph_writer);
    xrce_graph_untrack(st, &ss->graph_reader);
    nros_xrce_free(ss);
    server->backend_data = NULL;
    /* LAST — this may free `st`. Nothing may touch it afterwards. */
    xrce_session_entity_detach(st);
    return ret;
}

/* Issue 0773 — the length-or-status shape is retired here too.
 *
 * The W3.d step A adapters below were written as THIN translations over
 * length-returning helpers, separating a byte count from an error with
 * `if (n < 0)`. Step B then gave the error codes upstream's POSITIVE numbering
 * and nothing failed to compile: `NROS_RMW_RET_NO_DATA` (1003) and
 * `NROS_RMW_RET_BUFFER_TOO_SMALL` (1005) stopped being negative and started
 * being lengths. The cyclonedds copy of this same shape is what crashed a
 * user's executor with `range end index 1005 out of range for slice of
 * length 256`; xrce had not been exercised on the failing path, which is the
 * only reason it did not crash too.
 *
 * Status is returned, length goes to an out-parameter. */
/* Issue 2081 — a taken request's `rmw_service_info_t`, filled the way stock
 * `rmw_microxrcedds` fills it: the Agent hands each request its DDS
 * `SampleIdentity`, whose `writer_guid` (12-byte prefix + 4-byte entity id) is
 * the requesting client's 16-byte request-writer GUID and whose sequence number
 * is that client's. No SOURCE timestamp reaches the client library, so it
 * stays 0 ("not reported"); the RECEIVE time is this client's own fact,
 * stamped by the request callback (issue 2135). */
static void xrce_fill_service_info(const SampleIdentity* id, int64_t recv_ns,
                                   rmw_service_info_t* out) {
    memset(out, 0, sizeof(*out));
    memcpy(out->request_id.writer_guid, id->writer_guid.guidPrefix.data, 12);
    memcpy(out->request_id.writer_guid + 12, id->writer_guid.entityId.entityKey, 3);
    out->request_id.writer_guid[15] = (int8_t)id->writer_guid.entityId.entityKind;
    out->request_id.sequence_number =
        (int64_t)(((uint64_t)(uint32_t)id->sequence_number.high << 32) |
                  (uint64_t)id->sequence_number.low);
    out->received_timestamp = (rmw_time_point_value_t)recv_ns;
}

static rmw_ret_t xrce_service_take_request_len(const rmw_service_t* server, uint8_t* buf,
                                               size_t buf_len, int64_t* seq_out, size_t* out_len,
                                               rmw_service_info_t* info_out) {
    if (out_len == NULL) return NROS_RMW_RET_INVALID_ARGUMENT;
    *out_len = 0;
    if (server == NULL || server->backend_data == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_service_server_state* ss = (xrce_service_server_state*)server->backend_data;
    xrce_service_server_slot* slot = ss->slot;
    if (slot == NULL || slot->req_count == 0) {
        return NROS_RMW_RET_NO_DATA;
    }
    xrce_service_request_entry* e = &slot->req_ring[slot->req_read_idx];

    /* Advance the read cursor + drop the head entry. */
#define XRCE_REQ_RING_POP()                                                                        \
    do {                                                                                           \
        slot->req_read_idx =                                                                       \
            (uint16_t)((slot->req_read_idx + 1) % XRCE_SERVICE_REQUEST_RING_DEPTH);                \
        slot->req_count--;                                                                         \
    } while (0)

    if (e->overflow) {
        XRCE_REQ_RING_POP();
        return NROS_RMW_RET_MESSAGE_TOO_LARGE;
    }
    size_t len = e->len;
    if (len > buf_len) {
        XRCE_REQ_RING_POP();
        /* Issue 1632 — the staged length is the request's whole size, so the
         * caller can name what it dropped (the `take` rule, issue 1612). */
        *out_len = len;
        return NROS_RMW_RET_BUFFER_TOO_SMALL;
    }
    /* Phase 237 — move the request's `SampleIdentity` into a seq-keyed reply
     * token so the reply can be sent after later requests (deferred action
     * `get_result`). Return the token index as the runtime `sequence_number`;
     * `send_response(seq)` reads it back. WOULD_BLOCK (leaving the request in the
     * ring) if the token table is full so the runtime retries on a later spin
     * rather than losing the correlation. */
    int reply_idx = -1;
    for (int i = 0; i < XRCE_MAX_PENDING_REPLIES; ++i) {
        if (!slot->reply_tokens[i].in_use) {
            reply_idx = i;
            break;
        }
    }
    if (reply_idx < 0) {
        return NROS_RMW_RET_WOULD_BLOCK;
    }
    if (buf != NULL && len > 0) {
        memcpy(buf, xrce_request_entry_bytes(slot, slot->req_read_idx), len);
    }
    slot->reply_tokens[reply_idx].sample_id = e->sample_id;
    slot->reply_tokens[reply_idx].in_use = true;
    if (info_out != NULL) {
        xrce_fill_service_info(&e->sample_id, e->recv_ns, info_out);
    }
    if (seq_out != NULL) {
        *seq_out = (int64_t)reply_idx;
    }
    XRCE_REQ_RING_POP();
#undef XRCE_REQ_RING_POP
    *out_len = len;
    return NROS_RMW_RET_OK;
}

/* Phase 376 W3.b/W3.d step A — upstream's shape over the unchanged body above.
 * A THIN adapter rather than a rewrite: the length-returning logic below has
 * error paths that are easy to get subtly wrong (WOULD_BLOCK is an error here,
 * not "nothing to take"), so it is preserved verbatim and only the reporting
 * convention is translated. NO_DATA is the one code that becomes
 * `taken = false` with OK. */
static rmw_ret_t xrce_service_take_request_locked(const rmw_service_t* server,
                                                  rmw_mut_byte_span_t* request, int64_t* seq_out,
                                                  bool* taken, rmw_service_info_t* info_out) {
    /* phase-406 W2 — one span in, the old three names out, so the body below
       is unchanged. `len` lives IN the span now, which is what removes the
       "who writes the count" question the flat triple kept raising. */
    if (request == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    uint8_t* buf = request->data;
    size_t buf_len = request->capacity;
    size_t* out_len = &request->len;
    if (out_len == NULL || taken == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    *out_len = 0;
    *taken = false;
    size_t n = 0;
    rmw_ret_t rc = xrce_service_take_request_len(server, buf, buf_len, seq_out, &n, info_out);
    if (rc == NROS_RMW_RET_NO_DATA) {
        return NROS_RMW_RET_OK;
    }
    if (rc == NROS_RMW_RET_BUFFER_TOO_SMALL) {
        *out_len = n; /* issue 1632 — the size the request needed */
    }
    if (rc != NROS_RMW_RET_OK) {
        return rc;
    }
    *out_len = n;
    *taken = true;
    return NROS_RMW_RET_OK;
}

static rmw_ret_t xrce_service_has_request_locked(rmw_service_t* server, bool* out_has_request) {
    /* Phase 376 W3.d step A — flag out, status returned. */
    if (out_has_request == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    if (server == NULL || server->backend_data == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_service_server_state* ss = (xrce_service_server_state*)server->backend_data;
    if (ss->slot == NULL) {
        *out_has_request = false;
        return NROS_RMW_RET_OK;
    }
    *out_has_request = ss->slot->req_count > 0;
    return NROS_RMW_RET_OK;
}

static rmw_ret_t xrce_service_send_response_locked(const rmw_service_t* server, int64_t seq,
                                                   rmw_byte_span_t response) {
    const uint8_t* data = response.data;
    size_t len = response.len;
    if (server == NULL || server->backend_data == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    if (data == NULL && len > 0) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_service_server_state* ss = (xrce_service_server_state*)server->backend_data;
    xrce_session_state_t* st = ss->session_state;

    /* Phase 237 — resolve the reply token captured by `take_request`. `seq`
     * is its index; the token holds the request's `SampleIdentity` and survives
     * later requests on the same server, so a deferred `get_result` reply still
     * reaches the original requester. */
    if (seq < 0 || seq >= XRCE_MAX_PENDING_REPLIES || !ss->slot->reply_tokens[seq].in_use) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    SampleIdentity* reply_sample_id = &ss->slot->reply_tokens[seq].sample_id;

    /* XRCE-DDS interop: strip the executor's 4-byte CDR encapsulation header —
     * the XRCE reply payload is the bare serialized sample (the agent owns the
     * DDS representation header). Symmetric with the reply-inbox re-prepend and
     * the topic publish path. */
    const uint8_t* body = data;
    size_t body_len = len;
    if (body_len >= XRCE_CDR_HEADER_LEN) {
        body += XRCE_CDR_HEADER_LEN;
        body_len -= XRCE_CDR_HEADER_LEN;
    }

    bool too_large = false;
    uint16_t req =
        xrce_write_reply(st, ss->replier_oid, reply_sample_id, body, body_len, &too_large);
    if (too_large) {
        /* Issue 2978 -- a reply the WRITE_DATA length cannot state is never
         * sendable, so its token is released like any other lost reply. */
        ss->slot->reply_tokens[seq].in_use = false;
        return NROS_RMW_RET_MESSAGE_TOO_LARGE;
    }
    if (req == UXR_INVALID_REQUEST_ID) {
        /* Issue 2577 — the reliable output stream is full, so this reply is
         * lost. The token belongs to THIS call: the executor sends each reply
         * once and never retries, so keeping it leaks it, and after
         * `XRCE_MAX_PENDING_REPLIES` such failures every `take_request`
         * answers WOULD_BLOCK for the life of the process. Release it, so the
         * service drops one reply (a client retry recovers) instead of dying.
         * Issue 3078 -- and says which refusal it was, as a publish does. */
        ss->slot->reply_tokens[seq].in_use = false;
        return xrce_output_refusal(st, XRCE_WRITE_DATA_REQUEST_LEN + XRCE_SAMPLE_IDENTITY_LEN +
                                           body_len);
    }
    /* Release the token whether or not the flush below fully drains — the
     * request has been answered at the XRCE layer. */
    ss->slot->reply_tokens[seq].in_use = false;
    xrce_session_flush(st, XRCE_SESSION_FLUSH_TIMEOUT_MS);
    return NROS_RMW_RET_OK;
}

/* Phase 130.4 — non-blocking send/recv split (paired vtable
 * slots). Avoids the removed blocking-call shape that conflated
 * "send pending request" + "block for reply"; lets the
 * executor's spin loop poll for a late-arriving reply without
 * re-sending the request or sleeping in a never-signaled
 * wake-primitive wait (Phase 127.C.4 root cause for the C++
 * action send_goal trampoline). */
static rmw_ret_t xrce_service_send_request_raw_locked(const rmw_client_t* client,
                                                      rmw_byte_span_t request_span,
                                                      int64_t* sequence_id) {
    const uint8_t* request = request_span.data;
    size_t req_len = request_span.len;
    if (client == NULL || client->backend_data == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    if (request == NULL && req_len > 0) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_service_client_state* cs = (xrce_service_client_state*)client->backend_data;
    xrce_session_state_t* st = cs->session_state;
    xrce_service_client_slot* slot = cs->slot;
    if (slot == NULL) {
        return NROS_RMW_RET_ERROR;
    }
    /* Clear any stale reply so take_response_raw doesn't surface
     * an earlier request's response. */
    slot->has_reply = false;
    slot->overflow = false;
    /* XRCE-DDS interop: strip the 4-byte CDR encapsulation header (see
     * send_response / publish_raw). */
    const uint8_t* body = request;
    size_t body_len = req_len;
    if (body_len >= XRCE_CDR_HEADER_LEN) {
        body += XRCE_CDR_HEADER_LEN;
        body_len -= XRCE_CDR_HEADER_LEN;
    }
    bool too_large = false;
    uint16_t req = xrce_write_request(st, cs->requester_oid, body, body_len, &too_large);
    if (too_large) {
        return NROS_RMW_RET_MESSAGE_TOO_LARGE; /* issue 2978 */
    }
    if (req == UXR_INVALID_REQUEST_ID) {
        /* Issue 3078 -- a full window (WOULD_BLOCK, the request can be sent
         * again) or one the window can never hold (MESSAGE_TOO_LARGE). */
        return xrce_output_refusal(st, XRCE_WRITE_DATA_REQUEST_LEN + body_len);
    }
    /* Issue 0778 — XRCE's own request id IS the sequence. It was read here
     * only to test it for validity and then discarded, which is what left a
     * client unable to tell two replies apart. */
    if (sequence_id != NULL) {
        *sequence_id = (int64_t)req;
    }
    /* Flush the reliable output stream so the request actually
     * leaves the session — matches the publisher / send_response
     * paths' explicit flush. Subsequent `drive_io` calls drive
     * reliable retransmission. */
    xrce_session_flush(st, XRCE_SESSION_FLUSH_TIMEOUT_MS);
    return NROS_RMW_RET_OK;
}

static rmw_ret_t xrce_service_take_response_raw_len(const rmw_client_t* client, uint8_t* reply_buf,
                                                    size_t reply_buf_len, int64_t* seq_out,
                                                    size_t* out_len,
                                                    rmw_service_info_t* info_out) {
    if (out_len == NULL) return NROS_RMW_RET_INVALID_ARGUMENT;
    *out_len = 0;
    if (client == NULL || client->backend_data == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_service_client_state* cs = (xrce_service_client_state*)client->backend_data;
    xrce_service_client_slot* slot = cs->slot;
    if (slot == NULL) {
        return NROS_RMW_RET_ERROR;
    }
    if (!slot->has_reply) {
        return NROS_RMW_RET_NO_DATA;
    }
    if (slot->overflow) {
        slot->overflow = false;
        slot->has_reply = false;
        return NROS_RMW_RET_MESSAGE_TOO_LARGE;
    }
    size_t len = slot->len;
    if (len > reply_buf_len) {
        slot->has_reply = false;
        /* Issue 1632 — as for a refused request. */
        *out_len = len;
        return NROS_RMW_RET_BUFFER_TOO_SMALL;
    }
    if (reply_buf != NULL && len > 0) {
        memcpy(reply_buf, slot->data, len);
    }
    slot->has_reply = false;
    /* Issue 0778 — the slot holds one reply for one outstanding request, so
     * the id it answers is the one the slot recorded at send time. */
    if (seq_out != NULL) {
        *seq_out = (int64_t)slot->reply_request_id;
    }
    /* Issue 2136 — the reply's `rmw_service_info_t`, as much of it as reaches
     * the client library: the receive time `xrce_reply_callback` stamped, and
     * the sequence number of the request it answers. The request writer's
     * GUID does not (the Agent owns that DataWriter, and an XRCE reply names
     * its request by the client's own request id), so `writer_guid` stays
     * zero and the runtime reports no request id; no source timestamp
     * reaches the client either. */
    if (info_out != NULL) {
        memset(info_out, 0, sizeof(*info_out));
        info_out->request_id.sequence_number = (int64_t)slot->reply_request_id;
        info_out->received_timestamp = (rmw_time_point_value_t)slot->recv_ns;
    }
    *out_len = len;
    return NROS_RMW_RET_OK;
}

/* Phase 376 W3.b/W3.d step A — upstream's shape over the unchanged body above.
 * A THIN adapter rather than a rewrite: the length-returning logic below has
 * error paths that are easy to get subtly wrong (WOULD_BLOCK is an error here,
 * not "nothing to take"), so it is preserved verbatim and only the reporting
 * convention is translated. NO_DATA is the one code that becomes
 * `taken = false` with OK. */
static rmw_ret_t xrce_service_take_response_locked(const rmw_client_t* client,
                                                   rmw_mut_byte_span_t* reply, int64_t* seq_out,
                                                   bool* taken, rmw_service_info_t* info_out) {
    if (reply == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    uint8_t* reply_buf = reply->data;
    size_t reply_buf_len = reply->capacity;
    size_t* out_len = &reply->len;
    if (out_len == NULL || taken == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    *out_len = 0;
    *taken = false;
    size_t n = 0;
    rmw_ret_t rc = xrce_service_take_response_raw_len(client, reply_buf, reply_buf_len, seq_out,
                                                      &n, info_out);
    if (rc == NROS_RMW_RET_NO_DATA) {
        return NROS_RMW_RET_OK;
    }
    if (rc == NROS_RMW_RET_BUFFER_TOO_SMALL) {
        *out_len = n; /* issue 1632 — the size the reply needed */
    }
    if (rc != NROS_RMW_RET_OK) {
        return rc;
    }
    *out_len = n;
    *taken = true;
    return NROS_RMW_RET_OK;
}

/* ---- Service client -------------------------------------------------- */

static rmw_ret_t xrce_client_create_locked(const rmw_node_t* node,
                                           const rmw_service_type_support_t* type_support,
                                           const char* service_name, uint32_t domain_id,
                                           const rmw_qos_profile_t* qos, rmw_client_t* out) {
    /* phase-406 W1 — one argument in, two locals out, so the body below is
       unchanged. A NULL type support is INVALID_ARGUMENT rather than an
       empty type: the identity is what the entity is keyed on, and one
       created without it matches nothing and reports nothing. */
    if (type_support == NULL) return NROS_RMW_RET_INVALID_ARGUMENT;
    const char* type_name = type_support->type_name;
    const char* type_hash = type_support->type_hash;
    (void)type_name;
    /* Phase 376 W5/B1 — the entity is created ON ITS NODE, as upstream does.
     * The node carries the route to its session (our `context`). */
    if (node == NULL) return NROS_RMW_RET_INVALID_ARGUMENT;
    rmw_session_t* session = node->session;
    (void)type_hash;
    (void)domain_id;

    if (session == NULL || out == NULL || service_name == NULL || type_name == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_session_state_t* st = (xrce_session_state_t*)session->backend_data;
    if (st == NULL) {
        return NROS_RMW_RET_ERROR;
    }

    xrce_service_client_slot* slot = NULL;
    for (size_t i = 0; i < XRCE_MAX_SERVICE_CLIENTS; ++i) {
        if (!st->service_client_slots[i].active) {
            slot = &st->service_client_slots[i];
            break;
        }
    }
    if (slot == NULL) {
        /* issue 1033 — see subscriber.c. Derived from the sizing descriptor
         * (declared clients plus three per action client) since phase-400 W6;
         * an image that opens an undeclared client lands here. */
        xrce_report_capacity_exhausted("service client", service_name,
                                       (unsigned)XRCE_MAX_SERVICE_CLIENTS,
                                       "NROS_XRCE_MAX_SERVICE_CLIENTS");
        return NROS_RMW_RET_INVALID_CONFIG;
    }

    xrce_service_client_state* cs =
        (xrce_service_client_state*)nros_xrce_calloc(1, sizeof(xrce_service_client_state));
    if (cs == NULL) {
        return NROS_RMW_RET_BAD_ALLOC;
    }
    cs->session_state = st;
    cs->slot = slot;

    /* Issue 1292 — see publisher.c: before any CREATE is buffered. */
    xrce_graph_ensure_counter(st);

    uxrObjectId requester_oid = xrce_alloc_entity_id(st, UXR_REQUESTER_ID);

    char service_buf[XRCE_DDS_NAME_BUF_SIZE];
    char req_type_buf[XRCE_DDS_NAME_BUF_SIZE];
    char reply_type_buf[XRCE_DDS_NAME_BUF_SIZE];
    char req_topic_buf[XRCE_DDS_NAME_BUF_SIZE];
    char reply_topic_buf[XRCE_DDS_NAME_BUF_SIZE];

    size_t sn_len = strlen(service_name);
    if (sn_len + 1 > sizeof(service_buf)) sn_len = sizeof(service_buf) - 1;
    memcpy(service_buf, service_name, sn_len);
    service_buf[sn_len] = '\0';

    /* See `service_create` — the profile is resolved first so the topic names
     * can honour `avoid_ros_namespace_conventions` (issue 1329). */
    rmw_qos_profile_t default_qos = NROS_RMW_QOS_PROFILE_SERVICES_DEFAULT;
    const rmw_qos_profile_t* eff_qos = (qos != NULL) ? qos : &default_qos;
    /* nros-qos-honours: AVOID_ROS_NAMESPACE_CONVENTIONS — drops the `rq/` +
     * `rr/` prefixes (`xrce_dds_request_topic` / `xrce_dds_reply_topic`), the
     * service-side counterpart of publisher.c dropping `rt/`. */
    const int avoid_ros = eff_qos->avoid_ros_namespace_conventions != 0;
    uxrQoS_t xrce_qos = xrce_map_qos(eff_qos);

    xrce_dds_request_type(type_name, req_type_buf, sizeof(req_type_buf));
    xrce_dds_reply_type(type_name, reply_type_buf, sizeof(reply_type_buf));
    xrce_dds_request_topic(service_name, avoid_ros, req_topic_buf, sizeof(req_topic_buf));
    xrce_dds_reply_topic(service_name, avoid_ros, reply_topic_buf, sizeof(reply_topic_buf));

    /* Issue 2120 — XML, because the BIN create's QoS reaches no endpoint (see
     * `xrce_actual_qos_service`). BIN only when the XML does not fit the output
     * stream (a small MTU x history), and then the Agent's fixed profile is what
     * `*_get_actual_qos` reports. */
    char xml[XRCE_SERVICE_XML_BUF_SIZE];
    uint16_t req = UXR_INVALID_REQUEST_ID;
    if (xrce_service_qos_xml(xml, sizeof(xml), false, service_buf, req_type_buf,
                             reply_type_buf, req_topic_buf, reply_topic_buf, &xrce_qos) != 0) {
        req = uxr_buffer_create_requester_xml(&st->session, st->output_reliable, requester_oid,
                                            st->participant_oid, xml, UXR_REPLACE);
    }
    cs->qos_applied = req != UXR_INVALID_REQUEST_ID;
    cs->sent_qos = xrce_qos;
    if (req == UXR_INVALID_REQUEST_ID) {
        req = uxr_buffer_create_requester_bin(&st->session, st->output_reliable, requester_oid,
                                          st->participant_oid, service_buf, req_type_buf,
                                          reply_type_buf, req_topic_buf, reply_topic_buf, xrce_qos,
                                          UXR_REPLACE);
    }

    uint16_t requests[1] = {req};
    uint8_t statuses[1] = {0};
    rmw_ret_t cret = xrce_confirm_entities(st, service_buf, requests, statuses, 1);
    uint32_t graph_key = 0;
    bool keyed = xrce_graph_claim(st, 2, cret == NROS_RMW_RET_OK, &graph_key);
    if (cret != NROS_RMW_RET_OK) {
        nros_xrce_free(cs);
        return cret;
    }
    if (keyed) {
        /* Request writer first, reply reader second — the Agent's order. */
        xrce_graph_track(st, &cs->graph_writer, node, graph_key, XRCE_GRAPH_WRITER);
        xrce_graph_track(st, &cs->graph_reader, node, graph_key + 1u, XRCE_GRAPH_READER);
    }

    cs->avoid_ros = avoid_ros != 0; /* issue 2107 */

    slot->requester_id = requester_oid.id;
    slot->has_reply = false;
    slot->overflow = false;
    slot->len = 0;
    slot->active = true;
    cs->requester_oid = requester_oid;

    uxrDeliveryControl delivery = {
        .max_samples = UXR_MAX_SAMPLES_UNLIMITED,
        .max_elapsed_time = UXR_MAX_ELAPSED_TIME_UNLIMITED,
        .max_bytes_per_second = UXR_MAX_BYTES_PER_SECOND_UNLIMITED,
        .min_pace_period = 0,
    };
    (void)uxr_buffer_request_data(&st->session, st->output_reliable, requester_oid,
                                  st->input_reliable, &delivery);
    xrce_session_flush(st, XRCE_SESSION_FLUSH_TIMEOUT_MS);

    /* Issue 0847 — this entity now holds a pointer into the session state, so
     * the session may not free itself until this handle is gone. */
    xrce_session_entity_attach(st);
    out->backend_data = cs;
    return NROS_RMW_RET_OK;
}

static rmw_ret_t xrce_client_destroy_locked(rmw_client_t* client) {
    if (client == NULL || client->backend_data == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_service_client_state* cs = (xrce_service_client_state*)client->backend_data;
    xrce_session_state_t* st = cs->session_state;

    if (cs->slot != NULL) {
        cs->slot->active = false;
        cs->slot->on_new = NULL; /* issue 2109 — destroy clears it */
        cs->slot->on_new_user = NULL;
        cs->slot->has_reply = false;
    }
    /* Issue 0847 — a CLOSED session has already deleted the uxr session and shut
     * the transport, so the agent dropped this entity with it. Reading
     * `st->session` here is the use-after-free itself, so the check comes first.
     * Skipping is not a failure: this is the supported teardown order. */
    rmw_ret_t ret = NROS_RMW_RET_OK;
    if (!xrce_session_is_closed(st)) {
        /* Phase 376 W5 — see xrce_publisher_destroy: fire-and-forget by design,
         * so a buffering failure is the only verdict this frame can have. */
        uint16_t req =
            uxr_buffer_delete_entity(&st->session, st->output_reliable, cs->requester_oid);
        xrce_session_flush(st, 0);
        ret = req == UXR_INVALID_REQUEST_ID ? NROS_RMW_RET_ERROR : NROS_RMW_RET_OK;
    }

    xrce_graph_untrack(st, &cs->graph_writer);
    xrce_graph_untrack(st, &cs->graph_reader);
    nros_xrce_free(cs);
    client->backend_data = NULL;
    /* LAST — this may free `st`. Nothing may touch it afterwards. */
    xrce_session_entity_detach(st);
    return ret;
}

/* ---- Issue 1734: locked entry points ---------------------------------
 *
 * Each public entry point takes its session's API lock around the body (see
 * `api_lock` in `internal.h`). `st` is read BEFORE the body, which may free
 * the entity that leads to it; a destroy that leaves a closed session empty
 * has its free deferred to the unlock below. */

rmw_ret_t xrce_service_create(const rmw_node_t* node,
                              const rmw_service_type_support_t* type_support,
                              const char* service_name, uint32_t domain_id,
                              const rmw_qos_profile_t* qos, const rmw_service_options_t* options,
                              rmw_service_t* out) {
    xrce_session_state_t* st = XRCE_ST_OF_NODE(node);
    xrce_session_lock(st);
    rmw_ret_t ret =
        xrce_service_create_locked(node, type_support, service_name, domain_id, qos, out);
    xrce_session_unlock(st);
    return ret;
}

rmw_ret_t xrce_service_destroy(rmw_service_t* server) {
    xrce_session_state_t* st = XRCE_ST_OF(xrce_service_server_state, server);
    xrce_session_lock(st);
    rmw_ret_t ret = xrce_service_destroy_locked(server);
    xrce_session_unlock(st);
    return ret;
}

rmw_ret_t xrce_service_take_request(const rmw_service_t* server, rmw_mut_byte_span_t* request,
                                    int64_t* seq_out, bool* taken) {
    xrce_session_state_t* st = XRCE_ST_OF(xrce_service_server_state, server);
    xrce_session_lock(st);
    rmw_ret_t ret = xrce_service_take_request_locked(server, request, seq_out, taken, NULL);
    xrce_session_unlock(st);
    return ret;
}

/* Issue 2081 — `take_request` plus the request's `SampleIdentity` as an
 * `rmw_service_info_t` (`xrce_fill_service_info`). */
rmw_ret_t xrce_service_take_request_with_info(const rmw_service_t* server,
                                              rmw_mut_byte_span_t* request, int64_t* seq_out,
                                              bool* taken, rmw_service_info_t* service_info) {
    if (service_info == NULL) return NROS_RMW_RET_INVALID_ARGUMENT;
    xrce_session_state_t* st = XRCE_ST_OF(xrce_service_server_state, server);
    xrce_session_lock(st);
    rmw_ret_t ret = xrce_service_take_request_locked(server, request, seq_out, taken, service_info);
    xrce_session_unlock(st);
    return ret;
}

rmw_ret_t xrce_service_has_request(rmw_service_t* server, bool* out_has_request) {
    xrce_session_state_t* st = XRCE_ST_OF(xrce_service_server_state, server);
    xrce_session_lock(st);
    rmw_ret_t ret = xrce_service_has_request_locked(server, out_has_request);
    xrce_session_unlock(st);
    return ret;
}

rmw_ret_t xrce_service_send_response(const rmw_service_t* server, int64_t seq,
                                     rmw_byte_span_t response) {
    xrce_session_state_t* st = XRCE_ST_OF(xrce_service_server_state, server);
    xrce_session_lock(st);
    rmw_ret_t ret = xrce_service_send_response_locked(server, seq, response);
    xrce_session_unlock(st);
    return ret;
}

rmw_ret_t xrce_service_send_request_raw(const rmw_client_t* client, rmw_byte_span_t request_span,
                                        int64_t* sequence_id) {
    xrce_session_state_t* st = XRCE_ST_OF(xrce_service_client_state, client);
    xrce_session_lock(st);
    rmw_ret_t ret = xrce_service_send_request_raw_locked(client, request_span, sequence_id);
    xrce_session_unlock(st);
    return ret;
}

rmw_ret_t xrce_service_take_response(const rmw_client_t* client, rmw_mut_byte_span_t* reply,
                                     int64_t* seq_out, bool* taken) {
    xrce_session_state_t* st = XRCE_ST_OF(xrce_service_client_state, client);
    xrce_session_lock(st);
    rmw_ret_t ret = xrce_service_take_response_locked(client, reply, seq_out, taken, NULL);
    xrce_session_unlock(st);
    return ret;
}

/* Issue 2136 — `take_response` plus the reply's `rmw_service_info_t`, written
 * only when a reply was taken. */
rmw_ret_t xrce_service_take_response_with_info(const rmw_client_t* client,
                                               rmw_mut_byte_span_t* reply, int64_t* seq_out,
                                               bool* taken, rmw_service_info_t* service_info) {
    if (service_info == NULL) return NROS_RMW_RET_INVALID_ARGUMENT;
    xrce_session_state_t* st = XRCE_ST_OF(xrce_service_client_state, client);
    xrce_session_lock(st);
    rmw_ret_t ret = xrce_service_take_response_locked(client, reply, seq_out, taken, service_info);
    xrce_session_unlock(st);
    return ret;
}

rmw_ret_t xrce_client_create(const rmw_node_t* node, const rmw_service_type_support_t* type_support,
                             const char* service_name, uint32_t domain_id,
                             const rmw_qos_profile_t* qos, const rmw_client_options_t* options,
                             rmw_client_t* out) {
    xrce_session_state_t* st = XRCE_ST_OF_NODE(node);
    xrce_session_lock(st);
    rmw_ret_t ret =
        xrce_client_create_locked(node, type_support, service_name, domain_id, qos, out);
    xrce_session_unlock(st);
    return ret;
}

rmw_ret_t xrce_client_destroy(rmw_client_t* client) {
    xrce_session_state_t* st = XRCE_ST_OF(xrce_service_client_state, client);
    xrce_session_lock(st);
    rmw_ret_t ret = xrce_client_destroy_locked(client);
    xrce_session_unlock(st);
    return ret;
}
