// Two C++ publishers on a live zenoh session, and the two upstream-shaped
// accessors ported code calls on them (GitHub #7388, after #7374):
//
//   - `size_t get_subscription_count() const`, the zero-argument form, read
//     from the graph of the executor the node was created on;
//   - `const rmw_gid_t& get_gid() const`, beside the buffer form
//     `get_gid(uint8_t (&)[24])`.
//
// The compile-time call-site probes link the stub RMW, which has no graph and
// a topic-derived gid, so neither accessor had answered from a real backend.
// Here a router and a second process (the int32 sink, subscribing to ONE of
// the two topics) supply both.
//
// Output the test keys on (prefix `pub-graph-gid-probe-cpp:`):
//   `GID pub=<name> upstream=<hex> identifier=<null|text> buffer=<hex> buffer_rc=<n>`
//                                    -- once per publisher, at start
//   `READY`                          -- both publishers created, gids printed
//   `COUNT listened=<n> unlistened=<n>`
//                                    -- the first reading, then each change
//   `DONE`                           -- run time elapsed
//
// With `PG_CONTROL=1` it instead reads the zero-argument count of a publisher
// that was never created -- the fallback path, which answers 1 and logs once --
// prints `CONTROL count=<n>` and exits. That is the test's evidence that the
// fallback log line reaches the output it checks for that line's absence.

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include <rclcpp/rclcpp.hpp>

#include "std_msgs.hpp"

namespace {

constexpr const char* kPrefix = "pub-graph-gid-probe-cpp:";
// The sink subscribes to this one; nothing subscribes to the other.
constexpr const char* kListenedTopic = "/pg_listened";
constexpr const char* kUnlistenedTopic = "/pg_unlistened";

using Pub = rclcpp::Publisher<std_msgs::msg::Int32>;
static_assert(Pub::GID_SIZE <= RMW_GID_STORAGE_SIZE, "the buffer form fits rmw_gid_t::data");

uint64_t env_u64(const char* key, uint64_t fallback) {
    const char* v = getenv(key);
    if (v == nullptr || *v == '\0') return fallback;
    char* end = nullptr;
    unsigned long long parsed = strtoull(v, &end, 10);
    return (end == v) ? fallback : static_cast<uint64_t>(parsed);
}

uint64_t monotonic_ms() {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return static_cast<uint64_t>(ts.tv_sec) * 1000ull +
           static_cast<uint64_t>(ts.tv_nsec) / 1000000ull;
}

void hex(const uint8_t* bytes, size_t n, char* out) {
    static const char kDigits[] = "0123456789abcdef";
    for (size_t i = 0; i < n; ++i) {
        out[2 * i] = kDigits[bytes[i] >> 4];
        out[2 * i + 1] = kDigits[bytes[i] & 0xf];
    }
    out[2 * n] = '\0';
}

// Both forms of the gid, as the test compares them: the upstream reference's
// bytes and identifier, and the buffer form's bytes and verdict. The
// reference's bytes are printed over the buffer form's width, the bytes the
// buffer form can be compared with.
void report_gid(const char* name, const Pub& pub) {
    const rmw_gid_t& upstream = pub.get_gid();
    uint8_t buf[Pub::GID_SIZE] = {};
    const rclcpp::Result rc = pub.get_gid(buf);
    char upstream_hex[2 * Pub::GID_SIZE + 1];
    char buffer_hex[2 * Pub::GID_SIZE + 1];
    hex(upstream.data, Pub::GID_SIZE, upstream_hex);
    hex(buf, Pub::GID_SIZE, buffer_hex);
    printf("%s GID pub=%s upstream=%s identifier=%s buffer=%s buffer_rc=%d\n", kPrefix, name,
           upstream_hex,
           upstream.implementation_identifier == nullptr ? "null"
                                                         : upstream.implementation_identifier,
           buffer_hex, rc.raw());
}

} // namespace

int main(int argc, char** argv) {
    (void)argc;
    (void)argv;
    setvbuf(stdout, nullptr, _IOLBF, 0);

    const uint64_t run_ms = env_u64("PG_RUN_MS", 30000);
    const uint64_t poll_ms = env_u64("PG_POLL_MS", 100);

    RCLCPP_TRY_RET(rclcpp::init_in(), 1);

    if (env_u64("PG_CONTROL", 0) != 0) {
        // Never created, so it has no executor and no graph.
        Pub never_created;
        const size_t n = never_created.get_subscription_count();
        printf("%s CONTROL count=%zu\n", kPrefix, n);
        rclcpp::shutdown();
        return 0;
    }

    rclcpp::Node node;
    RCLCPP_TRY_RET(rclcpp::create_node(node, "probe", "/pg"), 1);
    Pub listened;
    Pub unlistened;
    RCLCPP_TRY_RET(node.create_publisher(listened, kListenedTopic), 1);
    RCLCPP_TRY_RET(node.create_publisher(unlistened, kUnlistenedTopic), 1);

    report_gid("listened", listened);
    report_gid("unlistened", unlistened);
    printf("%s READY\n", kPrefix);

    const uint64_t started = monotonic_ms();
    uint64_t last_poll = 0;
    bool have_reading = false;
    size_t last_listened = 0;
    size_t last_unlistened = 0;
    while (monotonic_ms() - started < run_ms) {
        rclcpp::spin_once(20);
        const uint64_t now = monotonic_ms();
        if (have_reading && now - last_poll < poll_ms) continue;
        last_poll = now;

        const size_t n_listened = listened.get_subscription_count();
        const size_t n_unlistened = unlistened.get_subscription_count();
        if (!have_reading || n_listened != last_listened || n_unlistened != last_unlistened) {
            have_reading = true;
            last_listened = n_listened;
            last_unlistened = n_unlistened;
            printf("%s COUNT listened=%zu unlistened=%zu\n", kPrefix, n_listened, n_unlistened);
        }
    }
    printf("%s DONE\n", kPrefix);
    rclcpp::shutdown();
    return 0;
}
