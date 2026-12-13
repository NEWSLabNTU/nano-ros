/* GitHub #6195 — an entity create waits for the Agent while it is alive, and
 * fails fast when it is not.
 *
 * The QEMU bare-metal XRCE talker's publisher read "refused by the RMW
 * backend" exactly 1.0 s after it was asked for, with the Agent alive and
 * silent: the client waited a fixed 1 s for the Agent's STATUS, and under a
 * loaded lane the Agent took longer to create the DDS DataWriter. This drives
 * `xrce_confirm_entities` against a fake Agent, so NO AGENT is needed:
 *
 *   - a slow Agent that answers pings and sends its STATUS after 3 s: OK;
 *   - a dead Agent (no answer to anything): TIMEOUT, after exactly
 *     XRCE_ENTITY_CONFIRM_SILENT_SLICES unanswered pings (the early verdict,
 *     never the outer bound);
 *   - an Agent that refuses: ERROR, at once;
 *   - a STATUS that arrives during the liveness ping, outside the listening
 *     slice: still recorded (the client library would forget it);
 *   - an Agent that answers the ping "no session": SESSION_LOST;
 *   - an Agent alive that never answers: TIMEOUT at the outer bound, with
 *     more pings than the dead case.
 *
 * "Waited for the slow Agent" is proved by order, not by a clock: the fake
 * sends the STATUS only once 3 s have passed, so an OK can only come from a
 * wait that outlasted the old 1 s. */

#include "internal.h"
#include "nros/rmw_entity.h"
#include "nros/rmw_ret.h"

#include <stdio.h>
#include <string.h>

static int failures = 0;

#define CHECK(cond, what)                                                                          \
    do {                                                                                           \
        if (!(cond)) {                                                                             \
            printf("  FAIL: %s\n", (what));                                                        \
            failures++;                                                                            \
        } else {                                                                                   \
            printf("  ok    %s\n", (what));                                                        \
        }                                                                                          \
    } while (0)

rmw_ret_t nros_rmw_cffi_register_named(const char* name, const nros_rmw_vtable_t* vtable) {
    (void)name;
    (void)vtable;
    return NROS_RMW_RET_OK;
}

/* Agent v2.4.3's INFO answers (the same bytes `session_lost.c` uses): byte 13
 * is the implementation status, 1 in session and 0 not. */
static const uint8_t INFO_IN_SESSION[] = {0x81, 0x00, 0x00, 0x00, 0x06, 0x01, 0x1c, 0x00, 0x00,
                                          0x0a, 0xff, 0xfd, 0x00, 0x01, 0x01, 0x0d, 0x58, 0x52,
                                          0x43, 0x45, 0x01, 0x00, 0x01, 0x0f, 0x00, 0x01, 0x0d,
                                          0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00};
static const uint8_t INFO_NO_SESSION[] = {0x81, 0x00, 0x00, 0x00, 0x06, 0x01, 0x1c, 0x00, 0x00,
                                          0x0a, 0xff, 0xfd, 0x00, 0x00, 0x01, 0x0d, 0x58, 0x52,
                                          0x43, 0x45, 0x01, 0x00, 0x01, 0x0f, 0x00, 0x01, 0x0d,
                                          0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00};

enum ping_mode { PING_SILENT, PING_IN_SESSION, PING_NO_SESSION };

/* The fake Agent. */
static enum ping_mode g_ping = PING_SILENT;
static uint16_t g_status_req = 0;       /* the request its STATUS answers */
static uint8_t g_status = 0;            /* the status it sends */
static bool g_status_armed = false;     /* a STATUS is still to be sent */
static uint64_t g_status_at_ms = 0;     /* ... not before this instant */
static bool g_status_with_pong = false; /* ... or only just ahead of a pong */
static int g_get_infos = 0;

/* What `read` hands out next, one message per call. */
static uint8_t g_q[2][64];
static size_t g_q_len[2];
static int g_q_n = 0;

static void enqueue(const uint8_t* msg, size_t len) {
    if (g_q_n < 2 && len <= sizeof(g_q[0])) {
        memcpy(g_q[g_q_n], msg, len);
        g_q_len[g_q_n] = len;
        g_q_n++;
    }
}

/* The next sequence number on the Agent's reliable output stream (0x80). */
static uint16_t g_seq = 0;

/* A STATUS message as an Agent sends it: on the reliable stream 0x80 (on the
 * NONE stream the client reads a STATUS as the answer to a session DELETE),
 * session header with the stream's next sequence number (little-endian), then
 * submessage STATUS (id 5, little-endian flag) carrying the related request
 * and the result. The request id is two raw bytes, high byte first. */
