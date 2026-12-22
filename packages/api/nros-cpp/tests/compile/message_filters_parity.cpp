// message_filters on a board image pairs exactly what upstream pairs.
//
// ONE source, built twice by `just check message-filters`:
//   - against upstream message_filters 4.3.20 from the store (NROS_MF_UPSTREAM),
//     on a Linux image;
//   - against nano-ros's board headers (the board configuration, on the host).
// Both feed the same generated message stream (jitter, drops, bursts past the
// queue, out-of-order arrivals, exact-stamp runs) to five synchronizers and
// print every paired set; the lane requires the two outputs to be identical.
//
// The board build also counts every heap call while the stream is fed (none
// may happen: each message is copied into the synchronizer's block), and, in
// its other modes, checks the setup-time refusals a board image logs.

#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>

#ifdef NROS_MF_UPSTREAM
#include <memory>
#endif

#include <message_filters/pass_through.h>
#include <message_filters/sync_policies/approximate_time.h>
#include <message_filters/sync_policies/exact_time.h>
#include <message_filters/synchronizer.h>
#include <message_filters/time_synchronizer.h>
#ifndef NROS_MF_UPSTREAM
#include <message_filters/subscriber.h>
#include <message_filters/detail/board.hpp>
#endif

#include "rclc/log.h"

// No session is opened, so no RMW backend is registered; the C API still names
// the hook a real image defines.
extern "C" void nros_app_register_backends(void);
extern "C" void nros_app_register_backends(void) {}

// ---- Three stamped message types, shaped as generated ones are -------------
namespace mf_test {
struct Stamp {
    int32_t sec = 0;
    uint32_t nanosec = 0;
};
struct Header {
    Stamp stamp;
    char frame_id[16] = {};
};
#define NROS_MF_TEST_MSG(Name, Field)                                                              \
    struct Name {                                                                                  \
        Header header;                                                                             \
        int32_t Field = 0;                                                                         \
        using nros_derived_size_bounds = void;                                                     \
        static constexpr size_t TX_MAX_SERIALIZED_SIZE = 64;                                       \
        static constexpr size_t RX_MAX_SERIALIZED_SIZE = 64;                                       \
        static constexpr size_t SERIALIZED_SIZE_MAX = 64;                                          \
        static constexpr const char* TYPE_NAME = "mf_test::msg::dds_::" #Name "_";                 \
        static constexpr const char* TYPE_HASH = "RIHS01_stub_mf_test_" #Name;                     \
        static int ffi_publish(void*, const void*) {                                               \
            return 0;                                                                              \
        }                                                                                          \
        static int ffi_serialize(const void*, uint8_t*, size_t, size_t*) {                         \
            return -1;                                                                             \
        }                                                                                          \
        static int ffi_deserialize(const uint8_t*, size_t, void*) {                                \
            return 0;                                                                              \
        }                                                                                          \
    }
NROS_MF_TEST_MSG(Temperature, value);
NROS_MF_TEST_MSG(Pressure, value);
NROS_MF_TEST_MSG(Light, value);
#ifdef NROS_MF_TEST_UNBOUNDED
// Marked as generated, with no bound stated: an unbounded string or sequence.
struct Unbounded {
    Header header;
    using nros_derived_size_bounds = void;
    static constexpr const char* TYPE_NAME = "mf_test::msg::dds_::Unbounded_";
};
#endif
} // namespace mf_test

using mf_test::Light;
using mf_test::Pressure;
using mf_test::Temperature;

// ---- the heap, counted (board build) ---------------------------------------
#ifndef NROS_MF_UPSTREAM
extern "C" {
void* __real_malloc(size_t);
void* __real_calloc(size_t, size_t);
void* __real_realloc(void*, size_t);
void __real_free(void*);
static int g_counting = 0;
static long g_heap_calls = 0;
void* __wrap_malloc(size_t n) {
    g_heap_calls += g_counting;
    return __real_malloc(n);
}
void* __wrap_calloc(size_t a, size_t b) {
    g_heap_calls += g_counting;
    return __real_calloc(a, b);
}
void* __wrap_realloc(void* p, size_t n) {
    g_heap_calls += g_counting;
    return __real_realloc(p, n);
}
void __wrap_free(void* p) {
    g_heap_calls += g_counting && p != nullptr;
    __real_free(p);
}
}
// operator new reaches malloc inside the shared libstdc++, where --wrap does
// not, so it is counted here.
#include <new>
void* operator new(size_t n) {
    g_heap_calls += g_counting;
    void* p = __real_malloc(n ? n : 1);
    if (p == nullptr) {
        std::abort();
    }
    return p;
}
void* operator new[](size_t n) {
    return operator new(n);
}
void operator delete(void* p) noexcept {
    g_heap_calls += g_counting && p != nullptr;
    __real_free(p);
}
void operator delete[](void* p) noexcept {
    operator delete(p);
}
void operator delete(void* p, size_t) noexcept {
    operator delete(p);
}
void operator delete[](void* p, size_t) noexcept {
    operator delete(p);
}
#endif

