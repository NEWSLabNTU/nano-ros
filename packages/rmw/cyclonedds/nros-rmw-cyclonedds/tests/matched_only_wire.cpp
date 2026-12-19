// RFC-0125 D2 (phase-563 W2) — a Cyclone DDS image is matched-only on the
// wire by construction: a writer with no matched remote reader sends no DATA,
// and a reader in the same participant still receives every sample.
//
// This proves it rather than citing it (vendored Cyclone 0.10.5,
// q_transmit.c, the `addrset_empty (wr->as)` branch). The evidence is
// Cyclone's own trace, written by the image under a test-only
// `CYCLONEDDS_URI`:
//
//   * `write_sample <guid> #<seq>: ... rt/<topic>/...` — one line per sample
//     the writer took, which names the writer's GUID and proves the trace is
//     live and the writes happened (so a zero below is not vacuous);
//   * `xpack_addmsg ... data(<guid>:#<seq>/<frag>)` — one line per DATA
//     submessage queued for the NETWORK. Discovery traffic (SPDP/SEDP, and
//     the graph's `ros_discovery_info`) is written by other GUIDs, so
//     filtering on this writer's GUID counts this topic's DATA and nothing
//     else.
//
// Phase 1, no remote reader: N samples, every one taken by the same-image
// subscription, N `write_sample` lines, ZERO DATA submessages.
// Phase 2, the control: a reader in ANOTHER PROCESS subscribes; the same
// counter then reads non-zero, and the remote reader receives. Its first
// sample's delay after it subscribed is printed, the evidence RFC-0125
// Decision 1 asks for before the default changes.

#include <chrono>
#include <cinttypes>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <string>
#include <sys/wait.h>
#include <thread>
#include <unistd.h>

#include "nros/rmw_ret.h"
#include "nros/rmw_vtable.h"
#include "nros_rmw_cyclonedds.h"
#include "nros_test_domain.h"

