/* Phase 115.K.2 smoke test.
 *
 * Confirms:
 *   1. The static library compiles + links.
 *   2. `nros_rmw_xrce_register()` reaches its `nros_rmw_cffi_register_named`
 *      hand-off and propagates the return code unchanged.
 *
 * The real `nros_rmw_cffi_register_named` symbol lives in the
 * `nros-rmw-cffi` Rust crate; this test stubs it with a local
 * implementation that records the vtable pointer it received and
 * returns OK. Validating wire-up at the link layer + sanity-checking
 * that the vtable is non-NULL on the way through.
 */

#include "nros/rmw_ret.h"
#include "nros/rmw_vtable.h"
#include "nros_rmw_xrce.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const nros_rmw_vtable_t *g_received_vtable = NULL;

/* The NAMED registry entry, which is what `vtable.c` calls (phase 104.B.2;
 * issue 0787 — only the legacy single-argument form used to be stubbed). */
rmw_ret_t nros_rmw_cffi_register_named(const char *name, const nros_rmw_vtable_t *vtable) {
    (void) name;
    g_received_vtable = vtable;
    return NROS_RMW_RET_OK;
}

/* Issue 0832 — the platform clock, sleep and UDP primitives are NOT stubbed
 * here any more.
 *
 * Issue 0787 added nine local definitions because "they live in the Rust
 * platform layer, which a standalone C build of this backend does not link".
 * That is no longer true: the backend allocates through `nros_platform_alloc`,
 * so this project links `nros_platform_posix`, and the same archive defines
 * every one of these — `clock_ns` and `sleep_ms` in `platform.c`, all fifteen
 * `udp_*` entry points in `net.c`.
 *
 * Keeping the stubs would be a second implementation of the platform ABI
 * chosen by link order, and the two disagree: the stubs deliberately FAIL every
 * call while the real ones work. Only two collided at link time — `clock_ns`
 * and `sleep_ms` — because the linker pulls an archive member only for an
 * already-unresolved reference, so the local UDP definitions meant `net.c.o`
 * was never reached. A silent win by link order is exactly the hazard the
 * issue-0050 weak-symbol policy exists to prevent, arrived at without any weak
 * symbol.
 *
 * `nros_rmw_cffi_register_named` above stays stubbed: it lives in the Rust
 * cffi crate, which this project genuinely does not link, and the stub IS the
 * assertion — it records the vtable the backend hands over.
 */

/* Issue 0782 — the streamed-publish chunk loop.
 *
 * `xrce_publisher_publish_streamed` used to `malloc(total)` and memcpy the
 * header-stripped body into the reserved slot; it now writes straight into the
 * stream. The index arithmetic that replaced the memcpy spans two destinations
 * — a 4-byte encapsulation-header scratch, then the caller's slot — and is the
 * only part of that path a host with no XRCE agent can exercise. Left untested
 * it would have been verified by reading, which is how issue 0787's four
 * defects reached main.
 */
/* Issue 0782 — declared locally rather than by including `internal.h`, which
 * pulls in the whole micro-XRCE SDK include path this test deliberately does
 * not carry. A signature that drifts from the definition is a link error, not
 * silent breakage. */
size_t xrce_drive_streamed_body(uint8_t *body, size_t body_len, size_t total,
                                void (*chunk_cb)(uint8_t *out_buf, size_t cap,
                                                 size_t *out_written, void *user_ctx),
                                void *user_ctx);

static const uint8_t *g_src;
static size_t g_src_len;
static size_t g_src_pos;
static size_t g_max_chunk;

static void feed_chunk(uint8_t *out, size_t cap, size_t *written, void *ctx) {
    (void) ctx;
    size_t n = g_src_len - g_src_pos;
    if (n > cap) n = cap;
    if (n > g_max_chunk) n = g_max_chunk;
    memcpy(out, g_src + g_src_pos, n);
    g_src_pos += n;
    *written = n;
}