// ---- the output, kept in a fixed buffer so printing allocates nothing ------
namespace {
char g_out[1 << 20];
size_t g_out_len = 0;
void out(const char* fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    const int n = std::vsnprintf(g_out + g_out_len, sizeof(g_out) - g_out_len, fmt, ap);
    va_end(ap);
    if (n > 0) {
        g_out_len += static_cast<size_t>(n);
    }
}

#ifdef NROS_MF_UPSTREAM
template <class M> using Ref = std::shared_ptr<const M>;
template <class M> const M& msg(const Ref<M>& r) {
    return *r;
}
#else
template <class M> using Ref = M;
template <class M> const M& msg(const M& r) {
    return r;
}
#endif

void stamp_out(const mf_test::Header& h) {
    out(" %d.%09u", static_cast<int>(h.stamp.sec), static_cast<unsigned>(h.stamp.nanosec));
}

struct Printer {
    const char* name;
    void two(const Ref<Temperature>& a, const Ref<Pressure>& b) {
        out("%s", name);
        stamp_out(msg(a).header);
        stamp_out(msg(b).header);
        out("\n");
    }
    void three(const Ref<Temperature>& a, const Ref<Pressure>& b, const Ref<Light>& c) {
        out("%s", name);
        stamp_out(msg(a).header);
        stamp_out(msg(b).header);
        stamp_out(msg(c).header);
        out("\n");
    }
};

// ---- the stream ------------------------------------------------------------
struct Event {
    int input;
    int32_t sec;
    uint32_t nanosec;
    int64_t arrival;
};
constexpr int kMaxEvents = 4096;
Event g_events[kMaxEvents];
int g_nevents = 0;

uint64_t g_rng = 0;
uint32_t rnd() {
    g_rng = g_rng * 6364136223846793005ULL + 1442695040888963407ULL;
    return static_cast<uint32_t>(g_rng >> 33);
}

/// Three inputs at 10, 10 and 20 Hz over ~12 s: a jittered stamp most of the
/// time and an exact tick otherwise, 8% drops, a random delivery latency (so
/// inputs interleave out of stamp order), the occasional swap of two messages
/// of one input, and bursts that outrun a queue of 3.
void generate(uint64_t seed) {
    g_rng = seed;
    g_nevents = 0;
    const int64_t period[3] = {100000000, 100000000, 50000000};
    for (int input = 0; input < 3; ++input) {
        int64_t t = 1000000000LL + static_cast<int64_t>(rnd() % 20000000);
        for (int k = 0; k < 120 * (input == 2 ? 2 : 1) && g_nevents < kMaxEvents; ++k) {
            t += period[input];
            if (rnd() % 100 < 8) {
                continue;
            }
            int64_t stamp = (t / 10000000) * 10000000;
            if (rnd() % 100 < 60) {
                stamp += static_cast<int64_t>(rnd() % 16000000) - 8000000;
            }
            int64_t arrival = stamp + 1000000 + static_cast<int64_t>(rnd() % 30000000);
            if (rnd() % 100 < 4) {
                arrival += 150000000; // a late one, overtaken by the next
            }
            const int burst = (rnd() % 100 < 3) ? 5 : 1;
            for (int b = 0; b < burst && g_nevents < kMaxEvents; ++b) {
                const int64_t s = stamp + b * 1000000;
                g_events[g_nevents++] = Event{input, static_cast<int32_t>(s / 1000000000),
                                              static_cast<uint32_t>(s % 1000000000), arrival + b};
            }
        }
    }
    // Deliver in arrival order (insertion sort keeps it stable and heap-free).
    for (int i = 1; i < g_nevents; ++i) {
        Event e = g_events[i];
        int j = i - 1;
        while (j >= 0 && g_events[j].arrival > e.arrival) {
            g_events[j + 1] = g_events[j];
            --j;
        }
        g_events[j + 1] = e;
    }
}

template <class M> Ref<M> make(const Event& e, int value) {
#ifdef NROS_MF_UPSTREAM
    auto m = std::make_shared<M>();
    m->header.stamp.sec = e.sec;
    m->header.stamp.nanosec = e.nanosec;
    m->value = value;
    return m;
#else
    M m;
    m.header.stamp.sec = e.sec;
    m.header.stamp.nanosec = e.nanosec;
    m.value = value;
    return m;
#endif
}

using Approx2 = message_filters::sync_policies::ApproximateTime<Temperature, Pressure>;
using Approx3 = message_filters::sync_policies::ApproximateTime<Temperature, Pressure, Light>;
using Exact2 = message_filters::sync_policies::ExactTime<Temperature, Pressure>;

/// One set of inputs and the five synchronizers on them. Static: a board
/// synchronizer carries its block inside it, so it must never be a local.
struct Rig {
    message_filters::PassThrough<Temperature> a1, a2, a3, a4, a5;
    message_filters::PassThrough<Pressure> b1, b2, b3, b4, b5;
    message_filters::PassThrough<Light> c3;
    Printer p1{"approx"}, p2{"approx-tuned"}, p3{"approx3"}, p4{"exact"}, p5{"tsync"};
    message_filters::Synchronizer<Approx2> s1{Approx2(10), a1, b1};
    message_filters::Synchronizer<Approx2> s2{Approx2(3), a2, b2};
    message_filters::Synchronizer<Approx3> s3{Approx3(10), a3, b3, c3};
    message_filters::Synchronizer<Exact2> s4{Exact2(10), a4, b4};
    message_filters::TimeSynchronizer<Temperature, Pressure> s5{a5, b5, 5};

