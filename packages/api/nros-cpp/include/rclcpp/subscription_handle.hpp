// nros-cpp: the dispatch subscription's handle
// Freestanding C++ — no exceptions, no STL required

/**
 * @file subscription_handle.hpp
 * @ingroup grp_pubsub
 * @brief `rclcpp::SubscriptionHandle<M>` — what `Subscription<M>::SharedPtr` is.
 */

#ifndef NROS_RCLCPP_SUBSCRIPTION_HANDLE_HPP
#define NROS_RCLCPP_SUBSCRIPTION_HANDLE_HPP

#include <cstddef>

#include "rclcpp/detail/nros_cpp_ffi.h"
#include "rclcpp/detail/std_detect.hpp" // NROS_CPP_HAS_SHARED_PTR
#include "rclcpp/logging.hpp"           // rclcpp::detail::say_refused

/// `rclcpp::Subscription<M>` is what this handle REFERS to, and `element_type`
/// below names it. Declared rather than included: `rclcpp/subscription.hpp`
/// includes THIS header (the nested `SharedPtr` alias needs the type), and an
/// alias member is satisfied by an incomplete type.
namespace rclcpp {
template <typename M> class Subscription;
template <typename M> class PollSubscription;
class MessageInfo;
} // namespace rclcpp

// A take() on a handle whose samples go to a callback. Short: it is said at
// run time through nros_log, whose buffer bounds it.
#define NROS_RCLCPP_REFUSE_TAKE_ON_DISPATCHED_RUNTIME                                              \
    "take() on a subscription with a callback REFUSED by nano-ros: its samples go to the "         \
    "callback. Create it in a group not added to the executor to take() it."

namespace rclcpp {
namespace detail {
/// Said once per process, however many handles are misused: a take() in a
/// loop must not flood the log.
inline void say_take_on_dispatched_once() {
    static bool said = false;
    if (!said) {
        said = true;
        NROS_RCLCPP_SAY_REFUSED(NROS_RCLCPP_REFUSE_TAKE_ON_DISPATCHED_RUNTIME);
    }
}
} // namespace detail
} // namespace rclcpp

