// Phase 117.7 service request/reply data-plane round-trip.
//
// Drives a full send_request_raw → server.take_request →
// server.send_response → client take_response chain on the
// AddTwoInts test type.
//
// Wire format (CDR-LE, XCDR1):
//   Request:  int64 a, int64 b
//   Response: int64 sum
//
// Tests on a single thread by polling take_request between
// the client's reply poll loop. Cyclone services discovery happens
// in its background thread so the writer/reader pair will rendezvous
// after a short delay.
//
// Issue 2081 — the server takes through `take_request_with_info`, and the
// request's `rmw_service_info_t` must name the client: a non-zero writer GUID,
// the sequence number `send_request` gave the client (not the server's reply
// token), and the DDS source timestamp; no received timestamp (Cyclone 0.10
// has none, and stock `rmw_cyclonedds_cpp` writes 0 too).
//
// Issue 2136 — and the client takes the reply through
// `take_response_with_info`: the reply's request id names THIS client's
// request (the same header guid the server saw, the client's sequence number),
// with the reply sample's source timestamp, and again no received timestamp.

#include <chrono>
#include <cstdio>
#include <cstring>
#include <thread>

#include "nros/rmw_ret.h"
#include "nros/rmw_vtable.h"
#include "nros_rmw_cyclonedds.h"
#include "nros_test_domain.h"

namespace {
const nros_rmw_vtable_t *g_vt = nullptr;
int64_t g_client_seq = -1;
rmw_service_info_t g_reply_info;

void put_le64(uint8_t *out, int64_t v) {
    for (int i = 0; i < 8; ++i) {
        out[i] = static_cast<uint8_t>((v >> (i * 8)) & 0xff);
    }
}
int64_t get_le64(const uint8_t *in) {
    int64_t v = 0;
    for (int i = 0; i < 8; ++i) {
        v |= static_cast<int64_t>(in[i]) << (i * 8);
    }
    return v;
}

// Phase-301: the blocking `call_raw` vtable slot was deleted; emulate
// the old blocking call with the non-blocking send + poll pair.
// Issue 0773 — status returned, length out. This returned either a byte count
// or an `NROS_RMW_RET_*` code through one `int32_t`, the same shape that turned
// `BUFFER_TOO_SMALL` into a slice bound in the backend once W3.d step B made
// the codes positive. A test helper carrying the bug it is meant to catch is
// worse than no helper.
rmw_ret_t call_blocking(rmw_client_t *cli, const uint8_t *req, size_t req_len, uint8_t *rep,
                        size_t rep_cap, size_t *out_len) {
    if (out_len == nullptr) return NROS_RMW_RET_INVALID_ARGUMENT;
    *out_len = 0;
    rmw_ret_t sr = g_vt->send_request(cli, rmw_byte_span_t{req, req_len}, &g_client_seq);
    if (sr != NROS_RMW_RET_OK) {
        return sr;
    }
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(5);
    while (std::chrono::steady_clock::now() < deadline) {
        bool took = false;
        /* Issue 2136 — through the info slot. */
        rmw_mut_byte_span_t span{rep, rep_cap, 0};
        int64_t answered = -1;
        rmw_ret_t rc = g_vt->take_response_with_info(cli, &span, &answered, &took, &g_reply_info);
        size_t n = span.len;
        if (rc == NROS_RMW_RET_OK && took && answered != g_client_seq) {
            return NROS_RMW_RET_ERROR;
        }
        if (rc != NROS_RMW_RET_OK) {
            return rc;
        }
        if (took) {
            *out_len = n;
            return NROS_RMW_RET_OK;
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(5));
    }
    return NROS_RMW_RET_TIMEOUT;
}
} // namespace

extern "C" rmw_ret_t nros_rmw_cffi_register_named(const char * /*name*/,
                                                        const nros_rmw_vtable_t *vt) {
    g_vt = vt;
    return NROS_RMW_RET_OK;
}

