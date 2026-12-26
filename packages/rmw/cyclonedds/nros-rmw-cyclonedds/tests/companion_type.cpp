// GitHub #7351 -- the E2E companion message type is the backend's own.
//
// A companion subscription reaches this backend as an ORDINARY subscription
// of `std_msgs::msg::dds_::UInt8MultiArray_` on the companion topic: the
// backend refuses one created as a companion subscription (it does not verify
// frames itself, so `rmw_entity.h` obliges it to), and the runtime layer above
// re-creates it as an ordinary one and verifies each frame. So the type must
// resolve in an image that never names it. This test registers no type of its
// own and checks, through the vtable:
//
//   1. a subscription created as a companion one is refused (UNSUPPORTED);
//   2. the same subscription created as an ordinary one succeeds, and so does
//      a publisher of the type;
//   3. a UInt8MultiArray sample (a companion frame's wrapper) round-trips
//      byte for byte.

#include <chrono>
#include <cstdio>
#include <cstring>
#include <thread>

#include "nros/rmw_ret.h"
#include "nros/rmw_vtable.h"
#include "nros_rmw_cyclonedds.h"
#include "nros_test_domain.h"

namespace {
const nros_rmw_vtable_t* g_vt = nullptr;
constexpr const char* kType = "std_msgs::msg::dds_::UInt8MultiArray_";
constexpr const char* kTopic = "rt/si/e2e/companion_type";
} // namespace

extern "C" rmw_ret_t nros_rmw_cffi_register_named(const char* /*name*/,
                                                  const nros_rmw_vtable_t* vt) {
    g_vt = vt;
    return NROS_RMW_RET_OK;
}

int main() {
    if (nros_rmw_cyclonedds_register() != NROS_RMW_RET_OK || g_vt == nullptr) {
        std::fprintf(stderr, "register failed\n");
        return 1;
    }
    rmw_session_t s{};
    s.node_name = "companion_type";
    s.namespace_ = "/";
    if (g_vt->create_session(nullptr, 0, nros_test_domain(97), s.node_name, nullptr, &s) !=
        NROS_RMW_RET_OK) {
        return 2;
    }
    rmw_node_t node{};
    node.name = s.node_name;
    node.namespace_ = s.namespace_;
    node.session = &s;
    rmw_qos_profile_t qos = NROS_RMW_QOS_PROFILE_DEFAULT;
    const rmw_message_type_support_t ts{kType, ""};

    // 1. As a companion subscription: refused, so the runtime verifies.
    rmw_subscription_t refused{};
    refused.topic_name = kTopic;
    refused.type_name = kType;
    refused.qos = qos;
    rmw_subscription_options_t companion{};
    companion.e2e_companion = NROS_RMW_E2E_COMPANION_PRESENT | 0x0101u;
    const rmw_ret_t rr =
        g_vt->create_subscription(&node, &ts, kTopic, 97, &qos, &companion, &refused);
    if (rr != NROS_RMW_RET_UNSUPPORTED) {
        std::fprintf(stderr, "a companion subscription returned %d, not UNSUPPORTED\n", (int)rr);
        return 3;
    }

    // 2. As an ordinary one: the type resolves with nothing registered here.
    rmw_subscription_t sub{};
    sub.topic_name = kTopic;
    sub.type_name = kType;
    sub.qos = qos;
    const rmw_ret_t sr = g_vt->create_subscription(&node, &ts, kTopic, 97, &qos, nullptr, &sub);
    if (sr != NROS_RMW_RET_OK) {
        std::fprintf(stderr,
                     "an ordinary subscription of the companion type returned %d: the "
                     "backend's own descriptor is missing\n",
                     (int)sr);
        return 4;
    }
    rmw_publisher_t pub{};
    pub.topic_name = kTopic;
    pub.type_name = kType;
    pub.qos = qos;
    if (g_vt->create_publisher(&node, &ts, kTopic, 97, &qos, nullptr, &pub) != NROS_RMW_RET_OK) {
        std::fprintf(stderr, "a publisher of the companion type failed\n");
        return 5;
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(200));

    // 3. `data = {1..7}` with an empty layout, XCDR1 LE: encapsulation,
    //    layout.dim (length 0), layout.data_offset, data's length, data.
    const uint8_t cdr[] = {0x00, 0x01, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 0,
                           7,    0,    0,    0,    1, 2, 3, 4, 5, 6, 7};
    if (g_vt->publish(&pub, rmw_byte_span_t{cdr, sizeof(cdr)}) != NROS_RMW_RET_OK) {
        std::fprintf(stderr, "publish failed\n");
        return 6;
    }
    uint8_t buf[128] = {};
    size_t n = 0;
    bool took = false;
    for (int i = 0; i < 200 && !took; ++i) {
        if (nros_test_take(g_vt, &sub, buf, sizeof(buf), &n, &took) != NROS_RMW_RET_OK) {
            std::fprintf(stderr, "take failed\n");
            return 7;
        }
        if (!took) std::this_thread::sleep_for(std::chrono::milliseconds(10));
    }
    if (!took) {
        std::fprintf(stderr, "no sample of the companion type arrived\n");
        return 8;
    }
    // A sample may carry up to 3 alignment bytes after the CDR (issue 0964).
    if (n < sizeof(cdr) || std::memcmp(buf, cdr, sizeof(cdr)) != 0) {
        std::fprintf(stderr, "the companion type's sample did not round-trip (%zu bytes)\n", n);
        return 9;
    }
    g_vt->destroy_publisher(&pub);
    g_vt->destroy_subscription(&sub);
    (void)g_vt->destroy_session(&s);
    std::printf("OK companion type resolves and round-trips (%zu bytes)\n", n);
    return 0;
}