static int check_stream_loop(void) {
    /* 4-byte encap header + 10 body bytes. */
    static const uint8_t payload[14] = {0xAA, 0xBB, 0xCC, 0xDD, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9};
    /* Drive it at several chunk sizes: 1 forces the header to be absorbed over
     * four separate callbacks, 3 straddles the header/body boundary, 64 takes
     * everything the cap allows. */
    const size_t sizes[] = {1, 2, 3, 4, 5, 64};
    for (size_t i = 0; i < sizeof(sizes) / sizeof(sizes[0]); ++i) {
        uint8_t body[10];
        memset(body, 0xEE, sizeof(body));
        g_src = payload;
        g_src_len = sizeof(payload);
        g_src_pos = 0;
        g_max_chunk = sizes[i];

        size_t consumed =
            xrce_drive_streamed_body(body, sizeof(body), sizeof(payload), feed_chunk, NULL);
        if (consumed != sizeof(payload)) {
            fprintf(stderr, "FAIL: chunk=%zu consumed %zu, want %zu\n", sizes[i], consumed,
                    sizeof(payload));
            return 1;
        }
        if (memcmp(body, payload + 4, sizeof(body)) != 0) {
            fprintf(stderr, "FAIL: chunk=%zu body mismatch — the header was not stripped\n",
                    sizes[i]);
            return 1;
        }
    }

    /* EOF before `total`: report what was consumed so the caller can zero the
     * rest and error, rather than publishing uninitialised stream memory. */
    uint8_t body[10];
    memset(body, 0xEE, sizeof(body));
    g_src = payload;
    g_src_len = 9; /* header + 5 body bytes, then EOF */
    g_src_pos = 0;
    g_max_chunk = 64;
    size_t consumed =
        xrce_drive_streamed_body(body, sizeof(body), sizeof(payload), feed_chunk, NULL);
    if (consumed != 9) {
        fprintf(stderr, "FAIL: short delivery consumed %zu, want 9\n", consumed);
        return 1;
    }
    if (memcmp(body, payload + 4, 5) != 0) {
        fprintf(stderr, "FAIL: short delivery lost the bytes it DID receive\n");
        return 1;
    }
    return 0;
}

/* Issue 2978 -- a WRITE_DATA submessage's length is 16 bits: the 4-byte object
 * request, a reply's 24-byte SampleIdentity, then the body. Declared locally
 * for the reason `xrce_drive_streamed_body` is. */
bool xrce_write_data_fits(size_t body_len, size_t prefix_len);

static int check_write_data_limit(void) {
    const struct {
        size_t body, prefix;
        bool fits;
    } cases[] = {
        {0, 0, true},
        {65527, 0, true},  /* 4 + 4 + 65527 = 65535: the largest the Agent relays */
        {65528, 0, false}, /* one over: the Agent's fragment count wraps */
        {65531, 0, false}, /* fits the 16-bit field alone, and still wedges the Agent */
        {65536, 0, false}, /* would wrap to a short length */
        {70000, 0, false}, /* the measured case: delivered as 4,464 bytes */
        {65503, 24, true}, /* the largest reply */
        {65504, 24, false},
        {0, 65528, false},     /* a prefix past the room never fits */
        {(size_t)-1, 0, false} /* no overflow in the arithmetic */
    };
    for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); ++i) {
        if (xrce_write_data_fits(cases[i].body, cases[i].prefix) != cases[i].fits) {
            fprintf(stderr, "FAIL: write_data_fits(%zu, %zu) is %d, want %d\n", cases[i].body,
                    cases[i].prefix, !cases[i].fits, cases[i].fits);
            return 1;
        }
    }
    return 0;
}