    Rig() {
        s2.getPolicy()->setAgePenalty(0.5);
        s2.getPolicy()->setMaxIntervalDuration(rclcpp::Duration(0, 30000000));
        s3.getPolicy()->setInterMessageLowerBound(0, rclcpp::Duration(0, 90000000));
        s1.registerCallback(&Printer::two, &p1);
        s2.registerCallback(&Printer::two, &p2);
        s3.registerCallback(&Printer::three, &p3);
        s4.registerCallback(&Printer::two, &p4);
        s5.registerCallback(&Printer::two, &p5);
    }

    void feed(const Event& e, int value) {
        if (e.input == 0) {
            auto m = make<Temperature>(e, value);
            a1.add(m);
            a2.add(m);
            a3.add(m);
            a4.add(m);
            a5.add(m);
        } else if (e.input == 1) {
            auto m = make<Pressure>(e, value);
            b1.add(m);
            b2.add(m);
            b3.add(m);
            b4.add(m);
            b5.add(m);
        } else {
            c3.add(make<Light>(e, value));
        }
    }
};

#ifndef NROS_MF_UPSTREAM
// ---- the board refusals, read back through the log -------------------------
int g_errors = 0;
char g_last_error[512];
void record(void*, rcl_log_severity_t severity, const char*, size_t, const char* message,
            size_t message_len, const char*, size_t, uint32_t, uint64_t) {
    if (severity == RCLC_LOG_SEVERITY_ERROR) {
        ++g_errors;
        const size_t n =
            message_len < sizeof(g_last_error) - 1 ? message_len : sizeof(g_last_error) - 1;
        std::memcpy(g_last_error, message, n);
        g_last_error[n] = '\0';
    }
}

int g_fail = 0;
void expect(bool ok, const char* what) {
    if (!ok) {
        std::fprintf(stderr, "FAIL: %s\n", what);
        ++g_fail;
    }
}

int pairs_seen = 0;
void count_pair(const Temperature&, const Pressure&) {
    ++pairs_seen;
}

/// A synchronizer given more than NROS_MESSAGE_FILTERS_QUEUE_SIZE logs one
/// error naming its input types and both numbers, then pairs nothing.
int over_queue() {
    expect(rclc_log_add_sink(&record, nullptr), "a log sink is installed");
    static message_filters::PassThrough<Temperature> a;
    static message_filters::PassThrough<Pressure> b;
    static message_filters::Synchronizer<Approx2> s(Approx2(NROS_MESSAGE_FILTERS_QUEUE_SIZE + 1), a,
                                                    b);
    s.registerCallback(&count_pair);
    for (int i = 0; i < 20; ++i) {
        Event e{0, 1, static_cast<uint32_t>(i) * 1000u, 0};
        a.add(make<Temperature>(e, i));
        b.add(make<Pressure>(e, i));
    }
    char want[64];
    std::snprintf(want, sizeof(want), "queue_size %d is", NROS_MESSAGE_FILTERS_QUEUE_SIZE + 1);
    expect(g_errors == 1, "exactly one error is logged");
    expect(std::strstr(g_last_error, want) != nullptr, "the error names the queue_size given");
    expect(std::strstr(g_last_error, "mf_test::msg::dds_::Temperature_") != nullptr &&
               std::strstr(g_last_error, "mf_test::msg::dds_::Pressure_") != nullptr,
           "the error names the input types");
    expect(std::strstr(g_last_error, "NROS_MESSAGE_FILTERS_QUEUE_SIZE") != nullptr,
           "the error names the knob");
    expect(pairs_seen == 0, "the refused synchronizer pairs nothing");
    std::printf("over-queue: %s\n", g_last_error);
    return g_fail ? 1 : 0;
}

/// ExactTime's queue_size 0 is upstream's "unbounded", which a board refuses.
int exact_zero() {
    expect(rclc_log_add_sink(&record, nullptr), "a log sink is installed");
    static message_filters::PassThrough<Temperature> a;
    static message_filters::PassThrough<Pressure> b;
    static message_filters::Synchronizer<Exact2> s(Exact2(0), a, b);
    s.registerCallback(&count_pair);
    Event e{0, 1, 0, 0};
    a.add(make<Temperature>(e, 1));
    b.add(make<Pressure>(e, 1));
    expect(g_errors == 1 && std::strstr(g_last_error, "queue_size 0") != nullptr,
           "queue_size 0 is refused, in the log");
    expect(pairs_seen == 0, "the refused synchronizer pairs nothing");
    std::printf("exact-zero: %s\n", g_last_error);
    return g_fail ? 1 : 0;
}

#endif

#ifdef NROS_MF_TEST_UNBOUNDED
message_filters::PassThrough<mf_test::Unbounded> g_unbounded_in;
message_filters::PassThrough<Temperature> g_temp_in;
message_filters::Synchronizer<
    message_filters::sync_policies::ExactTime<mf_test::Unbounded, Temperature>>
    g_unbounded_sync(message_filters::sync_policies::ExactTime<mf_test::Unbounded, Temperature>(2),
                     g_unbounded_in, g_temp_in);
#endif

#ifdef NROS_MF_TEST_SHARED_PTR_CALLBACK
void wants_pointers(const std::shared_ptr<const Temperature>&,
                    const std::shared_ptr<const Pressure>&) {}
#endif

Rig* g_rig = nullptr;
} // namespace

