// issue 3112 -- what a C++ client may do about its reply from INSIDE a
// callback, on the executor that is dispatching that callback.
//
// A server on the client's own executor level can never answer inside the
// client's callback: its callback needs the pass the client is running in.
// So the waits that loop on `spin_once` must not pretend to drive the
// executor there (`spin_once` refuses with REENTRANT), and the shape that does
// work on one level is an async send whose reply is taken on a later tick.
//
// RUNTIME, because both questions are behaviour: an unbounded
// `spin_until_future_complete` inside a callback used to loop forever (this
// test would hang rather than fail), and the next-tick recipe only proves
// itself by receiving the reply.
//
// The user ruled (2026-12-04) that a bounded `wait_for` and an unbounded
// `get()` inside a callback POLL rather than refuse: a server on a more urgent
// level, or in another image, still answers, because its reply reaches the
// client without this executor. A second thread staging the reply stands in
// for that server here. A same-level wait that times out says so once, and an
// unbounded `get()` says so up front; both lines are read through a log sink.
//
// Real `libnros_cpp.a` + the stub backend, whose replies the test stages by
// request id (`nros_stub_rmw_stage_reply_for`).

#include "rclcpp/rclcpp.hpp"

extern "C" {
#include "stub_rmw_backend.h"
}

#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <future>
#include <memory>
#include <thread>

extern "C" void nros_app_register_backends(void);
extern "C" void nros_app_register_backends(void) {
    (void)nros_stub_rmw_register();
}

namespace {

// A service whose FFI hooks copy the struct, so the staged reply bytes ARE
// the response the future deserializes.
struct AddTwoInts {
    struct Request {
        int64_t a = 0;
        int64_t b = 0;
        static constexpr const char* TYPE_NAME =
            "example_interfaces::srv::dds_::AddTwoInts_Request_";
        static constexpr const char* TYPE_HASH = "RIHS01_stub";
        static const size_t SERIALIZED_SIZE_MAX = sizeof(int64_t) * 2;
        static int ffi_serialize(const void* msg, uint8_t* buf, size_t cap, size_t* out) {
            if (cap < sizeof(Request)) return -1;
            ::std::memcpy(buf, msg, sizeof(Request));
            *out = sizeof(Request);
            return 0;
        }
        static int ffi_deserialize(const uint8_t* data, size_t len, void* out) {
            if (len != sizeof(Request)) return -1;
            ::std::memcpy(out, data, sizeof(Request));
            return 0;
        }
    };
    struct Response {
        int64_t sum = 0;
        static constexpr const char* TYPE_NAME =
            "example_interfaces::srv::dds_::AddTwoInts_Response_";
        static constexpr const char* TYPE_HASH = "RIHS01_stub";
        static const size_t SERIALIZED_SIZE_MAX = sizeof(int64_t);
        static int ffi_serialize(const void* msg, uint8_t* buf, size_t cap, size_t* out) {
            if (cap < sizeof(Response)) return -1;
            ::std::memcpy(buf, msg, sizeof(Response));
            *out = sizeof(Response);
            return 0;
        }
        static int ffi_deserialize(const uint8_t* data, size_t len, void* out) {
            if (len != sizeof(Response)) return -1;
            ::std::memcpy(out, data, sizeof(Response));
            return 0;
        }
    };
    static constexpr const char* TYPE_NAME = "example_interfaces::srv::dds_::AddTwoInts_";
};

using Client = rclcpp::PollClient<AddTwoInts>;

int g_failures = 0;

void check(bool cond, const char* what) {
    if (!cond) {
        ++g_failures;
        std::fprintf(stderr, "FAIL: %s\n", what);
    }
}

void stage_sum_for(int64_t seq, int64_t sum) {
    AddTwoInts::Response resp;
    resp.sum = sum;
    check(nros_stub_rmw_stage_reply_for(seq, reinterpret_cast<const uint8_t*>(&resp), sizeof(resp)),
          "stage a reply for a request id on the stub");
}

// The two in-callback reports, counted from a real log sink.
std::atomic<int> g_wait_for_reports{0};
std::atomic<int> g_get_reports{0};

bool starts_with(const char* message, size_t len, const char* prefix) {
    const size_t n = std::strlen(prefix);
    return len >= n && std::memcmp(message, prefix, n) == 0;
}

extern "C" void capture_sink(void*, rcl_log_severity_t, const char*, size_t, const char* message,
                             size_t message_len, const char*, size_t, uint32_t, uint64_t) {
    if (starts_with(message, message_len, "wait_for() inside a callback")) ++g_wait_for_reports;
    if (starts_with(message, message_len, "get() inside a callback")) ++g_get_reports;
}

/// Stage the reply for `seq` after `delay_ms`, from another thread: a server
/// that is not on the client's executor level.
std::thread stage_later(int64_t seq, int64_t sum, int delay_ms, std::atomic<bool>& staged) {
    return std::thread([seq, sum, delay_ms, &staged]() {
        std::this_thread::sleep_for(std::chrono::milliseconds(delay_ms));
        AddTwoInts::Response resp;
        resp.sum = sum;
        staged = nros_stub_rmw_stage_reply_for(seq, reinterpret_cast<const uint8_t*>(&resp),
                                               sizeof(resp));
    });
}

/// A timer callback that sends and then waits for the reply in place, in one
/// of three ways. One timer and one client serve all three (the executor's
/// table is small): `arm` picks the way and lets the next tick run it once.
class WaitInCallback {
  public:
    enum class How { WaitForNobodyAnswers, WaitForOtherThreadAnswers, UnboundedGet };

