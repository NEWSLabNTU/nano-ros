// nros-cpp: the dispatch service client's handle
// Freestanding C++ — no exceptions, no STL required

/**
 * @file client_handle.hpp
 * @ingroup grp_service
 * @brief `rclcpp::ClientHandle<S>` — what `Client<S>::SharedPtr` is: a handle
 *        over an arena entry, carrying the verbs `{executor, handle_id}`
 *        answers.
 */

#ifndef NROS_RCLCPP_CLIENT_HANDLE_HPP
#define NROS_RCLCPP_CLIENT_HANDLE_HPP

#include <cstdint>
#include <cstddef>

#include "rclcpp/logging.hpp"           // NROS_RCLCPP_REFUSE_* + rclcpp::detail::refuse
#include "rclcpp/detail/std_detect.hpp" // NROS_CPP_HAS_SHARED_PTR
#include "rclcpp/result.hpp"
#include "rclcpp/size_bound.hpp" // rclcpp::detail::buffer_bounds<M>::tx — the request scratch bound

#include "rclcpp/detail/nros_cpp_ffi.h"

/// `rclcpp::Client<S>` is what this handle REFERS to, and `element_type` below
/// names it. Declared rather than included: `rclcpp/client.hpp` includes THIS
/// header (the nested `SharedPtr` alias needs the type), and an alias member is
/// satisfied by an incomplete type.
namespace rclcpp {
template <typename S> class Client;
// The future-style client a hosted handle may hold, and the
// by-value wrapper `create_client<S>(name)` returns it in.
template <typename S> class PollClient;
template <typename T> class Owned;
} // namespace rclcpp