#ifndef NROS_MF_UPSTREAM
// The Subscriber compiles against nano-ros's rclcpp::Node, every member.
template class message_filters::Subscriber<Temperature>;
#endif

int main(int argc, char** argv) {
#ifndef NROS_MF_UPSTREAM
    if (argc > 1 && std::strcmp(argv[1], "over-queue") == 0) {
        return over_queue();
    }
    if (argc > 1 && std::strcmp(argv[1], "exact-zero") == 0) {
        return exact_zero();
    }
#ifdef NROS_MF_TEST_SHARED_PTR_CALLBACK
    static message_filters::PassThrough<Temperature> sa;
    static message_filters::PassThrough<Pressure> sb;
    static message_filters::Synchronizer<Approx2> ss(Approx2(2), sa, sb);
    ss.registerCallback(&wants_pointers);
#endif
#endif
    (void)argc;
    (void)argv;
    static Rig rig;
    g_rig = &rig;
    long fed = 0;
    for (uint64_t seed = 1; seed <= 6; ++seed) {
        generate(seed * 7919u);
        out("seed %d events %d\n", static_cast<int>(seed), g_nevents);
#ifndef NROS_MF_UPSTREAM
        g_counting = 1;
#endif
        for (int i = 0; i < g_nevents; ++i) {
            rig.feed(g_events[i], i);
        }
#ifndef NROS_MF_UPSTREAM
        g_counting = 0;
#endif
        fed += g_nevents;
    }
    std::fwrite(g_out, 1, g_out_len, stdout);
#ifndef NROS_MF_UPSTREAM
    std::fprintf(stderr,
                 "board: %ld messages fed, %ld heap calls while feeding, block %zu bytes "
                 "for the two-input approximate synchronizer\n",
                 fed, g_heap_calls,
                 static_cast<size_t>(message_filters::Synchronizer<Approx2>::kBlockBytes));
    if (g_heap_calls != 0) {
        std::fprintf(stderr, "FAIL: the board synchronizers called the heap while pairing\n");
        return 1;
    }
#endif
    return 0;
}
