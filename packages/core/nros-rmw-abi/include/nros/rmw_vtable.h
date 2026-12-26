#ifndef NROS_RMW_VTABLE_H
#define NROS_RMW_VTABLE_H

/* This header defines the GENERIC RMW ABI: its types are
 * `rmw_publisher_t`, `rmw_ret_t`, and so on, with no vendor prefix, because a
 * backend author implements RMW rather than nano-ros.
 *
 * That makes it impossible to share a translation unit with upstream's
 * `<rmw/rmw.h>`, which defines the same names differently. Refuse LOUDLY rather
 * than let one definition silently win a redefinition race — two types of one
 * name whose layouts disagree is the class this repo has already paid for three
 * times in hand-mirrored FFI structs.
 *
 * A target image never links real rmw, and host-side consumers reach the
 * backend through Rust, so nothing in this repo trips this today. It exists for
 * the day something does. */
#if defined(RMW_RMW_H_) || defined(RMW__RMW_H_)
#error "nros/rmw_vtable.h defines the generic RMW ABI and cannot share a translation unit with upstream <rmw/rmw.h>. Include one or the other."
#endif

#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>

#include "nros/rmw_ret.h"
#include "nros/rmw_entity.h"
#include "nros/rmw_event.h"

#ifdef __cplusplus
extern "C" {
#endif

/**
 * @file rmw_vtable.h
 * @brief C function table for plugging third-party RMW backends into nros.
 *
 * Implement the functions in nros_rmw_vtable_t and call
 * nros_rmw_cffi_register_named() before creating any nros sessions.
 *
 * **Storage ownership.** The runtime owns the entity-struct storage
 * (`rmw_session_t`, `rmw_publisher_t`, `rmw_subscription_t`,
 * `rmw_service_t`, `rmw_client_t`). Each
 * `create_*` call receives a runtime-allocated, zero-initialised struct
 * via the `out` pointer; the backend writes its `backend_data` into it.
 * (It does NOT write `can_loan_messages`: the runtime derives that from
 * the loan slots.) The runtime fills the metadata
 * fields (`topic_name`, `type_name`, `qos`) before calling
 * `create_*`; the backend reads them through the same struct.
 *
 * `destroy_*` releases the backend's `backend_data` only. The struct
 * shell stays valid until the runtime drops its owner.
 *
 * **Return-value conventions.** One rule, no exceptions:
 *
 *  - EVERY slot returns `rmw_ret_t`. `NROS_RMW_RET_OK` (which is 0, upstream's
 *    value) on success; a POSITIVE named constant on failure, upstream's where
 *    upstream has a name for it and one above `NROS_RMW_RET_EXTENSION_BASE`
 *    where it does not. See `<nros/rmw_ret.h>`.
 *  - An ANSWER is an out-parameter, never the return: `bool *taken`,
 *    `size_t *out_len`, `bool *out_has_data`. No slot multiplexes a count or a
 *    flag with a status, so no caller may test a status by its SIGN — gated by
 *    `scripts/check-rmw-ret-sign.py`.
 *  - Out-parameters are written only on `NROS_RMW_RET_OK` unless a slot says
 *    otherwise.
 *
 * This paragraph described the PRE-W3.d ABI until 2026-08-24 and was wrong on
 * five counts at once: it promised NEGATIVE error constants (step B adopted
 * upstream's positive numbering), it said try_recv_* returned a byte count
 * and `has_data` returned 1-or-0 (step A moved both to out-parameters), it said
 * `destroy_*` returned void (W5 gave all six a status), and it named five slots
 * that no longer exist — publish_raw, send_reply, try_recv_raw,
 * try_recv_request, try_recv_reply_raw, all renamed by W3.b (written without
 * code ticks on purpose: a backtick in this header means "this identifier
 * exists", and `check-rmw-doc-slot-names` reads it that way). Prose in the
 * SSoT header is not covered by any of the shape gates, which compare
 * DECLARATIONS against the header and never read what the header says about
 * itself.
 */


/* ---- Graph enumeration visitors ----
 *
 * Upstream returns `rcutils_string_array_t` and `rmw_names_and_types_t`, which
 * ALLOCATE — two levels deep for names-and-types. There is no allocator at this
 * seam, and a caller-provides-the-buffer shape is worse than it looks: the ROS
 * graph has no bound the CALLER can know, so a 128 KiB image would have to
 * reserve permanently for the worst graph it might ever meet, and the backend
 * would still have to materialise the whole list to fill the buffer.
 *
 * So enumeration is a VISITOR. Peak extra RAM is one entry, the backend streams
 * from state it already holds, and a caller with a bound stops early by
 * returning `false` — a normal outcome, not a truncation error. Same shape as
 * `process_raw_in_place` and `publish_streamed` already use here.
 *
 * Every string handed to a visitor is BORROWED for that call only.
 */

/** Visit one node. `enclave` is NULL where the backend does not track one —
 *  which is what lets a single slot answer both `rmw_get_node_names` and
 *  `rmw_get_node_names_with_enclaves`. Return `false` to stop. */
typedef bool (*rmw_node_visit_fn)(void *ctx, const char *node_name,
    const char *node_namespace, const char *enclave);

/** Visit one name and the types on it. `types_count` may legitimately be 0 on a
 *  partially discovered graph — reporting the name without a type beats
 *  dropping it. Return `false` to stop. */
typedef bool (*rmw_names_and_types_visit_fn)(void *ctx, const char *name,
    const char *const *types, size_t types_count);

/** Visit one discovered endpoint. Return `false` to stop. */
typedef bool (*rmw_topic_endpoint_info_visit_fn)(void *ctx,
    const rmw_topic_endpoint_info_t *info);

/** An opaque per-loan handle.
 *
 *  Was a bare `void *`. The type says nothing a reader can use, and nothing
 *  stops a caller returning a publisher's loan token to a subscription, or a
 *  token from one backend to another: both compile, and both are undefined
 *  behaviour discovered at run time on a target with no allocator to notice.
 *
 *  An INCOMPLETE type costs nothing at the ABI — it is still a pointer — and
 *  makes those two mistakes a compile error. The backend defines the struct
 *  privately; nobody outside it may dereference one, which was already the
 *  contract and is now enforced rather than documented.
 *
 *  Whether the subscription-side loan slots earn their place was asked,
 *  given nothing implements them. The answer taken here is KEEP AND TYPE: a
 *  slot nobody can use safely is worse than one nobody uses. */
typedef struct rmw_loan_token_t rmw_loan_token_t;

/** A visitor: the function and the context it needs.
 *
 *  Upstream fills a heap-owning out-parameter the caller must `fini`
 *  (`rmw_names_and_types_t`, `rcutils_string_array_t`). We visit instead: one
 *  call per entry, strings borrowed for the call, no allocation and nothing to
 *  leak — which is what makes the graph family available on a target with no
 *  allocator at all.
 *
 *  The pair was TWO arguments on twelve slots, and they are meaningless apart:
 *  a `visit` without its `ctx` cannot find its state, and a `ctx` without its
 *  `visit` goes nowhere. Grouping them is the same move as the type support,
 *  and it makes "pass one, forget the other" unrepresentable rather than merely
 *  discouraged.
 *
 *  `fn == NULL` is INVALID_ARGUMENT, never a silent no-op: a graph query that
 *  visits nothing is indistinguishable from an empty graph, which is the exact
 *  confusion that once cost days.
 *
 *  Passed BY VALUE — two words, and nothing is written back through it. */
#define NROS_RMW_VISITOR_DEFINED 1
typedef struct rmw_node_visitor_t {
    /* Named `visit`, not `fn`: `fn` is a Rust keyword, and this struct is
       mirrored into Rust by bindgen (the C header is the SSoT,
       so the C side is where a name has to be chosen that both languages
       can spell). */
    rmw_node_visit_fn visit;
    void *ctx;
} rmw_node_visitor_t;

typedef struct rmw_names_and_types_visitor_t {
    /* Named `visit`, not `fn`: `fn` is a Rust keyword, and this struct is
       mirrored into Rust by bindgen (the C header is the SSoT,
       so the C side is where a name has to be chosen that both languages
       can spell). */
    rmw_names_and_types_visit_fn visit;
    void *ctx;
} rmw_names_and_types_visitor_t;

typedef struct rmw_topic_endpoint_info_visitor_t {
    /* Named `visit`, not `fn`: `fn` is a Rust keyword, and this struct is
       mirrored into Rust by bindgen (the C header is the SSoT,
       so the C side is where a name has to be chosen that both languages
       can spell). */
    rmw_topic_endpoint_info_visit_fn visit;
    void *ctx;
} rmw_topic_endpoint_info_visitor_t;


/* Teardown and loan-return REPORT.
 *
 * These six returned `void`. That was never a target constraint: upstream
 * returns `rmw_ret_t` from all of them, and a backend that cannot release a
 * handle — a queue still draining, a token from another publisher, a
 * double-destroy — had no way to say so. The runtime then reported success it
 * had not verified, which on an RTOS is the difference between a leak that
 * shows up in a log and a leak that shows up as an allocation failure an hour
 * later with no provenance.
 *
 * A caller that genuinely has nothing to do with the status may ignore it;
 * `void` denied it the choice. Backends that cannot fail return
 * `NROS_RMW_RET_OK` unconditionally, which costs one instruction and keeps the
 * signature honest for the ones that can.
 */
typedef struct nros_rmw_vtable_t {
    /* ---- Session lifecycle ---- */
    /** Create a session (renamed from `open` to the table's
     *  own `create_*` convention). The runtime supplies a
     *  zero-initialised `rmw_session_t` via @p out with
     *  `node_name` / `namespace_` already filled. The backend writes
     *  `out->backend_data`.
     *
     *  @param mode One of `nros_rmw_session_mode_t`. Passed as `uint8_t`
     *              rather than the enum to keep the slot's width fixed
     *              across compilers. A backend with no peer/client
     *              distinction must IGNORE it, not reject it.
     *  @param options NULLable; NULL means every default. The
     *              home for init-time context this flat list cannot grow
     *              without another break. `mode` is NOT moved into it: doing
     *              so would be a second break for no gain, and it is already
     *              a named argument every backend reads. What moved in are the
     *              two fields once measured as GAPS, `localhost_only`
     *              and `enclave`. */
    rmw_ret_t (*create_session)(const char *locator, uint8_t mode,
                           uint32_t domain_id, const char *node_name,
                           const rmw_session_options_t *options,
                           rmw_session_t *out);
    rmw_ret_t (*destroy_session)(rmw_session_t *session);
    rmw_ret_t (*drive_io)(rmw_session_t *session, int32_t timeout_ms);

    /* ---- Publisher ---- */
    /** Create a publisher. The runtime fills `out->topic_name`,
     *  `out->type_name`, `out->qos` before this call; the backend
     *  writes `out->backend_data`. `out->can_loan_messages` is DERIVED
     *  by the runtime, not written here.
     *  `options` carries transport hints (moved out of the
     *  QoS struct); NULL = all defaults. */
    rmw_ret_t (*create_publisher)(const rmw_node_t *node,
        const rmw_message_type_support_t *type_support,
        const char *topic_name,
        uint32_t domain_id, const rmw_qos_profile_t *qos,
        const rmw_publisher_options_t *options,
        rmw_publisher_t *out);
    rmw_ret_t (*destroy_publisher)(rmw_publisher_t *publisher);
    rmw_ret_t (*publish)(const rmw_publisher_t *publisher,
        rmw_byte_span_t payload);

    /* ---- Subscription (rmw's term; was `subscriber`) ---- */
    /** `options` carries transport hints (moved out of the
     *  QoS struct); NULL = all defaults. */
    rmw_ret_t (*create_subscription)(const rmw_node_t *node,
        const rmw_message_type_support_t *type_support,
        const char *topic_name,
        uint32_t domain_id, const rmw_qos_profile_t *qos,
        const rmw_subscription_options_t *options,
        rmw_subscription_t *out);
    rmw_ret_t (*destroy_subscription)(rmw_subscription_t *subscription);
    /** Upstream `rmw_take`.
     *
     *  `*taken` says whether a message was copied; `*out_len` is
     *  how many bytes, meaningful only when taken. Both are
     *  written only on `NROS_RMW_RET_OK`.
     *
     *  Second slot to retire `NROS_RMW_RET_NO_DATA`: an empty
     *  subscription is `taken = false` with OK, which is what
     *  upstream's `taken` out-parameter means.
     *
     *  Deviations from upstream, declared:
     *  - `buf` / `buf_len` / `*out_len` replace upstream's typed
     *    `void *ros_message`. There is no typesupport indirection
     *    on target — the payload is bytes and the caller owns the
     *    buffer, so it needs the length back.
     *  - no `rmw_subscription_allocation_t *`: it is an OPAQUE
     *    per-implementation handle (`{const char *implementation_identifier;
     *    void *data;}` in Humble's `rmw/types.h` — no allocator in
     *    it), and the only thing that produces one is
     *    `rmw_init_subscription_allocation`, whose other parameters
     *    are a typesupport pointer and a sequence bound, both
     *    declined ABI-wide. Nothing can make one, so the argument has
     *    nothing to point at. Two earlier reasons here were wrong:
     *    "pools are baked" (cyclonedds calls
     *    `ddsrt_calloc` on this very path) and then "upstream
     *    pre-sizes an `rcutils_allocator_t`" (there is none).
     *
     *  `buf_len` is AUTHORITATIVE on every call, and a
     *  sample that does not fit it is a FAILURE (`*taken = false` with
     *  `NROS_RMW_RET_BUFFER_TOO_SMALL`), never a truncated success.
     *  That holds however the backend treated
     *  `rmw_subscription_options_t.rx_buffer_hint`, whose doc writes the
     *  rule out in full.
     *
     *  On that failure `out->len` is the size the sample
     *  NEEDED, so the caller can say how big the dropped sample was rather
     *  than only that it did not fit. A backend that cannot know leaves it at
     *  `NROS_RMW_TAKE_LEN_UNKNOWN`, which is what the caller pre-sets. */
    rmw_ret_t (*take)(const rmw_subscription_t *subscription,
        rmw_mut_byte_span_t *out, bool *taken);
    /** Status in the return, answer in the
     *  out-parameter, so no slot multiplexes a flag with a status.
     *  `*out_has_data` is written only on `NROS_RMW_RET_OK`.
     *
     *  RTOS addition: upstream has no equivalent, because a hosted
     *  caller reaches for a wait-set. This is the poll a loop with
     *  no wait-set needs, and it allocates nothing.
     *
     *  Logically read-only, and that is weaker than it sounds: zenoh's
     *  implementation fires deadline and liveliness callbacks from inside this
     *  probe and writes their cells, and cyclonedds' peeks its reader (which
     *  marks samples READ). The rule a backend must actually keep is that a
     *  probe may not CONSUME a message — the sample a `has_data` reports must
     *  still be there for the `take` that follows. The stronger "must not
     *  mutate subscription state" was recorded here and true of nobody.
     */
    rmw_ret_t (*has_data)(rmw_subscription_t *subscription,
        bool *out_has_data);

    /* ---- Service (rmw's term; was `service_server`) ---- */
    /* `qos` applies to both the request + reply endpoints
       (one profile per service, mirrors create_publisher/subscription). */
    rmw_ret_t (*create_service)(const rmw_node_t* node,
                                const rmw_service_type_support_t* type_support,
                                const char* service_name, uint32_t domain_id,
                                const rmw_qos_profile_t* qos, const rmw_service_options_t* options,
                                rmw_service_t* out);
    rmw_ret_t (*destroy_service)(rmw_service_t *server);
    /** Upstream `rmw_take_request`.
     *
     *  `*taken` says whether a request was copied, `*out_len` how
     *  many bytes, `*seq_out` the sequence number to reply against.
     *  All three are written only on `NROS_RMW_RET_OK`.
     *
     *  Deviations from upstream, declared: the payload is bytes
     *  (`buf` / `buf_len` / `*out_len`) rather than a typed
     *  `void *ros_request`, and `*seq_out` stands in for
     *  `rmw_service_info_t *` — an RTOS reply needs the sequence
     *  and nothing else in that struct. A backend that has the rest
     *  (who sent the request, when) reports it through
     *  `take_request_with_info`.
     *
     *  `taken = false` with `NROS_RMW_RET_OK` means NOTHING WAS
     *  PENDING, and only that (upstream `rmw.h`). A backend that
     *  holds a request it cannot accept right now — every
     *  reply-correlation slot held by a request not yet answered
     *  with `send_response` — returns `NROS_RMW_RET_WOULD_BLOCK`,
     *  consumes nothing, and leaves the request for a later take.
     *  Folding that into `taken = false` makes a saturated server
     *  indistinguishable from an idle one.
     *
     *  A request bigger than `request->capacity` is refused with
     *  `NROS_RMW_RET_BUFFER_TOO_SMALL`, and `request->len` then carries the
     *  size it NEEDED (`NROS_RMW_TAKE_LEN_UNKNOWN`, which the caller pre-sets,
     *  when the backend cannot know) — the `take` slot's rule, widened. */
    rmw_ret_t (*take_request)(const rmw_service_t *server,
        rmw_mut_byte_span_t *request, int64_t *seq_out, bool *taken);
    /** The service-side sibling of
     *  `has_data`; same contract, same reason. */
    rmw_ret_t (*has_request)(rmw_service_t *server,
        bool *out_has_request);
    rmw_ret_t (*send_response)(const rmw_service_t *server,
        int64_t seq, rmw_byte_span_t response);

    /* ---- Client (rmw's term; was `service_client`) ---- */
    rmw_ret_t (*create_client)(const rmw_node_t* node,
                               const rmw_service_type_support_t* type_support,
                               const char* service_name, uint32_t domain_id,
                               const rmw_qos_profile_t* qos, const rmw_client_options_t* options,
                               rmw_client_t* out);
    rmw_ret_t (*destroy_client)(rmw_client_t *client);

    /** Non-blocking send_request_raw. The
     *  deprecated blocking `call_raw` slot is DELETED (rmw has no
     *  blocking call); this + `take_response` is the ONE
     *  request/reply path and both slots are now REQUIRED for a backend
     *  that supports services.
     *
     *  Sends the request to the backend without blocking for a
     *  reply. Returns immediately.
     *
     *  `*sequence_id` is the id the backend assigned, written only on
     *  `NROS_RMW_RET_OK`. Upstream returns it for one reason and it is the
     *  same reason here: a client with two calls outstanding has nothing else
     *  to match a reply against.
     *
     *  This out-parameter was ABSENT until 2026-08-25, and every
     *  backend computed the id and threw it away (cyclonedds a
     *  `RequestId{guid, seq}`, zenoh a `fetch_add` into the rmw attachment,
     *  xrce `uxr_buffer_request`'s id). With nothing to correlate BY, each
     *  invented a policy: cyclonedds ABANDONED the first request when a second
     *  was sent, zenoh took FIRST REPLY WINS on the grounds that "a queryable
     *  is idempotent at the application layer" — which this ABI cannot
     *  enforce and which is false for `send_goal` and `SetParameters`, both of
     *  which travel this path. Same application code, different behaviour per
     *  transport. The id is what deletes both policies.
     *
     *  The caller pre-sets `*sequence_id` to
     *  `NROS_RMW_SEQUENCE_ID_UNKNOWN`; a backend that cannot assign ids
     *  leaves it there, and the runtime then keeps one call in flight on that
     *  client instead of matching replies it cannot tell apart. */
    rmw_ret_t (*send_request)(const rmw_client_t *client,
        rmw_byte_span_t request, int64_t *sequence_id);

    /** Upstream `rmw_take_response`. Same shape and the same
     *  declared deviations as `take_request`.
     *
     *  `*seq_out` is the `sequence_id` of the request this reply answers,
     *  written only when `*taken` is true. It is the other half of issue
     *  0778: handing the id out at send time is useless if it does not come
     *  back. Mirrors `take_request`'s `seq_out`, which the SERVER side has
     *  always had — the asymmetry was the tell.
     *
     *  The runtime delivers a reply ONLY to the request whose id
     *  it carries, and drops a reply whose request was cancelled or is not
     *  pending. `*seq_out` is pre-set to `NROS_RMW_SEQUENCE_ID_UNKNOWN`; a
     *  reply that comes back with it is delivered only when one request is
     *  pending on the client.
     *
     *  (The paragraph that used to sit here described `>= 0` = bytes and
     *  "other negative = backend error", the pre-W3.d shape, three phases
     *  after step A moved the count to an out-parameter and step B made the
     *  errors positive.)
     *
     *  On `NROS_RMW_RET_BUFFER_TOO_SMALL`, `reply->len` is the
     *  size the reply NEEDED, as for `take_request`.
     *
     *  A backend that has the rest of upstream's `rmw_service_info_t` (the
     *  reply's timestamps, the request id it answers) reports it through
     *  `take_response_with_info`. */
    rmw_ret_t (*take_response)(const rmw_client_t *client,
        rmw_mut_byte_span_t *reply, int64_t *seq_out, bool *taken);

    /* ---- Status events (optional) ---- */
    /** Register a callback for a subscription-side event. NULL function
     *  pointer = backend doesn't generate any subscription events.
     *  Specific kind unsupported on a backend that supports some
     *  events = `NROS_RMW_RET_UNSUPPORTED` return.
     *  `deadline_ms` is consulted for `REQUESTED_DEADLINE_MISSED`
     *  only; ignored otherwise. */
    rmw_ret_t (*subscription_event_init)(
        const rmw_subscription_t *subscription,
        rmw_event_type_t  kind,
        uint32_t               deadline_ms,
        rmw_status_event_callback_t cb,
        void                  *user_context);

    /** Register a callback for a publisher-side event. Same NULL /
     *  unsupported-kind conventions as `subscription_event_init`.
     *  `deadline_ms` is consulted for
     *  `NROS_RMW_EVENT_OFFERED_DEADLINE_MISSED` only. */
    /* How status events map onto the three upstream parts.
     *
     * Upstream's model is three-part: `*_event_init` fills an `rmw_event_t`
     * HANDLE, `rmw_event_set_callback` attaches a callback to that handle, and
     * `rmw_take_event` polls it for a status.
     *
     *  - `rmw_event_set_callback` is FUSED into `*_event_init`, which takes the
     *    callback directly. There is no handle to attach one to afterwards.
     *    What that costs is real and small: upstream can replace or clear a
     *    callback later, and we cannot.
     *
     *  - `rmw_take_event` is a SLOT, split per entity kind
     *    because we have no `rmw_event_t` to carry the entity — see
     *    `subscription_take_event` / `publisher_take_event` below.
     *
     * It was DECLINED until 2026-08-25 on two clauses that both turned out
     * false, and they are worth recording because each sounded right:
     *
     *   "Upstream polls because the WAIT SET said one was ready, and the wait
     *   set is declined here, so a poll would be blind."
     *      — This ABI is a poll-WITHOUT-a-wait-set design by construction.
     *        `has_data`'s own doc says so: "the poll a loop with no wait-set
     *        needs, and it allocates nothing." A poll with no wait set is the
     *        model here, not a blindness.
     *
     *   "Our callback already runs on the safe context — from inside
     *   `drive_io`, on the executor thread, never an ISR or a transport
     *   thread."
     *      — True of no backend. zenoh fires from `take` and
     *        `has_data`; cyclonedds' DDS listeners fire on Cyclone's own
     *        worker thread while its `drive_io` is a sleep with no callback
     *        path at all. So a cyclonedds status event has nowhere safe to be
     *        delivered from, and buffer-plus-poll IS `take_event`. A
     *        per-backend fact stated ABI-wide — the same shape as the
     *        network-flow decline W5 flipped.
     */

    /** Upstream `rmw_take_event`, subscription side.
     *
     *  `*taken` says whether an event was copied into `*out`; both are written
     *  only on `NROS_RMW_RET_OK`. `kind` selects which event to drain, and
     *  which member of the payload union is valid.
     *
     *  Deviations from upstream, declared: no `rmw_event_t *` — that handle is
     *  declined, so the entity plus the kind identifies the event — and the
     *  payload is our `rmw_event_payload_t` union rather than a `void *` the
     *  caller must know the shape of.
     *
     *  NULL is the normal answer for a backend that delivers status events
     *  through the `*_event_init` callback and has a safe context to do it
     *  from. It is NOT the right answer for a backend whose notifications
     *  arrive on a thread of its own. */
    rmw_ret_t (*subscription_take_event)(const rmw_subscription_t *subscription,
        rmw_event_type_t kind, rmw_event_payload_t *out, bool *taken);

    /** Upstream `rmw_take_event`, publisher side. Same contract as
     *  `subscription_take_event`; `rmw_take_event` is recorded as GROUPED onto
     *  that one, since upstream has a single name for both. */
    rmw_ret_t (*publisher_take_event)(const rmw_publisher_t *publisher,
        rmw_event_type_t kind, rmw_event_payload_t *out, bool *taken);

    rmw_ret_t (*publisher_event_init)(
        const rmw_publisher_t  *publisher,
        rmw_event_type_t  kind,
        uint32_t               deadline_ms,
        rmw_status_event_callback_t cb,
        void                  *user_context);

    /** Manually assert this publisher's liveliness.
     *  Required for `MANUAL_BY_TOPIC` / `MANUAL_BY_NODE` liveliness
     *  kinds; no-op (return `NROS_RMW_RET_OK`) for other kinds.
     *  NULL function pointer = backend doesn't support manual
     *  liveliness; runtime returns `NROS_RMW_RET_OK` for AUTOMATIC /
     *  NONE callers and `NROS_RMW_RET_UNSUPPORTED` for MANUAL_*. */
    rmw_ret_t (*publisher_assert_liveliness)(
        const rmw_publisher_t *publisher);

    /* ---- Executor wake + next-deadline hints (optional) ---- */
    /** Backend's next internal-event deadline in
     *  milliseconds from now (lease keepalive, heartbeat, reader
     *  ACK-NACK timeout, etc.). The runtime caps its `drive_io`
     *  timeout against `min(user_timeout, timer_deadline, this)` so
     *  quiet links don't wake early, see no user-visible work, and
     *  round-trip back into `drive_io`.
     *
     *  `*out_ms` carries the value and
     *  `*has_deadline` whether there is one; both are written only
     *  on `NROS_RMW_RET_OK`.
     *
     *  This slot was the ONE member of the eleven that step B's
     *  renumbering did not force: its old negative return was a
     *  "no deadline" SENTINEL, not an error code, so nothing would
     *  have collided. It is converted anyway because it had the
     *  shape every other conversion found a silent failure in — a
     *  backend that FAILED to compute its deadline returned `-1`
     *  and was read as "quiet link", which is exactly the reading
     *  that makes the executor sleep longer. It now has an error
     *  channel it never had.
     *
     *  NULL function pointer is permitted — the runtime treats it
     *  the same as `*has_deadline = false`. */
    rmw_ret_t (*next_deadline_ms)(const rmw_session_t *session,
        uint32_t *out_ms, bool *has_deadline);

    /** Executor wake callback.
     *
     *  The runtime calls this once per session right after `open`
     *  with `cb` pointing at a runtime-supplied function and `ctx`
     *  pointing at the executor's wake state. The backend stores
     *  both in its per-session state and calls `cb(ctx)` whenever
     *  its transport-notification path fires — datagram arrival,
     *  condvar wake-up, select-fd ready, etc. The runtime cb does
     *  flag-write + condvar-signal atomically so a `spin_once`
     *  blocked on the wake condvar resumes immediately.
     *
     *  `cb == NULL` clears any previously installed callback; the
     *  backend must drop the stored (cb, ctx) and never invoke
     *  again after this returns.
     *
     *  NULL slot = backend has no asynchronous wake path (purely
     *  poll-driven: bare-metal). The runtime still drains the
     *  session on its deadline-bound cv-wait boundary.
     *
     *  A backend that also fills `readiness_source`
     *  is believed on THAT: the runtime treats the session as woken
     *  by this callback only when it reports
     *  `NROS_RMW_READINESS_NOTIFY`. So a backend may fill this slot
     *  for every session and install the callback only where its
     *  transport can call it — XRCE hands it to the UDP stack's
     *  receive notification on lwIP and NetX, and installs nothing
     *  over a descriptor or a board's custom transport. */
    rmw_ret_t (*set_wake_callback)(rmw_session_t *session,
                                         void (*cb)(void *ctx),
                                         void *ctx);

    /* ---- Zero-copy loans (optional) ---- */
    /** Zero-copy publisher loan.
     *
     *  Reserve a writable slot of at least `requested_len` bytes inside
     *  the backend's outbound buffer. Returns:
     *    * `NROS_RMW_RET_OK` + writes `*out_buf` / `*out_cap` / `*out_token`.
     *    * `NROS_RMW_RET_WOULD_BLOCK` if the backend has no slot
     *      available (caller may retry or fall back to a copy path).
     *      This line said `TRY_AGAIN` once — a spelling
     *      `rmw_ret.h` has never defined, in the header that
     *      IS the ABI contract a third-party backend writes against.
     *      The runtime reads `WOULD_BLOCK` (and `NO_DATA`) as "no slot,
     *      not an error"; every other code propagates as a failure.
     *    * `NROS_RMW_RET_INVALID_ARGUMENT` on bad pointers / size.
     *
     *  `*out_cap` may exceed `requested_len`. The slot's bytes are
     *  valid until the matching `publish_loaned_message` or
     *  `return_loaned_message_from_publisher` runs.
     *  `*out_token` is an opaque per-loan handle the backend uses to
     *  match commit / discard back to the right slot.
     *
     *  NULL function pointer = backend doesn't natively lend. The
     *  fallback then depends on whether the image has an allocator:
     *  with `alloc`, `try_lend_slot` allocates a staging `Vec` PER
     *  LOAN, hands its pointer back as the slot, and commit memcpys
     *  it into `publish`; without `alloc` there is no fallback at
     *  all and the loan is refused PERMANENTLY, not "try again"
     *  (both facts are about the image and the vtable,
     *  neither can change while the publisher lives).
     *
     *  This said "a per-publisher staging arena" until 2026-09-11.
     *  There is no per-publisher buffer anywhere in this tree — the
     *  same fiction corrected 200 lines below, on
     *  `publish_streamed`, and left standing here. */
    rmw_ret_t (*borrow_loaned_message)(const rmw_publisher_t *publisher,
                                size_t                 requested_len,
                                rmw_mut_byte_span_t   *out_slot,
                                rmw_loan_token_t     **out_token);

    /** Commit a previously loaned slot.
     *
     *  `token` MUST be a value returned from a prior `pub_loan` on the
     *  same publisher. `actual_len` is the byte count actually
     *  written into the slot (≤ the loan's `out_cap`). Triggers the
     *  wire send.
     *
     *  NULL = paired NULL with `pub_loan`. */
    rmw_ret_t (*publish_loaned_message)(const rmw_publisher_t *publisher,
                                  rmw_loan_token_t     *token,
                                  size_t                actual_len);

    /** Abandon a previously loaned slot.
     *
     *  Releases the slot without sending. `token` MUST be a value
     *  returned from a prior `pub_loan` on the same publisher.
     *
     *  NULL = paired NULL with `pub_loan`. */
    rmw_ret_t (*return_loaned_message_from_publisher)(const rmw_publisher_t *publisher, rmw_loan_token_t *token);

    /** Upstream `rmw_take_loaned_message`.
     *
     *  `*taken` says whether a view was handed out; `*out_buf`,
     *  `*out_len` and `*out_token` describe it and are meaningful
     *  only when taken. All are written only on
     *  `NROS_RMW_RET_OK`.
     *
     *  Before this, the length was returned AND written to
     *  `*out_len`, and the runtime used the return — so a backend
     *  that disagreed with itself had one of its two answers
     *  silently ignored. There is now one length.
     *
     *  Deviation from upstream, declared: upstream loans a typed
     *  `void **loaned_message`; ours is a byte view plus an opaque
     *  token to release, because there is no typesupport on target
     *  and the backend owns the buffer until `sub_release`.
     *
     *  **No backend fills this slot today** (Cyclone NULL, XRCE NULL, and the
     *  Rust adapter leaves it at `EMPTY_VTABLE`), so every `try_borrow` through
     *  the C ABI takes the copy fallback. The slot is carried, not deleted,
     *  because it is the only shape that can hand a view to a caller which
     *  outlives the call — `nros-c` / `nros-cpp` `try_borrow` — where
     *  `process_raw_in_place`'s scoped callback cannot reach. Zenoh's native
     *  zero-copy receive is live but arrives through Rust
     *  `SlotBorrowing for ZenohSubscriber`, not through here. Recorded so
     *  "the slot exists" is not read as "the capability works". */
    rmw_ret_t (*take_loaned_message)(const rmw_subscription_t *subscription,
                           rmw_byte_span_t       *out_view,
                           rmw_loan_token_t     **out_token,
                           bool                  *taken);

    /** Release a previously borrowed view.
     *
     *  `token` MUST be a value returned from a prior `sub_borrow`
     *  on the same subscription. Lets the next message advance into
     *  the buffer.
     *
     *  NULL = paired NULL with `sub_borrow`. */
    rmw_ret_t (*return_loaned_message_from_subscription)(const rmw_subscription_t *subscription, rmw_loan_token_t *token);

    /* ---- Service-server availability (optional) ---- */
    /** Service-server availability probe.
     *
     *  `*out_available` says whether ≥ 1 matching server has been
     *  discovered on the RMW graph; the return is a plain status.
     *  (This opened by describing the answer as the RETURN — `1`,
     *  `0`, or a negative code — the pre-W3.d shape that the rest of
     *  this same block goes on to explain was retired. Corrected
     *  2026-09-11.) The runtime exposes this to user
     *  code as `rclc_client_server_available()` /
     *  `Client<S>::server_available()` — clients use it to gate the
     *  first request so a startup-ordering race doesn't surface as
     *  a request-side timeout.
     *
     *  Implementation notes per backend:
     *  - **Zenoh**: `z_session` tracks matched queryables via
     *    interest declarations.
     *  - **Cyclone DDS / dust-DDS**: built-in topic readers expose
     *    matched-pub counts.
     *  - **XRCE**: agent has no participant enumeration; return
     *    `NROS_RMW_RET_UNSUPPORTED`.
     *
     *  NULL function pointer = backend cannot answer; the runtime
     *  surfaces `NROS_RMW_RET_UNSUPPORTED` to the caller.
     *
     *  Upstream's shape: the STATUS is the
     *  return value and the answer is an out-parameter. Previously
     *  this slot multiplexed both through one `int32_t` (1 = yes,
     *  0 = no, negative = error), which is what makes upstream's
     *  positive `RMW_RET_ERROR = 1` unadoptable — `1` would mean
     *  both "available" and "failed". Splitting them is what lets
     *  step B renumber at all.
     *
     *  A backend writes `*out_available` only on
     *  `NROS_RMW_RET_OK`; on any error the caller's value is
     *  untouched. The old contract's tolerance for "any positive
     *  value other than 1 means available" is gone with the int:
     *  a `bool` has no non-spec value to be lenient about.
     *
     *  Deviation from upstream, declared: no `node` parameter.
     *  `rmw_service_server_is_available` takes both a node and a
     *  client; an image has no node object to pass — the client
     *  reaches its session directly. */
    rmw_ret_t (*service_server_is_available)(
        const rmw_client_t *client,
        bool *out_available);

    /* ---- Batched take + streamed publish (optional) ---- */
    /** Upstream `rmw_take_sequence`.
     *  The COUNT moves to `*taken`, matching upstream's
     *  `size_t *taken`, and the return carries only a status.
     *  `*taken` is written only on `NROS_RMW_RET_OK`; a partial
     *  drain reports what it got rather than erroring.
     *
     *  Drains up to `max_msgs` queued messages into a contiguous
     *  caller buffer in a single backend call, avoiding N × vtable
     *  dispatch when a burst-sensor subscription catches up on a
     *  backlog (e.g. a 100 Hz IMU feed polled at 10 Hz).
     *
     *  Storage contract:
     *    * `buf` is a contiguous `max_msgs * per_msg_cap` block.
     *    * The i-th delivered message lives at `buf + i * per_msg_cap`
     *      and has byte length `out_lens[i]`.
     *    * `out_lens` is at least `max_msgs` entries long.
     *
     *  NULL slot = the backend does not natively batch; the runtime
     *  loops the single `take` instead, which gives identical
     *  observable behaviour (each message still costs one vtable hop)
     *  while letting user code commit to the batched API.
     *
     *  Which leaves a question the count alone cannot
     *  answer: WHY the drain stopped. A batch that ends because a
     *  message did not fit `per_msg_cap` returns the same shape as
     *  one that drained the reader, and the message that stopped it
     *  is consumed — deliberately, for the reason the single take
     *  consumes it too: a sample left behind that no caller can
     *  ever take is a stuck subscription
     *  (`nros-verification`'s `take_post_fix` /
     *  `no_silent_truncation`).
     *
     *  So a backend that stops a drain for a reason the caller must
     *  hear PARKS that status on the subscription and returns it
     *  from the NEXT `take` or `take_sequence`, which takes nothing
     *  else that call. That rule is what makes the fallback note
     *  above true rather than aspirational: without it the runtime's
     *  `take` loop and a native batch answer the same
     *  condition differently — the loop erroring out and discarding
     *  the count it had already earned, the native path reporting a
     *  count and no reason. */
    rmw_ret_t (*take_sequence)(const rmw_subscription_t *subscription,
                                  uint8_t              *buf,
                                  size_t                per_msg_cap,
                                  size_t                max_msgs,
                                  size_t               *out_lens,
                                  size_t               *taken);

    /** Streamed publish.
     *
     *  Caller hands the backend two callbacks. The backend invokes
     *  `size_cb` once to learn the total payload length, allocates
     *  a single slot of that size in its outbound buffer, then
     *  invokes `chunk_cb` repeatedly to fill the slot in chunks
     *  until the buffer is full. What it saves is the CALLER-side
     *  buffer holding a whole serialised message.
     *
     *  That justification used to read "saves the per-publisher
     *  staging buffer … where the staging buffer dominates `.bss`",
     *  which described a design this tree does not have.
     *  There is no per-publisher buffer and none of it is in `.bss`:
     *  `EmbeddedPublisher::publish` serialises into a per-CALL STACK
     *  array of `DEFAULT_TX_BUF` (= `NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES`,
     *  1024 by default), and the runtime's own NULL-slot fallback
     *  stages into a frame of the image's publish stage
     *  (`executor.publish_stage_bytes`) and refuses anything larger.
     *  The saving is real and it is STACK — which on an MCU with
     *  small per-task stacks is the tighter budget of the two — but a
     *  reason has to name the thing it is about.
     *
     *  Callback contract:
     *    * `size_cb(*out_total_len, user_ctx)` — write the exact
     *      total payload length, in bytes, to `*out_total_len`.
     *      Called exactly once per `publish_streamed` invocation.
     *    * `chunk_cb(out_buf, cap, *out_written, user_ctx)` —
     *      write up to `cap` bytes starting at `out_buf`, then
     *      report the count written via `*out_written`. The backend
     *      may call `chunk_cb` repeatedly until the total promised
     *      by `size_cb` has been delivered. `*out_written == 0`
     *      means EOF; the backend tears down the slot.
     *
     *  Lesson from micro-ROS's
     *  `rmw_uros_set_continous_serialization_callbacks`: pass the
     *  callbacks per-call rather than binding them to publisher
     *  state, so different messages on the same publisher can use
     *  different serialisation strategies.
     *
     *  NULL function pointer = backend doesn't stream; the runtime
     *  stages the message on the CALLER's stack, in a frame of the
     *  image's publish stage (`executor.publish_stage_bytes`, by default
     *  the largest type the image publishes), and then `publish`es it,
     *  refusing a total larger than that before any chunk is asked for. A slot that returns
     *  `NROS_RMW_RET_UNSUPPORTED` must not have invoked either callback,
     *  so the runtime can stage instead. This used to be a fixed 4 KiB
     *  buffer the runtime held on its own stack, past the embedded frame
     *  cap and at a size no image chose. */
    rmw_ret_t (*publish_streamed)(
        rmw_publisher_t *publisher,
        void (*size_cb)(size_t *out_total_len, void *user_ctx),
        void (*chunk_cb)(uint8_t *out_buf, size_t cap,
                         size_t *out_written, void *user_ctx),
        void *user_ctx);

    /* ---- Session liveness probe (optional) ---- */
    /** Session-level connectivity probe.
     *
     *  Sends a wire-level round-trip probe ("is the peer / agent /
     *  router still reachable?") and waits up to `timeout_ms` for
     *  a reply. No discovery state required — cheaper than the
     *  service-availability probe (which needs matched-publication
     *  bookkeeping). Lesson from micro-ROS's
     *  `rmw_uros_ping_agent`.
     *
     *  Returns:
     *    * `NROS_RMW_RET_OK` — peer responded within budget.
     *    * `NROS_RMW_RET_TIMEOUT` — no reply before `timeout_ms`.
     *    * `NROS_RMW_RET_SESSION_LOST` — the peer replied and holds no such
     *      session (an XRCE Agent that restarted). Latched: the
     *      session stays lost, and the caller destroys it and creates a new
     *      one.
     *    * `NROS_RMW_RET_UNSUPPORTED` — backend can't probe (DDS
     *      with no participant introspection).
     *    * any other named constant — backend error. (This read
     *      "other negative" until 2026-09-11; W3.d step B made every
     *      error positive.)
     *
     *  Implementation notes per backend:
     *  - **Zenoh**: one keep-alive frame (`zpico_send_keep_alive`);
     *    zenoh-pico has no round-trip ping, so OK means only that the
     *    local link accepted the frame.
     *  - **XRCE**: `uxr_ping_agent_session`. Its "no session" answer is
     *    SESSION_LOST, which `drive_io` also returns once a probe of a quiet
     *    link (every `XRCE_SESSION_PROBE_MS`) has heard it.
     *  - **DDS**: built-in participant ping if available, else
     *    `NROS_RMW_RET_UNSUPPORTED`.
     *
     *  NULL function pointer = runtime surfaces
     *  `NROS_RMW_RET_UNSUPPORTED` to the caller. */
    rmw_ret_t (*ping_session)(
        rmw_session_t *session,
        int32_t             timeout_ms);

    /* ---- Zero-copy in-place subscription take ---- */

    /** Capability query: does this subscription support process_raw_in_place()?
     *  The runtime consults it once at subscription registration to choose
     *  in-place dispatch over the buffered (copying) path.
     *
     *  `*out_supports` is written only on `NROS_RMW_RET_OK` (capability
     *  out, status returned).
     *
     *  **The capability is the CONJUNCTION** of this probe answering true and
     *  `process_raw_in_place` being non-NULL. Either alone is unsupported.
     *
     *  Why the probe is not redundant with that nullity (deleting it was
     *  deleting it, and this is the counterexample that stopped it):
     *  `RustBackendAdapter::<R>::VTABLE` is a `const`, so it installs
     *  `process_raw_in_place` for EVERY `R: RustBackend` — the slot is non-NULL
     *  whatever the backend can do. The Rust-side answer is a runtime `&self`
     *  method (`Subscription::supports_process_in_place`) because
     *  `CffiSubscription` multiplexes over whichever backend registered, so it
     *  cannot become an associated const the vtable initializer could branch
     *  on. Today `nros-rmw-zenoh` says true and `nros-rmw-metadata` takes the
     *  `false` default behind an identically-shaped vtable: two backends, same
     *  nullity, different capability. Deriving from nullity would route
     *  metadata's subscriptions into in-place dispatch and every take would
     *  return `MessageTooLarge` from the trait default.
     *
     *  A C backend that knows its answer at compile time (XRCE says true,
     *  Cyclone leaves both NULL) may express it with nullity alone; the
     *  conjunction makes that spelling correct without making it the only one.
     *
     *  NULL function pointer = treated as unsupported (buffered path). */
    rmw_ret_t (*subscription_supports_in_place)(
        rmw_subscription_t *subscription,
        bool *out_supports);

    /** Borrow one ready message in place: hand its raw CDR bytes to `cb` (with
     *  the opaque `ctx`) for the duration of the call, then release the slot.
     *  `cb` MUST NOT re-enter this subscription's receive.
     *
     *  Deviation from upstream, declared. Avoiding the copy is NOT the reason —
     *  upstream already has a name for that, `rmw_take_loaned_message`, and we
     *  carry it (`take_loaned_message`). What this shape buys is that the
     *  borrow is SCOPED: it ends when `cb` returns, so there is no release
     *  token to hold and nothing a caller can forget. Upstream's loan is
     *  unscoped — a caller who misses
     *  `rmw_return_loaned_message_from_subscription` retires one entry of a
     *  fixed-depth receive ring for good, and a target with no reclaim and no
     *  swap does not get that entry back. That is the RTOS constraint; "no
     *  copy" is a property both shapes share.
     *
     *  Both are carried because they answer different callers: this one serves
     *  dispatch from inside the executor, where the callback frame is the
     *  natural scope, and the loan pair serves `nros-c` / `nros-cpp`, whose
     *  `try_borrow` hands a view back to a caller that outlives the call.
     *
     *  NULL function pointer = unsupported (the runtime uses the buffered
     *  path); see `subscription_supports_in_place` for the conjunction. */
    /** "Did it process one" moves to an
     *  out-parameter and the return is a plain status.
     *
     *  This retires `NROS_RMW_RET_NO_DATA` from this slot: an empty
     *  subscription is `*out_processed = false` with
     *  `NROS_RMW_RET_OK`, which is upstream's `taken = false`
     *  semantics. A sentinel that means "fine, but nothing" is
     *  exactly the shape that makes a status enum ambiguous.
     *
     *  `*out_processed` is written only on OK. */
    rmw_ret_t (*process_raw_in_place)(
        rmw_subscription_t *subscription,
        void                  *ctx,
        void                 (*cb)(void *ctx, rmw_byte_span_t message),
        bool                  *out_processed);
    /* ---- Identity + matched counts (all optional) ---- */

    /** Upstream `rmw_get_implementation_identifier`.
     *
     *  The backend's name, static for the life of the image. A gid is only
     *  comparable with another carrying the same identifier, which matters here
     *  because `nros_rmw_cffi_register_named` admits several backends at once.
     *
     *  RETURN THE STRING THE BACKEND STAMPS INTO `rmw_gid_t`. That is the
     *  identity that is load-bearing: `rmw_compare_gids_equal` compares it
     *  before the bytes, so a backend has ONE spelling of its name and this
     *  slot hands it out. Cyclone's `kImplementationIdentifier` is that shape.
     *
     *  THE NANO-ROS NAME, NOT A STOCK `rmw_*_cpp` NAME. In-tree answers are the
     *  registry names: `"zenoh"`, `"cyclonedds"`, `"xrce"`, `"uorb"`. Upstream's
     *  identifier is a process-local type tag — each rmw checks a handle's
     *  `implementation_identifier` against its own, and the string never
     *  crosses the wire — so answering `"rmw_zenoh_cpp"` would buy no interop
     *  (wire compatibility is the serialization format and the gid derivation,
     *  which are answered elsewhere) and would tell a tool or ported code that
     *  branches on the name that it runs on an implementation it does not.
     *
     *  READ by `CffiSession::implementation_identifier_cstr`, which the
     *  per-node accessors in every language reach
     *  (`Node::rmw_implementation_identifier`,
     *  `rclc_node_get_rmw_implementation_identifier`,
     *  `rclcpp::Node::rmw_implementation_identifier`) — per SESSION, because
     *  an image linking two backends has two answers.
     *
     *  NULL slot: FALLBACK class — the runtime answers with the name the vtable
     *  was registered under (`nros_rmw_cffi_register_named`; the first such
     *  name if one vtable is registered twice). That name is a real fact about
     *  the backend, not a guess; it is what a foreign vtable that predates the
     *  slot is known by. (Until 2026-10-27 this slot had no reader and this doc
     *  had once promised that fallback with no code behind it — corrected
     *  later, implemented with the reader.) */
    const char *(*get_implementation_identifier)(void);

    /** Upstream `rmw_get_serialization_format`.
     *
     *  The backend's wire encoding, as its cross-image identity STRING
     *  (the `u8` discriminant is assigned per image and means
     *  nothing outside it; the name is what two images can agree on). Static
     *  for the life of the image, like the identifier above.
     *
     *  PRODUCED by every backend now. It was reserved until
     *  then for a stated reason — "every backend here speaks CDR, nothing
     *  asks, so a body would be parity shape with no reader" — and both halves
     *  of that reason have since stopped being true. uORB's wire is the PX4
     *  struct verbatim, so it answers `"uorb"` where every other
     *  backend answers `"cdr"`; and `nros_rmw_cffi_register_named` admits
     *  several backends in one image, so a bridge has two sessions whose
     *  formats differ and one compile-time constant cannot describe both.
     *  `CffiSession::serialization_format` is the reader.
     *
     *  This is the ONLY per-session answer. `nros_node::IMAGE_SERIALIZATION_
     *  FORMAT` and the generated `NROS_SERIALIZATION_FORMAT` macro are
     *  compile-time constants and are meaningful only in a single-backend
     *  image; ask the slot whenever the image links more than one.
     *
     *  NULL slot: the runtime answers NULL — it does NOT guess `"cdr"`. A
     *  backend that does not declare its format has not told anyone what it
     *  speaks, and inventing an answer is how the identifier slot's doc came
     *  to promise a fallback nobody had written (since corrected). */
    const char *(*get_serialization_format)(void);

    /** Upstream `rmw_feature_supported`.
     *
     *  Whether the backend populates an optional piece of CONTENT — upstream's
     *  two values both concern message-info sequence numbers. Deliberately not
     *  expressed as slot nullity: a NULL pointer says the backend cannot
     *  perform an OPERATION, which is a different question from whether the
     *  data an implemented operation returns is populated.
     *
     *  NULL slot: there is NOTHING TO ANSWER — no code in this tree
     *  reads this slot, so a NULL one is not "answered elsewhere as
     *  false", it is unreachable. This doc promised the `false`
     *  fallback until 2026-09-11 and no such code was ever written:
     *  the same fiction corrected 60 lines above on
     *  `get_implementation_identifier`, and left standing here.
     *  It earns a dispatch site when a caller
     *  exists. */
    bool (*feature_supported)(rmw_feature_t feature);

    /** Upstream `rmw_get_gid_for_publisher`. Exact parity.
     *
     *  The backend zero-pads to the full width; see `rmw_gid_t`. */
    rmw_ret_t (*get_gid_for_publisher)(const rmw_publisher_t *publisher,
        rmw_gid_t *gid);

    /** Upstream `rmw_publisher_count_matched_subscriptions`. Exact parity.
     *
     *  Every backend already tracks this to implement liveliness events — see
     *  `service_server_is_available`, which is the same question one entity
     *  over. NULL where a backend has no discovery at all (XRCE). */
    rmw_ret_t (*publisher_count_matched_subscriptions)(
        const rmw_publisher_t *publisher, size_t *subscription_count);

    /** Upstream `rmw_subscription_count_matched_publishers`. Exact parity. */
    rmw_ret_t (*subscription_count_matched_publishers)(
        const rmw_subscription_t *subscription, size_t *publisher_count);

    /* ---- QoS read-back + clean shutdown (all optional) ---- */

    /** Upstream `rmw_publisher_get_actual_qos`. Exact parity.
     *
     *  We bake the REQUESTED profile and, until now, never read back the
     *  GRANTED one. On DDS the two differ whenever a writer and reader
     *  negotiate, and the difference is exactly what answers "why is nothing
     *  arriving" — so a consumer that cannot ask has to guess.
     *
     *  PARTIAL ANSWERS ARE ALLOWED (W5/B2). A backend that can determine four
     *  policies and not the fifth writes the four it knows and
     *  `*_UNKNOWN` for the fifth, then returns `NROS_RMW_RET_OK`. Until the
     *  policy values took upstream's numbering there was no `UNKNOWN` to write,
     *  so the contract had to be all-or-nothing — a partial answer would have
     *  been indistinguishable from a confident one, and W4 chose
     *  `NROS_RMW_RET_UNSUPPORTED` over lying.
     *
     *  `NROS_RMW_RET_UNSUPPORTED` now means what it says: this backend has no
     *  read-back at all. It is NOT the answer for "I know some of it".
     *
     *  A caller that treats `UNKNOWN` as a value rather than as an absence gets
     *  a wrong comparison, so `rmw_qos_profile_check_compatible` reports it as
     *  a WARNING rather than an incompatibility — upstream's
     *  `RMW_QOS_COMPATIBILITY_WARNING`, which was unreachable here until there
     *  was a sentinel to trigger it.
     *
     *  Six upstream entry points, six slots, deliberately: the name rule is
     *  mechanical so that no alias table has to be authored and kept true.
     *  Backends share ONE helper and write six one-line thunks — sharing an
     *  implementation is free, sharing an ABI slot is not. */
    rmw_ret_t (*publisher_get_actual_qos)(const rmw_publisher_t *publisher,
        rmw_qos_profile_t *qos);

    /** Upstream `rmw_subscription_get_actual_qos`. Exact parity. */
    rmw_ret_t (*subscription_get_actual_qos)(const rmw_subscription_t *subscription,
        rmw_qos_profile_t *qos);

    /** Upstream `rmw_client_request_publisher_get_actual_qos`. Exact parity.
     *
     *  The four service/client read-backs carry information available NOWHERE
     *  else: `rmw_client_t` and `rmw_service_t` have no `qos` field, and
     *  `create_client` / `create_service` take ONE profile for both
     *  directions, so the granted per-direction profile is otherwise
     *  unobservable. */
    rmw_ret_t (*client_request_publisher_get_actual_qos)(const rmw_client_t *client,
        rmw_qos_profile_t *qos);

    /** Upstream `rmw_client_response_subscription_get_actual_qos`. */
    rmw_ret_t (*client_response_subscription_get_actual_qos)(const rmw_client_t *client,
        rmw_qos_profile_t *qos);

    /** Upstream `rmw_service_request_subscription_get_actual_qos`. */
    rmw_ret_t (*service_request_subscription_get_actual_qos)(const rmw_service_t *service,
        rmw_qos_profile_t *qos);

    /** Upstream `rmw_service_response_publisher_get_actual_qos`. */
    rmw_ret_t (*service_response_publisher_get_actual_qos)(const rmw_service_t *service,
        rmw_qos_profile_t *qos);

    /** Upstream `rmw_publisher_wait_for_all_acked`.
     *
     *  Blocks until every sample this publisher sent has been acknowledged, or
     *  the timeout elapses. Without it an image that publishes and then halts
     *  cannot know whether anything left the box.
     *
     *  Deviation from upstream, declared: `uint32_t timeout_ms` for upstream's
     *  by-value `rmw_time_t`. Every duration in this ABI is u32 milliseconds
     *  — one width, one unit, no per-call struct.
     *
     *  Best-effort backends (zenoh best-effort, XRCE) leave this NULL. */
    rmw_ret_t (*publisher_wait_for_all_acked)(const rmw_publisher_t *publisher,
        uint32_t timeout_ms);

    /* ---- With-info takes + entity callbacks (optional) ---- */

    /** Upstream `rmw_take_with_info`.
     *
     *  `take` plus the sample's metadata, written to caller-owned storage. See
     *  `rmw_message_info_t` for why this is a pointer parameter rather than the
     *  side table the runtime uses today.
     *
     *  Deviations from upstream, declared: the same two `take` declares —
     *  bytes (`buf`/`buf_len`/`*out_len`) instead of a typed `void *`, because
     *  there is no typesupport on target; and no allocation argument, because
     *  nothing in this ABI can produce upstream's opaque
     *  `rmw_subscription_allocation_t` — see `take`, which carries the full
     *  reason and the two wrong ones that preceded it.
     *
     *  DISPATCHED now: a with-info take on the runtime
     *  calls this slot when it is non-NULL and converts the struct to
     *  `MessageInfo`. A NULL slot falls back to `take` plus the Rust
     *  adapter's side table, which is metadata for a Rust backend and
     *  none for a C/C++ one. (Before that, nothing called this slot at
     *  all, so filling it changed no behaviour — and the
     *  the fallback prose describing a mechanism that did not exist.) */
    rmw_ret_t (*take_with_info)(const rmw_subscription_t *subscription,
        rmw_mut_byte_span_t *message, bool *taken, rmw_message_info_t *message_info);

    /** Upstream `rmw_take_loaned_message_with_info`.
     *
     *  `take_loaned_message` plus metadata; same deviations as that slot (a
     *  byte view and an opaque release token rather than a typed loan). */
    rmw_ret_t (*take_loaned_message_with_info)(const rmw_subscription_t *subscription,
        rmw_byte_span_t *out_view, rmw_loan_token_t **out_token,
        bool *taken, rmw_message_info_t *message_info);

    /* ---- Graph introspection (all optional) ----
     *
     * NONE of these may block on the wire, and none takes a timeout: this
     * vtable's premise is that no background transport thread is assumed, so a
     * query-based backend keeps a `drive_io`-fed cache or leaves the slot NULL
     * rather than stalling the executor's only thread inside an introspection
     * call.
     *
     * A 128 KiB target cannot hold a graph cache, and NULL is the expected
     * answer there — the runtime surfaces UNSUPPORTED. XRCE cannot enumerate
     * participants at all; it answers `get_node_names` alone, from the
     * `ros_discovery_info` samples it reads through the Agent.
     */

    /** Upstream `rmw_get_node_names` AND `rmw_get_node_names_with_enclaves`.
     *
     *  One slot, two upstream names: upstream split them only because appending
     *  to a fixed out-parameter list would have broken its ABI. A visitor has
     *  no such list, so the enclave is simply a fourth argument, NULL where
     *  untracked. Recorded in the checker's grouping table. */
    rmw_ret_t (*get_node_names)(const rmw_session_t *session,
        rmw_node_visitor_t visitor);

    /** Upstream `rmw_get_topic_names_and_types`. */
    rmw_ret_t (*get_topic_names_and_types)(const rmw_session_t *session,
        bool no_demangle, rmw_names_and_types_visitor_t visitor);

    /** Upstream `rmw_get_service_names_and_types`. */
    rmw_ret_t (*get_service_names_and_types)(const rmw_session_t *session,
        rmw_names_and_types_visitor_t visitor);

    /** Upstream `rmw_get_publisher_names_and_types_by_node`. */
    rmw_ret_t (*get_publisher_names_and_types_by_node)(const rmw_session_t *session,
        const char *node_name, const char *node_namespace, bool no_demangle,
        rmw_names_and_types_visitor_t visitor);

    /** Upstream `rmw_get_subscriber_names_and_types_by_node`. */
    rmw_ret_t (*get_subscriber_names_and_types_by_node)(const rmw_session_t *session,
        const char *node_name, const char *node_namespace, bool no_demangle,
        rmw_names_and_types_visitor_t visitor);

    /** Upstream `rmw_get_service_names_and_types_by_node`. */
    rmw_ret_t (*get_service_names_and_types_by_node)(const rmw_session_t *session,
        const char *node_name, const char *node_namespace,
        rmw_names_and_types_visitor_t visitor);

    /** Upstream `rmw_get_client_names_and_types_by_node`. */
    rmw_ret_t (*get_client_names_and_types_by_node)(const rmw_session_t *session,
        const char *node_name, const char *node_namespace,
        rmw_names_and_types_visitor_t visitor);

    /** Upstream `rmw_get_publishers_info_by_topic`. */
    rmw_ret_t (*get_publishers_info_by_topic)(const rmw_session_t *session,
        const char *topic_name, bool no_mangle,
        rmw_topic_endpoint_info_visitor_t visitor);

    /** Upstream `rmw_get_subscriptions_info_by_topic`. */
    rmw_ret_t (*get_subscriptions_info_by_topic)(const rmw_session_t *session,
        const char *topic_name, bool no_mangle,
        rmw_topic_endpoint_info_visitor_t visitor);

    /** Upstream `rmw_count_publishers`. */
    rmw_ret_t (*count_publishers)(const rmw_session_t *session,
        const char *topic_name, size_t *count);

    /** Upstream `rmw_count_subscribers`. */
    rmw_ret_t (*count_subscribers)(const rmw_session_t *session,
        const char *topic_name, size_t *count);

    /** Upstream `rmw_node_get_graph_guard_condition`.
     *
     *  Registers a callback fired when the graph CHANGES. Upstream returns a
     *  guard condition the caller adds to a wait set; we have no wait set to
     *  add it to, and guard conditions are an executor concept here, so this is
     *  the `set_wake_callback` shape instead — the one guard condition whose
     *  trigger is genuinely backend knowledge.
     *
     *  The callback is an EDGE, carrying no payload: delivering WHAT changed
     *  would mean buffering it, which is the graph cache a small target cannot
     *  afford.
     *
     *  Named after upstream mechanically, per the campaign's rule, but the
     *  honest name for this shape would be set-on-graph-change-callback —
     *  flagged for W5 rather than decided quietly here. (Unticked: no such
     *  slot exists, and a backtick in this header means it does.)
     *
     *  `callback == NULL` clears any previously installed edge; the backend
     *  must drop the stored (callback, user_data) and never invoke it again
     *  after this returns. A clear is also the runtime's CAPABILITY PROBE, so
     *  it must be cheap and must answer the way a real install would:
     *  `NROS_RMW_RET_OK` from a backend that has a graph,
     *  `NROS_RMW_RET_UNSUPPORTED` from one that does not. Nullity of this
     *  slot cannot serve as that probe on the Rust road, where the adapter
     *  fills every slot for every backend.
     *
     *  NULL slot = backend has no graph-change edge (uORB, and any
     *  backend that discovers nothing). The runtime surfaces that as
     *  UNSUPPORTED and declines to create the guard condition: handing back
     *  one nothing will ever trigger is the silent difference the ROS 2 adoption rule
     *  refuses. This paragraph was written because the slot had
     *  carried no NULL sentence at all — unlike `set_wake_callback` two
     *  hundred lines above — and `check-rmw-slot-producers.py` reads a
     *  REACHABLE slot with neither a producer nor a documented NULL as
     *  `unimplemented`. */
    rmw_ret_t (*node_get_graph_guard_condition)(rmw_session_t *session,
        rmw_event_callback_t callback, const void *user_data);

    /* ---- Graph node lifecycle (optional) ----
     *
     * The rest of upstream's lifecycle group is deliberately absent, and the
     * absences are decisions rather than omissions:
     *
     *  - `rmw_init` / `rmw_shutdown` / `rmw_context_fini` are
     *    `create_session` / `destroy_session`. There is no second teardown
     *    phase: the session shell is caller-owned, so there is nothing left to
     *    free after the backend releases `backend_data`.
     *
     *  - `rmw_init_options_{init,copy,fini}` have nothing to do here. Upstream
     *    needs the trio because its options OWN heap and carry an
     *    `rcutils_allocator_t`, which cannot cross this seam; ours is a
     *    build-time POD, so "copy" is `=` and "fini" is nothing.
     *
     *    This does NOT decide what the options CARRY. Of Humble's eight
     *    fields, `create_session` takes `domain_id`; `implementation_identifier`
     *    and `impl` are answered elsewhere (the identity slot,
     *    `rmw_session_t::backend_data`); `allocator` is declined ABI-wide and
     *    `instance_id` is rcl-side process identity. `security_options` is
     *    declined on the target: it is a DDS-SROS2 keystore PATH plus an
     *    enforcement switch, and neither a filesystem nor a security plugin
     *    exists where this ABI runs. `localhost_only` and `enclave` are
     *    CARRIED, by `create_session`'s NULLable `rmw_session_options_t`
     *    (which closed the two gaps): Cyclone honours
     *    `localhost_only` by restricting discovery to loopback, and a backend
     *    with no discovery to restrict ignores both, as it does `mode`.
     *
     *    `discovery_options` is NOT in this list: it is an IRON field, and the
     *    recorded contract is Humble. It was named here once, the
     *    third unchecked sentence about an upstream struct in this campaign.
     *    Read the header, not the memory.
     *
     *  - `rmw_wait`, the wait set, and the guard conditions are declined
     *    together, because `has_data` / `has_request` + `drive_io` +
     *    `set_wake_callback` + `next_deadline_ms` ARE upstream's `rmw_wait`,
     *    decomposed. What a vtable `wait` would add is only the BLOCK, moved
     *    from the platform into the backend — and the block cannot live there:
     *    one executor drives sessions from several backends at once
     *    (`create_node_on(name, rmw)`), timers fire off the platform clock, and
     *    guard conditions fire from another thread or an ISR. A backend can
     *    only block on its own handles. `next_deadline_ms` is exactly the piece
     *    of `rmw_wait` that CANNOT be answered above the seam, and it is
     *    already a slot; that is the decomposition working, not a gap.
     */

    /** Upstream `rmw_create_node`.
     *
     *  Declares a node on the graph. NULL slot is the expected implementation
     *  in a static image: the runtime still tracks the node, the backend simply
     *  has nothing to declare.
     *
     *  Deviations from upstream, declared: no `rmw_context_t *` (an image has
     *  one session and reaches it directly), and the node is an OUT parameter
     *  rather than a returned pointer — no runtime allocation, the caller owns
     *  the storage, exactly as `create_publisher` does.
     *
     *  The runtime calls this once per distinct `(name, namespace_)`. */
    rmw_ret_t (*create_node)(rmw_session_t *session,
        const char *name, const char *namespace_,
        rmw_node_t *out);

    /** Upstream `rmw_destroy_node`.
     *
     *  Releases the backend's `backend_data`; the shell stays valid until its
     *  owner drops it. Called for every node the session created, from
     *  `close()`, BEFORE `destroy_session` — a backend's node state hangs off
     *  its session state, so the order is not free.
     *
     *  NULL slot: nothing is called and the runtime simply forgets the node.
     *  Correct only for a backend that allocates nothing in `create_node`;
     *  a backend that fills `backend_data` there must fill this too, or it
     *  leaks one node's state per session close (this slot had a
     *  producer in no backend and a consumer nowhere, so the leak was
     *  indistinguishable from an optional slot nobody needed). */
    rmw_ret_t (*destroy_node)(rmw_node_t *node);

    /** Upstream `rmw_set_log_severity`. Exact parity.
     *
     *  Sets the verbosity of the BACKEND's own logging — Cyclone's `dds_log`,
     *  zenoh-pico's log, the XRCE client's. Not `nros_log`: that is the
     *  runtime's logger, already runtime-settable through
     *  `nros_log::Logger::set_level`, and it needs no ABI to reach.
     *
     *  This IS a slot rather than a plain ABI function, and the distinction is
     *  the one the pure functions turn on: "what does this middleware print"
     *  genuinely varies by middleware, so a per-backend answer is correct here
     *  rather than a defect. All three reference implementations
     *  (`librmw_{cyclonedds,fastrtps,zenoh}_cpp.so`) implement it with real
     *  bodies, which is the opposite of what they do for
     *  `rmw_get_serialized_message_size`.
     *
     *  This was DECLINED, on the reasoning that "log level is a
     *  build-time constant (nros_log); a runtime setter implies a mutable
     *  global". Both clauses were false: `Logger::level` is an `AtomicU8` with a
     *  public `set_level` already used by tests, and the compile-time part is a
     *  CEILING that defaults open. The decline described a design we do not
     *  have.
     *
     *  NULL slot: the backend has no adjustable logging, and the runtime
     *  surfaces `UNSUPPORTED`. */
    rmw_ret_t (*set_log_severity)(rmw_log_severity_t severity);

    /* `required_rx_bytes` (slot "how many take-buffer bytes does
     * this type need") is DELETED, not reserved. Nothing ever dispatched it:
     * the work that owned the dispatch site closed by sizing every
     * receive buffer from the message type's own bound instead (via
     * `RosMessage`), so the runtime never needed to ask. Its one body —
     * zenoh-pico's — answered the hint itself for every bounded type, and
     * refused only a hint no size class could hold, which
     * `create_subscription` already refuses. A query whose answer equals its
     * own argument, with no caller, is not parity shape (upstream has no such
     * symbol); it is a body nobody can reach. `rx_buffer_hint` in
     * `rmw_subscription_options_t` remains the one carrier of the size. */

    /* ---- Which QoS policies THIS backend honours ---- */

    /** The `NROS_RMW_QOS_POLICY_*` bits this backend honours, for the session
     *  behind @p session. RTOS addition; upstream has no counterpart, because
     *  upstream links ONE rmw per process and its equivalent knowledge is
     *  compiled into `rmw_qos_profile_check_compatible`.
     *
     *  The runtime validates a requested profile against this mask at entity
     *  create and answers `NROS_RMW_RET_INCOMPATIBLE_QOS` for a policy the
     *  backend cannot enforce — the no-silent-downgrade contract, decided
     *  where it can still be reported.
     *
     *  WHY IT IS A SLOT AND NOT A CONSTANT. The cffi route multiplexes: which
     *  backend it is talking to is decided at run time by
     *  `nros_rmw_cffi_register_named`, and until this slot existed the route
     *  had no way to ask. It therefore answered the UNION of what any
     *  nano-ros-supported RMW honours — measured — so an
     *  application asking cyclonedds for `avoid_ros_namespace_conventions`, or
     *  XRCE for a deadline, was admitted and then ignored downstream. A union
     *  is an over-claim for every member of it.
     *
     *  A BIT IS EARNED, NOT DECLARED. Setting one asserts that the backend
     *  READS the mapped profile field and either applies the request or
     *  refuses a value it cannot serve. Forwarding the field to somebody else
     *  — a discovery keyexpr, an Agent that may ignore it — is not honouring
     *  it. `check-qos-mask-derivation` holds each backend's mask equal to the
     *  set of `nros-qos-honours:` claims sited in its own sources, in both
     *  directions, so this slot cannot drift away from the code under it.
     *
     *  NULL SLOT: the backend has NOT SAID, and the runtime assumes
     *  `NROS_RMW_QOS_POLICY_NONE`. The same is true of a non-OK return; @p
     *  out_mask is then not read.
     *
     *  That choice is the one thing here worth arguing, so: the two
     *  alternatives are both worse. "NULL means the union" reinstates issue
     *  1329 with the ABI as its author — a route that cannot ask answering as
     *  though every backend honoured everything. "NULL means do not validate"
     *  is worse still: it admits even the bits no backend implements, and it
     *  switches off the no-silent-downgrade contract at the one seam that
     *  enforces it, invisibly. NONE is the same answer
     *  `nros_rmw::Session::supported_qos_policies` gives an implementation
     *  that has written no code (that default moved from `CORE`
     *  to nothing for exactly this reason), so the ABI and the trait give one
     *  answer to one question.
     *
     *  NONE is loud rather than silent: the affected creates fail with
     *  `INCOMPATIBLE_QOS` at once, naming a policy, and the route logs the
     *  missing slot once per session. An application cannot mistake it for
     *  working, which is what the union allowed for as long as it stood.
     *
     *  So a backend that honours ANY policy must fill this slot — not as an
     *  ABI requirement (`first_missing_vtable_slot` does not demand it, and
     *  `check-rmw-required-slots` holds that set equal to what the runtime
     *  `.expect()`s), but because leaving it NULL is a declaration that it
     *  honours nothing. `check-qos-mask-derivation` refuses a backend that
     *  carries claims and no slot.
     *
     *  @p session is BORROWED for the call. A backend whose answer does not
     *  depend on the session ignores it; one that configures policies per
     *  session (a connection-parameter-driven Agent, say) reads its own state
     *  off `session->backend_data`. */
    rmw_ret_t (*supported_qos_policies)(const rmw_session_t *session,
        uint32_t *out_mask);

    /* ---- Per-entity new-data callbacks ---- */

    /** Upstream `rmw_subscription_set_on_new_message_callback`. Exact parity
     *  in name and signature.
     *
     *  `set_wake_callback` above wakes the session's executor on ANY arrival;
     *  this names the entity. The backend stores `(callback, user_data)`
     *  against @p subscription and calls `callback(user_data, n)` from its
     *  arrival path when samples become takeable on it, with `n >= 1`.
     *
     *  `n` is a LOWER BOUND, not upstream's exact count: a backend that
     *  cannot count calls once per arrival with 1, and none is required to
     *  track per-entity pending depth for it (the RAM argument, kept).
     *  Nor is a backend required to replay samples that arrived BEFORE the
     *  registration, as upstream's backends do; a caller registers first and
     *  then checks `has_data`, which closes the gap.
     *
     *  A second call REPLACES the stored registration; `callback == NULL`
     *  clears it. After either returns, the backend never calls the previous
     *  pair again. `destroy_subscription` clears it as well.
     *
     *  `callback` may run on a backend thread, concurrently with any other
     *  slot, so it must be short and non-blocking (set a flag, signal a
     *  condition variable).
     *
     *  @p subscription is BORROWED for the call; the backend keys the
     *  registration on its own `backend_data`, not on the struct's address.
     *
     *  NULL SLOT, or `NROS_RMW_RET_UNSUPPORTED`: the backend cannot name the
     *  entity whose data arrived (uORB, a poll-only bare-metal link).
     *  The runtime then reports the registration as unsupported rather than
     *  OK, and an executor falls back to the session wake. */
    rmw_ret_t (*subscription_set_on_new_message_callback)(
        rmw_subscription_t *subscription, rmw_event_callback_t callback,
        const void *user_data);

    /** Upstream `rmw_service_set_on_new_request_callback`: `callback` fires
     *  when a request becomes takeable. Same contract as the subscription
     *  slot above. */
    rmw_ret_t (*service_set_on_new_request_callback)(rmw_service_t *service,
        rmw_event_callback_t callback, const void *user_data);

    /** Upstream `rmw_client_set_on_new_response_callback`: `callback` fires
     *  when a response becomes takeable. Same contract as the subscription
     *  slot above. */
    rmw_ret_t (*client_set_on_new_response_callback)(rmw_client_t *client,
        rmw_event_callback_t callback, const void *user_data);

    /* ---- The Jazzy contract's four ADOPT additions ----
     *
     * Jazzy's `rmw_implementation` dispatch table carries seven symbols
     * Humble's does not; three are dynamic typesupport (declined, see
     * `docs/reference/rmw-api-map.toml`) and these four were adopted. All
     * optional, appended, NULL = UNSUPPORTED like their siblings. */

    /** Upstream `rmw_count_clients` (Jazzy). The service twin of
     *  `count_publishers`: how many service CLIENTS this session can see on
     *  @p service_name, a ROS name (`/add_two_ints`) the backend mangles as it
     *  does for its own clients. Same warm-up caveat as every graph slot: a
     *  count reflects what has already been discovered.
     *
     *  NULL slot, or `NROS_RMW_RET_UNSUPPORTED`: the backend has no graph
     *  (XRCE, uORB) or it is not running — never a fabricated 0, which would
     *  claim there are none. */
    rmw_ret_t (*count_clients)(const rmw_session_t *session,
        const char *service_name, size_t *count);

    /** Upstream `rmw_count_services` (Jazzy). As `count_clients`, counting
     *  service SERVERS. */
    rmw_ret_t (*count_services)(const rmw_session_t *session,
        const char *service_name, size_t *count);

    /** Upstream `rmw_get_gid_for_client` (Jazzy). Exact parity. The client
     *  twin of `get_gid_for_publisher`: this client's own identity, the value
     *  a server keys the request id on (zenoh: the gid stamped into the request
     *  attachment; Cyclone: the request writer's GUID). The backend zero-pads to
     *  the full width; see `rmw_gid_t`. */
    rmw_ret_t (*get_gid_for_client)(const rmw_client_t *client, rmw_gid_t *gid);

    /** Upstream `rmw_event_type_is_supported` (Jazzy). Exact parity.
     *
     *  A STATIC per-backend answer: whether ANY entity of this backend can
     *  carry status event @p event_type, through either event shape
     *  (`*_event_init` callback or `*_take_event` poll). It is the question a
     *  port asks at configuration so it fails there rather than at entity
     *  creation; registration stays the per-entity authority (a kind the
     *  backend supports can still be refused for one entity).
     *
     *  A `true` is only meaningful where the backend also fills an event path
     *  for that kind's side; the runtime requires both.
     *
     *  NULL slot: the backend states nothing per kind, and the runtime falls
     *  back to slot granularity — a kind is supported iff its side has an
     *  event path. A backend with neither (uORB) therefore answers
     *  `false` for every kind. The runtime reads this slot through ONE helper
     *  (cffi's `backend_event_type_is_supported`), never a per-layer guess. */
    bool (*event_type_is_supported)(rmw_event_type_t event_type);

    /** Upstream `rmw_take_request`, with its `rmw_service_info_t`.
     *
     *  Optional, appended. `take_request` plus the request's metadata — who sent it
     *  (`request_id`: the client's writer GUID and its sequence number) and the
     *  timestamps the backend has — written to caller-owned storage. The
     *  service twin of `take_with_info`.
     *
     *  Deviations from upstream, declared: the payload is bytes, as for
     *  `take_request`; and `*seq_out`, the backend's reply-correlation token
     *  that `send_response` takes back, is reported BESIDE the struct rather
     *  than as its `request_id.sequence_number`, because a backend's token
     *  (a reply-slot index on Cyclone, XRCE and zenoh) is not the client's
     *  sequence number, and both are needed.
     *
     *  Every other rule is `take_request`'s: `*taken`, `request->len`,
     *  `*seq_out` and `*service_info` are written only on `NROS_RMW_RET_OK`
     *  with `*taken = true`; a field the backend cannot report is zero (see
     *  `rmw_service_info_t`).
     *
     *  DISPATCHED when non-NULL: the runtime takes every request through this
     *  slot and converts the struct to its `ServiceInfo`. A NULL slot falls
     *  back to `take_request` plus the Rust adapter's side table, which is
     *  metadata for a Rust backend and none for a C/C++ one. */
    rmw_ret_t (*take_request_with_info)(const rmw_service_t *server,
        rmw_mut_byte_span_t *request, int64_t *seq_out, bool *taken,
        rmw_service_info_t *service_info);

    /** Upstream `rmw_take_response`, with its `rmw_service_info_t`.
     *
     *  Optional, appended. The client twin of
     *  `take_request_with_info`: `take_response` plus the reply's metadata,
     *  written to caller-owned storage —
     *
     *  - `request_id`: the request this reply answers, as upstream's client
     *    sees it — the CLIENT's own request-writer GUID and the sequence
     *    number of its request;
     *  - `source_timestamp`: the SERVER's clock when it sent the reply;
     *  - `received_timestamp`: this client's clock when the reply arrived.
     *
     *  Deviations from upstream, declared: the payload is bytes, as for
     *  `take_response`; and `*seq_out` stays beside the struct, because it is
     *  what the runtime matches a reply against whether or not
     *  the backend can report the rest.
     *
     *  Every other rule is `take_response`'s: `*taken`, `reply->len`,
     *  `*seq_out` and `*service_info` are written only on `NROS_RMW_RET_OK`
     *  with `*taken = true`; a field the backend cannot report is zero (see
     *  `rmw_service_info_t`), and a request id whose writer GUID is all zero
     *  is "not reported" however its sequence number reads.
     *
     *  DISPATCHED when non-NULL: the runtime takes every reply through this
     *  slot and keeps the struct as the client's response info. A NULL slot
     *  falls back to `take_response`, and the reply reports nothing. */
    rmw_ret_t (*take_response_with_info)(const rmw_client_t *client,
        rmw_mut_byte_span_t *reply, int64_t *seq_out, bool *taken,
        rmw_service_info_t *service_info);

    /** How this session reports an arrival.
     *
     *  Optional, appended. The executor's park ends on exactly two things:
     *  the sched task's deadline, or readiness. This slot says which form of
     *  readiness the session has, so the park can be ended by data rather
     *  than the executor blocking inside the transport's own receive:
     *
     *  - `NROS_RMW_READINESS_NOTIFY`: the backend calls the callback
     *    `set_wake_callback` installed when data arrives. `*out_handle` is
     *    not written.
     *  - `NROS_RMW_READINESS_WAITABLE`: the backend has an OS handle that
     *    becomes readable when data arrives — a file descriptor on POSIX and
     *    NuttX — written to `*out_handle`. The executor multiplexes it with
     *    its own wake object (`nros_platform_wake_park_handles_us`) and
     *    drives the session non-blockingly after the park. The handle stays
     *    valid until the session closes.
     *  - `NROS_RMW_READINESS_NONE`: neither. The runtime
     *    refuses such a session at open; the executor never
     *    blocks inside `drive_io`.
     *
     *  `*out_kind` and `*out_handle` are written only on `NROS_RMW_RET_OK`.
     *
     *  NULL slot: the session is `NROS_RMW_READINESS_NOTIFY` when
     *  `set_wake_callback` is non-NULL and `NROS_RMW_READINESS_NONE`
     *  otherwise — what the runtime inferred before this slot existed, so
     *  a backend that delivers a wake callback needs no change. */
    rmw_ret_t (*readiness_source)(const rmw_session_t *session,
        uint8_t *out_kind, int32_t *out_handle);

    /** Publish one sample on a publisher created with
     *  `rmw_publisher_options_t::on_demand`.
     *
     *  Optional, appended. No upstream counterpart: upstream's publisher is
     *  always a held writer. The runtime hands the topic back on every call
     *  (@p type_support, @p topic_name and @p domain_id are what it passed to
     *  `create_publisher`), so a backend that holds no writer for the
     *  publisher can build the topic's transport key for this call and put on
     *  it. Every string is borrowed for the call only.
     *
     *  A backend that holds a writer for @p publisher (it ignored
     *  `on_demand`, or the profile needs one, such as TRANSIENT_LOCAL)
     *  publishes through it, as `publish` does.
     *
     *  NULL slot: the runtime never sets `on_demand` and publishes through
     *  `publish`. */
    rmw_ret_t (*publish_on_demand)(const rmw_session_t *session,
        const rmw_publisher_t *publisher,
        const rmw_message_type_support_t *type_support,
        const char *topic_name, uint32_t domain_id,
        rmw_byte_span_t payload);

    /** Mark an entity just created as one the RUNTIME created for its own
     *  use, rather than the application.
     *
     *  Optional, appended; one slot per entity kind, like the
     *  `*_get_actual_qos` family. No upstream counterpart: rcl creates its
     *  parameter services, `/rosout` writer and action endpoints through the
     *  same `rmw_create_*` calls as an application's, and nothing below rcl
     *  can tell them apart. Here the runtime's own endpoints (parameter
     *  services, `/parameter_events`, `/rosout`, lifecycle services and
     *  `~/transition_event`, the services and topics an action is built from)
     *  are named, so a build-time recorder can exempt them from a check of the
     *  application's code against its contract.
     *
     *  The runtime calls it at most once per entity, right after the
     *  `create_*` call that produced @p publisher (resp. @p subscription,
     *  @p service, @p client) returned `NROS_RMW_RET_OK`, on the same thread,
     *  and only for an entity the runtime created. The entity is identified
     *  by its handle, so the fact attaches to exactly the entity it names.
     *  A transport has no use for it and leaves every slot NULL.
     *
     *  A non-OK return is reported and otherwise ignored: the entity exists,
     *  and reads as the application's.
     *
     *  NULL slot: no entity of that kind is ever marked, i.e. every one reads
     *  as created by the application. */
    rmw_ret_t (*publisher_mark_runtime_created)(const rmw_session_t *session,
        const rmw_publisher_t *publisher);
    /** See `publisher_mark_runtime_created`. */
    rmw_ret_t (*subscription_mark_runtime_created)(const rmw_session_t *session,
        const rmw_subscription_t *subscription);
    /** See `publisher_mark_runtime_created`. */
    rmw_ret_t (*service_mark_runtime_created)(const rmw_session_t *session,
        const rmw_service_t *service);
    /** See `publisher_mark_runtime_created`. */
    rmw_ret_t (*client_mark_runtime_created)(const rmw_session_t *session,
        const rmw_client_t *client);

    /** Link-traffic callback: tell bytes on the link from a message.
     *
     *  Optional, appended. No upstream counterpart: upstream's executor waits
     *  on entities, never on a transport.
     *
     *  The runtime calls it right after `set_wake_callback`, with the same
     *  @p ctx. A backend that answers `NROS_RMW_RET_OK` to a non-NULL @p cb
     *  states two things until it is cleared:
     *
     *  - it calls the WAKE callback once it has delivered a message, a request
     *    or a reply to an entity with no `*_set_on_new_*_callback` registered,
     *    also from inside `drive_io`, and for nothing else;
     *  - it calls @p cb where it only knows that bytes arrived (a network
     *    stack's receive notification). The runtime then drives the session
     *    to learn whether they held a message. A backend with no such
     *    notification stores nothing and still answers OK.
     *
     *  The runtime needs the difference because a peer decides how often link
     *  traffic comes: a keep-alive or a discovery message costs the image one
     *  `drive_io`, and no pass over its callbacks.
     *
     *  `cb == NULL` clears it, with the guarantee `set_wake_callback` gives.
     *  The runtime clears this one first.
     *
     *  NULL slot, or any answer but OK: every wake, and every ready
     *  `readiness_source` handle, may stand for a message, and the runtime
     *  runs a pass for each. */
    rmw_ret_t (*set_link_callback)(rmw_session_t *session,
                                         void (*cb)(void *ctx),
                                         void *ctx);

} nros_rmw_vtable_t;

/** Values of `readiness_source`'s `*out_kind`. */
#define NROS_RMW_READINESS_NONE     0u
#define NROS_RMW_READINESS_NOTIFY   1u
#define NROS_RMW_READINESS_WAITABLE 2u

/**
 * Session mode for `create_session`'s @p mode parameter.
 *
 * These values were previously an undocumented bare `uint8_t` with no legal-
 * value list — the only slot in the vtable without one — encoded inline as
 * `0u8` / `1u8` at the Rust boundary.
 *
 * Divergence from `rmw.h`, recorded deliberately: Humble's
 * `rmw_init_options_t` carries `instance_id`, `implementation_identifier`,
 * `domain_id`, `security_options`, `localhost_only`, `enclave`, `allocator`
 * and `impl` — and has NO session-mode concept. (This list said "domain_id,
 * enclave, security_options and discovery_options" until 2026-08-24, which
 * omitted five of the eight and named one, `discovery_options`, that is an
 * IRON field and does not exist in the distro our recorded contract is taken
 * from.) This parameter is closest to zenoh's `whatami`, and a
 * backend that has no such notion (cyclonedds, XRCE) is expected to IGNORE it
 * rather than fail. Folding it into backend-private config behind the locator
 * — so the agnostic vtable stops carrying a backend-shaped field — is the
 * structural fix, and is not done here.
 */
typedef enum nros_rmw_session_mode_t {
    /** Connect to a router/agent as a client. The default. */
    NROS_RMW_SESSION_MODE_CLIENT = 0,
    /** Peer-to-peer, no router. Backends without a peer mode ignore this. */
    NROS_RMW_SESSION_MODE_PEER = 1,
    /** Width pin, not a value: never emitted. New
     *  enumerators go above it. See NROS_RMW_ASSERT_ENUM_INT_WIDTH. */
    NROS_RMW_SESSION_MODE_FORCE_INT_WIDTH_ = 0x7fffffff,
} nros_rmw_session_mode_t;
NROS_RMW_ASSERT_ENUM_INT_WIDTH(nros_rmw_session_mode_t);

/** Register a backend under a stable name. Multiple
 *  backends can coexist (bridge nodes); consumers select via
 *  `nros_rmw_cffi_lookup` or the higher-level
 *  `Executor::node_builder(...).rmw(...)` path.
 *
 *  Names: UTF-8, NUL-terminated, ≤ 31 bytes (excluding NUL).
 *  Reserved: "zenoh", "dds", "xrce", "cyclonedds", future "uorb".
 *  ("default" was the implicit name of the unnamed single-argument form,
 *  deleted; name the protocol instead.)
 *
 *  Duplicate registration of the same name overwrites the previous
 *  vtable (idempotent for ctor-fires-twice).
 *
 *  Returns:
 *    * NROS_RMW_RET_OK on success.
 *    * NROS_RMW_RET_INVALID_ARGUMENT if name or vtable is NULL,
 *      the name is empty, or exceeds 31 bytes.
 *    * NROS_RMW_RET_ERROR if the registry is full
 *      (NROS_RMW_MAX_BACKENDS reached). */
rmw_ret_t nros_rmw_cffi_register_named(const char *name,
                                            const nros_rmw_vtable_t *vtable);

/** Look up a backend's vtable by name. Returns NULL if no backend is
 *  registered under `name`. The returned pointer is valid for the
 *  program's lifetime. */
const nros_rmw_vtable_t *nros_rmw_cffi_lookup(const char *name);

/** Diagnostic helper — fills `buf` with pointers to up to `cap`
 *  registered backend names. Returns the total number of registered
 *  backends (may exceed `cap`; caller can re-query with a larger
 *  buffer). Pointer-valid for the program's lifetime. Pass
 *  `buf=NULL, cap=0` to query the count only. */
size_t nros_rmw_cffi_registered_names(const char **buf, size_t cap);


/** Convenience macro for static-library backends.
 *  Place in exactly one TU per backend to self-register the backend
 *  on library load. `REGISTER_FN` is a no-arg function that calls
 *  `nros_rmw_cffi_register_named` for the backend.
 *
 *  Example:
 *      static void zenoh_register(void) {
 *          nros_rmw_cffi_register_named("zenoh", &VTABLE);
 *      }
 *      NROS_RMW_REGISTER_BACKEND(zenoh_register)
 *
 *  HOSTED (Rust + C/C++ on a hosted loader): the macro expands to an
 *  `.init_array` constructor (`__attribute__((constructor))`) that the
 *  loader fires before `main()` — hence before `rclc_support_init` /
 *  `rclcpp::init` — calling `REGISTER_FN`. The `--whole-archive` link
 *  keeps this object's `.init_array` slot. `nros_rmw_cffi_register_named`
 *  is idempotent (same-name overwrite), so re-registration is harmless.
 *  This consolidates the former `linkme` section walk onto the ctor
 *  (the `linkme` distributed slice / section walker is
 *  deleted).
 *
 *  EMBEDDED (bare-metal / RTOS: Zephyr, NuttX, esp-idf, VxWorks): the
 *  loader does not run `.init_array` constructors on the startup path,
 *  so the macro expands to nothing. Registration is wired explicitly
 *  by the board / typed carrier via an explicit `nros_rmw_<x>_register()`
 *  call. For C/C++-via-cmake the `nano_ros_link_rmw`
 *  strong stub is the primary registration trigger (P2b/P4a); this
 *  hosted ctor is belt-and-suspenders.
 *
 *  Gating mirrors the cyclonedds vtable.cpp constructor (off the RTOS
 *  targets) and requires GCC/Clang constructor-attribute support. */
#if (defined(__GNUC__) || defined(__clang__)) && !defined(__ZEPHYR__) &&       \
    !defined(__NuttX__) && !defined(ESP_PLATFORM) && !defined(__VXWORKS__)
#define NROS_RMW_REGISTER_BACKEND(REGISTER_FN)                                 \
    __attribute__((constructor)) static void nros_rmw_ctor_##REGISTER_FN(      \
        void) {                                                                \
        (void) REGISTER_FN();                                                  \
    }
#else
/* Embedded / unsupported toolchain: board calls nros_rmw_<x>_register(). */
#define NROS_RMW_REGISTER_BACKEND(REGISTER_FN)
#endif

#ifdef __cplusplus
}
#endif

#endif /* NROS_RMW_VTABLE_H */
