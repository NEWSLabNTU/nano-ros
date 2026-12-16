// nros-cpp: the poll-style (future-style) service client
// Freestanding C++ -- no exceptions, no STL required

/**
 * @file polling_client.hpp
 * @ingroup grp_service
 * @brief `rclcpp::PollClient<S>` — the service client the CALLER owns and drains.
 *
 * WHICH ONE DO I WANT
 *
 *   `PollClient<S>`      — the caller owns an `RmwServiceClient` in its own
 *                          storage, drives `spin_once()` itself, and drains the
 *                          reply with a `Future` (`send_request`), a blocking
 *                          `call()`, or `call_polling()`. This is the type that
 *                          carries every verb that reads caller storage — the
 *                          `Future` pair, `call`, `call_polling` and their
 *                          `_sized` forms.
 *   `rclcpp::Client<S>`  — the DISPATCH client (`rclcpp/client.hpp`). A response
 *                          handler is registered into the executor arena, which
 *                          owns the client and runs the handler during spin. Its
 *                          send verb is `async_send_request`; since the
 *                          2026-09-28 follow-up to W9 it also answers
 *                          `wait_for_service` and `service_is_ready`, which are
 *                          reads of DISCOVERY state and need no caller storage
 *                          once their FFI can be handed an arena index.
 *
 * WHY THE DRAINING API LIVES HERE
 *
 * It used to live on `rclcpp::Client<S>`, which served BOTH ownership models
 * behind a ~~`callback_mode_`~~ flag. On the dispatch path the arena owns the client
 * and `storage_` is never filled, so `wait_for_service()` on a callback-mode
 * object handed `NROS_SERVICE_CLIENT_SIZE` value-initialized zero bytes to
 * `nros_cpp_service_client_wait_for_service` — whose own doc comment says
 * `storage` must be "a valid initialized future-style service client". Nothing
 * on that path checked; `initialized_` is true for both. `service_is_ready()`,
 * `server_available()`, `send_request()`, `call()` and `call_polling()` were all
 * reachable the same way. The split is what makes those calls UNWRITABLE rather
 * than merely wrong, which is the same reason and the same remedy W2b applied to
 * `rclcpp::PollSubscription<M>` and W5 to `rclcpp::PollService<S>`.
 *
 * The 2026-09-28 follow-up then closed the gap the split RECORDED, and the
 * distinction it draws is worth keeping: two of those verbs read nothing of the
 * caller's. `wait_for_service` and `service_is_ready` ask the backend about
 * DISCOVERY, so once their FFI takes `(executor, handle_id)` beside `storage` —
 * the shape `nros_cpp_service_client_get_actual_qos` has had for a while —
 * the dispatch half answers them on upstream's own spelling. The four that
 * remain here (`send_request`, `call`, `call_polling`, the `_sized` forms) read
 * an `RmwServiceClient` and a reply buffer the CALLER owns, and no arena index
 * can stand in for those.
 *
 * It is also what unblocks the alias. `Node::create_client<S>(name, qos)` with
 * no handler returns and exists to be `->send_request()`'d, so while one class
 * served both, `Client<S>::SharedPtr` had to be both a handle and a pointer to a
 * future-style object. W3 recorded that collision as the blocker and W6 costed
 * it; this is its removal.
 *
 * UPSTREAM PARITY, STATED: upstream has no poll-style service client — a
 * `rclcpp::Client` belongs to the node, and a reply is taken either through the
 * future `async_send_request` returns or through a callback given to it. So this
 * type is OURS, and the upstream NAMES it carries (`wait_for_service`,
 * `service_is_ready`, `get_service_name`, the two granted-QoS accessors) each
 * carry a ledger row of their own rather than inheriting `cpp:PollClient`'s
 * verdict silently — the shape W5 settled for `PollService`.
 */

#ifndef NROS_RCLCPP_POLLING_CLIENT_HPP
#define NROS_RCLCPP_POLLING_CLIENT_HPP

#include <cstdint>
#include <cstddef>

#include "rclcpp/detail/config.hpp"
#include "rclcpp/detail/entity_name.hpp" // The one entity-name copy
#include "rclcpp/future.hpp"
#include "rclcpp/detail/driven_future.hpp" // What share() returns
#include "rclcpp/logging.hpp"              // NROS_RCLCPP_REFUSE_* + rclcpp::detail::refuse
#include "rclcpp/result.hpp"
#include "rclcpp/size_bound.hpp" // rclcpp::rx_buffer_capacity<M> — the receive-buffer size

#include "rclcpp/detail/nros_cpp_ffi.h"
#include "rclcpp/detail/rmw_request_id.hpp" // take_response's request header

// Excluded from cbindgen (its Rust signature names
// `nros_node::RawRequestId`, an external-crate type); declared here against
// `rmw_request_id_t`, the same 24-byte layout.
extern "C" {
nros_cpp_ret_t nros_cpp_service_client_take_response_with_request_id(void* storage,
                                                                     uint8_t* resp_data,
                                                                     size_t resp_capacity,
                                                                     size_t* resp_len,
                                                                     rmw_request_id_t* request_id);
} // extern "C"

// The header's spelling of "no id" and the FFI's must agree, or a
// future would treat a backend's "no id" as a real one.
static_assert(::rclcpp::detail::SEQUENCE_ID_UNKNOWN == NROS_CPP_SEQUENCE_ID_UNKNOWN,
              "rclcpp::detail::SEQUENCE_ID_UNKNOWN drifted from NROS_CPP_SEQUENCE_ID_UNKNOWN");