int main() {
    if (nros_rmw_cyclonedds_register() != NROS_RMW_RET_OK || g_vt == nullptr) {
        return 1;
    }

    rmw_session_t s{};
    s.node_name  = "service_roundtrip";
    s.namespace_ = "/";
    if (g_vt->create_session(nullptr, 0, nros_test_domain(99), s.node_name, nullptr, &s) != NROS_RMW_RET_OK) {
        return 2;
    }

    // Phase 376 W5/B1 — entities are created ON A NODE now. The node
    // carries its own identity plus the route to its session.
    rmw_node_t node{};
    node.name       = s.node_name;
    node.namespace_ = s.namespace_;
    node.session    = &s;

    // Phase 193.5 — exercise the non-default QoS path (not the `nullptr` ⇒
    // SERVICES_DEFAULT branch). A RELIABLE + VOLATILE + KEEP_LAST(5) profile is a
    // valid non-default for request/reply (RELIABLE is effectively required); the
    // same profile on both endpoints keeps the reader/writer matched. This drives
    // Cyclone's `qos != nullptr ? *qos : SERVICES_DEFAULT` branch end-to-end.
    rmw_qos_profile_t qos{};
    qos.reliability     = NROS_RMW_RELIABILITY_RELIABLE;
    qos.durability      = NROS_RMW_DURABILITY_VOLATILE;
    qos.history         = NROS_RMW_HISTORY_KEEP_LAST;
    qos.liveliness_kind = NROS_RMW_LIVELINESS_SYSTEM_DEFAULT;
    qos.depth           = 5;

    rmw_service_t srv{};
    srv.service_name = "svc_roundtrip";
    srv.type_name    = "nros_test::srv::dds_::AddTwoInts";
    const rmw_service_type_support_t ts_1{srv.type_name, ""};
    if (g_vt->create_service(&node, &ts_1, srv.service_name, 99, &qos, nullptr, &srv) !=
        NROS_RMW_RET_OK) {
        return 3;
    }

    rmw_client_t cli{};
    cli.service_name = "svc_roundtrip";
    cli.type_name    = "nros_test::srv::dds_::AddTwoInts";
    const rmw_service_type_support_t ts_2{cli.type_name, ""};
    if (g_vt->create_client(&node, &ts_2, cli.service_name, 99, &qos, nullptr, &cli) !=
        NROS_RMW_RET_OK) {
        g_vt->destroy_service(&srv);
        (void) g_vt->destroy_session(&s);
        return 4;
    }

    // Discovery delay.
    std::this_thread::sleep_for(std::chrono::milliseconds(300));

    // Build CDR-LE request: a=7, b=11.
    uint8_t req[24] = {
        0x00, 0x01, 0x00, 0x00,  // encap CDR_LE
    };
    put_le64(req + 4,  7);
    put_le64(req + 12, 11);

    // The client's call_blocking poll loop runs until the reply
    // arrives; service the request from a worker thread.
    rmw_service_info_t info;
    std::memset(&info, 0, sizeof(info));
    int64_t token = -1;
    std::thread server([&]() {
        for (int i = 0; i < 200; ++i) {
            bool has_r = false;
            /* Phase 376 W3.d step A — flag out, status returned. */
            if (g_vt->has_request(&srv, &has_r) == NROS_RMW_RET_OK && has_r) {
                uint8_t rbuf[64] = {};
                int64_t seq = -1;
                size_t r = 0;
                bool rtook = false;
                /* Issue 2081 — through the info slot. */
                rmw_mut_byte_span_t span{rbuf, sizeof(rbuf), 0};
                const rmw_ret_t trc =
                    g_vt->take_request_with_info(&srv, &span, &seq, &rtook, &info);
                r = span.len;
                if (trc == NROS_RMW_RET_OK && rtook && r > 0) {
                    token = seq;
                    int64_t a = get_le64(rbuf + 4);
                    int64_t b = get_le64(rbuf + 12);
                    uint8_t reply[12] = {0x00, 0x01, 0x00, 0x00};
                    put_le64(reply + 4, a + b);
                    (void) g_vt->send_response(&srv, seq, rmw_byte_span_t{reply, sizeof(reply)});
                    return;
                }
            }
            std::this_thread::sleep_for(std::chrono::milliseconds(10));
        }
    });

    uint8_t rep[64] = {};
    size_t n = 0;
    rmw_ret_t call_rc = call_blocking(&cli, req, sizeof(req), rep, sizeof(rep), &n);
    server.join();

    if (call_rc != NROS_RMW_RET_OK || n == 0) {
        std::fprintf(stderr, "call_blocking failed rc=%d len=%zu\n", (int) call_rc, n);
        g_vt->destroy_client(&cli);
        g_vt->destroy_service(&srv);
        (void) g_vt->destroy_session(&s);
        return 5;
    }

    int64_t sum = get_le64(rep + 4);
    if (sum != 18) {
        std::fprintf(stderr, "expected sum=18, got %lld\n", static_cast<long long>(sum));
        return 6;
    }

    // Issue 2081 — who sent it.
    bool guid_set = false;
    for (int i = 0; i < 16; ++i) guid_set = guid_set || info.request_id.writer_guid[i] != 0;
    if (!guid_set) {
        std::fprintf(stderr, "take_request_with_info reported an all-zero writer GUID\n");
        return 7;
    }
    if (g_client_seq == -1 || info.request_id.sequence_number != g_client_seq) {
        std::fprintf(stderr, "request_id.sequence_number %lld != the client's %lld\n",
                     static_cast<long long>(info.request_id.sequence_number),
                     static_cast<long long>(g_client_seq));
        return 8;
    }
    if (info.source_timestamp <= 0 || info.received_timestamp != 0) {
        std::fprintf(stderr, "timestamps: source %lld (want > 0), received %lld (want 0)\n",
                     static_cast<long long>(info.source_timestamp),
                     static_cast<long long>(info.received_timestamp));
        return 9;
    }
    (void)token;

    // Issue 2136 — the reply's info names the request it answers.
    if (std::memcmp(g_reply_info.request_id.writer_guid, info.request_id.writer_guid, 8) != 0) {
        std::fprintf(stderr, "reply request_id.writer_guid's header guid is not the client's\n");
        return 10;
    }
    if (g_reply_info.request_id.sequence_number != g_client_seq) {
        std::fprintf(stderr, "reply request_id.sequence_number %lld != the client's %lld\n",
                     static_cast<long long>(g_reply_info.request_id.sequence_number),
                     static_cast<long long>(g_client_seq));
        return 11;
    }
    if (g_reply_info.source_timestamp < info.source_timestamp ||
        g_reply_info.received_timestamp != 0) {
        std::fprintf(stderr,
                     "reply timestamps: source %lld (want >= the request's %lld), received %lld "
                     "(want 0)\n",
                     static_cast<long long>(g_reply_info.source_timestamp),
                     static_cast<long long>(info.source_timestamp),
                     static_cast<long long>(g_reply_info.received_timestamp));
        return 12;
    }

    g_vt->destroy_client(&cli);
    g_vt->destroy_service(&srv);
    (void) g_vt->destroy_session(&s);
    std::printf("OK 7+11=18\n");
    return 0;
}