namespace rclcpp {

/// A registered dispatch service client.
///
/// WHY THIS ONE IS NOT `ServiceHandle`'s TWIN, AND THE DIFFERENCE IS THAT IT
/// HAS VERBS AT ALL
///
/// `SubscriptionHandle<M>` and `ServiceHandle<S>` are two words with no method,
/// because a measurement showed that the ported corpus invokes NOTHING
/// on a dispatch subscription or a dispatch service: each is stored and dropped,
/// which is what a keep-alive is. W3 ran the same census over clients and got a
/// DIFFERENT answer — `async_send_request`, at one site, and nothing else. So a
/// bare keep-alive would be too little here and `Owned<Client<S>>` too much (the
/// arena owns the entity, not the caller). This is the two-word handle with that
/// verb on it.
///
/// Re-measured on this base (the same four trees: `examples/`,
/// `tests/`, `book/`, `packages/`): still ONE verb INVOKED, still one site —
/// `examples/workspaces/cpp/src/service_client_callback_pkg/src/AddCallbackClient.cpp:32`, plus
/// `tests/compile/bind_service.cpp:139`, which W3 added to pin that a MOVED
/// registered client can still send. Nothing else is invoked on a dispatch
/// client anywhere.
///
/// 2026-09-28 added the two DISCOVERY reads — @ref service_is_ready and @ref
/// wait_for_service — and nothing about that census changed: no in-tree site
/// calls them on a handle yet. They are here because a ported node reaches for
/// them (upstream's own service tutorial opens with `wait_for_service`), and
/// because they now cost nothing to offer: both FFI entry points take
/// `(executor, handle_id)`, so the handle stays TWO WORDS and gains no member.
///
/// WHAT IT IS, AND WHY IT IS NOT A POINTER TO A `Client<S>`
///
/// A client created with a RESPONSE HANDLER is owned by the Rust executor
/// arena: `nros_cpp_service_client_register` returns a handle id, the arena
/// holds the `RmwServiceClient`, and it holds the user's
/// handler as its own trampoline context. Nothing of the caller's is referenced
/// after registration, so there is no C++ object to point at and none is made.
///
/// `{executor, handle_id}` is not bookkeeping here — it is the ARGUMENT LIST of
/// `nros_cpp_service_client_send_on_handle`. That is why the verb fits on two
/// words: the send road for a dispatch client never goes through caller storage.
///
/// WHAT IT DELIBERATELY DOES NOT HAVE
///
/// No `operator->`. There is no object at the other end, and the verb is a
/// member of the handle itself, so a ported `client_->async_send_request(req)`
/// is a compile error naming `ClientHandle` and the mechanical edit is one
/// character (`->` becomes `.`). A self-returning `operator->` would have made
/// that line compile by claiming a pointee that does not exist, and it would
/// have made `client_->send_request(...)` fail with a message about the wrong
/// type. Measured: no in-tree site writes `->` on a dispatch client handle, so
/// nothing pays for this today.
///
/// No `send_request` / `call` / `call_polling`, nor their `_sized` forms. Those
/// read an `RmwServiceClient` AND a reply buffer in CALLER storage, and a
/// dispatch client has neither — that road is `rclcpp::PollClient<S>`
/// (`rclcpp/polling_client.hpp`). Offering them here is the defect the W2b/W5
/// splits removed one entity at a time.
///
/// `wait_for_service` and `service_is_ready` WERE on that list, and 2026-09-28
/// took them off it — the line to draw is what a verb READS, not which half
/// declared it. Both ask the backend about DISCOVERY and touch nothing of the
/// caller's, so once their FFI entry points gained the `(executor, handle_id)`
/// arm (the shape `nros_cpp_service_client_get_actual_qos` has had since issue
/// 1437) they need exactly the two words this handle already carries. Until then
/// a porter holding a `Client<S>::SharedPtr` could not wait for a server at all,
/// which is the gap W9 ledgered at `cpp:Client::wait_for_service` rather than
/// papering over with an invented `Executor&` parameter.
///
/// HOW IT ENDS
///
/// `cli_.reset()` RELEASES the client, as `timer_.reset()` releases a timer:
/// the client leaves the graph, a reply it was still waiting for is abandoned,
/// and the arena entry and the response handler's capture are freed for the
/// next registration. Destroying the node that created it does the same.
/// Dropping or overwriting a handle does NOT. A stale copy carries the
/// generation of the registration it was issued for, so after a
/// reset it answers `Error` and never reaches the slot's next occupant.
template <typename S> class ClientHandle {
  public:
    /// The service type, for the same reason `std::shared_ptr` exposes one.
    using service_type = S;
    /// What this handle refers to. A NAME, not a dereference — there is no
    /// `operator->`, and no C++ object at the other end.
    using element_type = ::rclcpp::Client<S>;

    using RequestType = typename S::Request;
    using ResponseType = typename S::Response;

    constexpr ClientHandle() : executor_(nullptr), handle_id_(0) {}
    /// Null, spelled the way a ported file spells it
    /// (`Client<S>::SharedPtr cli_ = nullptr;`).
    constexpr ClientHandle(decltype(nullptr)) : executor_(nullptr), handle_id_(0) {}
    constexpr ClientHandle(void* executor, size_t handle_id)
        : executor_(executor), handle_id_(handle_id) {}

#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    /// HOLD the future-style client `create_client<S>(name)`
    /// returns, so the line most rclcpp components write compiles unchanged:
    ///
    /// ```cpp
    /// rclcpp::Client<S>::SharedPtr client_;
    /// client_ = create_client<S>("add_two_ints");
    /// client_->async_send_request(request, [](rclcpp::Client<S>::SharedFuture f) {...});
    /// ```
    ///
    /// The client moves to the heap and the handle shares it, as upstream's
    /// `shared_ptr` does; copies of the handle are the same client. It needs
    /// `std::shared_ptr` and nothing else, so a hosted libstdc++ without
    /// threads (an RTOS toolchain's) has it too. On a freestanding build (no
    /// `NROS_CPP_STD`) it does not exist, and the future-style client is held
    /// as `Owned<PollClient<S>>`.
    ClientHandle(::rclcpp::Owned<::rclcpp::PollClient<S>>&& owned)
        : executor_(new PollRef(::std::make_shared<::rclcpp::PollClient<S>>(
              static_cast<::rclcpp::PollClient<S>&&>(*owned)))),
          handle_id_(kPollArm) {}

    // The poll arm owns a heap `shared_ptr`, so copies share the client and
    // the last one destroys it; a dispatch handle copies its two words.
    ClientHandle(const ClientHandle& o)
        : executor_(o.poll_ref() ? new PollRef(*o.poll_ref()) : o.executor_),
          handle_id_(o.handle_id_) {}
    ClientHandle(ClientHandle&& o) : executor_(o.executor_), handle_id_(o.handle_id_) {
        o.executor_ = nullptr;
        o.handle_id_ = 0;
    }
    ClientHandle& operator=(const ClientHandle& o) {
        if (this != &o) {
            ClientHandle copy(o);
            swap(copy);
        }
        return *this;
    }
    ClientHandle& operator=(ClientHandle&& o) {
        if (this != &o) {
            drop_poll_ref();
            executor_ = o.executor_;
            handle_id_ = o.handle_id_;
            o.executor_ = nullptr;
            o.handle_id_ = 0;
        }
        return *this;
    }
    ~ClientHandle() { drop_poll_ref(); }

    /// `client_->verb(...)`, the spelling of a handle held as a
    /// `shared_ptr`. The verbs are this handle's own, and each one answers on
    /// whichever client the handle holds.
    const ClientHandle* operator->() const { return this; }

    /// `async_send_request(request)` on a held future-style
    /// client: its `FutureAndRequestId`. On a dispatch client the request is
    /// sent and the reply goes to the registered handler, so the future
    /// returned is empty (`valid()` false), as upstream has no such client.
    template <typename R = S>
    typename ::rclcpp::PollClient<R>::FutureAndRequestId
    async_send_request(const ::std::shared_ptr<RequestType>& request) const {
        if (auto* p = poll()) return p->async_send_request(request);
        if (request) (void)async_send_request(*request);
        return typename ::rclcpp::PollClient<R>::FutureAndRequestId();
    }

    /// `async_send_request(request, callback)`: see
    /// `PollClient::async_send_request(request, callback)` for when the
    /// callback runs. Only a held future-style client takes a per-request
    /// callback; on a dispatch client (whose one handler was given at
    /// registration) this sends nothing and returns an empty future.
    template <typename CallbackT, typename R = S>
    typename ::rclcpp::PollClient<R>::SharedFutureAndRequestId
    async_send_request(const ::std::shared_ptr<RequestType>& request, CallbackT&& callback) const {
        if (auto* p = poll())
            return p->async_send_request(request, static_cast<CallbackT&&>(callback));
        return typename ::rclcpp::PollClient<R>::SharedFutureAndRequestId();
    }

    /// `remove_pending_request(request_id)` on a held
    /// future-style client; false on a dispatch client.
    bool remove_pending_request(int64_t request_id) const {
        auto* p = poll();
        return p ? p->remove_pending_request(request_id) : false;
    }

    /// `prune_pending_requests()` on a held future-style client;
    /// 0 on a dispatch client.
    size_t prune_pending_requests() const {
        auto* p = poll();
        return p ? p->prune_pending_requests() : 0;
    }
#endif

    /// `if (cli_)` / `if (!cli_)`. A default-constructed handle is empty; one
    /// from a successful `create_client` never is.
    explicit constexpr operator bool() const { return executor_ != nullptr; }

    /// THE SEND VERB — send a request; the reply reaches the handler the
    /// registration carries, during `spin_once`.
    ///
    /// Same body as @ref rclcpp::Client::async_send_request, on the same two
    /// words, because that method needed no more than these two. See that one
    /// for what upstream's return differs by (a future, which our dispatch road
    /// does not produce — the reply goes to the handler).
    ///
    /// Returns `NotInitialized` on an empty handle, `Error` if the request does
    /// not serialize, and the transport's code otherwise.
    Result async_send_request(const RequestType& req) const {
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
        // A held future-style client sends with its future; a
        // reply to a request sent this way has nowhere to go.
        if (poll()) return Result(::rclcpp::ErrorCode::Unsupported);
#endif
        if (executor_ == nullptr) return Result(::rclcpp::ErrorCode::NotInitialized);
        uint8_t req_buf[::rclcpp::detail::buffer_bounds<RequestType>::tx];
        size_t req_len = 0;
        if (RequestType::ffi_serialize(&req, req_buf, sizeof(req_buf), &req_len) != 0) {
            return Result(::rclcpp::ErrorCode::Error);
        }
        return Result(
            nros_cpp_service_client_send_on_handle(executor_, handle_id_, req_buf, req_len));
    }

    /// The probe behind @ref service_is_ready. Same body and same tri-state as
    /// @ref rclcpp::Client::probe_service_is_ready, on the same two words; see
    /// that method for what the three answers mean.
    ///
    /// `NotInitialized` on an empty handle.
    ::rclcpp::ResultOf<bool> probe_service_is_ready() const {
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
        if (auto* p = poll()) return p->probe_service_is_ready();
#endif
        if (executor_ == nullptr) {
            return ::rclcpp::ResultOf<bool>::error(::rclcpp::ErrorCode::NotInitialized);
        }
        int32_t out = -1;
        nros_cpp_ret_t ret =
            nros_cpp_service_client_server_available(nullptr, executor_, handle_id_, &out);
        if (ret != 0) return ::rclcpp::ResultOf<bool>::error(static_cast<::rclcpp::ErrorCode>(ret));
        if (out < 0) return ::rclcpp::ResultOf<bool>::error(::rclcpp::ErrorCode::Unsupported);
        return ::rclcpp::ResultOf<bool>::ok(out != 0);
    }

    /// Is a matching service server visible? — `rclcpp::ClientBase::
    /// service_is_ready`, with upstream's signature: `true` only when the probe
    /// succeeded AND a server is visible. A probe that failed, or a backend
    /// that cannot tell, reads as not ready, so upstream's
    /// `if (!client->service_is_ready())` waits rather than sending into the
    /// void. @ref probe_service_is_ready keeps the three answers apart.
    bool service_is_ready() const {
        const ::rclcpp::ResultOf<bool> ready = probe_service_is_ready();
        return ready.ok() && ready.value();
    }

    /// Block until a matching service server is discoverable —
    /// `rclcpp::ClientBase::wait_for_service`. Spins the executor cooperatively,
    /// so not from inside a callback; use @ref service_is_ready there.
    ///
    /// The budget is REQUIRED, and the no-argument form below says why.
    Result wait_for_service(uint32_t timeout_ms) const {
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
        if (auto* p = poll()) return p->wait_for_service(timeout_ms);
#endif
        if (executor_ == nullptr) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(
            nros_cpp_service_client_wait_for_service(nullptr, executor_, handle_id_, timeout_ms));
    }

    /// **REFUSED** — `wait_for_service()` with no budget. The refusal
    /// reached this type 2026-09-28 with the verb itself: the refusal is the
    /// other half of adopting the name, since a ported argument-free call is
    /// exactly what upstream's tutorials write.
    template <typename T = void> Result wait_for_service() const {
        static_assert(::rclcpp::detail::refuse<T>::value, NROS_RCLCPP_REFUSE_UNBOUNDED_WAIT);
        return Result(::rclcpp::ErrorCode::Unsupported);
    }

#ifdef NROS_CPP_HAS_STD_CHRONO // hosted-family: chrono-interop
    /// `wait_for_service(std::chrono::duration)` — upstream's argument type.
    /// The same wait as the millisecond form, with the budget rounded UP and
    /// clamped to `UINT32_MAX` ms; a NEGATIVE duration (upstream's "forever")
    /// is refused at the call. Still returns `Result`, whose explicit
    /// `operator bool` keeps `while (!client->wait_for_service(1s))` compiling.
    template <typename Rep, typename Period>
    Result wait_for_service(::std::chrono::duration<Rep, Period> timeout) const {
        const int64_t ms = ::rclcpp::detail::chrono_wait_budget_ms(timeout);
        if (ms < 0) {
            NROS_RCLCPP_SAY_REFUSED(NROS_RCLCPP_REFUSE_UNBOUNDED_WAIT_RUNTIME);
            return Result(::rclcpp::ErrorCode::Unsupported);
        }
        return wait_for_service(static_cast<uint32_t>(ms));
    }
#endif // NROS_CPP_HAS_STD_CHRONO

    /// The executor arena slot this registration occupies. Present for
    /// introspection and for tests that assert a registration happened; it is
    /// also half of what @ref async_send_request sends on.
    constexpr size_t handle_id() const { return handle_id_; }

    /// `cli_.reset()` — release the client: it leaves the graph,
    /// a pending reply is abandoned, and this handle becomes empty. After it,
    /// @ref async_send_request answers `NotInitialized` on this handle and
    /// `Error` on any other copy. A no-op on an empty handle.
    void reset() {
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
        if (poll_ref()) {            // the last holder destroys the client
            drop_poll_ref();
            handle_id_ = 0;
            return;
        }
#endif
        if (executor_ != nullptr) {
            (void)nros_cpp_service_client_release(executor_, handle_id_);
        }
        executor_ = nullptr;
        handle_id_ = 0;
    }

#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    /// The held future-style client, or null.
    const ::rclcpp::PollClient<S>* poll_client() const { return poll(); }
#endif

  private:
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    /// The poll arm keeps the handle TWO WORDS: `executor_`
    /// points at a heap `shared_ptr` to the client and `handle_id_` is
    /// `kPollArm`, an id no arena registration has (an unregistered
    /// `Client<S>` holds the same value, and it never reaches a handle).
    using PollRef = ::std::shared_ptr<::rclcpp::PollClient<S>>;
    static constexpr size_t kPollArm = static_cast<size_t>(-1);
    PollRef* poll_ref() const {
        return (executor_ != nullptr && handle_id_ == kPollArm) ? static_cast<PollRef*>(executor_)
                                                                : nullptr;
    }
    ::rclcpp::PollClient<S>* poll() const {
        PollRef* r = poll_ref();
        return r ? r->get() : nullptr;
    }
    void drop_poll_ref() {
        if (PollRef* r = poll_ref()) {
            delete r;
            executor_ = nullptr;
        }
    }
    void swap(ClientHandle& o) {
        void* e = executor_;
        size_t h = handle_id_;
        executor_ = o.executor_;
        handle_id_ = o.handle_id_;
        o.executor_ = e;
        o.handle_id_ = h;
    }
#endif
    void* executor_;
    size_t handle_id_;
};

template <typename S>
constexpr bool operator==(const ClientHandle<S>& a, const ClientHandle<S>& b) {
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    if (a.poll_client() != b.poll_client()) return false;
#endif
    return a.handle_id() == b.handle_id() && static_cast<bool>(a) == static_cast<bool>(b);
}
template <typename S>
constexpr bool operator!=(const ClientHandle<S>& a, const ClientHandle<S>& b) {
    return !(a == b);
}
template <typename S> constexpr bool operator==(const ClientHandle<S>& a, decltype(nullptr)) {
    return !static_cast<bool>(a);
}
template <typename S> constexpr bool operator!=(const ClientHandle<S>& a, decltype(nullptr)) {
    return static_cast<bool>(a);
}
template <typename S> constexpr bool operator==(decltype(nullptr), const ClientHandle<S>& a) {
    return !static_cast<bool>(a);
}
template <typename S> constexpr bool operator!=(decltype(nullptr), const ClientHandle<S>& a) {
    return static_cast<bool>(a);
}

} // namespace rclcpp

#endif // NROS_RCLCPP_CLIENT_HANDLE_HPP