// The two granted-QoS accessors return a `rclcpp::QoS` BY VALUE from
// an inline body, so the complete type must be here, not only by the time
// `rclcpp/node.hpp` is pulled in below.
//
// AFTER `nros_cpp_ffi.h`, never before: `qos.hpp` defines the four
// `nros_cpp_qos_*_t` enums ITSELF under `#ifndef NROS_CPP_FFI_H`, so
// reaching it first makes the cbindgen header a REDEFINITION of all four.
#include "rclcpp/qos.hpp"

// `Node` is DEFINED in `rclcpp::`. The friend declaration below
// is qualified, and a qualified friend names an existing entity rather than
// introducing one, so the name has to be declared first — and in `rclcpp::`,
// because an elaborated `class Node;` in `rclcpp::` would declare a second,
// distinct class.
namespace rclcpp {
class Node;
}

namespace rclcpp {

/// Poll-style service client — caller-owned storage, caller-driven reply.
///
/// This is the class `rclcpp::Client<S>` used to be when it was
/// created through the out-ref `create_client(out, name, qos)`.
///
/// Usage (future — preferred):
/// ```cpp
/// rclcpp::PollClient<example_interfaces::srv::AddTwoInts> client;
/// RCLCPP_TRY(node.create_client(client, "/add_two_ints"));
/// RCLCPP_TRY(client.wait_for_service(10000));
/// auto fut = client.send_request(req);
/// typename decltype(client)::ResponseType resp;
/// RCLCPP_TRY(fut.wait(executor.handle(), 5000, resp));
/// ```
template <typename S> class PollClient {
  public:
    using RequestType = typename S::Request;
    using ResponseType = typename S::Response;

#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    /// Upstream's `Client<S>::SharedRequest` / `SharedResponse`.
    using SharedRequest = ::std::shared_ptr<RequestType>;
    using SharedResponse = ::std::shared_ptr<ResponseType>;
#endif

    struct SharedFutureAndRequestId;

    /// `rclcpp::Client<S>::FutureAndRequestId`. ADOPT-BOUNDED.
    ///
    /// What `async_send_request` returns: the request's future as the public
    /// member `future` and its sequence id as `request_id`, the id
    /// `remove_pending_request(request_id)` takes and the id the reply is
    /// matched on. `get()`, `wait_for()`, `valid()` and the
    /// `is_ready()` that `spin_until_future_complete` polls forward to
    /// `future`, as upstream's do; `share()` turns it into a
    /// `SharedFutureAndRequestId` several waiters can hold.
    ///
    /// THE BOUND: `future` is an `rclcpp::Future<Response>`, not a
    /// `std::future`. Nothing here fulfils a promise from another thread,
    /// so its waits DRIVE the executor instead, outside a callback (`wait_for`,
    /// `rclcpp::Future::get` after the reply); it has the members a ported
    /// caller uses — `get()` returning `std::shared_ptr<Response>`,
    /// `wait_for()`, `valid()` — and `share()` is where a real
    /// `std::shared_future` comes from. Move-only, as `std::future` is.
    struct FutureAndRequestId {
        ::rclcpp::Future<ResponseType> future;
        int64_t request_id = ::rclcpp::detail::SEQUENCE_ID_UNKNOWN;

        FutureAndRequestId() {}
        FutureAndRequestId(::rclcpp::Future<ResponseType>&& f, int64_t id)
            : future(static_cast<::rclcpp::Future<ResponseType>&&>(f)), request_id(id) {}

        /// `future.valid()`.
        bool valid() const { return future.valid(); }
        /// What `spin_until_future_complete` polls: `future.is_ready()`.
        bool is_ready() { return future.is_ready(); }
        /// Upstream's `operator->`: the future.
        ::rclcpp::Future<ResponseType>* operator->() { return &future; }

#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
        /// `future.get()`: the reply as a `std::shared_ptr<Response>`, consuming
        /// the future (see `rclcpp::Future::get` for the bound).
        ::std::shared_ptr<ResponseType> get() { return future.get(); }
#endif
#if defined(NROS_CPP_HAS_STD_FUTURE) // hosted-family: future-interop
        /// `future.wait_for(timeout)`, which drives the executor outside a
        /// callback and only polls inside one (see `rclcpp::Future::wait_for`).
        template <typename Rep, typename Period>
        ::std::future_status wait_for(::std::chrono::duration<Rep, Period> timeout) {
            return future.wait_for(timeout);
        }
#endif
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
        /// `share()`. Moves the future into shared state and returns
        /// a `SharedFutureAndRequestId` whose `future` is a
        /// `SharedFuture`: a `std::shared_future<std::shared_ptr<Response>>`
        /// (`rclcpp::detail::DrivenSharedFuture`) where there is a
        /// `std::promise`, and the same contract over a shared slot
        /// (`rclcpp::detail::PumpedSharedFuture`) where there is not. Copy it to as many waiters as
        /// you like, and each `get()` returns the SAME response. Its waits
        /// drive the executor the client was created on; a request whose client
        /// went away (or that was removed) settles to a null response instead
        /// of waiting forever. This object is left empty, as upstream's is.
        SharedFutureAndRequestId share() {
            return PollClient::share_request(static_cast<FutureAndRequestId&&>(*this));
        }
#else
        /// **REFUSED** on a freestanding build (no `std::shared_ptr`). Keep
        /// the one `FutureAndRequestId` and read it with `future.try_take` /
        /// `wait`. A hosted libstdc++ without threads (no `std::promise`) has
        /// it, over a shared slot instead of a promise.
        template <typename T = void> void share() {
            static_assert(::rclcpp::detail::refuse<T>::value, NROS_RCLCPP_REFUSE_SHARED_FUTURE);
        }
#endif
    };

#if defined(NROS_CPP_HAS_SHARED_PTR)  // hosted-family: shared-ptr-interop
#if defined(NROS_CPP_HAS_STD_PROMISE) // hosted-family: shared-future-interop
    /// `rclcpp::Client<S>::SharedFuture`: a
    /// `std::shared_future<SharedResponse>` that drives the executor while it
    /// waits (`rclcpp::detail::DrivenSharedFuture`).
    using SharedFuture = ::rclcpp::detail::DrivenSharedFuture<::std::shared_ptr<ResponseType>>;
#else
    /// `rclcpp::Client<S>::SharedFuture` without `std::promise` (a libstdc++
    /// built without threads, as an RTOS toolchain's is): the same driven
    /// contract over a shared slot (`rclcpp::detail::PumpedSharedFuture`).
    using SharedFuture = ::rclcpp::detail::PumpedSharedFuture<::std::shared_ptr<ResponseType>>;
#endif

    /// `rclcpp::Client<S>::SharedFutureAndRequestId`: what
    /// `FutureAndRequestId::share()` returns. Copyable; every copy's `get()`
    /// returns the same response.
    struct SharedFutureAndRequestId {
        SharedFuture future;
        int64_t request_id = ::rclcpp::detail::SEQUENCE_ID_UNKNOWN;

        bool valid() const { return future.valid(); }
        bool is_ready() const { return future.is_ready(); }
        const ::std::shared_ptr<ResponseType>& get() const { return future.get(); }
        template <typename Rep, typename Period>
        ::std::future_status wait_for(::std::chrono::duration<Rep, Period> timeout) const {
            return future.wait_for(timeout);
        }
        const SharedFuture* operator->() const { return &future; }
    };
#endif

    /// Send a request and return a Future for the response (non-blocking).
    ///
    /// Call `wait()` on the returned future to block until the response
    /// arrives, or poll with `is_ready()` / `try_take()`.
    ///
    /// The future is keyed by the request's sequence id, so any
    /// number may be in flight on this client and each gets its own reply. See
    /// `rclcpp::detail::PendingList` for the bound.
    ///
    /// @param req  Request to send.
    /// @return Future that resolves to the response. Returns a consumed
    ///         (empty) future on serialization or send failure — including a
    ///         backend that refuses the send because it already holds as many
    ///         outstanding requests as it can, and a backend that cannot assign
    ///         ids while this client already has a request in flight.
    ::rclcpp::Future<ResponseType> send_request(const RequestType& req) {
        return send_request_sized<::rclcpp::rx_buffer_capacity<ResponseType>::value>(req);
    }

    /// @ref send_request with the REPLY buffer sized by the caller.
    ///
    /// The receive buffer of a `Future<T>` is a member, so the capacity is a
    /// class template argument rather than a function one: this returns a
    /// `Future<ResponseType, RespCap>`. The request buffer is a
    /// transmit scratch buffer and is deliberately left on the estimate --
    /// over-sizing there only wastes stack.
    ///
    /// @tparam RespCap  Stack bytes the returned future holds for the reply.
    template <size_t RespCap>
    ::rclcpp::Future<ResponseType, RespCap> send_request_sized(const RequestType& req) {
        using Fut = ::rclcpp::Future<ResponseType, RespCap>;
        if (!initialized_) return Fut();
        // A backend that sent the last request WITHOUT an id can
        // keep only that one in flight: a second reply could not be told apart.
        if (!pending_.can_send()) return Fut();

        uint8_t req_buf[::rclcpp::detail::buffer_bounds<RequestType>::tx];
        size_t req_len = 0;
        if (RequestType::ffi_serialize(&req, req_buf, sizeof(req_buf), &req_len) != 0) {
            return Fut();
        }

        int64_t seq = ::rclcpp::detail::SEQUENCE_ID_UNKNOWN;
        nros_cpp_ret_t ret =
            nros_cpp_service_client_send_request_seq(storage_, req_buf, req_len, &seq);
        if (ret != 0) return Fut();

        // Keyed by `seq` and linked into this client's pending
        // list: the reply naming `seq` reaches this future and no other.
        return Fut(storage_, &nros_cpp_service_client_take_response_seq, seq, &pending_,
                   executor_ // what `Future::wait_for` drives
        );
    }

#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    /// `rclcpp::Client::async_send_request(SharedRequest)`.
    /// ADOPT-BOUNDED.
    ///
    /// The stock client builds its request with `std::make_shared` and hands
    /// the pointer over; this sends `*request` exactly as
    /// `send_request(const Request&)` does and returns the same
    /// `rclcpp::Future`, which `spin_until_future_complete` takes and whose
    /// `get()` returns the reply as a `std::shared_ptr<Response>`.
    ///
    /// The future is keyed by the request's sequence id, as
    /// upstream's is: several may be in flight on one client and each gets its
    /// own reply. THE BOUND is `send_request`'s: the transport's own
    /// outstanding-request limit, past which the send is refused and the
    /// future comes back empty. A null `request` returns an empty future
    /// (`valid()` false).
    ///
    /// Absent on a freestanding build, where there is no `<memory>`: send the
    /// request by reference with `send_request(req)`.
    ///
    /// Returns upstream's `FutureAndRequestId`: the future as
    /// `.future` and the request's sequence id as `.request_id`, with `get()`,
    /// `wait_for()`, `valid()` and `share()` beside them.
    FutureAndRequestId async_send_request(const ::std::shared_ptr<RequestType>& request) {
        if (!request) return FutureAndRequestId();
        ::rclcpp::Future<ResponseType> f = send_request(*request);
        const int64_t id = f.valid() ? f.link_.seq : ::rclcpp::detail::SEQUENCE_ID_UNKNOWN;
        return FutureAndRequestId(static_cast<::rclcpp::Future<ResponseType>&&>(f), id);
    }
#endif // NROS_CPP_HAS_SHARED_PTR

#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    /// `rclcpp::Client::async_send_request(request, callback)`.
    /// ADOPT-BOUNDED.
    ///
    /// Sends `*request` as the one-argument form does and returns the request
    /// shared (`FutureAndRequestId::share()`), as upstream's callback form does.
    /// When the reply arrives, `callback(future)` runs from the executor,
    /// during a spin, with a `SharedFuture` whose `get()` returns it.
    ///
    /// What runs it: a 1 ms timer this client registers on its executor the
    /// first time a callback is given, and cancels whenever no callback is
    /// waiting, so an idle client costs one callback slot and no wake-ups.
    /// Upstream's executor dispatches the reply to the client and looks the
    /// callback up by sequence number; here the client polls its own requests
    /// on that timer, so a callback runs up to one timer period after the
    /// reply is taken. A request removed with `remove_pending_request` (or
    /// whose client is destroyed) never runs its callback, as upstream's does
    /// not. A send the transport refuses returns an invalid future and the
    /// callback is dropped.
    ///
    /// THE BOUND: the callback type is `void(SharedFuture)`. Upstream's
    /// `void(SharedFutureWithRequest)` overload is not provided.
    template <typename CallbackT>
    SharedFutureAndRequestId async_send_request(const ::std::shared_ptr<RequestType>& request,
                                                CallbackT&& callback) {
        SharedFutureAndRequestId shared = async_send_request(request).share();
        if (!shared.valid() || executor_ == nullptr) return shared;
        if (callback_pump_ == nullptr) {
            CallbackPump* p = new CallbackPump();
            p->executor = executor_;
            callback_pump_ = p;
        }
        CallbackPump* pump = static_cast<CallbackPump*>(callback_pump_);
        pump->pending.emplace_back(
            shared, ::std::function<void(SharedFuture)>(static_cast<CallbackT&&>(callback)));
        pump->arm();
        return shared;
    }
#endif

    /// `rclcpp::Client::remove_pending_request(future)`.
    /// ADOPT-BOUNDED.
    ///
    /// Forgets the request `future` is waiting on: the future is cancelled
    /// (`valid()` false afterwards) and its reply will not be delivered
    /// through it. Returns true if `future` was a pending request of THIS
    /// client, false if it was already taken or cancelled, or belongs to
    /// another client — upstream's "was it in the pending map".
    ///
    /// As upstream does, this erases the request keyed by its sequence number:
    /// a reply that arrives later is DROPPED, never taken by a
    /// future this client hands out afterwards.
    ///
    /// THE BOUND, for a backend that cannot assign ids only: the late reply
    /// cannot say whose it is, so the NEXT reply that comes back without an id
    /// is dropped in its place (`rclcpp::detail::PendingList::orphans`) rather
    /// than handed to a newer request. Every in-tree backend assigns ids.
    template <size_t RespCap>
    bool remove_pending_request(::rclcpp::Future<ResponseType, RespCap>& future) {
        if (!future.valid() || future.link_.storage != static_cast<void*>(storage_)) {
            return false;
        }
        future.cancel();
        return true;
    }

    /// `remove_pending_request(const FutureAndRequestId&)`: the
    /// stock `minimal_client`'s spelling, on what `async_send_request` returns.
    bool remove_pending_request(FutureAndRequestId& future) {
        return remove_pending_request(future.future);
    }

    /// `remove_pending_request(int64_t request_id)`. Forgets the
    /// pending request with that sequence id: the future waiting on it becomes
    /// invalid and a reply that arrives later is dropped. False when this
    /// client has no pending request with that id.
    bool remove_pending_request(int64_t request_id) { return pending_.remove_seq(request_id); }

#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    /// `remove_pending_request(const SharedFutureAndRequestId&)`:
    /// by its request id. Every copy of the shared future then settles to a
    /// null response on its next poll.
    bool remove_pending_request(const SharedFutureAndRequestId& future) {
        return remove_pending_request(future.request_id);
    }
#endif

    /// `rclcpp::Client::prune_pending_requests()`.
    ///
    /// Forgets every request this client has in flight, exactly as
    /// `remove_pending_request` forgets one: each waiting future becomes
    /// invalid (`valid()` false) and a reply that arrives later is dropped.
    /// Returns how many requests were pending. A future whose reply had
    /// already arrived is not pending and keeps it.
    size_t prune_pending_requests() { return pending_.prune(); }

    /// Send a request and block until a reply is received.
    ///
    /// Spins the executor internally (like the runtime's `Promise::wait`).
    /// Never calls ~~`zpico_get`~~ — all I/O is driven by `spin_once`.
    ///
    /// @param req          Request to send.
    /// @param resp         Output response struct (filled on success).
    /// @param timeout_ms   Maximum wait time (default 5000ms).
    /// @return Result indicating success, timeout, or failure.
    Result call(const RequestType& req, ResponseType& resp, uint32_t timeout_ms = 5000) {
        return call_sized<::rclcpp::rx_buffer_capacity<ResponseType>::value>(req, resp, timeout_ms);
    }

    /// @ref call with the REPLY buffer sized by the caller.
    template <size_t RespCap>
    Result call_sized(const RequestType& req, ResponseType& resp, uint32_t timeout_ms = 5000) {
        if (!initialized_ || !executor_) return Result(::rclcpp::ErrorCode::NotInitialized);
        auto fut = send_request_sized<RespCap>(req);
        return fut.wait(executor_, timeout_ms, resp);
    }

    /// Send a request and block up to `timeout_ms` for the
    /// reply WITHOUT spinning the executor, so this is safe to call from inside
    /// a subscription/timer callback (where `call()`/`Future::wait` would return
    /// `Reentrant`). It sends then sleep-polls the reply queue.
    ///
    /// CONSTRAINT: usable from a callback only on a MULTI-THREADED backend
    /// (zenoh MT, cyclonedds), where the backend's own read task delivers the
    /// reply into the client's queue while this loop yields. On a
    /// single-threaded / polled backend the reply can only arrive via
    /// `spin_once` — which the callback is blocking — so it will TIME OUT; use
    /// `call()` from the main loop there. Keep `timeout_ms` SHORT (tens of ms):
    /// this blocks the executor's dispatch thread for its duration.
    ///
    /// @param req          Request to send.
    /// @param resp         Output response struct (filled on success).
    /// @param timeout_ms   Maximum wait (default 100ms).
    /// @return success on a received reply; ErrorCode::Timeout on no reply in
    ///         time; NotInitialized / Error otherwise.
    Result call_polling(const RequestType& req, ResponseType& resp, uint32_t timeout_ms = 100) {
        return call_polling_sized<::rclcpp::rx_buffer_capacity<ResponseType>::value>(req, resp,
                                                                                     timeout_ms);
    }

    /// @ref call_polling with the REPLY buffer sized by the caller (issue
    /// 0964). The request buffer stays on the estimate: it is transmit
    /// scratch, where an over-estimate only wastes stack.
    template <size_t RespCap>
    Result call_polling_sized(const RequestType& req, ResponseType& resp,
                              uint32_t timeout_ms = 100) {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        uint8_t req_buf[::rclcpp::detail::buffer_bounds<RequestType>::tx];
        size_t req_len = 0;
        if (RequestType::ffi_serialize(&req, req_buf, sizeof(req_buf), &req_len) != 0) {
            return Result(::rclcpp::ErrorCode::Error);
        }
        uint8_t resp_buf[RespCap];
        size_t resp_len = 0;
        nros_cpp_ret_t ret = nros_cpp_service_client_call_raw(
            storage_, req_buf, req_len, resp_buf, sizeof(resp_buf), &resp_len, timeout_ms);
        if (ret != 0) return Result(ret);
        if (resp_len == 0) return Result(::rclcpp::ErrorCode::Timeout);
        if (ResponseType::ffi_deserialize(resp_buf, resp_len, &resp) != 0) {
            return Result(::rclcpp::ErrorCode::Error);
        }
        return Result::success();
    }

    /// `rclcpp::Client::take_response(response, request_header)`.
    ///
    /// Takes the next reply off this client WITH its request header, upstream
    /// `rmw_take_response`'s `rmw_request_id_t`:
    /// `request_header.sequence_number` is the id the request went out under
    /// (the `request_id` of the `FutureAndRequestId` that sent it), always;
    /// `request_header.writer_guid` is this client's request-writer GUID where
    /// the backend reports one (zenoh, Cyclone DDS, XRCE-DDS), all zero where
    /// it does not.
    ///
    /// As upstream's, this takes WHATEVER reply is next and touches no pending
    /// future: a reply taken here is not delivered to the future that sent its
    /// request, so a caller mixing the two owns the correlation — the header
    /// is what it correlates on. Non-blocking; replies arrive through
    /// `spin_once`.
    ///
    /// @return Result::success() with `response` and `request_header` filled;
    ///         ErrorCode::TryAgain if no reply is waiting;
    ///         ErrorCode::NotInitialized, the FFI error code, or
    ///         ErrorCode::Error (the reply did not deserialize) otherwise.
    ///
    /// UPSTREAM PARITY: upstream returns `bool` and throws on a failed take;
    /// the C++ API has no exceptions, so a failure and "no reply yet" are
    /// distinguished by the `Result` instead — whose explicit `operator bool`
    /// keeps `if (client.take_response(resp, header))` compiling.
    Result take_response(ResponseType& response, rmw_request_id_t& request_header) {
        return take_response_sized<::rclcpp::rx_buffer_capacity<ResponseType>::value>(
            response, request_header);
    }

    /// @ref take_response with the receive buffer sized by the CALLER (issue
    /// 0964). This IS a receive buffer: the reply is deserialized out of it,
    /// so an under-estimate truncates. See @ref PollSubscription::take_sized.
    template <size_t RespCap>
    Result take_response_sized(ResponseType& response, rmw_request_id_t& request_header) {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        uint8_t buf[RespCap];
        size_t len = 0;
        rmw_request_id_t header{};
        nros_cpp_ret_t ret = nros_cpp_service_client_take_response_with_request_id(
            storage_, buf, sizeof(buf), &len, &header);
        if (ret != 0) return Result(ret);
        if (len == 0) return Result(::rclcpp::ErrorCode::TryAgain);
        if (ResponseType::ffi_deserialize(buf, len, &response) != 0) {
            return Result(::rclcpp::ErrorCode::Error);
        }
        request_header = header;
        return Result::success();
    }

    /// Check if the client is initialized and valid.
    bool is_valid() const { return initialized_; }

    /// Read back the service name this client was created on.
    ///
    /// See @ref rclcpp::Client::get_service_name, which is the same accessor on
    /// the dispatch half and states why each half keeps its own copy of the name
    /// rather than sharing one.
    const char* get_service_name() const { return initialized_ ? service_name_ : ""; }

    /// The QoS the backend GRANTED this client's REQUEST endpoint — the
    /// publisher that sends calls.
    ///
    /// ONE create builds TWO endpoints that negotiate against DIFFERENT peers,
    /// so this and @ref get_response_subscription_actual_qos are two answers and
    /// neither stands for the other. A policy the backend cannot report is an
    /// ABSENCE (`ReliabilityPolicy::Unknown` and friends), never the request echoed
    /// back — see @ref Publisher::get_actual_qos.
    ///
    /// This half OWNS its `RmwServiceClient`, so it passes `storage_` and the
    /// ~~`callback_mode_`~~ branch is gone. See
    /// @ref rclcpp::Client::get_request_publisher_actual_qos for why the
    /// dispatch half answers too — the client comes out the way the SERVICE did
    /// and not the way the subscription did, because both
    /// service halves have an `executor_` beside the index.
    ///
    /// UPSTREAM PARITY: upstream has no poll-style service client, so the method
    /// name is borrowed from `rclcpp::Client` on the type that is ours.
    ::rclcpp::QoS get_request_publisher_actual_qos() const { return actual_qos_half(true); }

    /// The QoS the backend GRANTED this client's RESPONSE endpoint — the
    /// subscription that receives replies. See
    /// @ref get_request_publisher_actual_qos.
    ::rclcpp::QoS get_response_subscription_actual_qos() const { return actual_qos_half(false); }

    /// Graph-aware "is the matching server up?" probe, behind
    /// @ref service_is_ready.
    ///
    /// Returns the RMW backend's matched-server view:
    /// * `ok(true)` — at least one matching server is currently visible.
    /// * `ok(false)` — no matching server discovered yet.
    /// * `error(Unsupported)` — backend cannot answer (e.g. XRCE without
    ///           participant enumeration); caller must fall back to a timed
    ///           `wait_for_service` or assume reachability.
    /// * `error(<code>)` — the probe itself failed.
    ///
    /// Never spins the executor — synchronous, safe to call from
    /// inside callbacks. The tri-state result keeps "don't know" and "no"
    /// apart, where @ref service_is_ready, upstream's `bool`, reads both as
    /// not ready.
    ///
    /// The split put this on THIS half only, because
    /// `nros_cpp_service_client_server_available` read the `RmwServiceClient` in
    /// `storage_` and a dispatch client has none. The 2026-09-28 follow-up gave
    /// that entry point the `(executor, handle_id)` arm, so `rclcpp::Client<S>`
    /// and `rclcpp::ClientHandle<S>` answer it too; this half keeps passing its
    /// own `storage_`, and the FFI takes exactly one of the two roads.
    ::rclcpp::ResultOf<bool> probe_service_is_ready() const {
        if (!initialized_)
            return ::rclcpp::ResultOf<bool>::error(::rclcpp::ErrorCode::NotInitialized);
        int32_t out = -1;
        nros_cpp_ret_t ret = nros_cpp_service_client_server_available(
            const_cast<uint8_t*>(storage_), nullptr, 0, &out);
        // A failed CALL and a backend that cannot ANSWER are different facts,
        // and the old `int` form reported both as `-1`. Keep them apart.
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

    /// Block until a matching service server is discoverable.
    ///
    /// Mirrors `rclcpp::ClientBase::wait_for_service`. Prefer this over
    /// hand-rolling a retry loop around the first `call()` / `send_request()`:
    /// it waits for the actual condition instead of guessing an attempt count,
    /// and it re-probes, so a server that starts AFTER the wait begins is still
    /// seen (a single liveliness query samples the router's current token list
    /// and terminates).
    ///
    /// Spins the executor cooperatively while probing, so do NOT call it from
    /// inside a callback — use the non-blocking `service_is_ready()` there.
    ///
    /// Returns ok when the server is visible, `Timeout` when the budget
    /// elapses, `Unsupported` at once when the backend cannot know (XRCE;
    /// a caller that may send blind proceeds).
    ///
    /// **The budget is REQUIRED**. Upstream's default is
    /// `-1`, WAIT FOREVER; this call cannot (the blocking-API rule: it drives the executor
    /// cooperatively, and a wait that never returns starves every other entity
    /// on a single-threaded transport), and `uint32_t` has no value to port -1
    /// to. It used to default to 5000, so a ported argument-free
    /// `client->wait_for_service()` returned `Timeout` after five seconds where
    /// upstream was still waiting — and `[[nodiscard]]` does not catch
    /// `if (!client->wait_for_service())`, which is what upstream code writes.
    /// The no-argument form is now a compile error carrying
    /// `NROS_RCLCPP_REFUSE_UNBOUNDED_WAIT`.
    ///
    /// The split put this on THIS half only; the 2026-09-28 follow-up gave
    /// the FFI the arena arm, so the dispatch half answers it too — see
    /// @ref service_is_ready. This half passes its own `storage_` and a
    /// `handle_id` the FFI ignores on that road.
    Result wait_for_service(uint32_t timeout_ms) {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_service_client_wait_for_service(storage_, executor_, 0, timeout_ms));
    }

    /// **REFUSED** — `wait_for_service()` with no budget.
    ///
    /// A member template rather than `= delete` for the C++14 reason given on
    /// `Executor::spin_once()`: a deleted function carries no message there.
    template <typename T = void> Result wait_for_service() {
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
    Result wait_for_service(::std::chrono::duration<Rep, Period> timeout) {
        const int64_t ms = ::rclcpp::detail::chrono_wait_budget_ms(timeout);
        if (ms < 0) {
            NROS_RCLCPP_SAY_REFUSED(NROS_RCLCPP_REFUSE_UNBOUNDED_WAIT_RUNTIME);
            return Result(::rclcpp::ErrorCode::Unsupported);
        }
        return wait_for_service(static_cast<uint32_t>(ms));
    }
#endif // NROS_CPP_HAS_STD_CHRONO

    /// Destructor -- releases the service client.
    ///
    /// Unconditional: every `PollClient<S>` owns an
    /// `RmwServiceClient` in `storage_`. The `!callback_mode_` guard this
    /// replaced existed because one class served two owners; the dispatch entity
    /// is `rclcpp::Client<S>` now and has no storage to free.
    ///
    /// A future still waiting on this client becomes invalid
    /// (`valid()` false) rather than pointing at freed storage.
    ~PollClient() {
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
        drop_callback_pump();        // its timer stops before the requests go
#endif
        pending_.orphan_all();
        if (initialized_) {
            nros_cpp_service_client_destroy(storage_);
        }
        initialized_ = false;
    }

    // Move semantics (non-copyable). Relocation goes through the
    // `nros_cpp_service_client_relocate` runtime call. Issue
    // 2009 — the futures pending on `other` follow the client to its new
    // address; the ones pending on a client that is moved OVER are orphaned.
    PollClient(PollClient&& other)
        : executor_(other.executor_), initialized_(other.initialized_), service_name_{} {
        ::rclcpp::detail::assign_entity_name(service_name_, other.service_name_);
        if (other.initialized_) {
            nros_cpp_service_client_relocate(other.storage_, storage_);
        }
        other.pending_.move_to(pending_, static_cast<void*>(storage_));
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
#endif
        callback_pump_ = other.callback_pump_;
        other.callback_pump_ = nullptr;
        other.initialized_ = false;
    }

    PollClient& operator=(PollClient&& other) {
        if (this != &other) {
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
            drop_callback_pump();
#endif
            pending_.orphan_all();
            if (initialized_) {
                nros_cpp_service_client_destroy(storage_);
            }
            executor_ = other.executor_;
            initialized_ = other.initialized_;
            ::rclcpp::detail::assign_entity_name(service_name_, other.service_name_);
            if (other.initialized_) {
                nros_cpp_service_client_relocate(other.storage_, storage_);
            }
            other.pending_.move_to(pending_, static_cast<void*>(storage_));
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
#endif
            callback_pump_ = other.callback_pump_;
            other.callback_pump_ = nullptr;
            other.initialized_ = false;
        }
        return *this;
    }

    /// Default constructor -- creates an uninitialized service client.
    /// Use `Node::create_client()` to initialize.
    PollClient() : storage_(), executor_(nullptr), initialized_(false), service_name_{} {}

  private:
    PollClient(const PollClient&) = delete;
    PollClient& operator=(const PollClient&) = delete;

    friend class ::rclcpp::Node;

#if defined(NROS_CPP_HAS_SHARED_PTR)  // hosted-family: shared-ptr-interop
#if defined(NROS_CPP_HAS_STD_PROMISE) // hosted-family: shared-future-interop
    /// What a `SharedFutureAndRequestId` drives: the request's own
    /// future, moved off the caller, and the promise every copy waits on. The
    /// pump cell is the first member so a `shared_ptr<PumpCell>` can alias this
    /// object and keep it alive for as long as any copy exists.
    struct SharedRequestState {
        ::rclcpp::detail::PumpCell cell;
        ::rclcpp::Future<ResponseType> future;
        ::std::promise<::std::shared_ptr<ResponseType>> promise;
        bool settled = false;

        ::rclcpp::detail::PumpCell& pump_cell() { return cell; }
        bool is_settled() const { return settled; }
        void settle(::std::shared_ptr<ResponseType> v) {
            settled = true;
            promise.set_value(static_cast<::std::shared_ptr<ResponseType>&&>(v));
        }
    };
#else
    /// The same, with no `std::promise` to wait on (a libstdc++ without
    /// threads): the value lands in a shared slot every copy reads. The slot,
    /// and so its pump cell, is the first member.
    struct SharedRequestState {
        ::rclcpp::detail::SharedSlot<::std::shared_ptr<ResponseType>> slot;
        ::rclcpp::Future<ResponseType> future;

        ::rclcpp::detail::PumpCell& pump_cell() { return slot.cell; }
        bool is_settled() const { return slot.settled; }
        void settle(::std::shared_ptr<ResponseType> v) {
            slot.value = static_cast<::std::shared_ptr<ResponseType>&&>(v);
            slot.settled = true;
        }
    };
#endif

    /// One poll of a shared request: settle it with the reply, or with a null
    /// response once it can never be answered (removed, or its client
    /// destroyed / moved over), so no copy waits forever.
    static void pump_request(void* ctx) {
        SharedRequestState* st = static_cast<SharedRequestState*>(ctx);
        if (st->is_settled()) return;
        if (st->future.is_ready()) {
            st->settle(st->future.get());
        } else if (!st->future.valid()) {
            st->settle(::std::shared_ptr<ResponseType>());
        }
    }

    /// The requests that were given a callback, and the timer
    /// that runs them. On the heap, so the timer's context survives the
    /// client being moved; the client's destructor releases the timer.
    struct CallbackPump {
        void* executor = nullptr;
        size_t timer_id = 0;
        bool timer_live = false;
        bool armed = false;
        ::std::vector<::std::pair<SharedFutureAndRequestId, ::std::function<void(SharedFuture)>>>
            pending;

        CallbackPump() {}
        CallbackPump(const CallbackPump&) = delete;
        CallbackPump& operator=(const CallbackPump&) = delete;
        ~CallbackPump() {
            if (timer_live) (void)nros_cpp_timer_release(executor, timer_id);
        }

        /// Make the timer fire: create it on the first callback, restart it
        /// after it was cancelled for want of one.
        void arm() {
            if (armed) return;
            if (!timer_live) {
                if (nros_cpp_timer_create(executor, 1, &CallbackPump::on_tick, this, &timer_id) !=
                    0) {
                    return;
                }
                timer_live = true;
            } else if (nros_cpp_timer_reset(executor, timer_id) != 0) {
                return;
            }
            armed = true;
        }

        /// One tick: run the callback of every request that has settled. The
        /// ready ones are taken out first, so a callback may send again.
        static void on_tick(void* ctx) {
            CallbackPump* p = static_cast<CallbackPump*>(ctx);
            ::std::vector<
                ::std::pair<SharedFutureAndRequestId, ::std::function<void(SharedFuture)>>>
                ready;
            for (size_t i = 0; i < p->pending.size();) {
                if (p->pending[i].first.is_ready()) {
                    ready.push_back(static_cast<decltype(ready[0])&&>(p->pending[i]));
                    p->pending.erase(p->pending.begin() + static_cast<long>(i));
                } else {
                    ++i;
                }
            }
            if (p->pending.empty() && p->armed) {
                (void)nros_cpp_timer_cancel(p->executor, p->timer_id);
                p->armed = false;
            }
            for (auto& r : ready) {
                // A removed request settles to a null response: no callback.
                if (r.first.get()) r.second(r.first.future);
            }
        }
    };

    void drop_callback_pump() {
        delete static_cast<CallbackPump*>(callback_pump_);
        callback_pump_ = nullptr;
    }

    static SharedFutureAndRequestId share_request(FutureAndRequestId&& f) {
        SharedFutureAndRequestId out;
        out.request_id = f.request_id;
        if (!f.future.valid()) return out; // an empty future shares as an empty one
        ::std::shared_ptr<SharedRequestState> st = ::std::make_shared<SharedRequestState>();
        st->pump_cell().fn = &PollClient::pump_request;
        st->pump_cell().ctx = st.get();
        st->pump_cell().executor = f.future.executor_;
        st->future = static_cast<::rclcpp::Future<ResponseType>&&>(f.future);
        f.request_id = ::rclcpp::detail::SEQUENCE_ID_UNKNOWN;
#if defined(NROS_CPP_HAS_STD_PROMISE) // hosted-family: shared-future-interop
        ::std::shared_future<::std::shared_ptr<ResponseType>> sf = st->promise.get_future().share();
        ::std::shared_ptr<::rclcpp::detail::PumpCell> cell(st, &st->cell);
        out.future = SharedFuture(sf, cell);
#else
        out.future = SharedFuture(
            ::std::shared_ptr<::rclcpp::detail::SharedSlot<::std::shared_ptr<ResponseType>>>(
                st, &st->slot));
#endif
        pump_request(st.get()); // a reply already in settles now
        return out;
    }
#endif

    /// The two directions differ only in which out-pointer is read, so one
    /// body serves both and they cannot end up swapped.
    ///
    /// `executor` is always NULL and `handle_id` always 0 here: this half owns
    /// its client, so `storage_` is the road, and the FFI takes exactly one of
    /// the two.
    ::rclcpp::QoS actual_qos_half(bool request) const {
        nros_cpp_qos_t req{};
        nros_cpp_qos_t resp{};
        if (!initialized_) return ::rclcpp::detail::qos_all_unknown();
        if (nros_cpp_service_client_get_actual_qos(static_cast<const void*>(storage_), nullptr, 0,
                                                   &req, &resp) != 0) {
            return ::rclcpp::detail::qos_all_unknown();
        }
        return ::rclcpp::detail::qos_from_ffi(request ? req : resp);
    }

    alignas(8) uint8_t storage_[NROS_SERVICE_CLIENT_SIZE];
    void* executor_;
    bool initialized_;
    /// The futures this client has requests in flight for, keyed
    /// by sequence id. Two words; the entries are the futures themselves.
    ::rclcpp::detail::PendingList pending_;
    /// The `CallbackPump`, once a request is sent with a
    /// callback; null otherwise. A pointer in EVERY configuration, so the
    /// hosted and freestanding layouts agree; only a hosted
    /// build ever sets it.
    void* callback_pump_ = nullptr;
    /// The service name, kept C++-side for `get_service_name()`.
    /// See `rclcpp::Client`'s field of the same name.
    char service_name_[::rclcpp::SERVICE_NAME_MAX];
};

} // namespace rclcpp

// Out-of-line definition of the future-style `Node::create_client<S>()`. Placed
// after the class for the reason every entity's is: a consumer
// pays for this template only when it uses a poll client.
#include "rclcpp/node.hpp"

namespace rclcpp {
template <typename S>
Result Node::create_client(::rclcpp::PollClient<S>& out, const char* service_name,
                           const ::rclcpp::QoS& qos) {
    if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
    nros_cpp_qos_t ffi_qos = ::rclcpp::detail::qos_to_ffi(qos);
    nros_cpp_ret_t ret = nros_cpp_service_client_create(
        &handle_, service_name, S::TYPE_NAME, S::Request::TYPE_HASH, ffi_qos, out.storage_);
    if (ret == 0) {
        out.executor_ = executor_handle_;
        // Remember the name for `get_service_name()`; the runtime
        // takes `service_name` and drops it.
        ::rclcpp::detail::assign_entity_name(out.service_name_, service_name);
        out.initialized_ = true;
    }
    return Result(ret);
}
} // namespace rclcpp

#endif // NROS_RCLCPP_POLLING_CLIENT_HPP