namespace rclcpp {

/// A registered dispatch subscription.
///
/// WHAT IT IS, AND WHY IT IS NOT A POINTER TO A `Subscription<M>`
///
/// A subscription created with a CALLBACK is owned by the Rust executor arena:
/// the arena holds the `RmwSubscriber`, the rx buffer, the callback and
/// the callback's capture. Nothing of the caller's is referenced
/// after registration, so there is no C++ object to point at and none is made.
///
/// `nros.hpp` used to hand back a `std::shared_ptr<Subscription<M>>` aliasing
/// into a heap cell, and said in its own comment what that pointer was:
///
///     WHAT THE RETURNED POINTER IS: a keep-alive ... The executor owns the
///     real subscriber, so `sub->take(msg)` on it answers `NotInitialized` --
///     the sample went to your callback.
///
/// So the object carried `take()`, `take_serialized()`, `take_validated()`,
/// `take_sequence()` and `borrow()`, every one of them present on the type a
/// porter is handed and every one guaranteed to fail. This type is the same
/// keep-alive with the failing half removed.
///
/// WHAT IT DELIBERATELY DOES NOT HAVE
///
/// No `operator->`, because there is nothing to dereference. A ported file that
/// calls a method on its subscription handle gets a compile error naming the
/// handle, which is the mechanical edit the adoption rule asks for — and a better
/// outcome than a call that compiles and returns `NotInitialized` at runtime.
/// Measured: the ported corpus calls NOTHING on it. It is
/// stored and dropped, which is exactly what a keep-alive is for.
///
/// HOW IT ENDS
///
/// `sub_.reset()` RELEASES the subscription, as `timer_.reset()` releases a
/// timer: the callback stops, the subscriber leaves the graph, and the arena
/// entry and the callback's capture are freed for the next registration.
/// Destroying the node that created it does the same. Dropping or overwriting a
/// handle does NOT — the handle is two copyable words, not an owner.
///
/// What a stale COPY does: every copy names the registration it was issued for,
/// with that slot's generation, so once one copy is reset the
/// others resolve to nothing. Resetting one is a harmless no-op; none of them
/// can reach whatever registration takes the slot next. From inside the
/// subscription's own callback the release takes effect when the callback
/// returns, so the callback finishes on intact state.
///
/// WHAT IT COSTS
///
/// Two words, trivially copyable, no allocation. `Subscription<M>` on the
/// dispatch path used to be 888 bytes of which `storage_` was unused, plus a
/// heap cell.
template <typename M> class SubscriptionHandle {
  public:
    /// The message type, for the same reason `std::shared_ptr` exposes one.
    using message_type = M;
    /// What this handle refers to.
    ///
    /// W2 could not write this. `Subscription<M>` then carried `take()`,
    /// `take_serialized()`, `take_validated()`, `take_sequence()` and
    /// `borrow()`, so naming it as the referent would have promised operations
    /// a registration cannot perform, and the alias was left off with the cost
    /// recorded in the ledger instead. W2b moved that API to
    /// `rclcpp::PollSubscription<M>`, which is what repays it: every operation
    /// `Subscription<M>` now has is one an arena registration has.
    ///
    /// It is a NAME, not a dereference — there is still no `operator->`, and
    /// still no C++ object at the other end. `std::shared_ptr` exposes
    /// `element_type` for generic code that needs to spell the pointee's type;
    /// this is that, and no more.
    using element_type = ::rclcpp::Subscription<M>;

    constexpr SubscriptionHandle() : executor_(nullptr), handle_id_(0) {}
    /// Null, spelled the way a ported file spells it
    /// (`Subscription<M>::SharedPtr sub_ = nullptr;`).
    constexpr SubscriptionHandle(decltype(nullptr)) : executor_(nullptr), handle_id_(0) {}
    constexpr SubscriptionHandle(void* executor, size_t handle_id)
        : executor_(executor), handle_id_(handle_id) {}

#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    /// HOLD a subscription nothing dispatches: what `create_subscription`
    /// returns for a callback group created with
    /// `automatically_add_to_executor_with_node = false`, upstream's way to own
    /// a subscription and read it with `take()`. The subscription lives on the
    /// heap and copies of the handle share it, as upstream's `shared_ptr` does.
    explicit SubscriptionHandle(::std::shared_ptr<::rclcpp::PollSubscription<M>> poll)
        : executor_(
              new PollRef(static_cast<::std::shared_ptr<::rclcpp::PollSubscription<M>>&&>(poll))),
          handle_id_(kPollArm) {}

    // The poll arm owns a heap `shared_ptr`, so copies share the subscription
    // and the last one destroys it; a dispatch handle copies its two words.
    SubscriptionHandle(const SubscriptionHandle& o)
        : executor_(o.poll_ref() ? new PollRef(*o.poll_ref()) : o.executor_),
          handle_id_(o.handle_id_) {}
    SubscriptionHandle(SubscriptionHandle&& o) : executor_(o.executor_), handle_id_(o.handle_id_) {
        o.executor_ = nullptr;
        o.handle_id_ = 0;
    }
    SubscriptionHandle& operator=(const SubscriptionHandle& o) {
        if (this != &o) {
            SubscriptionHandle copy(o);
            swap(copy);
        }
        return *this;
    }
    SubscriptionHandle& operator=(SubscriptionHandle&& o) {
        if (this != &o) {
            drop_poll_ref();
            executor_ = o.executor_;
            handle_id_ = o.handle_id_;
            o.executor_ = nullptr;
            o.handle_id_ = 0;
        }
        return *this;
    }
    ~SubscriptionHandle() { drop_poll_ref(); }

    /// `sub_->take(msg, info)`, the spelling of a handle held as a
    /// `shared_ptr`. The verb is this handle's own.
    const SubscriptionHandle* operator->() const { return this; }

    /// upstream's `Subscription::take(msg, message_info)`: the next sample,
    /// without blocking. `true` with `msg` and `info` filled, `false` when
    /// nothing is waiting.
    ///
    /// Only a subscription nothing dispatches can be taken. On one with a
    /// callback the samples go to the callback, so this answers `false` and
    /// says so once through nros_log at error level, rather than competing
    /// with the callback for samples.
    bool take(M& msg, ::rclcpp::MessageInfo& info) const {
        ::rclcpp::PollSubscription<M>* p = poll();
        if (p == nullptr) {
            if (executor_ != nullptr) ::rclcpp::detail::say_take_on_dispatched_once();
            return false;
        }
        return p->take(msg, info).ok();
    }

    /// The held subscription nothing dispatches, or null.
    const ::rclcpp::PollSubscription<M>* poll_subscription() const { return poll(); }
#endif

    /// `if (sub_)` / `if (!sub_)`. A default-constructed handle is empty; one
    /// from a successful `create_subscription` never is.
    explicit constexpr operator bool() const { return executor_ != nullptr; }

    /// The executor arena slot this registration occupies. Present for
    /// introspection and for tests that assert a registration happened; there
    /// is nothing to do with it through this API today.
    constexpr size_t handle_id() const { return handle_id_; }

    /// `sub_.reset()` — release the subscription: the callback
    /// stops, the subscriber leaves the graph, and this handle becomes empty.
    /// Other copies become stale and fail safely. A no-op on an empty handle.
    void reset() {
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
        if (poll_ref()) {            // the last holder destroys the subscription
            drop_poll_ref();
            handle_id_ = 0;
            return;
        }
#endif
        if (executor_ != nullptr) {
            (void)nros_cpp_subscription_unregister(executor_, handle_id_);
        }
        executor_ = nullptr;
        handle_id_ = 0;
    }

  private:
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    /// The poll arm keeps the handle TWO WORDS: `executor_` points at a heap
    /// `shared_ptr` to the subscription and `handle_id_` is `kPollArm`, an id
    /// no arena registration has.
    using PollRef = ::std::shared_ptr<::rclcpp::PollSubscription<M>>;
    static constexpr size_t kPollArm = static_cast<size_t>(-1);
    PollRef* poll_ref() const {
        return (executor_ != nullptr && handle_id_ == kPollArm) ? static_cast<PollRef*>(executor_)
                                                                : nullptr;
    }
    ::rclcpp::PollSubscription<M>* poll() const {
        PollRef* r = poll_ref();
        return r ? r->get() : nullptr;
    }
    void drop_poll_ref() {
        if (PollRef* r = poll_ref()) {
            delete r;
            executor_ = nullptr;
        }
    }
    void swap(SubscriptionHandle& o) {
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

template <typename M>
inline bool operator==(const SubscriptionHandle<M>& a, const SubscriptionHandle<M>& b) {
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    // Every poll arm carries the same id; the subscription tells them apart.
    if (a.poll_subscription() != b.poll_subscription()) return false;
#endif
    return a.handle_id() == b.handle_id() && static_cast<bool>(a) == static_cast<bool>(b);
}
template <typename M>
inline bool operator!=(const SubscriptionHandle<M>& a, const SubscriptionHandle<M>& b) {
    return !(a == b);
}
template <typename M> constexpr bool operator==(const SubscriptionHandle<M>& a, decltype(nullptr)) {
    return !static_cast<bool>(a);
}
template <typename M> constexpr bool operator!=(const SubscriptionHandle<M>& a, decltype(nullptr)) {
    return static_cast<bool>(a);
}
template <typename M> constexpr bool operator==(decltype(nullptr), const SubscriptionHandle<M>& a) {
    return !static_cast<bool>(a);
}
template <typename M> constexpr bool operator!=(decltype(nullptr), const SubscriptionHandle<M>& a) {
    return static_cast<bool>(a);
}

} // namespace rclcpp

#endif // NROS_RCLCPP_SUBSCRIPTION_HANDLE_HPP
