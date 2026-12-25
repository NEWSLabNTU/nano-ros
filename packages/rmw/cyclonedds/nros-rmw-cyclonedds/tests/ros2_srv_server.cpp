// Phase 117.12.B — nano-ros service server binary for stock-RMW
// interop E2E. Hosts `/add_two_ints` (example_interfaces/srv/
// AddTwoInts), waits up to 30 s for a request, replies with `sum =
// a + b`, then exits. Companion `ros2_srv_e2e.sh` drives `ros2
// service call` against this binary and asserts the reply value.

#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <thread>

#include "nros/rmw_ret.h"
#include "nros/rmw_vtable.h"
#include "nros_rmw_cyclonedds.h"
#include "nros_test_domain.h"

namespace {
const nros_rmw_vtable_t *g_vt = nullptr;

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
} // namespace

extern "C" rmw_ret_t nros_rmw_cffi_register_named(const char * /*name*/,
                                                        const nros_rmw_vtable_t *vt) {
    g_vt = vt;
    return NROS_RMW_RET_OK;
}

int main() {
    if (nros_rmw_cyclonedds_register() != NROS_RMW_RET_OK || g_vt == nullptr) {
        std::fprintf(stderr, "register failed\n");
        return 1;
    }

    rmw_session_t s{};
    s.node_name  = "ros2_srv_server";
    s.namespace_ = "/";
    uint32_t domain = 0;
    if (const char *e = std::getenv("ROS_DOMAIN_ID")) {
        domain = static_cast<uint32_t>(std::atoi(e));
    }
    if (g_vt->create_session(nullptr, 0, domain, s.node_name, nullptr, &s) != NROS_RMW_RET_OK) {
        return 2;
    }

    // Phase 376 W5/B1 — entities are created ON A NODE now. The node
    // carries its own identity plus the route to its session.
    rmw_node_t node{};
    node.name       = s.node_name;
    node.namespace_ = s.namespace_;
    node.session    = &s;

    rmw_service_t srv{};
    srv.service_name = "add_two_ints";
    srv.type_name    = "example_interfaces::srv::dds_::AddTwoInts";
    const rmw_service_type_support_t ts_1{srv.type_name, ""};
    if (g_vt->create_service(&node, &ts_1, srv.service_name, domain, nullptr, nullptr, &srv) !=
        NROS_RMW_RET_OK) {
        std::fprintf(stderr, "create_service failed\n");
        return 3;
    }

    const auto deadline = std::chrono::steady_clock::now() +
                          std::chrono::seconds(600);
    long iters = 1;
    if (const char *e = std::getenv("NROS_ROUNDTRIP_ITERS")) {
        const long parsed = std::strtol(e, nullptr, 10);
        if (parsed > 0) iters = parsed;
    }
    long served = 0;

    while (std::chrono::steady_clock::now() < deadline) {
        bool has_r = false;
        /* Phase 376 W3.d step A — flag out, status returned. */
        if (g_vt->has_request(&srv, &has_r) == NROS_RMW_RET_OK && has_r) {
            uint8_t rbuf[64] = {};
            int64_t seq = -1;
            size_t n = 0;
            bool took = false;
            /* Issue 2081 — through the info slot, so the stock client's
             * identity is reported (printed as REQUEST_ID for the e2e). */
            rmw_service_info_t info;
            std::memset(&info, 0, sizeof(info));
            rmw_mut_byte_span_t span{rbuf, sizeof(rbuf), 0};
            const rmw_ret_t trc = g_vt->take_request_with_info(&srv, &span, &seq, &took, &info);
            n = span.len;
            if (trc == NROS_RMW_RET_OK && took && n > 0) {
                std::printf("REQUEST_ID guid=");
                for (int i = 0; i < 16; ++i)
                    std::printf("%02x", static_cast<unsigned>(
                                            static_cast<uint8_t>(info.request_id.writer_guid[i])));
                std::printf(" seq=%lld source_ts=%lld received_ts=%lld\n",
                            static_cast<long long>(info.request_id.sequence_number),
                            static_cast<long long>(info.source_timestamp),
                            static_cast<long long>(info.received_timestamp));
                int64_t a = get_le64(rbuf + 4);
                int64_t b = get_le64(rbuf + 12);
                uint8_t reply[12] = {0x00, 0x01, 0x00, 0x00};
                put_le64(reply + 4, a + b);
                if (g_vt->send_response(&srv, seq, rmw_byte_span_t{reply, sizeof(reply)})
                    != NROS_RMW_RET_OK) {
                    std::fprintf(stderr, "send_response failed\n");
                    return 4;
                }
                std::printf("REPLIED a=%lld b=%lld sum=%lld\n",
                            static_cast<long long>(a),
                            static_cast<long long>(b),
                            static_cast<long long>(a + b));
                std::fflush(stdout);
                // Issue 0969 — serve `NROS_ROUNDTRIP_ITERS` requests, not one,
                // so a client measuring its data path by slope has a peer for
                // every iteration. Default 1 keeps the interop test's meaning:
                // one call, one reply, exit.
                if (++served >= iters) {
                    g_vt->destroy_service(&srv);
                    (void) g_vt->destroy_session(&s);
                    return 0;
                }
                continue;
            }
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(20));
    }
    std::fprintf(stderr, "timeout waiting for request\n");
    g_vt->destroy_service(&srv);
    (void) g_vt->destroy_session(&s);
    return 5;
}