int main(void) {
    g_received_vtable = NULL;

    rmw_ret_t r = nros_rmw_xrce_register();
    if (r != NROS_RMW_RET_OK) {
        fprintf(stderr, "FAIL: nros_rmw_xrce_register returned %d, expected NROS_RMW_RET_OK\n",
                (int)r);
        return EXIT_FAILURE;
    }
    if (g_received_vtable == NULL) {
        fprintf(stderr, "FAIL: nros_rmw_cffi_register_named received NULL vtable\n");
        return EXIT_FAILURE;
    }
    if (g_received_vtable->create_session == NULL) {
        fprintf(stderr, "FAIL: vtable->create_session is NULL\n");
        return EXIT_FAILURE;
    }
    if (g_received_vtable->create_publisher == NULL) {
        fprintf(stderr, "FAIL: vtable->create_publisher is NULL\n");
        return EXIT_FAILURE;
    }
    if (g_received_vtable->create_subscription == NULL) {
        fprintf(stderr, "FAIL: vtable->create_subscription is NULL\n");
        return EXIT_FAILURE;
    }

    /* Phase 115.K.2.1 — open() now actually attempts UDP transport
     * + uxr_create_session against the configured agent. Without an
     * agent listening, the call fails with NROS_RMW_RET_ERROR; with
     * an agent it returns OK. Either is fine for this smoke; what
     * we care about is that the call REACHES the backend instead
     * of hitting the K.2.0 UNSUPPORTED stub.
     *
     * Use port 1 to make the "no agent" case deterministic — it's
     * reserved + nothing is listening. */
    rmw_session_t session = {0};
    r = g_received_vtable->create_session("127.0.0.1:1", 0, 0, "smoke", NULL, &session);
    if (r == NROS_RMW_RET_UNSUPPORTED) {
        fprintf(stderr,
                "FAIL: open returned UNSUPPORTED — K.2.1 should have replaced the stub\n");
        return EXIT_FAILURE;
    }
    if (r == NROS_RMW_RET_OK) {
        /* Surprise — agent on port 1. Close cleanly. */
        g_received_vtable->destroy_session(&session);
    }

    /* Phase 115.K.2.2 — publish_raw on a NULL backend_data publisher
     * must reach the backend (no longer the K.2.0 UNSUPPORTED stub)
     * and return INVALID_ARGUMENT. */
    rmw_publisher_t pub = {0};
    r = g_received_vtable->publish(&pub, (rmw_byte_span_t){NULL, 0});
    if (r != NROS_RMW_RET_INVALID_ARGUMENT) {
        fprintf(stderr,
                "FAIL: publish_raw on NULL backend_data returned %d, expected INVALID_ARGUMENT\n",
                (int)r);
        return EXIT_FAILURE;
    }

    /* Phase 115.K.2.2 — take / has_data on a fresh subscriber
     * shell with NULL backend_data must reach the backend. */
    rmw_subscription_t sub = {0};
    /* phase-406 W2 — the empty byte range is a span with a NULL base, which
     * is the same input the flat (NULL, 0) pair carried: the point is that a
     * NULL backend_data still reaches the backend and is rejected there. */
    rmw_mut_byte_span_t rr_span = {NULL, 0, 0};
    bool rr_took = false;
    rmw_ret_t rr = g_received_vtable->take(&sub, &rr_span, &rr_took);
    if (rr != NROS_RMW_RET_INVALID_ARGUMENT) {
        fprintf(stderr, "FAIL: take on NULL backend_data returned %d, expected INVALID_ARGUMENT\n",
                (int)rr);
        return EXIT_FAILURE;
    }
    /* Phase 376 W3.d step A — a NULL `backend_data` is now INVALID_ARGUMENT
       rather than a silent "no data". The two were indistinguishable before:
       an unbound subscription and an empty one gave the same answer, so a
       caller could poll a broken handle forever and read it as quiet. The flag
       must also be left untouched on that path. */
    bool hd = true;
    rmw_ret_t hd_rc = g_received_vtable->has_data(&sub, &hd);
    if (hd_rc != NROS_RMW_RET_INVALID_ARGUMENT) {
        fprintf(stderr, "FAIL: has_data on NULL backend_data returned %d, expected INVALID_ARGUMENT\n",
                (int)hd_rc);
        return EXIT_FAILURE;
    }
    if (!hd) {
        fprintf(stderr, "FAIL: has_data wrote the out-parameter on an error path\n");
        return EXIT_FAILURE;
    }

    /* Phase 115.K.2.3 — service paths must reach the backend. With a
     * NULL session, create_service returns INVALID_ARGUMENT
     * (no longer UNSUPPORTED stub). */
    rmw_service_t srv = {0};
    const rmw_service_type_support_t srv_ts = {"Foo_", NULL};
    rmw_ret_t srv_r = g_received_vtable->create_service(NULL, &srv_ts, "/foo", 0, NULL, NULL, &srv);
    if (srv_r != NROS_RMW_RET_INVALID_ARGUMENT) {
        fprintf(stderr,
                "FAIL: create_service with NULL session returned %d, expected INVALID_ARGUMENT\n",
                (int)srv_r);
        return EXIT_FAILURE;
    }

    /* take_request / has_request / send_response / send_request_raw
     * on NULL backend_data also reach the backend. */
    int64_t seq = 0;
    rmw_mut_byte_span_t tr_span = {NULL, 0, 0};
    bool tr_took = false;
    rmw_ret_t tr = g_received_vtable->take_request(&srv, &tr_span, &seq, &tr_took);
    if (tr != NROS_RMW_RET_INVALID_ARGUMENT) {
        fprintf(stderr,
                "FAIL: take_request on NULL backend_data returned %d, expected INVALID_ARGUMENT\n",
                (int)tr);
        return EXIT_FAILURE;
    }

    if (check_stream_loop() != 0) {
        return EXIT_FAILURE;
    }
    if (check_write_data_limit() != 0) {
        return EXIT_FAILURE;
    }

    rmw_client_t cli = {0};
    /* Issue 0778 — `send_request` reports the id it assigned. NULL is accepted
     * for a caller that does not want it; this one is checking the reject
     * path, so it passes NULL. */
    int32_t cr = g_received_vtable->send_request(&cli, (rmw_byte_span_t){NULL, 0}, NULL);
    if (cr != NROS_RMW_RET_INVALID_ARGUMENT) {
        fprintf(stderr,
                "FAIL: send_request_raw on NULL backend_data returned %d, expected INVALID_ARGUMENT\n",
                (int)cr);
        return EXIT_FAILURE;
    }

    /* Phase 115.K.2.4 — custom-transport bridge:
     *  (a) `nros_rmw_xrce_init_custom_transport` returns UNSUPPORTED
     *      until the runtime drain symbol lands.
     *  (b) `nros_rmw_xrce_set_custom_transport_ops` rejects NULL.
     *  (c) opening a `custom://` session without first arming the
     *      bridge returns INVALID_ARGUMENT (no UNSUPPORTED stub).
     *  (d) After arming the bridge with a NULL-call vtable, the
     *      open path tries to use it and fails at the agent level
     *      (write returns 0 because read returns 0 — OK / -1, anything
     *      non-OK is acceptable, just not UNSUPPORTED). */
    rmw_ret_t r4 = nros_rmw_xrce_init_custom_transport(0);
    if (r4 != NROS_RMW_RET_UNSUPPORTED) {
        fprintf(stderr,
                "FAIL: nros_rmw_xrce_init_custom_transport returned %d, "
                "expected UNSUPPORTED (K.2.4 drain-from-runtime gap)\n",
                (int)r4);
        return EXIT_FAILURE;
    }

    rmw_ret_t r4_null = nros_rmw_xrce_set_custom_transport_ops(NULL, 0);
    if (r4_null != NROS_RMW_RET_INVALID_ARGUMENT) {
        fprintf(stderr,
                "FAIL: set_custom_transport_ops(NULL) returned %d, expected INVALID_ARGUMENT\n",
                (int)r4_null);
        return EXIT_FAILURE;
    }

    rmw_session_t cust_session = {0};
    rmw_ret_t cret = g_received_vtable->create_session(
        "custom://noop", 0, 0, "smoke-custom", NULL, &cust_session);
    if (cret != NROS_RMW_RET_INVALID_ARGUMENT) {
        fprintf(stderr,
                "FAIL: custom:// open without armed bridge returned %d, "
                "expected INVALID_ARGUMENT\n",
                (int)cret);
        return EXIT_FAILURE;
    }

    printf("ok: pub/sub + services + custom-transport bridge wired (K.2.2/2.3/2.4)\n");
    return EXIT_SUCCESS;
}