namespace {

const nros_rmw_vtable_t* g_vt = nullptr;

constexpr const char* kTopic = "rt/matched_only_wire";
constexpr const char* kType = "nros_test::msg::TestString";
constexpr int kSamples = 50;
// What the remote reader reports when nothing arrived within its window.
constexpr int64_t kNothingReceived = -1;

using Clock = std::chrono::steady_clock;

/// CDR of `TestString { data = text }`.
size_t make_cdr(uint8_t* out, size_t cap, const char* text) {
    const size_t n = std::strlen(text) + 1;
    if (8 + n > cap) return 0;
    const uint8_t head[8] = {0x00,
                             0x01,
                             0x00,
                             0x00,
                             static_cast<uint8_t>(n & 0xff),
                             static_cast<uint8_t>((n >> 8) & 0xff),
                             static_cast<uint8_t>((n >> 16) & 0xff),
                             static_cast<uint8_t>((n >> 24) & 0xff)};
    std::memcpy(out, head, 8);
    std::memcpy(out + 8, text, n);
    return 8 + n;
}

struct Endpoint {
    rmw_session_t session{};
    rmw_node_t node{};
};

bool open_endpoint(Endpoint& e, const char* name, uint32_t domain) {
    e.session.node_name = name;
    e.session.namespace_ = "/";
    if (g_vt->create_session(nullptr, 0, domain, name, nullptr, &e.session) != NROS_RMW_RET_OK) {
        return false;
    }
    e.node.name = name;
    e.node.namespace_ = "/";
    e.node.session = &e.session;
    return true;
}

bool make_sub(Endpoint& e, rmw_subscription_t& sub) {
    rmw_qos_profile_t qos = NROS_RMW_QOS_PROFILE_DEFAULT;
    sub.topic_name = kTopic;
    sub.type_name = kType;
    sub.qos = qos;
    const rmw_message_type_support_t ts{kType, ""};
    return g_vt->create_subscription(&e.node, &ts, kTopic, 99, &qos, nullptr, &sub) ==
           NROS_RMW_RET_OK;
}

/// Take one sample within `ms`, spinning the session.
bool take_within(Endpoint& e, rmw_subscription_t& sub, int ms) {
    const auto until = Clock::now() + std::chrono::milliseconds(ms);
    uint8_t buf[128];
    while (Clock::now() < until) {
        size_t n = 0;
        bool took = false;
        if (nros_test_take(g_vt, &sub, buf, sizeof(buf), &n, &took) == NROS_RMW_RET_OK && took) {
            return true;
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(2));
    }
    return false;
}

/// The remote reader: its own process, its own participant. Waits for a byte
/// on `go`, subscribes, and writes the ms from subscribing to its first
/// sample on `result` (-1 when nothing arrived within 15 s).
[[noreturn]] void remote_reader(int go, int result, uint32_t domain) {
    char c = 0;
    if (read(go, &c, 1) != 1) _exit(20);
    if (nros_rmw_cyclonedds_register() != NROS_RMW_RET_OK || g_vt == nullptr) _exit(21);
    Endpoint e;
    if (!open_endpoint(e, "matched_only_wire_remote", domain)) _exit(22);
    rmw_subscription_t sub{};
    if (!make_sub(e, sub)) _exit(23);
    const auto t0 = Clock::now();
    int64_t ms = kNothingReceived;
    if (take_within(e, sub, 15000)) {
        ms = std::chrono::duration_cast<std::chrono::milliseconds>(Clock::now() - t0).count();
    }
    (void)write(result, &ms, sizeof(ms));
    g_vt->destroy_subscription(&sub);
    (void)g_vt->destroy_session(&e.session);
    _exit(0);
}

/// This writer's GUID as Cyclone's trace prints it, from the first
/// `write_sample` line naming the topic; empty when none is there yet.
std::string writer_guid(const std::string& trace) {
    std::ifstream in(trace);
    std::string line;
    while (std::getline(in, line)) {
        const auto at = line.find("write_sample ");
        if (at == std::string::npos || line.find(kTopic) == std::string::npos) continue;
        const auto start = at + std::strlen("write_sample ");
        const auto end = line.find(' ', start);
        if (end != std::string::npos) return line.substr(start, end - start);
    }
    return {};
}

/// Lines of `trace` containing `needle`.
int count_lines(const std::string& trace, const std::string& needle) {
    std::ifstream in(trace);
    std::string line;
    int n = 0;
    while (std::getline(in, line)) {
        if (line.find(needle) != std::string::npos) n++;
    }
    return n;
}

} // namespace

extern "C" rmw_ret_t nros_rmw_cffi_register_named(const char* /*name*/,
                                                  const nros_rmw_vtable_t* vt) {
    g_vt = vt;
    return NROS_RMW_RET_OK;
}