    explicit WaitInCallback(rclcpp::Node::SharedPtr node)
        : node_(node), client_(node->create_client<AddTwoInts>("i3112_wait")) {
        timer_ = node_->create_wall_timer(std::chrono::milliseconds(5), [this]() { on_timer(); });
    }

    void arm(How how) {
        how_ = how;
        staged_ = false;
        status_ = std::future_status::deferred;
        got_ = -1;
        waited_ms_ = -1;
        ran_ = false;
    }

    void on_timer() {
        if (ran_) return;
        ran_ = true;
        auto req = std::make_shared<AddTwoInts::Request>();
        req->a = 20;
        req->b = 22;
        auto f = client_->async_send_request(req);
        const int64_t id = f.request_id;
        const auto t0 = std::chrono::steady_clock::now();
        if (how_ == How::WaitForNobodyAnswers) {
            status_ = f.wait_for(std::chrono::milliseconds(50));
        } else if (how_ == How::WaitForOtherThreadAnswers) {
            std::thread server = stage_later(id, 42, 20, staged_);
            status_ = f.wait_for(std::chrono::seconds(2));
            server.join();
            AddTwoInts::Response resp;
            if (status_ == std::future_status::ready && f.future.try_take(resp).ok()) {
                got_ = resp.sum;
            }
        } else {
            auto shared = f.share();
            std::thread server = stage_later(id, 42, 20, staged_);
            const std::shared_ptr<AddTwoInts::Response>& r = shared.get();
            server.join();
            if (r) got_ = r->sum;
        }
        waited_ms_ = std::chrono::duration_cast<std::chrono::milliseconds>(
                         std::chrono::steady_clock::now() - t0)
                         .count();
    }

    rclcpp::Node::SharedPtr node_;
    rclcpp::Owned<Client> client_;
    rclcpp::TimerBase::SharedPtr timer_;
    How how_ = How::WaitForNobodyAnswers;
    bool ran_ = true; // idle until armed
    std::atomic<bool> staged_{false};
    std::future_status status_ = std::future_status::deferred;
    int64_t got_ = -1;
    int64_t waited_ms_ = -1;
};

void spin_for(const rclcpp::Node::SharedPtr& node, int ms) {
    const auto end = std::chrono::steady_clock::now() + std::chrono::milliseconds(ms);
    while (std::chrono::steady_clock::now() < end) {
        rclcpp::spin_some(node);
    }
}

/// A timer callback that waits for its reply with an UNBOUNDED
/// `spin_until_future_complete`. Before the refusal it never returned.
class SpinUntilInCallback {
  public:
    explicit SpinUntilInCallback(rclcpp::Node::SharedPtr node)
        : node_(node), client_(node->create_client<AddTwoInts>("add_two_ints")) {
        timer_ = node_->create_wall_timer(std::chrono::milliseconds(5), [this]() { on_timer(); });
    }

    void on_timer() {
        if (ran_) return;
        ran_ = true;
        AddTwoInts::Request req;
        req.a = 1;
        req.b = 2;
        auto f = client_->async_send_request(std::make_shared<AddTwoInts::Request>(req));
        code_ = rclcpp::spin_until_future_complete(node_, f);
    }

    rclcpp::Node::SharedPtr node_;
    rclcpp::Owned<Client> client_;
    rclcpp::TimerBase::SharedPtr timer_;
    bool ran_ = false;
    rclcpp::FutureReturnCode code_ = rclcpp::FutureReturnCode::SUCCESS;
};

/// The same-level recipe: tick 1 sends and keeps the future, a later tick
/// takes the reply. Nothing here waits.
class NextTick {
  public:
    explicit NextTick(rclcpp::Node::SharedPtr node)
        : node_(node), client_(node->create_client<AddTwoInts>("add_two_ints_next_tick")) {
        timer_ = node_->create_wall_timer(std::chrono::milliseconds(5), [this]() { on_timer(); });
    }

