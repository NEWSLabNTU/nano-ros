/* Phase 115.K.2.2 — publisher path.
 *
 * Ported from the retired Rust impl's ~~`XrceSession::create_publisher`~~ /
 * ~~`XrcePublisher::publish_raw`~~ shape; bin-create only (no QoS XML
 * fallback in the C backend — see internal.h for the K.2 scope
 * gaps).
 */

#include "internal.h"

#include "nros/rmw_ret.h"

#include <stdbool.h>
#include <stdlib.h>
#include <string.h>

#include <uxr/client/client.h>
#include <uxr/client/core/session/object_id.h>
#include <uxr/client/core/session/write_access.h>
#include <ucdr/microcdr.h>

static rmw_ret_t xrce_publisher_create_locked(const rmw_node_t* node,
                                     const rmw_message_type_support_t* type_support,
                                const char* topic_name,
                                     uint32_t domain_id,
                                     const rmw_qos_profile_t *qos,
                                     const rmw_publisher_options_t *options,
                                     rmw_publisher_t *out) {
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
    /* GitHub #7382 -- this backend does not send E2E companion frames, so it
     * refuses a companion publisher rather than publish the topic alone
     * (`rmw_publisher_options_t.e2e_companion`). */
    if (options != NULL && options->e2e_companion != 0u) return NROS_RMW_RET_UNSUPPORTED;

    if (session == NULL || out == NULL || topic_name == NULL || type_name == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_session_state_t *st = (xrce_session_state_t *)session->backend_data;
    if (st == NULL) {
        return NROS_RMW_RET_ERROR;
    }

    xrce_publisher_state *ps = (xrce_publisher_state *)
        nros_xrce_calloc(1, sizeof(xrce_publisher_state));
    if (ps == NULL) {
        return NROS_RMW_RET_BAD_ALLOC;
    }
    ps->session_state = st;

    /* Issue 1292 — before any CREATE is buffered: the datawriter's GID is
     * predicted from the Agent's endpoint numbering, so that must be known. */
    xrce_graph_ensure_counter(st);

    /* Allocate 3 entity ids (TOPIC, PUBLISHER, DATAWRITER). */
    uxrObjectId topic_oid = xrce_alloc_entity_id(st, UXR_TOPIC_ID);
    uxrObjectId pub_oid   = xrce_alloc_entity_id(st, UXR_PUBLISHER_ID);
    uxrObjectId dw_oid    = xrce_alloc_entity_id(st, UXR_DATAWRITER_ID);

    /* nros-qos-honours: AVOID_ROS_NAMESPACE_CONVENTIONS — drops the `rt/`
     * prefix from the DDS topic name (`xrce_dds_topic_name`). */
    int avoid_ros = 0;
    if (qos != NULL) {
        avoid_ros = qos->avoid_ros_namespace_conventions != 0;
    }

    char dds_topic[XRCE_DDS_NAME_BUF_SIZE];
    char dds_type[XRCE_DDS_NAME_BUF_SIZE];
    xrce_dds_topic_name(topic_name, avoid_ros, dds_topic, sizeof(dds_topic));
    /* Type name: copy as-is. */
    size_t tn_len = strlen(type_name);
    if (tn_len + 1 > sizeof(dds_type)) {
        tn_len = sizeof(dds_type) - 1;
    }
    memcpy(dds_type, type_name, tn_len);
    dds_type[tn_len] = '\0';

    uxrQoS_t xrce_qos = xrce_map_qos(qos);

    uint16_t req_topic = uxr_buffer_create_topic_bin(
        &st->session, st->output_reliable, topic_oid, st->participant_oid,
        dds_topic, dds_type, UXR_REPLACE);
    uint16_t req_pub = uxr_buffer_create_publisher_bin(
        &st->session, st->output_reliable, pub_oid, st->participant_oid,
        UXR_REPLACE);
    uint16_t req_dw = uxr_buffer_create_datawriter_bin(
        &st->session, st->output_reliable, dw_oid, pub_oid, topic_oid,
        xrce_qos, UXR_REPLACE);

    uint16_t requests[3] = { req_topic, req_pub, req_dw };
    uint8_t  statuses[3] = { 0, 0, 0 };
    rmw_ret_t cret = xrce_confirm_entities(st, dds_topic, requests, statuses, 3);
    uint32_t graph_key = 0;
    bool keyed = xrce_graph_claim(st, 1, cret == NROS_RMW_RET_OK, &graph_key);
    if (cret != NROS_RMW_RET_OK) {
        nros_xrce_free(ps);
        return cret;
    }

    ps->datawriter_oid = dw_oid;
    ps->sent_qos = xrce_qos;
    ps->avoid_ros = avoid_ros != 0;
    /* nros-qos-honours: DEADLINE — issue 2108. The profile's deadline is the
     * period an OFFERED_DEADLINE_MISSED registration that names none uses; the
     * miss is counted client-side (`xrce_deadline_check`). */
    ps->qos_deadline_ms = (qos != NULL) ? qos->deadline_ms : 0u;
    if (keyed) {
        xrce_graph_track(st, &ps->graph_writer, node, graph_key, XRCE_GRAPH_WRITER);
    }
    /* Issue 0847 — this entity now holds a pointer into the session state, so
     * the session may not free itself until this handle is gone. */
    xrce_session_entity_attach(st);
    out->backend_data = ps;
    out->can_loan_messages = false;
    return NROS_RMW_RET_OK;
}

static rmw_ret_t xrce_publisher_destroy_locked(rmw_publisher_t *publisher) {
    if (publisher == NULL || publisher->backend_data == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_publisher_state *ps = (xrce_publisher_state *)publisher->backend_data;
    xrce_session_state_t *st = ps->session_state;

    /* Phase 376 W5 — the slot reports now, but XRCE cannot know. The delete is
     * deliberately fire-and-forget (close-time teardown must not block on
     * agent acks), so the only failure this frame can see is a request that
     * would not BUFFER. That is worth reporting; the agent's own verdict is
     * not available at any price this path is willing to pay. */
    /* Issue 0847 — a CLOSED session has already deleted the uxr session and shut
     * the transport, so the agent dropped this entity with it and there is
     * nowhere for a DELETE_ENTITY to go. Reading `st->session` here is the
     * use-after-free itself, so the check comes first and the request is not
     * attempted. Skipping is not a failure: this is the supported teardown
     * order, so it returns OK. */
    rmw_ret_t ret = NROS_RMW_RET_OK;
    if (!xrce_session_is_closed(st)) {
        /* Phase 376 W5 — the slot reports now, but XRCE cannot know. The delete
         * is deliberately fire-and-forget (close-time teardown must not block on
         * agent acks), so the only failure this frame can see is a request that
         * would not BUFFER. That is worth reporting; the agent's own verdict is
         * not available at any price this path is willing to pay. */
        uint16_t req = uxr_buffer_delete_entity(&st->session, st->output_reliable, ps->datawriter_oid);
        xrce_session_flush(st, 0);
        ret = req == UXR_INVALID_REQUEST_ID ? NROS_RMW_RET_ERROR : NROS_RMW_RET_OK;
    }

    xrce_graph_untrack(st, &ps->graph_writer);
    xrce_deadline_unlist_publisher(st, ps); /* issue 2108 */
    nros_xrce_free(ps);
    publisher->backend_data = NULL;
    /* LAST — this may free `st`. Nothing may touch it afterwards. */
    xrce_session_entity_detach(st);
    return ret;
}

static rmw_ret_t xrce_publisher_publish_raw_locked(const rmw_publisher_t *publisher,
                                          rmw_byte_span_t payload) {
    /* phase-406 W2 — by value; unpacked so the body is unchanged. */
    const uint8_t *data = payload.data;
    const size_t len = payload.len;
    if (publisher == NULL || publisher->backend_data == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    if (data == NULL && len > 0) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_publisher_state *ps = (xrce_publisher_state *)publisher->backend_data;
    xrce_session_state_t *st = ps->session_state;
    if (st->session_lost) {
        return NROS_RMW_RET_SESSION_LOST; /* issue 2576 */
    }

    /* XRCE-DDS interop: strip the 4-byte CDR encapsulation header the executor
     * prepends. The XRCE DATA payload carries the bare serialized sample; the
     * agent owns the DDS-side representation header. Real PX4 / ROS 2 endpoints
     * read headerless XRCE payloads — sending the header makes our samples
     * unparseable to them (and is symmetric with the subscriber, which
     * re-prepends the header on receive). */
    const uint8_t *body = data;
    size_t body_len = len;
    if (body_len >= XRCE_CDR_HEADER_LEN) {
        body += XRCE_CDR_HEADER_LEN;
        body_len -= XRCE_CDR_HEADER_LEN;
    }

    /* Try the non-fragmented fast path first. */
    bool too_large = false;
    uint16_t req = xrce_write_topic(st, ps->datawriter_oid, body, body_len, &too_large);
    if (too_large) {
        return NROS_RMW_RET_MESSAGE_TOO_LARGE; /* issue 2978 */
    }
    if (req != UXR_INVALID_REQUEST_ID) {
        /* Flush so the bytes reach the agent without waiting for the
         * next drive_io tick. Mirrors the Rust impl. */
        xrce_session_flush(st, 0);
        xrce_deadline_touch(&ps->deadline, xrce_now_ms()); /* issue 2108 */
        return NROS_RMW_RET_OK;
    }

    /* Issue 2576 — a refusal is either a full window (the Agent has stopped
     * acknowledging: WOULD_BLOCK, or SESSION_LOST once it said why) or a sample
     * bigger than one slot.
     *
     * TODO 115.K.2.x: fragmented fallback via
     * `uxr_prepare_output_stream_fragmented` for messages larger than
     * a single stream slot. The Rust impl has it; skipped here until
     * a smoke test demonstrates the need. */
    return xrce_output_refusal(st, body_len + XRCE_WRITE_DATA_REQUEST_LEN);
}

/* Phase 124.E.3 — streamed publish.
 *
 * `uxr_prepare_output_stream` reserves a `len`-byte WRITE_DATA
 * submessage in the reliable output stream and hands back a
 * `ucdrBuffer` whose `iterator` points straight at the payload
 * region. The user's `chunk_cb` writes directly into that region —
 * no per-publisher staging buffer — and we advance the cursor by
 * the reported byte count. Once the full `total` is delivered the
 * session is flushed so the bytes reach the agent immediately
 * (mirrors `publish_raw`). */
/* Issue 0782 — the chunk-drive loop, factored out so it can be TESTED.
 *
 * It is four lines of index arithmetic across two destinations (a throwaway
 * encapsulation-header scratch, then the caller's stream slot) and it is the
 * only part of the streaming publish that a host without an XRCE agent can
 * exercise at all. Left inline it would have been verified by reading.
 *
 * Writes the caller's payload MINUS its leading 4-byte CDR encapsulation
 * header into `body[0 .. body_len)`. Returns how many payload bytes were
 * consumed in total (header included), which equals `total` on success and
 * less when `chunk_cb` reported EOF early.
 */
size_t xrce_drive_streamed_body(uint8_t *body, size_t body_len, size_t total,
                                void (*chunk_cb)(uint8_t *out_buf, size_t cap,
                                                 size_t *out_written, void *user_ctx),
                                void *user_ctx) {
    size_t consumed = 0;
    uint8_t encap[XRCE_CDR_HEADER_LEN];
    (void)body_len;

    while (consumed < total) {
        uint8_t *dst;
        size_t cap;
        if (consumed < XRCE_CDR_HEADER_LEN) {
            /* Still inside the encapsulation header: absorb into scratch and
             * drop it. `cap` is deliberately tiny — the contract lets the
             * backend call `chunk_cb` as many times as it likes. */
            dst = encap + consumed;
            cap = XRCE_CDR_HEADER_LEN - consumed;
        } else {
            dst = body + (consumed - XRCE_CDR_HEADER_LEN);
            cap = total - consumed;
        }
        size_t written = 0;
        chunk_cb(dst, cap, &written, user_ctx);
        if (written == 0) {
            break; /* EOF from the caller before `total` */
        }
        if (written > cap) {
            written = cap; /* defensive clamp against a misbehaving cb */
        }
        consumed += written;
    }
    return consumed;
}

static rmw_ret_t xrce_publisher_publish_streamed_locked(
        rmw_publisher_t *publisher,
        void (*size_cb)(size_t *out_total_len, void *user_ctx),
        void (*chunk_cb)(uint8_t *out_buf, size_t cap,
                         size_t *out_written, void *user_ctx),
        void *user_ctx) {
    if (publisher == NULL || publisher->backend_data == NULL ||
        size_cb == NULL || chunk_cb == NULL) {
        return NROS_RMW_RET_INVALID_ARGUMENT;
    }
    xrce_publisher_state *ps = (xrce_publisher_state *)publisher->backend_data;
    xrce_session_state_t *st = ps->session_state;
    if (st->session_lost) {
        return NROS_RMW_RET_SESSION_LOST; /* issue 2576 */
    }

    size_t total = 0;
    size_cb(&total, user_ctx);
    if (total == 0) {
        return NROS_RMW_RET_OK; /* nothing to publish */
    }
    if (total > UINT32_MAX) {
        return NROS_RMW_RET_MESSAGE_TOO_LARGE;
    }

    /* XRCE-DDS interop: the executor's serialized `total` bytes start with the
     * 4-byte CDR encapsulation header, which must NOT be on the XRCE wire (the
     * agent owns the DDS representation header). Same contract as `publish_raw`
     * / the subscriber re-prepend.
     *
     * Issue 0782 — this used to `malloc(total)`, stage the whole message and
     * memcpy the header-stripped body into the reserved slot. That was the ONLY
     * message-sized, per-publish allocation in this backend: every other
     * allocation here is create-time entity state, bounded and knowable at
     * design time. A variable-size allocation on the publish path is the
     * classic way to fragment a small FreeRTOS / Zephyr / NuttX heap, and a
     * caller reaching for `publish_streamed` is doing it precisely to CONTROL
     * memory — so handing it a hidden heap allocation inverted the point of the
     * slot.
     *
     * The header does not need a staging buffer, only somewhere to put four
     * bytes. Reserve `total - 4` up front, absorb the encapsulation header
     * through a 4-byte scratch, then let `chunk_cb` write the body STRAIGHT
     * into the stream slot. No allocation of any size. */
    if (total < XRCE_CDR_HEADER_LEN) {
        return NROS_RMW_RET_ERROR; /* malformed: no room for a CDR header */
    }
    size_t body_len = total - XRCE_CDR_HEADER_LEN;

    ucdrBuffer ub;
    bool too_large = false;
    uint16_t req = xrce_prepare_topic_stream(st, ps->datawriter_oid, &ub, body_len, &too_large);
    if (too_large) {
        return NROS_RMW_RET_MESSAGE_TOO_LARGE; /* issue 2978 */
    }
    if (req == UXR_INVALID_REQUEST_ID) {
        /* A full window or a `body_len` past one stream slot (no fragmented
         * path in the K.2 backend yet — same gap as `publish_raw`); issue
         * 2576 tells them apart. */
        return xrce_output_refusal(st, body_len + XRCE_WRITE_DATA_REQUEST_LEN);
    }
    if ((size_t)(ub.final - ub.iterator) < body_len) {
        return NROS_RMW_RET_MESSAGE_TOO_LARGE;
    }

    /* From here the slot is COMMITTED: `uxr` has no cancel for a prepared
     * output stream, so whatever is in it goes out on the next
     * session run (`xrce_session_flush`). A caller whose `chunk_cb` stops short of the
     * `total` its own `size_cb` promised therefore cannot be un-published —
     * the best available is to zero the remainder so the peer sees
     * deterministic padding rather than uninitialised stream memory, and to
     * report the error. zenoh's implementation of this slot CAN abort
     * (`z_bytes_writer_drop`); this one cannot, and that asymmetry is the
     * price of removing the staging buffer. Issue 0782 records it. */
    size_t consumed = xrce_drive_streamed_body(ub.iterator, body_len, total, chunk_cb, user_ctx);
    bool short_delivery = consumed != total;

    if (short_delivery) {
        size_t body_written =
            consumed > XRCE_CDR_HEADER_LEN ? consumed - XRCE_CDR_HEADER_LEN : 0;
        memset(ub.iterator + body_written, 0, body_len - body_written);
        ub.iterator += body_len;
        xrce_session_flush(st, 0);
        return NROS_RMW_RET_ERROR; /* size_cb / chunk_cb disagreed */
    }

    ub.iterator += body_len;

    xrce_session_flush(st, 0);
    xrce_deadline_touch(&ps->deadline, xrce_now_ms()); /* issue 2108 */
    return NROS_RMW_RET_OK;
}

/* ---- Issue 1734: locked entry points ---------------------------------
 *
 * Each public entry point takes its session's API lock around the body (see
 * `api_lock` in `internal.h`). `st` is read BEFORE the body, which may free
 * the entity that leads to it; a destroy that leaves a closed session empty
 * has its free deferred to the unlock below. */

rmw_ret_t xrce_publisher_create(const rmw_node_t* node,
                                const rmw_message_type_support_t* type_support,
                                const char* topic_name, uint32_t domain_id,
                                const rmw_qos_profile_t* qos,
                                const rmw_publisher_options_t* options, rmw_publisher_t* out) {
    xrce_session_state_t* st = XRCE_ST_OF_NODE(node);
    xrce_session_lock(st);
    rmw_ret_t ret =
        xrce_publisher_create_locked(node, type_support, topic_name, domain_id, qos, options, out);
    xrce_session_unlock(st);
    return ret;
}

rmw_ret_t xrce_publisher_destroy(rmw_publisher_t* publisher) {
    xrce_session_state_t* st = XRCE_ST_OF(xrce_publisher_state, publisher);
    xrce_session_lock(st);
    rmw_ret_t ret = xrce_publisher_destroy_locked(publisher);
    xrce_session_unlock(st);
    return ret;
}

rmw_ret_t xrce_publisher_publish_raw(const rmw_publisher_t* publisher, rmw_byte_span_t payload) {
    xrce_session_state_t* st = XRCE_ST_OF(xrce_publisher_state, publisher);
    xrce_session_lock(st);
    rmw_ret_t ret = xrce_publisher_publish_raw_locked(publisher, payload);
    xrce_session_unlock(st);
    return ret;
}

rmw_ret_t xrce_publisher_publish_streamed(rmw_publisher_t* publisher,
                                          void (*size_cb)(size_t* out_total_len, void* user_ctx),
                                          void (*chunk_cb)(uint8_t* out_buf, size_t cap,
                                                           size_t* out_written, void* user_ctx),
                                          void* user_ctx) {
    xrce_session_state_t* st = XRCE_ST_OF(xrce_publisher_state, publisher);
    xrce_session_lock(st);
    rmw_ret_t ret = xrce_publisher_publish_streamed_locked(publisher, size_cb, chunk_cb, user_ctx);
    xrce_session_unlock(st);
    return ret;
}
