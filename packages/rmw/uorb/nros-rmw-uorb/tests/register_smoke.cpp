// Phase 115.K.4.0–K.4.3 smoke test.
//
// Stubs both `nros_rmw_cffi_register_named` (Rust-staticlib side) and the
// uORB ABI (`orb_advertise_multi`, `orb_publish`, …). With both
// stubbed the test driver builds standalone on a dev box without
// PX4 SDK or Rust toolchain.

#include <cstdio>
#include <cstdlib>
#include <cstring>

#include "nros_rmw_uorb.h"
#include "nros_rmw_uorb_registry.h"
#include "nros/rmw_ret.h"
#include "nros/rmw_vtable.h"

// Pull in the same ABI declarations the backend sees.
#include "uorb_abi.hpp"

/* phase-406 W2 — `take` carries ONE `rmw_mut_byte_span_t` where it used to
 * carry buf / cap / *out_len. This adapter keeps the flat call shape for the
 * assertions below, which are about what uORB delivers, not about how the byte
 * range is spelled at the ABI. */
static inline rmw_ret_t uorb_test_take(const nros_rmw_vtable_t* vt, const rmw_subscription_t* sub,
                                       uint8_t* buf, size_t cap, size_t* out_len, bool* taken) {
    rmw_mut_byte_span_t span{buf, cap, 0};
    const rmw_ret_t rc = vt->take(sub, &span, taken);
    if (out_len != nullptr) *out_len = span.len;
    return rc;
}

namespace {
const nros_rmw_vtable_t* g_stashed_vtable = nullptr;

// uORB ABI mock — tracks call counts + most-recent payload so the
// test can validate the pub/sub trampoline plumbing.
struct MockOrbState {
    int advertise_calls = 0;
    int publish_calls = 0;
    int unadvertise_calls = 0;
    int subscribe_calls = 0;
    int unsubscribe_calls = 0;
    int check_calls = 0;
    int copy_calls = 0;
    uint8_t last_payload[64] = {};
    size_t last_payload_len = 0;
    // Subscriber side — queue a single pending sample.
    bool pending = false;
    uint8_t pending_payload[64] = {};
    size_t pending_len = 0;
    int next_sub_handle = 1;
};
MockOrbState g_orb;
} // namespace

// The NAMED registry entry, which is what `vtable.cpp` calls (phase 104.B.2;
// issue 0787 — only the legacy single-argument form used to be stubbed).
extern "C" rmw_ret_t nros_rmw_cffi_register_named(const char* /*name*/,
                                                  const nros_rmw_vtable_t* vtable) {
    g_stashed_vtable = vtable;
    return NROS_RMW_RET_OK;
}

extern "C" {

orb_advert_t orb_advertise_multi(const struct orb_metadata* meta, const void* data, int* instance) {
    g_orb.advertise_calls++;
    if (instance != nullptr) {
        *instance = 0;
    }
    if (data != nullptr && meta != nullptr) {
        size_t n = meta->o_size;
        if (n > sizeof(g_orb.last_payload)) {
            n = sizeof(g_orb.last_payload);
        }
        std::memcpy(g_orb.last_payload, data, n);
        g_orb.last_payload_len = n;
    }
    // Non-null sentinel.
    return reinterpret_cast<orb_advert_t>(0xCAFEBABEull);
}

int orb_publish(const struct orb_metadata* meta, orb_advert_t handle, const void* data) {
    g_orb.publish_calls++;
    if (handle == nullptr) {
        return -1;
    }
    if (data != nullptr && meta != nullptr) {
        size_t n = meta->o_size;
        if (n > sizeof(g_orb.last_payload)) {
            n = sizeof(g_orb.last_payload);
        }
        std::memcpy(g_orb.last_payload, data, n);
        g_orb.last_payload_len = n;
    }
    return 0;
}

int orb_unadvertise(orb_advert_t /*handle*/) {
    g_orb.unadvertise_calls++;
    return 0;
}

int orb_subscribe_multi(const struct orb_metadata* /*meta*/, unsigned) {
    g_orb.subscribe_calls++;
    return g_orb.next_sub_handle++;
}
int orb_unsubscribe(int /*handle*/) {
    g_orb.unsubscribe_calls++;
    return 0;
}
int orb_copy(const struct orb_metadata* meta, int /*handle*/, void* buf) {
    g_orb.copy_calls++;
    if (!g_orb.pending || buf == nullptr || meta == nullptr) {
        return -1;
    }
    size_t n = meta->o_size;
    if (n > g_orb.pending_len) n = g_orb.pending_len;
    std::memcpy(buf, g_orb.pending_payload, n);
    g_orb.pending = false;
    return 0;
}
int orb_check(int /*handle*/, bool* updated) {
    g_orb.check_calls++;
    if (updated != nullptr) *updated = g_orb.pending;
    return 0;
}

// Push-wake ABI override. Strong symbols beat the weak default in
// callback_default.cpp at link time. The test driver stashes the
// (cb, arg) pair so it can fire the callback synthetically and
// verify subscriber.cpp's atomic flag latches.
struct PushWakeState {
    nros_orb_callback_t cb = nullptr;
    void* arg = nullptr;
    int last_handle = -1;
    int register_calls = 0;
    int unregister_calls = 0;
} g_push;

int nros_orb_register_callback(const struct orb_metadata* /*meta*/, uint8_t /*instance*/,
                               int handle, nros_orb_callback_t cb, void* arg) {
    g_push.register_calls++;
    g_push.cb = cb;
    g_push.arg = arg;
    g_push.last_handle = handle;
    return 0;
}

int nros_orb_unregister_callback(int handle) {
    g_push.unregister_calls++;
    if (g_push.last_handle == handle) {
        g_push.cb = nullptr;
        g_push.arg = nullptr;
        g_push.last_handle = -1;
    }
    return 0;
}

} // extern "C"