    void on_timer() {
        if (!pending_.valid() && !done_) {
            auto req = std::make_shared<AddTwoInts::Request>();
            req->a = 4;
            req->b = 5;
            pending_ = client_->async_send_request(req);
            sent_id_ = pending_.request_id;
            return;
        }
        if (pending_.valid() && pending_.is_ready()) {
            AddTwoInts::Response resp;
            if (pending_.future.try_take(resp).ok()) got_ = resp.sum;
            done_ = true;
        }
    }

    rclcpp::Node::SharedPtr node_;
    rclcpp::Owned<Client> client_;
    rclcpp::TimerBase::SharedPtr timer_;
    Client::FutureAndRequestId pending_;
    int64_t sent_id_ = -1;
    int64_t got_ = -1;
    bool done_ = false;
};

} // namespace

int main() {
    if (!rclcpp::init_with_rmw(NROS_STUB_RMW_NAME, nullptr, 0, "i3112").ok()) {
        std::fprintf(stderr, "client_wait_in_callback_runtime: init on the stub failed\n");
        return 1;
    }
    nros_stub_rmw_set_accept_entities(true);
    if (!rclc_log_add_sink(&capture_sink, nullptr)) {
        std::fprintf(stderr,
                     "client_wait_in_callback_runtime: rclc_log_add_sink refused the sink\n");
        return 1;
    }
    auto node = rclcpp::Node::make_shared("i3112_client");
    check(node && node->initialized(), "a node comes up on the stub backend");

    // --- an unbounded spin_until_future_complete inside a callback ---------
    // Every case object lives to the end of main: its timer stays registered
    // with the executor, and a guard keeps it from acting twice.
    SpinUntilInCallback spin_until(node);
    {
        SpinUntilInCallback& c = spin_until;
        spin_for(node, 100);
        check(c.ran_, "the timer ran");
        check(c.code_ == rclcpp::FutureReturnCode::INTERRUPTED,
              "spin_until_future_complete inside a callback returns INTERRUPTED instead of "
              "spinning forever");
    }

    // --- the same-level recipe: send now, take the reply on a later tick ---
    NextTick next_tick(node);
    {
        NextTick& c = next_tick;
        spin_for(node, 50);
        check(c.sent_id_ >= 0, "the first tick sent the request");
        check(!c.done_, "no reply is taken before one exists");
        stage_sum_for(c.sent_id_, 9);
        spin_for(node, 100);
        check(c.done_ && c.got_ == 9, "a later tick takes the reply for its own request");
    }

    // --- a same-level wait_for: nobody can answer, it times out, says so once --
    WaitInCallback waiter(node);
    {
        WaitInCallback& c = waiter;
        c.arm(WaitInCallback::How::WaitForNobodyAnswers);
        spin_for(node, 150);
        check(c.ran_, "the timer ran");
        check(c.status_ == std::future_status::timeout,
              "wait_for inside a callback with no other server times out");
        check(c.waited_ms_ >= 45, "...after waiting out its budget, not at once");
        check(g_wait_for_reports.load() == 1, "...and says once that a same-level server cannot "
                                              "answer");
    }

    // --- wait_for answered from another thread: ready, and silent -----------
    {
        WaitInCallback& c = waiter;
        c.arm(WaitInCallback::How::WaitForOtherThreadAnswers);
        spin_for(node, 150);
        check(c.ran_ && c.staged_.load(), "the other thread staged the reply");
        check(c.status_ == std::future_status::ready,
              "wait_for inside a callback sees a reply that does not need this executor");
        check(c.got_ == 42, "...and it is the reply for its own request");
        check(c.waited_ms_ < 1000, "...well before its budget");
        check(g_wait_for_reports.load() == 1, "an answered wait says nothing");
    }

    // --- an unbounded get() inside a callback: reports, then polls to the reply
    {
        WaitInCallback& c = waiter;
        c.arm(WaitInCallback::How::UnboundedGet);
        spin_for(node, 150);
        check(c.ran_ && c.staged_.load(), "the other thread staged the reply");
        check(c.got_ == 42, "get() inside a callback returns the reply from another thread");
        check(g_get_reports.load() == 1, "...after saying once that it does not drive its "
                                         "executor");
    }

    if (g_failures != 0) {
        std::fprintf(stderr, "client_wait_in_callback_runtime: %d failure(s)\n", g_failures);
        return 1;
    }
    std::printf("client_wait_in_callback_runtime: OK\n");
    return 0;
}