static size_t status_message(uint8_t* out, uint16_t request_id, uint8_t status) {
    uint16_t seq = g_seq++;
    /* clang-format off */
    const uint8_t msg[] = {0x81, 0x80, (uint8_t)(seq & 0xff), (uint8_t)(seq >> 8),
                           0x05, 0x01, 0x06, 0x00, /* STATUS, LE, length 6 */
                           (uint8_t)(request_id >> 8), (uint8_t)(request_id & 0xff),
                           0x00, 0x00,             /* object id (unused by the client) */
                           status, 0x00};          /* result, implementation status */
    /* clang-format on */
    memcpy(out, msg, sizeof(msg));
    return sizeof(msg);
}

static void queue_status(void) {
    uint8_t m[16];
    size_t n = status_message(m, g_status_req, g_status);
    enqueue(m, n);
    g_status_armed = false;
}

static bool t_open(uxrCustomTransport* t) {
    (void)t;
    return true;
}
static bool t_close(uxrCustomTransport* t) {
    (void)t;
    return true;
}
/* Every write is taken. A GET_INFO (submessage id 2 after the 4-byte header)
 * is answered per the ping mode; a STATUS held for the pong goes first. */
static size_t t_write(uxrCustomTransport* t, const uint8_t* buf, size_t len, uint8_t* err) {
    (void)t;
    (void)err;
    if (len > 4 && buf[4] == 0x02) {
        g_get_infos++;
        if (g_status_armed && g_status_with_pong) {
            queue_status();
        }
        if (g_ping == PING_IN_SESSION) {
            enqueue(INFO_IN_SESSION, sizeof(INFO_IN_SESSION));
        } else if (g_ping == PING_NO_SESSION) {
            enqueue(INFO_NO_SESSION, sizeof(INFO_NO_SESSION));
        }
    }
    return len;
}
static size_t t_read(uxrCustomTransport* t, uint8_t* buf, size_t len, int timeout, uint8_t* err) {
    (void)t;
    (void)err;
    if (g_status_armed && !g_status_with_pong && xrce_now_ms() >= g_status_at_ms) {
        queue_status();
    }
    if (g_q_n > 0 && len >= g_q_len[0]) {
        size_t n = g_q_len[0];
        memcpy(buf, g_q[0], n);
        if (g_q_n == 2) {
            memcpy(g_q[0], g_q[1], g_q_len[1]);
            g_q_len[0] = g_q_len[1];
        }
        g_q_n--;
        return n;
    }
    /* Nothing to say yet: sleep at most until the STATUS is due. */
    int wait = timeout > 0 ? timeout : 0;
    if (g_status_armed && !g_status_with_pong) {
        uint64_t now = xrce_now_ms();
        int until = g_status_at_ms > now ? (int)(g_status_at_ms - now) : 0;
        if (until < wait) {
            wait = until;
        }
    }
    nros_platform_sleep_ms((uint32_t)wait);
    return 0;
}

static xrce_session_state_t* open_fake(void) {
    xrce_session_state_t* st =
        (xrce_session_state_t*)nros_xrce_calloc(1, sizeof(xrce_session_state_t));
    if (st == NULL) {
        return NULL;
    }
    uxr_set_custom_transport_callbacks(&st->custom, false, t_open, t_close, t_write, t_read);
    (void)uxr_init_custom_transport(&st->custom, NULL);
    uxr_init_session(&st->session, &st->custom.comm, 0x6195AAAAu);
    st->output_reliable =
        uxr_create_output_reliable_stream(&st->session, st->output_reliable_buf,
                                          sizeof(st->output_reliable_buf), XRCE_STREAM_HISTORY);
    st->input_reliable = uxr_create_input_reliable_stream(
        &st->session, st->input_reliable_buf, sizeof(st->input_reliable_buf), XRCE_STREAM_HISTORY);
    xrce_liveness_tap(st, xrce_now_ms());
    xrce_status_tap(st);
    g_q_n = 0;
    g_seq = 0;
    g_get_infos = 0;
    g_status_armed = false;
    g_status_with_pong = false;
    return st;
}

/* One request to wait on: a participant create, as session open sends. */
static uint16_t ask(xrce_session_state_t* st) {
    st->participant_oid = xrce_alloc_entity_id(st, UXR_PARTICIPANT_ID);
    return uxr_buffer_create_participant_bin(&st->session, st->output_reliable, st->participant_oid,
                                             0, "confirm_wait", UXR_REPLACE);
}