int main() {
    const uint32_t domain = nros_test_domain(99);

    // The remote reader is forked before any DDS state exists in this
    // process, so the child starts clean and does not inherit the trace.
    int go[2];
    int result[2];
    if (pipe(go) != 0 || pipe(result) != 0) return 1;
    const pid_t child = fork();
    if (child < 0) return 1;
    if (child == 0) {
        close(go[1]);
        close(result[0]);
        remote_reader(go[0], result[1], domain);
    }
    close(go[0]);
    close(result[1]);
    auto fail = [&](int code, const char* what) {
        std::fprintf(stderr, "matched_only_wire: %s\n", what);
        kill(child, SIGKILL);
        waitpid(child, nullptr, 0);
        return code;
    };

    char trace_path[] = "/tmp/nros_matched_only_wire_XXXXXX";
    const int fd = mkstemp(trace_path);
    if (fd < 0) return fail(2, "mkstemp");
    close(fd);
    const std::string trace = trace_path;
    const std::string uri = "<CycloneDDS><Domain id=\"any\"><Tracing><Category>trace</Category>"
                            "<OutputFile>" +
                            trace + "</OutputFile></Tracing></Domain></CycloneDDS>";
    setenv("CYCLONEDDS_URI", uri.c_str(), 1);

    if (nros_rmw_cyclonedds_register() != NROS_RMW_RET_OK || g_vt == nullptr) {
        return fail(3, "register failed");
    }
    Endpoint image;
    if (!open_endpoint(image, "matched_only_wire_image", domain)) {
        return fail(4, "open failed");
    }
    rmw_qos_profile_t qos = NROS_RMW_QOS_PROFILE_DEFAULT;
    rmw_publisher_t pub{};
    pub.topic_name = kTopic;
    pub.type_name = kType;
    pub.qos = qos;
    const rmw_message_type_support_t ts{kType, ""};
    if (g_vt->create_publisher(&image.node, &ts, kTopic, 99, &qos, nullptr, &pub) !=
        NROS_RMW_RET_OK) {
        return fail(5, "create_publisher failed");
    }
    rmw_subscription_t local{};
    if (!make_sub(image, local)) return fail(6, "create_subscription failed");
    std::this_thread::sleep_for(std::chrono::milliseconds(500));

    // Phase 1 — no remote reader.
    uint8_t cdr[64];
    for (int i = 0; i < kSamples; ++i) {
        char text[32];
        std::snprintf(text, sizeof(text), "local %d", i);
        const size_t len = make_cdr(cdr, sizeof(cdr), text);
        if (g_vt->publish(&pub, rmw_byte_span_t{cdr, len}) != NROS_RMW_RET_OK) {
            return fail(7, "publish failed");
        }
        if (!take_within(image, local, 2000)) {
            return fail(8, "a sample never reached the same-image subscription");
        }
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(500));
    const std::string guid = writer_guid(trace);
    if (guid.empty()) {
        return fail(9, "the trace names no write_sample on the topic: is tracing live?");
    }
    const int writes = count_lines(trace, "write_sample " + guid + " ");
    const int unmatched = count_lines(trace, "data(" + guid + ":");
    std::printf("[matched-only] cyclone: %d samples, %d write_sample, %d DATA submessages "
                "with no remote reader (writer %s)\n",
                kSamples, writes, unmatched, guid.c_str());
    if (writes < kSamples) {
        return fail(10, "fewer write_sample lines than samples: the trace cannot vouch for a zero");
    }
    if (unmatched != 0) {
        return fail(11, "DATA went to the network with no remote reader matched");
    }

    // Phase 2, the control — a reader in another process.
    const char g = 1;
    if (write(go[1], &g, 1) != 1) return fail(12, "signal the remote reader");
    int64_t first_ms = kNothingReceived;
    bool reported = false;
    for (int i = 0; i < 1500 && !reported; ++i) {
        char text[32];
        std::snprintf(text, sizeof(text), "remote %d", i);
        const size_t len = make_cdr(cdr, sizeof(cdr), text);
        (void)g_vt->publish(&pub, rmw_byte_span_t{cdr, len});
        (void)take_within(image, local, 10);
        struct timeval tv {
            0, 0
        };
        fd_set rd;
        FD_ZERO(&rd);
        FD_SET(result[0], &rd);
        if (select(result[0] + 1, &rd, nullptr, nullptr, &tv) > 0) {
            reported = read(result[0], &first_ms, sizeof(first_ms)) == sizeof(first_ms);
        }
    }
    int status = 0;
    waitpid(child, &status, 0);
    auto fail_reaped = [&](int code, const char* what) {
        std::fprintf(stderr, "matched_only_wire: %s\n", what);
        return code;
    };
    std::this_thread::sleep_for(std::chrono::milliseconds(200));
    const int matched = count_lines(trace, "data(" + guid + ":");
    std::printf("[matched-only] cyclone: first remote sample %" PRId64
                " ms after the remote reader subscribed; %d DATA submessages after it matched\n",
                first_ms, matched);
    if (!reported || first_ms == kNothingReceived) {
        return fail_reaped(13, "the remote reader received nothing within 15 s");
    }
    if (matched == 0) {
        return fail_reaped(14, "the remote reader received, yet the trace counted no DATA: the "
                               "counter is blind, so phase 1's zero proves nothing");
    }

    g_vt->destroy_subscription(&local);
    g_vt->destroy_publisher(&pub);
    (void)g_vt->destroy_session(&image.session);
    std::remove(trace_path);
    std::printf("OK\n");
    return 0;
}