// The descriptor's `[rmw.facts] services` value: 1 for `true`, 0 for `false`,
// -1 when the descriptor states nothing (unknown), -2 when it cannot be read.
// A line scan, not a TOML parser: the smoke only needs the one key, and a
// descriptor the scan cannot read fails the check rather than passing it.
static int descriptor_services_fact(const char* path) {
    FILE* f = std::fopen(path, "r");
    if (f == nullptr) return -2;
    char line[512];
    bool in_facts = false;
    int fact = -1;
    while (std::fgets(line, sizeof line, f) != nullptr) {
        if (line[0] == '[') in_facts = std::strncmp(line, "[rmw.facts]", 11) == 0;
        if (!in_facts) continue;
        if (std::strncmp(line, "services", 8) == 0) {
            fact = std::strstr(line, "false") != nullptr  ? 0
                   : std::strstr(line, "true") != nullptr ? 1
                                                          : -2;
        }
    }
    std::fclose(f);
    return fact;
}

int main() {
    rmw_ret_t rc = nros_rmw_uorb_register();
    if (rc != NROS_RMW_RET_OK) {
        std::fprintf(stderr, "register returned %d, expected 0\n", rc);
        return 1;
    }
    if (g_stashed_vtable == nullptr) {
        std::fprintf(stderr, "vtable pointer not stashed\n");
        return 1;
    }
    // Spot-check: a few slots must be non-null. NULL is reserved for
    // optional event hooks; the lifecycle / data-plane slots must
    // resolve to real (stub-returning-UNSUPPORTED) functions.
    const auto* vt = g_stashed_vtable;
    if (vt->create_session == nullptr || vt->destroy_session == nullptr ||
        vt->create_publisher == nullptr || vt->create_subscription == nullptr) {
        std::fprintf(stderr, "required vtable slot is NULL\n");
        return 1;
    }
    // K.4.1 — open + close round-trip. uORB ignores the locator,
    // session mode, and domain id; the only validated state is
    // `backend_data` allocated by open and freed by close.
    rmw_session_t session{};
    rc = vt->create_session("/* ignored */", 0, 0, "test_module", nullptr, &session);
    if (rc != NROS_RMW_RET_OK) {
        std::fprintf(stderr, "open returned %d, expected OK\n", rc);
        return 1;
    }

    // Phase 376 W5/B1 — entities are created ON A NODE now. The node
    // carries its own identity plus the route to its session.
    rmw_node_t node{};
    node.name = session.node_name;
    node.namespace_ = session.namespace_;
    node.session = &session;
    if (session.backend_data == nullptr) {
        std::fprintf(stderr, "open did not populate backend_data\n");
        return 1;
    }
    // drive_io is a no-op for uORB (push-based delivery).
    rc = vt->drive_io(&session, 0);
    if (rc != NROS_RMW_RET_OK) {
        std::fprintf(stderr, "drive_io returned %d, expected OK\n", rc);
        return 1;
    }
    // The descriptor's `[rmw.facts] services = false` is MEASURED here, not
    // authored: configure refuses a node that would serve services (the stock
    // parameter services, lifecycle) on a backend stating it, so the fact must
    // be what the slots actually answer. Both slots, then the descriptor.
    {
        rmw_service_t srv{};
        rmw_client_t cli{};
        const rmw_service_type_support_t sts{"test::Srv", "H"};
        const rmw_ret_t s = vt->create_service(&node, &sts, "/svc", 0, nullptr, nullptr, &srv);
        const rmw_ret_t c = vt->create_client(&node, &sts, "/svc", 0, nullptr, nullptr, &cli);
        const bool serves = s != NROS_RMW_RET_UNSUPPORTED || c != NROS_RMW_RET_UNSUPPORTED;
        const int fact = descriptor_services_fact(NROS_RMW_UORB_DESCRIPTOR);
        if (serves || fact != 0) {
            std::fprintf(stderr,
                         "create_service returned %d and create_client %d (UNSUPPORTED is %d), "
                         "but %s states [rmw.facts] services as %d (0 = false, 1 = true, "
                         "-1 = absent, -2 = unreadable): the measured answer and the "
                         "descriptor disagree\n",
                         s, c, NROS_RMW_RET_UNSUPPORTED, NROS_RMW_UORB_DESCRIPTOR, fact);
            return 1;
        }
    }

    rc = vt->destroy_session(&session);
    if (rc != NROS_RMW_RET_OK) {
        std::fprintf(stderr, "close returned %d, expected OK\n", rc);
        return 1;
    }
    if (session.backend_data != nullptr) {
        std::fprintf(stderr, "close did not clear backend_data\n");
        return 1;
    }

    // -- K.4.2 / K.4.3 publisher path --
    //
    // Re-open the session for the publisher exercise (close above
    // freed the state).
    rc = vt->create_session("", 0, 0, "test_module", nullptr, &session);
    if (rc != NROS_RMW_RET_OK) {
        std::fprintf(stderr, "re-open returned %d\n", rc);
        return 1;
    }

    // Without a registered topic, create_publisher must reject with
    // TOPIC_NAME_INVALID — distinct from UNSUPPORTED.
    rmw_publisher_t pubp{};
    const rmw_message_type_support_t ts_1{"T", "H"};
    rc = vt->create_publisher(&node, &ts_1, "/unregistered", 0, nullptr, nullptr, &pubp);
    if (rc != NROS_RMW_RET_TOPIC_NAME_INVALID) {
        std::fprintf(
            stderr,
            "create_publisher on unregistered topic returned %d, expected TOPIC_NAME_INVALID\n",
            rc);
        return 1;
    }

    // Register a synthetic topic and create the publisher.
    static const struct orb_metadata kFakeMeta = {
        /*o_name           =*/"test_topic",
        /*o_size           =*/8,
        /*o_size_no_padding=*/8,
        /*message_hash      =*/0,
        /*o_id              =*/0,
        /*o_queue           =*/1,
    };
    nros_rmw_uorb_clear_registry();
    rc = nros_rmw_uorb_register_topic("/test_topic", "test::Msg", &kFakeMeta);
    if (rc != NROS_RMW_RET_OK) {
        std::fprintf(stderr, "register_topic returned %d\n", rc);
        return 1;
    }

    const rmw_message_type_support_t ts_2{"test::Msg", "H"};
    rc = vt->create_publisher(&node, &ts_2, "/test_topic", 0, nullptr, nullptr, &pubp);
    if (rc != NROS_RMW_RET_OK) {
        std::fprintf(stderr, "create_publisher returned %d, expected OK\n", rc);
        return 1;
    }
    if (pubp.backend_data == nullptr) {
        std::fprintf(stderr, "create_publisher did not populate backend_data\n");
        return 1;
    }

    // First publish must trigger lazy orb_advertise_multi.
    uint8_t payload[8] = {1, 2, 3, 4, 5, 6, 7, 8};
    rc = vt->publish(&pubp, rmw_byte_span_t{payload, sizeof(payload)});
    if (rc != NROS_RMW_RET_OK) {
        std::fprintf(stderr, "publish_raw[0] returned %d\n", rc);
        return 1;
    }
    if (g_orb.advertise_calls != 1) {
        std::fprintf(stderr, "expected 1 advertise call, got %d\n", g_orb.advertise_calls);
        return 1;
    }
    if (g_orb.publish_calls != 0) {
        std::fprintf(stderr,
                     "first publish must use advertise, not publish; got %d publish calls\n",
                     g_orb.publish_calls);
        return 1;
    }
    if (std::memcmp(g_orb.last_payload, payload, sizeof(payload)) != 0) {
        std::fprintf(stderr, "advertise did not propagate the payload\n");
        return 1;
    }

    // Subsequent publish must use orb_publish.
    payload[0] = 0xff;
    rc = vt->publish(&pubp, rmw_byte_span_t{payload, sizeof(payload)});
    if (rc != NROS_RMW_RET_OK) {
        std::fprintf(stderr, "publish_raw[1] returned %d\n", rc);
        return 1;
    }
    if (g_orb.publish_calls != 1) {
        std::fprintf(stderr, "expected 1 publish call, got %d\n", g_orb.publish_calls);
        return 1;
    }
    if (g_orb.last_payload[0] != 0xff) {
        std::fprintf(stderr, "publish payload mismatch\n");
        return 1;
    }

    // Short payload must reject with BUFFER_TOO_SMALL.
    rc = vt->publish(&pubp, rmw_byte_span_t{payload, sizeof(payload) - 1});
    if (rc != NROS_RMW_RET_BUFFER_TOO_SMALL) {
        std::fprintf(stderr, "short publish returned %d, expected BUFFER_TOO_SMALL\n", rc);
        return 1;
    }

    // destroy_publisher must unadvertise.
    vt->destroy_publisher(&pubp);
    if (g_orb.unadvertise_calls != 1) {
        std::fprintf(stderr, "expected 1 unadvertise call, got %d\n", g_orb.unadvertise_calls);
        return 1;
    }
    if (pubp.backend_data != nullptr) {
        std::fprintf(stderr, "destroy_publisher did not clear backend_data\n");
        return 1;
    }

    // -- K.4.2 subscriber path --
    //
    // Without a registered topic, create_subscription must reject
    // with TOPIC_NAME_INVALID.
    rmw_subscription_t subp{};
    const rmw_message_type_support_t ts_3{"T", "H"};
    rc = vt->create_subscription(&node, &ts_3, "/unregistered", 0, nullptr, nullptr, &subp);
    if (rc != NROS_RMW_RET_TOPIC_NAME_INVALID) {
        std::fprintf(
            stderr,
            "create_subscription on unregistered topic returned %d, expected TOPIC_NAME_INVALID\n",
            rc);
        return 1;
    }

    const rmw_message_type_support_t ts_4{"test::Msg", "H"};
    rc = vt->create_subscription(&node, &ts_4, "/test_topic", 0, nullptr, nullptr, &subp);
    if (rc != NROS_RMW_RET_OK) {
        std::fprintf(stderr, "create_subscription returned %d, expected OK\n", rc);
        return 1;
    }
    if (subp.backend_data == nullptr) {
        std::fprintf(stderr, "create_subscription did not populate backend_data\n");
        return 1;
    }
    if (g_orb.subscribe_calls != 1) {
        std::fprintf(stderr, "expected 1 subscribe call, got %d\n", g_orb.subscribe_calls);
        return 1;
    }
    // K.4.2-sub-push: subscriber_create must register a callback.
    if (g_push.register_calls != 1 || g_push.cb == nullptr) {
        std::fprintf(stderr, "expected 1 register_callback call with non-null cb, got %d / %p\n",
                     g_push.register_calls, (void*)g_push.cb);
        return 1;
    }

    // First take_serialized: the create-time `ready` pin makes us fall
    // through to orb_check even before the broker fires anything;
    // orb_check returns no-update, we re-arm. After re-arm,
    // has_data must short-circuit to 0 *without* an extra orb_check
    // syscall.
    uint8_t rxbuf[16] = {};
    // Phase 376 W3.b/W3.d step A — `take` reports a status; "nothing to take"
    // is `taken = false` with OK, so an empty queue and a FAILED take are no
    // longer the same observation.
    size_t n = 0;
    bool took = true;
    rc = uorb_test_take(vt, &subp, rxbuf, sizeof(rxbuf), &n, &took);
    if (rc != NROS_RMW_RET_OK || took) {
        std::fprintf(stderr, "take empty[0] rc=%d taken=%d, expected OK/false\n", (int)rc,
                     (int)took);
        return 1;
    }
    int check_after_first = g_orb.check_calls;
    // Fast-path check: with `ready` cleared by the re-arm above,
    // has_data must NOT call orb_check.
    bool has_empty = true;
    if (vt->has_data(&subp, &has_empty) != NROS_RMW_RET_OK || has_empty) {
        std::fprintf(stderr, "has_data on empty queue returned true\n");
        return 1;
    }
    if (g_orb.check_calls != check_after_first) {
        std::fprintf(stderr, "has_data fast-path missed: orb_check called %d times, expected %d\n",
                     g_orb.check_calls, check_after_first);
        return 1;
    }
    took = true;
    rc = uorb_test_take(vt, &subp, rxbuf, sizeof(rxbuf), &n, &took);
    if (rc != NROS_RMW_RET_OK || took) {
        std::fprintf(stderr, "take empty[1] rc=%d taken=%d, expected OK/false\n", (int)rc,
                     (int)took);
        return 1;
    }
    if (g_orb.check_calls != check_after_first) {
        std::fprintf(stderr, "take fast-path missed: orb_check called %d times, expected %d\n",
                     g_orb.check_calls, check_after_first);
        return 1;
    }

    // Broker fires the callback → ready flips → next poll goes
    // through to orb_check.
    g_push.cb(g_push.arg);

    // Stage a sample and drain.
    g_orb.pending = true;
    g_orb.pending_len = kFakeMeta.o_size;
    for (size_t i = 0; i < kFakeMeta.o_size; ++i) {
        g_orb.pending_payload[i] = static_cast<uint8_t>(0xA0 + i);
    }
    bool has_pending = false;
    if (vt->has_data(&subp, &has_pending) != NROS_RMW_RET_OK || !has_pending) {
        std::fprintf(stderr, "has_data with pending returned false\n");
        return 1;
    }
    rc = uorb_test_take(vt, &subp, rxbuf, sizeof(rxbuf), &n, &took);
    if (rc != NROS_RMW_RET_OK || !took || n != static_cast<size_t>(kFakeMeta.o_size)) {
        std::fprintf(stderr, "take returned rc=%d taken=%d %zu bytes, expected %u\n", (int)rc,
                     (int)took, n, kFakeMeta.o_size);
        return 1;
    }
    for (size_t i = 0; i < kFakeMeta.o_size; ++i) {
        if (rxbuf[i] != static_cast<uint8_t>(0xA0 + i)) {
            std::fprintf(stderr, "rxbuf[%zu] = 0x%02x, expected 0x%02x\n", i, rxbuf[i],
                         0xA0 + (int)i);
            return 1;
        }
    }

    // Short buffer rejects without draining. Re-stage sample +
    // fire callback (push-wake builds need both: the pending flag
    // tells orb_check there's data, and the callback flips
    // SubscriberState::ready so the fast-path doesn't short-
    // circuit).
    g_orb.pending = true;
    g_orb.pending_len = kFakeMeta.o_size;
    g_push.cb(g_push.arg);
    rc = uorb_test_take(vt, &subp, rxbuf, /*too small*/ 4, &n, &took);
    if (rc != NROS_RMW_RET_BUFFER_TOO_SMALL) {
        std::fprintf(stderr, "short take returned %d, expected BUFFER_TOO_SMALL\n", (int)rc);
        return 1;
    }
    // Issue 1612 — the refusal names the size the retry needs (`o_size`), not
    // only that 4 bytes were too few. `uorb_test_take` starts `len` at 0, which
    // is NROS_RMW_TAKE_LEN_UNKNOWN, so a backend that forgot reads as 0.
    if (n != static_cast<size_t>(kFakeMeta.o_size)) {
        std::fprintf(stderr, "short take reported len %zu, the sample needs %u\n", n,
                     kFakeMeta.o_size);
        return 1;
    }
    if (!g_orb.pending) {
        std::fprintf(stderr, "short take drained the queue (should not)\n");
        return 1;
    }
    // Retry with full buffer drains.
    rc = uorb_test_take(vt, &subp, rxbuf, sizeof(rxbuf), &n, &took);
    if (rc != NROS_RMW_RET_OK || !took || n != static_cast<size_t>(kFakeMeta.o_size)) {
        std::fprintf(stderr, "retry take returned rc=%d taken=%d %zu bytes, expected %u\n", (int)rc,
                     (int)took, n, kFakeMeta.o_size);
        return 1;
    }

    vt->destroy_subscription(&subp);
    if (g_orb.unsubscribe_calls != 1) {
        std::fprintf(stderr, "expected 1 unsubscribe call, got %d\n", g_orb.unsubscribe_calls);
        return 1;
    }
    if (g_push.unregister_calls != 1) {
        std::fprintf(stderr, "expected 1 unregister_callback call, got %d\n",
                     g_push.unregister_calls);
        return 1;
    }
    if (subp.backend_data != nullptr) {
        std::fprintf(stderr, "destroy_subscription did not clear backend_data\n");
        return 1;
    }

    vt->destroy_session(&session);

    // Null-arg rejection on open.
    rc = vt->create_session(nullptr, 0, 0, nullptr, nullptr, nullptr);
    if (rc != NROS_RMW_RET_INVALID_ARGUMENT) {
        std::fprintf(stderr, "open(null out) returned %d, expected INVALID_ARGUMENT\n", rc);
        return 1;
    }

    std::printf("[OK] nros_rmw_uorb K.4.0–K.4.3 (pub + sub) passes\n");
    return 0;
}