static rmw_ret_t confirm(xrce_session_state_t* st, uint16_t req, uint8_t* status) {
    uint16_t reqs[1] = {req};
    return xrce_confirm_entities(st, "test entity", reqs, status, 1);
}

int main(void) {
    printf("GitHub #6195: an entity create waits for a live Agent, and only a live one\n");
    uint8_t status = 0;

    /* 1. Slow but alive: answers every ping, sends its STATUS at 3 s. */
    xrce_session_state_t* st = open_fake();
    if (st == NULL) {
        printf("  FAIL: could not allocate a session state\n");
        return 1;
    }
    uint16_t req = ask(st);
    g_ping = PING_IN_SESSION;
    g_status_req = req;
    g_status = UXR_STATUS_OK;
    g_status_at_ms = xrce_now_ms() + 3000;
    g_status_armed = true;
    rmw_ret_t rc = confirm(st, req, &status);
    CHECK(rc == NROS_RMW_RET_OK && status == UXR_STATUS_OK,
          "a slow live Agent's STATUS at 3 s is waited for (OK, not 'refused')");
    CHECK(g_get_infos >= 1, "...and the wait asked it whether it was alive");
    nros_xrce_free(st);

    /* 2. Dead: answers nothing at all. */
    st = open_fake();
    req = ask(st);
    g_ping = PING_SILENT;
    rc = confirm(st, req, &status);
    CHECK(rc == NROS_RMW_RET_TIMEOUT, "a dead Agent is a TIMEOUT ('no answer'), not a refusal");
    CHECK(status == UXR_STATUS_NONE, "...with no status recorded");
    CHECK(g_get_infos == (int)XRCE_ENTITY_CONFIRM_SILENT_SLICES,
          "...given up after XRCE_ENTITY_CONFIRM_SILENT_SLICES unanswered pings, not the bound");
    nros_xrce_free(st);

    /* 3. A refusal, at once. */
    st = open_fake();
    req = ask(st);
    g_ping = PING_IN_SESSION;
    g_status_req = req;
    g_status = UXR_STATUS_ERR_DDS_ERROR;
    g_status_at_ms = 0;
    g_status_armed = true;
    rc = confirm(st, req, &status);
    CHECK(rc == NROS_RMW_RET_ERROR && status == UXR_STATUS_ERR_DDS_ERROR,
          "an Agent's error status is ERROR (a refusal), with that status");
    CHECK(g_get_infos == 0, "...decided at once, without a ping");
    nros_xrce_free(st);

    /* 4. The STATUS arrives during the liveness ping, ahead of the pong. */
    st = open_fake();
    req = ask(st);
    g_ping = PING_IN_SESSION;
    g_status_req = req;
    g_status = UXR_STATUS_OK;
    g_status_with_pong = true;
    g_status_armed = true;
    rc = confirm(st, req, &status);
    CHECK(rc == NROS_RMW_RET_OK && status == UXR_STATUS_OK,
          "a STATUS heard during the ping, outside the listening slice, is kept");
    CHECK(g_get_infos == 1, "...and ends the wait after that one ping");
    nros_xrce_free(st);

    /* 5. The ping is answered "no session": the Agent restarted. */
    st = open_fake();
    req = ask(st);
    g_ping = PING_NO_SESSION;
    rc = confirm(st, req, &status);
    CHECK(rc == NROS_RMW_RET_SESSION_LOST && st->session_lost,
          "an Agent that forgot the session is SESSION_LOST, and latched");
    nros_xrce_free(st);

    /* 6. Alive and never answering: the outer bound. */
    st = open_fake();
    req = ask(st);
    g_ping = PING_IN_SESSION;
    rc = confirm(st, req, &status);
    CHECK(rc == NROS_RMW_RET_TIMEOUT && status == UXR_STATUS_NONE,
          "a live Agent that never answers is a TIMEOUT at XRCE_ENTITY_CONFIRM_TIMEOUT_MS");
    CHECK(g_get_infos > (int)XRCE_ENTITY_CONFIRM_SILENT_SLICES,
          "...reached by waiting past the dead-Agent verdict (it kept answering pings)");
    nros_xrce_free(st);

    if (failures != 0) {
        printf("confirm_wait: %d check(s) FAILED\n", failures);
        return 1;
    }
    printf("confirm_wait: OK\n");
    return 0;
}
