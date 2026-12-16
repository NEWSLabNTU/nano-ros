// nros-cpp: the DISPATCH service client
// Freestanding C++ -- no exceptions, no STL required

/**
 * @file client.hpp
 * @ingroup grp_service
 * @brief `rclcpp::Client<S>` — the arena-registered (callback-style) service
 *        client, and `Client<S>::SharedPtr` = `rclcpp::ClientHandle<S>`.
 *
 * The FUTURE-style client — caller-owned storage, `send_request()` / `call()` /
 * `wait_for_service()` — is `rclcpp::PollClient<S>` in
 * `rclcpp/polling_client.hpp`. See there for why the two are
 * separate types.
 */

#ifndef NROS_RCLCPP_CLIENT_HPP
#define NROS_RCLCPP_CLIENT_HPP

#include <cstdint>
#include <cstddef>

#include "rclcpp/detail/callback_context.hpp" // The handler IS the arena context
#include "rclcpp/client_handle.hpp"           // What `Client<S>::SharedPtr` IS
#include "rclcpp/detail/config.hpp"
#include "rclcpp/detail/entity_name.hpp" // The one entity-name copy
#include "rclcpp/logging.hpp"            // NROS_RCLCPP_REFUSE_* + rclcpp::detail::refuse
#include "rclcpp/result.hpp"
#include "rclcpp/size_bound.hpp" // rclcpp::detail::buffer_bounds<M>::tx — the request scratch bound

#include "rclcpp/detail/nros_cpp_ffi.h"
#include "rclcpp/detail/driven_future.hpp" // `Client<S>::SharedFuture`

// `get_actual_qos()` returns a `rclcpp::QoS` BY VALUE from an
// inline body, so the complete type must be here, not only by the time
// `rclcpp/node.hpp` is pulled in below.
//
// AFTER `nros_cpp_ffi.h`, never before: `qos.hpp` defines the four
// `nros_cpp_qos_*_t` enums ITSELF under `#ifndef NROS_CPP_FFI_H`, so
// reaching it first makes the cbindgen header a REDEFINITION of all four.
#include "rclcpp/qos.hpp"

// `nros_cpp_service_client_register` is excluded from
// cbindgen (its Rust signature uses `RawResponseCallback`, an external-crate
// type alias). Declare it locally with a matching fn-ptr typedef.
// (`nros_cpp_service_client_send_on_handle` takes no callback, so it comes from
// the cbindgen header.)
extern "C" {
typedef void (*nros_cpp_service_response_callback_t)(const uint8_t* data, size_t len, void* ctx);

nros_cpp_ret_t nros_cpp_service_client_register(const nros_cpp_node_t* node,
                                                const char* service_name, const char* type_name,
                                                const char* type_hash, nros_cpp_qos_t qos,
                                                nros_cpp_service_response_callback_t callback,
                                                void* context, uint8_t sched_context,
                                                size_t* out_handle_id);
} // extern "C"

/// `rclcpp::Node` is named by the friend declaration below and by the
/// out-of-line `Node::create_*` bodies further down. `rclcpp/node.hpp` (included
/// below, after the class, so a consumer pays only for the entities it uses)
/// has the definition; a qualified friend needs the name to EXIST first, which
/// an unqualified `friend class Node;` used to supply implicitly.
///
/// Declared in `rclcpp::`, which is where the definition lives.
namespace rclcpp {
class Node;
}

// ============================================================================
// `rclcpp::Client<S>` -- DEFINED here (rclcpp:: is the home)
// ============================================================================
//
// The definition moved from `nros::` to `rclcpp::` (the `nros::`
// alias is gone). The nested `SharedPtr` / `ConstSharedPtr` / `UniquePtr`
// aliases live on the class itself, so the rclcpp way of indexing types
// (`rclcpp::Client<S>::SharedPtr`) resolves with no wrapper in between.
namespace rclcpp {

/// Dispatch service client for a ROS 2 service — the rclcpp model.
///
/// A response handler is registered into the executor arena, which owns the
/// `RmwServiceClient` and runs the handler during `spin_once`. The service type
/// `S` must provide nested `Request` and `Response` types with `TYPE_NAME`,
/// `TYPE_HASH`, `SERIALIZED_SIZE_MAX`, `ffi_serialize()`, and
/// `ffi_deserialize()`.
///
/// THIS OBJECT IS BOOKKEEPING PLUS ITS VERBS (amended
/// 2026-09-28). The client, the
/// reply buffer, the handler and its context are all the arena's; W3 made the
/// arena's trampoline context the user's HANDLER rather than `&out`, so after
/// registration nothing of the caller's is referenced and this object is freely
/// movable.
///
/// What it does hold is what a REGISTRATION can be asked about and the arena
/// cannot be asked for by an index alone: `{initialized_, handle_id_,
/// executor_, service_name_}`. `executor_` and `handle_id_` are the pair that
/// names the arena entry — and they are also the argument list of
/// `nros_cpp_service_client_send_on_handle`, which is why @ref
/// async_send_request needs nothing more. `service_name_` is the
/// C++-side copy, because the runtime takes the name at create and drops it.
///
/// THE SAME PAIR IS NOW THE WHOLE VERB SET. 2026-09-28 added @ref
/// service_is_ready and @ref wait_for_service, which W9 had to leave off — and
/// it added no member to do it: both FFI entry points took caller storage and
/// now take `(storage, executor, handle_id)` beside it, so `{executor_,
/// handle_id_}` answers three verbs rather than one. The object is still
/// bookkeeping over an arena entry; what changed is how much of the arena an
/// index can be asked about.
///
/// Measured (and re-measured), across `examples/`, `tests/`,
/// `book/` and `packages/`: a dispatch client has exactly ONE verb INVOKED on
/// it, `async_send_request`, at one example site plus the move probe W3 added.
/// That is why `Client<S>::SharedPtr` is a two-word `rclcpp::ClientHandle<S>` — a
/// handle with verbs, not the empty keep-alive `ServiceHandle<S>` is, and not an
/// `Owned<Client<S>>`, because the arena owns the entity and the caller does
/// not. The census says what ported source REACHES FOR today; it is not the
/// argument for which verbs a registration can answer, which is why the two
/// discovery reads landed on the handle as well.
///
/// Usage:
/// ```cpp
/// void on_response(const AddTwoInts::Response& resp) { /* ... */ }
/// rclcpp::Client<AddTwoInts> client;
/// RCLCPP_TRY(node.create_client(client, "/add_two_ints", &on_response));
/// RCLCPP_TRY(client.async_send_request(req));
/// // ... or, in ported shape:
/// auto handle = node.create_client<AddTwoInts>("/add_two_ints", &on_response);
/// RCLCPP_TRY(handle.async_send_request(req));
/// ```
template <typename S> class Client {
  public:
    /// `rclcpp::Client<S>::SharedPtr`.
    ///
    /// `rclcpp::Client<S>::SharedPtr member_;` is how ported source declares a
    /// client member, so this alias must exist on every target — which
    /// `std::shared_ptr` does not.
    ///
    /// IT IS NOT A POINTER TO A `Client<S>`. A registered client is the
    /// arena's; what this names is `rclcpp::ClientHandle<S>` — two words,
    /// copyable, carrying exactly the one verb the census says a dispatch client
    /// is asked for. See `client_handle.hpp`.
    using SharedPtr = ::rclcpp::ClientHandle<S>;
    /// `rclcpp::Client<S>::ConstSharedPtr` — see `SharedPtr`. The same handle:
    /// `async_send_request` is `const` on it (the handle is two words the caller
    /// owns; the mutation is the arena's), so there is no mutable/const
    /// distinction to draw.
    using ConstSharedPtr = ::rclcpp::ClientHandle<S>;
    /// `rclcpp::Client<S>::UniquePtr` — see `SharedPtr`.
    using UniquePtr = ::rclcpp::ClientHandle<S>;

    using RequestType = typename S::Request;
    using ResponseType = typename S::Response;

#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    /// Upstream's `Client<S>::SharedRequest` / `SharedResponse` /
    /// `SharedFuture`, the names a ported per-request callback is spelled in
    /// (`[](rclcpp::Client<S>::SharedFuture f) { f.get()->sum; }`). The same
    /// types as `PollClient<S>`'s, which is the client that sends such a request.
    using SharedRequest = ::std::shared_ptr<RequestType>;
    using SharedResponse = ::std::shared_ptr<ResponseType>;
#if defined(NROS_CPP_HAS_STD_PROMISE) // hosted-family: shared-future-interop
    using SharedFuture = ::rclcpp::detail::DrivenSharedFuture<SharedResponse>;
#else
    using SharedFuture = ::rclcpp::detail::PumpedSharedFuture<SharedResponse>;
#endif
#endif

    /// Typed response-handler signature for the
    /// *callback-style* client (rclcpp async dispatch). The handler runs during
    /// `spin_once` when a reply arrives for a request sent via
    /// `async_send_request`.
    ///
    /// The ~~`TypedResponseFnWithCtx`~~ sibling is deleted, for the
    /// reason stated on `Service<S>::TypedServiceFn`: the SFINAE guard on
    /// `Node::create_client` admits only a `void(*)(const Response&)`, so no
    /// overload could set it and the branch reading it was unreachable.
    using TypedResponseFn = void (*)(const ResponseType& response);

    /// THE ONE VERB. Send a request; the reply is delivered
    /// to the registered response handler during `spin_once` (no Future).
    /// Returns immediately after sending.
    ///
    /// UPSTREAM PARITY: upstream's `async_send_request(req)` returns a
    /// `std::shared_future<Response::SharedPtr>` and its two-argument form takes
    /// a callback per REQUEST. Ours returns a `Result` and the handler is bound
    /// once, at registration — ledgered at `cpp:Client::async_send_request`,
    /// divergence / adopt. What changed with the split is only that the
    /// ~~`callback_mode_`~~ check is gone with the flag: every `rclcpp::Client<S>`
    /// is a dispatch client now, and the future-style road is
    /// `rclcpp::PollClient<S>`.
    Result async_send_request(const RequestType& req) {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        uint8_t req_buf[::rclcpp::detail::buffer_bounds<RequestType>::tx];
        size_t req_len = 0;
        if (RequestType::ffi_serialize(&req, req_buf, sizeof(req_buf), &req_len) != 0) {
            return Result(::rclcpp::ErrorCode::Error);
        }
        return Result(
            nros_cpp_service_client_send_on_handle(executor_, handle_id_, req_buf, req_len));
    }

    /// Check if the client was registered.
    bool is_valid() const { return initialized_; }

    /// Read back the service name this client was created on.
    ///
    /// rclcpp's `ClientBase::get_service_name`, and the client half of "four
    /// entity families, one accessor" (ledger rows `cpp:Client::get_service_name`
    /// and `cpp:Service::get_service_name`): `Publisher` and `Subscription` have
    /// had `get_topic_name()` all along, both action tiers gained
    /// `get_action_name()`, and the service pair was the one
    /// family with no accessor in any C++ tier.
    ///
    /// The name lives C++-side in `service_name_`, for the reason
    /// `ActionServer::get_action_name` states: the runtime does NOT own it.
    /// `nros_cpp_service_client_register` takes `service_name` and drops it, so
    /// there is nothing FFI-side to hand back, and a borrowed `const char*`
    /// was rejected because `create_client` takes a pointer a hosted caller may
    /// well have obtained from a temporary.
    ///
    /// Returns `""` (never NULL) on an unregistered client, matching
    /// `Publisher::get_topic_name` and both action tiers.
    ///
    /// This class is split in two and the method answers on BOTH
    /// halves, unchanged — the same shape `Service::get_service_name` took under
    /// W5. Each half keeps its own `service_name_`, because the copy is made at
    /// create from the argument the caller passed and neither owner can recover
    /// it afterwards.
    const char* get_service_name() const { return initialized_ ? service_name_ : ""; }

    /// The QoS the backend GRANTED this client's REQUEST endpoint — the
    /// publisher that sends calls.
    ///
    /// `rclcpp::Client::get_request_publisher_actual_qos`. ONE
    /// `create_client` builds TWO endpoints that negotiate against DIFFERENT
    /// peers, so this and @ref get_response_subscription_actual_qos are two
    /// answers and neither stands for the other.
    ///
    /// A policy the backend cannot report is an ABSENCE (`ReliabilityPolicy::Unknown`
    /// and friends), never the request echoed back — see
    /// @ref Publisher::get_actual_qos.
    ///
    /// BOTH HALVES ANSWER, and this accessor is the WORKED
    /// EXAMPLE the two later closures copied. A dispatch client has
    /// `executor_` beside `handle_id_`, and
    /// `nros_cpp_service_client_get_actual_qos` serves both roads by
    /// construction — `storage` for the owner, `(executor, handle_id)` for the
    /// arena — so the upstream no-argument spelling was reachable here with no
    /// weakening and no ledger row was ever owed.
    ///
    /// W9 had to leave `get_actual_qos` off the dispatch `Subscription<M>` for
    /// want of exactly that: the type held only `sched_handle_id_`. Both ends of
    /// that gap are closed now, each by taking this shape rather than by
    /// changing a signature — the subscription carries its executor since
    /// 2026-09-25 (its ledger row deleted), and this class's own
    /// @ref service_is_ready / @ref wait_for_service since 2026-09-28.
    ::rclcpp::QoS get_request_publisher_actual_qos() const { return actual_qos_half(true); }

    /// The QoS the backend GRANTED this client's RESPONSE endpoint — the
    /// subscription that receives replies. See
    /// @ref get_request_publisher_actual_qos.
    ::rclcpp::QoS get_response_subscription_actual_qos() const { return actual_qos_half(false); }

    /// The probe behind @ref service_is_ready, with its three answers kept
    /// apart:
    ///
    /// * `ok(true)`  — at least one matching server is currently visible.
    /// * `ok(false)` — none discovered yet.
    /// * `error(Unsupported)` — the backend cannot answer (XRCE has no
    ///   participant enumeration); fall back to a timed @ref wait_for_service or
    ///   assume reachability.
    /// * `error(<code>)` — the probe itself failed.
    ///
    /// Never spins the executor, so it is safe inside a callback. The C++ API
    /// has no exceptions, so a failed probe and a successful "no" are told
    /// apart by return value here; @ref service_is_ready is upstream's `bool`.
    ///
    /// **This is the gap the split RECORDED, closed 2026-09-28.** The split
    /// left this verb on the future-style half alone, because
    /// `nros_cpp_service_client_server_available` read the `RmwServiceClient` in
    /// CALLER storage and a dispatch client has none — so a porter holding a
    /// `Client<S>::SharedPtr` could not ask at all. The fix is the FFI's, not
    /// the signature's: that entry point now takes `(storage, executor,
    /// handle_id)`, the shape `nros_cpp_service_client_get_actual_qos` has had
    /// for a long time, and this class already holds `{executor_, handle_id_}`.
    /// Inventing an `Executor&` parameter here was refused — a method that
    /// exists to adopt the upstream spelling cannot close a gap by leaving it.
    ::rclcpp::ResultOf<bool> probe_service_is_ready() const {
        if (!initialized_)
            return ::rclcpp::ResultOf<bool>::error(::rclcpp::ErrorCode::NotInitialized);
        int32_t out = -1;
        nros_cpp_ret_t ret =
            nros_cpp_service_client_server_available(nullptr, executor_, handle_id_, &out);
        // A failed CALL and a backend that cannot ANSWER are different facts;
        // the retired `int` form reported both as `-1`. Keep them apart.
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
    /// `rclcpp::ClientBase::wait_for_service`.
    ///
    /// Spins the executor cooperatively while probing, so do NOT call it from
    /// inside a callback; use @ref service_is_ready there. Returns ok when the
    /// server is visible, `Timeout` when the budget elapses, `Unsupported` at
    /// once when the backend cannot know (XRCE; a caller that may
    /// send blind proceeds).
    ///
    /// **The budget is REQUIRED**, and the reason is
    /// the blocking-API rule rather than convenience: this call drives a single-threaded
    /// executor, so a wait that never returns starves every other entity, and
    /// `uint32_t` has no value to port upstream's `-1` to. The no-argument form
    /// is a compile error carrying `NROS_RCLCPP_REFUSE_UNBOUNDED_WAIT`, exactly
    /// as it is on `rclcpp::PollClient<S>` and `rclcpp_action::Client<A>` — one
    /// concept, now three sites, each with its own expected-failure TU.
    ///
    /// Closed 2026-09-28 with @ref service_is_ready; that method's note carries
    /// why the remedy was the FFI's argument list and not this one.
    Result wait_for_service(uint32_t timeout_ms) {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(
            nros_cpp_service_client_wait_for_service(nullptr, executor_, handle_id_, timeout_ms));
    }

    /// **REFUSED** — `wait_for_service()` with no budget.
    ///
    /// A member template rather than `= delete` for the C++14 reason given on
    /// `Executor::spin_once()`: a deleted function carries no message.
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

    /// Executor arena slot for the registration; `SIZE_MAX` until registered.
    size_t handle_id() const { return handle_id_; }

    /// Destructor — there is nothing to release.
    ///
    /// The executor arena owns the client, the reply buffer and the handler.
    /// This destructor deliberately does not release them: it clears this
    /// object's own bookkeeping, and the registration lives until its node is
    /// destroyed or a `ClientHandle` releases it (`cli_.reset()`). Before the split
    /// the same destructor also freed a FUTURE-style client, behind an `if (initialized_ &&
    /// !callback_mode_)`; that half moved to `rclcpp::PollClient<S>`, where the
    /// condition is unconditional.
    ~Client() { initialized_ = false; }

    // Move semantics (non-copyable). Bookkeeping only — there is no storage to
    // relocate, so `nros_cpp_service_client_relocate` is not called here.
    //
    // A callback-style client is MOVABLE, and the warning that
    // used to stand here is gone with its subject. It said the arena holds
    // `this` as the response trampoline context; the arena holds the user's
    // HANDLER now, so nothing of the caller's is referenced after registration
    // and there is no pointer a move could leave stale. What survives the move
    // is `{executor_, handle_id_}`, which is what `async_send_request` needs and
    // all it needs.
    Client(Client&& other)
        : executor_(other.executor_), initialized_(other.initialized_),
          handle_id_(other.handle_id_), service_name_{} {
        ::rclcpp::detail::assign_entity_name(service_name_, other.service_name_);
        other.initialized_ = false;
    }

    Client& operator=(Client&& other) {
        if (this != &other) {
            executor_ = other.executor_;
            initialized_ = other.initialized_;
            handle_id_ = other.handle_id_;
            ::rclcpp::detail::assign_entity_name(service_name_, other.service_name_);
            other.initialized_ = false;
        }
        return *this;
    }

    /// Default constructor -- creates an unregistered service client.
    /// Use `Node::create_client()` to register one.
    Client() : executor_(nullptr), initialized_(false), service_name_{} {}

  private:
    Client(const Client&) = delete;
    Client& operator=(const Client&) = delete;

    friend class ::rclcpp::Node;

    /// Raw response trampoline matching `RawResponseCallback`
    /// (`void(data, len, ctx)`). Deserializes the reply, runs the user's typed
    /// handler.
    ///
    /// `ctx` is the USER'S HANDLER, carried by value in the
    /// arena's context slot, not the `Client` object (`this`).
    static void response_trampoline(const uint8_t* data, size_t len, void* ctx) {
        const TypedResponseFn user_fn = ::rclcpp::detail::fn_from_context<TypedResponseFn>(ctx);
        if (user_fn == nullptr) return;
        ResponseType response;
        if (ResponseType::ffi_deserialize(data, len, &response) != 0) return;
        user_fn(response);
    }

    /// The two directions differ only in which out-pointer is read, so one
    /// body serves both and they cannot end up swapped.
    ///
    /// `storage` is always NULL here: a dispatch client owns no
    /// `RmwServiceClient`, so `(executor_, handle_id_)` is the only road. The
    /// ~~`callback_mode_ ? nullptr : storage_`~~ branch this replaced existed
    /// because one class served two owners; `rclcpp::PollClient<S>` takes the
    /// other arm and passes its `storage_` unconditionally.
    ::rclcpp::QoS actual_qos_half(bool request) const {
        nros_cpp_qos_t req{};
        nros_cpp_qos_t resp{};
        if (!initialized_) return ::rclcpp::detail::qos_all_unknown();
        if (nros_cpp_service_client_get_actual_qos(nullptr, executor_, handle_id_, &req, &resp) !=
            0) {
            return ::rclcpp::detail::qos_all_unknown();
        }
        return ::rclcpp::detail::qos_from_ffi(request ? req : resp);
    }

    // Callback-style BOOKKEEPING. The handler itself is not
    // here — it lives in the arena — and neither is the client,
    // so what remains is the caller's own record of a registration that refers
    // back to nothing of the caller's. `{executor_, handle_id_}` is also the
    // send road, which is why this object has a verb where `Service<S>` has
    // none.
    void* executor_;
    bool initialized_;
    size_t handle_id_ = static_cast<size_t>(-1);
    /// The service name, kept C++-side for `get_service_name()`.
    /// `::rclcpp::SERVICE_NAME_MAX` bytes, the same bound every other entity
    /// family uses.
    char service_name_[::rclcpp::SERVICE_NAME_MAX];
};

} // namespace rclcpp

// Out-of-line definition of Node::create_client<S>().
#include "rclcpp/node.hpp"

namespace rclcpp {

// Callback-style (arena-registered) client. The arena owns
// the client AND the response handler, and dispatches it during spin_once;
// requests go through `async_send_request`, which needs only `out`'s own
// `{executor_, handle_id_}`. `options.sched_context` is functional.
} // namespace rclcpp

namespace rclcpp {
template <typename S, typename F, typename>
Result Node::create_client(Client<S>& out, const char* service_name, F callback,
                           const ::rclcpp::QoS& qos, const ::rclcpp::ClientOptions& options) {
    if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
    nros_cpp_qos_t ffi_qos = ::rclcpp::detail::qos_to_ffi(qos);

    // The user handler becomes the ARENA's context; the
    // conversion is still the compile error for a non-convertible `F`.
    const typename Client<S>::TypedResponseFn user_fn =
        typename Client<S>::TypedResponseFn(callback);

    uint8_t sched = (options.sched_context == ::rclcpp::SCHED_CONTEXT_UNSET)
                        ? 0u
                        : static_cast<uint8_t>(options.sched_context);
    size_t handle = static_cast<size_t>(-1);
    nros_cpp_ret_t ret = nros_cpp_service_client_register(
        &handle_, service_name, S::TYPE_NAME, S::Request::TYPE_HASH, ffi_qos,
        reinterpret_cast<nros_cpp_service_response_callback_t>(&Client<S>::response_trampoline),
        ::rclcpp::detail::fn_to_context(user_fn), sched, &handle);
    if (ret == 0) {
        out.executor_ = executor_handle_;
        out.handle_id_ = handle;
        // See `rclcpp::PollClient`'s overload, which does the same.
        ::rclcpp::detail::assign_entity_name(out.service_name_, service_name);
        out.initialized_ = true;
    }
    return Result(ret);
}
} // namespace rclcpp

namespace rclcpp {} // namespace rclcpp

#endif // NROS_RCLCPP_CLIENT_HPP
