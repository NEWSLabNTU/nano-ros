// nros-cpp: Publisher class
// Freestanding C++ — no exceptions, no STL required

/**
 * @file publisher.hpp
 * @ingroup grp_pubsub
 * @brief `rclcpp::Publisher<M>` — typed topic publisher.
 */

#ifndef NROS_RCLCPP_PUBLISHER_HPP
#define NROS_RCLCPP_PUBLISHER_HPP

#include <cstdint>
#include <cstddef>
#include <string.h> // memcpy — `<cstring>` isn't in Zephyr's minimal libcpp

#include "rclcpp/detail/traits.hpp"
#include "rclcpp/detail/config.hpp"
#include "rclcpp/detail/std_detect.hpp"  // `NROS_CPP_HAS_SHARED_PTR`
#include "rclcpp/detail/entity_name.hpp" // the one entity-name copy
#include "rclcpp/executor.hpp"           // the graph counter these forward to
#include "rclcpp/owned.hpp"              // `Publisher<M>::SharedPtr` IS `Owned<Publisher<M>>`
#include "rclcpp/result.hpp"
#include "rclc/detail/message_info.h" // `rmw_gid_t`, what `get_gid()` returns
#include "rclcpp/logging.hpp"         // rclcpp::detail::say_refused
#include "rclcpp/size_bound.hpp" // `detail::publish_limit`, the bound a publish is refused past

// The zero-argument `get_subscription_count()` could not read the graph. Short:
// it is said at run time through nros_log, whose buffer bounds it.
#define NROS_RCLCPP_SUBSCRIPTION_COUNT_UNKNOWN_RUNTIME                                             \
    "get_subscription_count(): the graph could not be read, so it answers 1. "                     \
    "get_subscription_count(executor, &n) returns the error."

namespace rclcpp {
namespace detail {
/// Said once per process, however often it is called: a count read every
/// publish must not flood the log.
inline void say_subscription_count_unknown_once() {
    static bool said = false;
    if (!said) {
        said = true;
        NROS_RCLCPP_SAY_REFUSED(NROS_RCLCPP_SUBSCRIPTION_COUNT_UNKNOWN_RUNTIME);
    }
}
} // namespace detail
} // namespace rclcpp
#if defined(NROS_CPP_STD) // hosted-family: ported-publish
#include <rclc/log.h>     // `detail::report_failed_publish`
#endif
// NROS_CPP_ASSERT_MESSAGE_FORMAT, expanded in the creator below.
#include "rclcpp/detail/serialization_format.hpp"

#include "rclcpp/detail/nros_cpp_ffi.h"
#include "rclcpp/event.hpp" // MatchedInfo / IncompatibleTypeInfo

// `get_actual_qos()` returns a `rclcpp::QoS` BY VALUE from an
// inline body, so the complete type must be here, not only by the time
// `rclcpp/node.hpp` is pulled in below.
//
// AFTER `nros_cpp_ffi.h`, never before: `qos.hpp` defines the four
// `nros_cpp_qos_*_t` enums ITSELF under `#ifndef NROS_CPP_FFI_H`, so
// reaching it first makes the cbindgen header a REDEFINITION of all four.
#include "rclcpp/qos.hpp"

// THIS HEADER NO LONGER DETECTS ANYTHING, and the include that
// used to sit here is gone with the block it served.
//
// `Publisher<M>::SharedPtr` and friends used to be
// `std::shared_ptr` / `std::unique_ptr`, so they needed `<memory>` — which a
// MINIMAL freestanding libcpp does not ship (Zephyr's is `<cstddef>`,
// `<cstdint>`, `<new>`, plus this repo's `zephyr/cxx-compat/`) — and the
// aliases were therefore ABSENT on exactly the targets ported source needs them
// on. The predicate that decided it needed three separate corrections to get
// right.
//
// The aliases name `rclcpp::Owned<Publisher<M>>` now, which is ours and exists
// everywhere, so there is no capability left to probe: the alias is present
// unconditionally and means the same thing on every target. That is the freestanding-API rule
// — one API, no shape decided by a toolchain flag — reached by deleting the
// question rather than by answering it more carefully.

namespace rclcpp {

/// Maximum topic name length stored inside a publisher (256).
/// The topic name is owned C++-side, not inside the runtime handle.
///
/// Stays in `rclcpp::`: the namespace flip moves the nine TYPES, and this is an
/// implementation bound of one of them, not a name upstream declares.
static constexpr size_t PUBLISHER_TOPIC_NAME_MAX = 256;

} // namespace rclcpp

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
// `rclcpp::Publisher<M>` -- DEFINED here (rclcpp:: is the home)
// ============================================================================
//
// The definition moved from `nros::` to `rclcpp::` (the `nros::`
// alias is gone). The nested `SharedPtr` / `ConstSharedPtr` / `UniquePtr`
// aliases live on the class itself, so `rclcpp::Publisher<M>::SharedPtr` -- the
// way rclcpp users index types -- resolves with no wrapper in between.
namespace rclcpp {

/// Typed publisher for a ROS 2 topic.
///
/// Mirrors upstream's `rclcpp::Publisher<M>`. The message type `M` must provide
/// `TYPE_NAME`, `TYPE_HASH`, and `ffi_publish()` (generated by codegen).
///
/// Serialized (CDR) publishing is always available via `publish_serialized()`.
///
/// Inline storage holds the runtime publisher handle directly
/// (`NROS_PUBLISHER_SIZE` bytes; size auto-derived from the runtime) plus
/// the node's lifecycle gate and one pointer: the contracted endpoint's
/// monitor cell, which the runtime resolves at create
/// time against the table
/// the entry installed with `nros_cpp_install_monitors` and bumps on every
/// publish, exactly as the Rust `EmbeddedPublisher` does. Null on an
/// uncontracted publisher. Topic name metadata lives C++-side in
/// `topic_name_`, avoiding a runtime hop for `get_topic_name()`.
///
/// WHY THIS ONE IS NOT AN ARENA HANDLE
///
/// Every other entity in this API is moving to a two-word handle over the Rust
/// executor arena, because the arena already owns the entity and the C++ object
/// was a second copy of state. A publisher is the exception, decided rather
/// than left over.
///
/// The arena holds only things the executor DISPATCHES to — its `EntryKind` is
/// subscription, service, client, timer, action server, action client, guard
/// condition — and a publisher is none of them. The Rust API says the same by
/// construction: `Node::create_publisher_with_qos` hands back an
/// `EmbeddedPublisher<M>` BY VALUE, a caller-owned value with a `Drop`. So the
/// phase's principle, that entity lifetime is a Rust data structure's, is
/// already satisfied here, and `rclcpp::Owned<Publisher<M>>` mirrors that
/// structure exactly.
///
/// It was also argued that it could not be moved without losing something —
/// the arena then had no removal path, so an arena publisher could never have
/// been destroyed before its executor. `9768795b1d` retired that
/// argument; the one above, that an arena slot would make C++ diverge from the
/// Rust lifetime, is what carries the decision.
///
/// Measured, so the question does not get re-opened on a size argument:
/// `sizeof(Publisher<M>)` is 872 bytes and INDEPENDENT of `M` — identical for a
/// 512-byte-bound string, an 8-byte `Int32` and a 65 552-byte image. It is
/// `storage_` 608 + `topic_name_` 256 + `initialized_` + padding. **Nothing
/// here is a transmit buffer sized from the type's bound**: serialisation goes
/// into the backend's outbound buffer, and `publish_streamed` stages on the
/// stack. That is what separates this type from the 888-byte `Subscription<M>`
/// whose `storage_` went unused on the dispatch path, and from the 4 672-byte
/// `Client<int>` that carried a reply buffer.
///
/// Usage:
/// ```cpp
/// rclcpp::Publisher<std_msgs::msg::String> pub;
/// RCLCPP_TRY(node.create_publisher(pub, "/chatter"));
/// pub.publish_serialized(cdr_data, cdr_len);
/// ```
#if defined(NROS_CPP_STD) // hosted-family: ported-publish
namespace detail {
/// What `Publisher<M>::publish` returns on the std surface (the one
/// ported code gets, through the ament verbs): the same `Result`, minus
/// `[[nodiscard]]`. Upstream's `publish()` returns `void` and throws, so ported
/// code writes `pub->publish(msg);` as a statement, and Autoware builds every
/// package `-Wall -Wextra -Wpedantic -Werror` (`autoware_package()`): under the
/// attribute that is one hard error per publish. A derived class does not
/// inherit a class's `[[nodiscard]]` (measured: gcc 11 and clang 14 both warn
/// for the base only), so this keeps the `ok()` / `code()` a caller who looks
/// can read. The failure is not silent either: `publish` logs it, which stands
/// in for upstream's throw. Freestanding code keeps the attribute.
class PublishResult : public ::rclcpp::ResultOf<void> {
  public:
    constexpr PublishResult(::rclcpp::ResultOf<void> r) : ::rclcpp::ResultOf<void>(r) {}
};

/// Log a failed publish: the first one per message type, then one in 1024, so a
/// dead transport under a 100 Hz publisher does not flood the log. A counter
/// per message type rather than per publisher, because a member would change
/// `Publisher<M>`'s layout between the std and freestanding surfaces.
template <typename M> inline void report_failed_publish(const char* topic, int32_t code) {
    static unsigned long failures = 0;
    if ((failures++ % 1024UL) == 0) {
        RCLC_LOG_ERROR(rclc_log_default_logger(),
                       "rclcpp::Publisher::publish on \"%.64s\" failed: rclcpp::ErrorCode %d "
                       "(%lu failure(s) so far)",
                       topic, static_cast<int>(code), failures);
    }
}
} // namespace detail
#endif

template <typename M> class Publisher {
  public:
    /// `rclcpp::Publisher<M>::SharedPtr`.
    ///
    /// `rclcpp::Publisher<M>::SharedPtr member_;` is close to universal in
    /// ported source, so this alias must exist on EVERY target — which
    /// `std::shared_ptr` does not. It names `rclcpp::Owned<Publisher<M>>`: the
    /// publisher BY VALUE, with `operator->` so every ported `pub_->publish(m)`
    /// keeps working, and no allocator, control block or `<memory>` anywhere.
    ///
    /// IT IS NOT AN ARENA HANDLE, and that is a decision rather than an
    /// omission — W4 measured the case and refused it. It was first argued from
    /// the arena having no removal path (`EntryKind` has no publisher at all), so
    /// that `~Publisher()` and `Owned<T>::reset()` would become no-ops; that
    /// argument expired with `9768795b1d`. The Rust side is what
    /// settles it: `create_publisher_with_qos`
    /// returns an `EmbeddedPublisher<M>` BY VALUE, with a `Drop`, and this
    /// phase's principle is that the C++ lifetime mirrors the Rust one.
    /// `owned.hpp` carries the long form.
    ///
    /// WHAT CHANGED FOR A PORTED FILE: one reference, not a shared count. The
    /// entity is destroyed when the holder is, which is what upstream does when
    /// the holder was the last owner — and the W0 census found no entity handle
    /// copied anywhere in this tree or the porting corpus.
    using SharedPtr = ::rclcpp::Owned<Publisher<M>>;
    /// `rclcpp::Publisher<M>::ConstSharedPtr` — the SAME type as `SharedPtr`.
    ///
    /// `Owned<const T>` is refused by a `static_assert` in `owned.hpp`: it
    /// declares cleanly and is ill-formed on the first move or `reset()`, which
    /// is worse than a refusal. A const/mutable distinction drawn over a
    /// handle presupposes shared ownership, which a sole owner does not have;
    /// `const SharedPtr&` already yields the `const Publisher<M>*` view.
    using ConstSharedPtr = ::rclcpp::Owned<Publisher<M>>;
    /// `rclcpp::Publisher<M>::UniquePtr` — also the SAME type as `SharedPtr`.
    ///
    /// `Owned<T>` IS unique ownership — move-only, one owner, destroys on scope
    /// exit — so a separate alias would be a second spelling of one type.
    /// Measured before the collapse: zero uses in the tree
    /// outside this definition and the one probe asserting its old shape.
    using UniquePtr = ::rclcpp::Owned<Publisher<M>>;

    /// Width of the buffer `get_gid()` fills — upstream's
    /// `RMW_GID_STORAGE_SIZE`.
    /// Named here so a call site spells the size once and the compiler
    /// checks it, rather than copying a `24` that has already moved once.
    static constexpr size_t GID_SIZE = 24;

    /// The `implementation_identifier` of a gid `get_gid()` minted locally
    /// because the backend reports none (see `get_gid()`).
    static constexpr const char* LOCAL_GID_IDENTIFIER = "nros_local";

    /// Publish a typed message.
    ///
    /// Calls the codegen-generated `M::ffi_publish()` which serializes the
    /// message to CDR and publishes it.
    ///
    /// The `initialized_` guard. `publish` was the ONLY
    /// entry point on this class without one, and the one that matters most:
    /// `M::ffi_publish` reaches `nros_cpp_publish_raw`, whose only check is
    /// `storage.is_null()`, and `storage_` is an in-object array that is never
    /// null. So an uninitialised publisher reinterpreted zero-initialised bytes
    /// as an `RmwPublisher` — silently wrong, then UB, with no diagnostic at any
    /// warning level. That is reachable straight from `create_publisher`, which
    /// returns a `Result` a ported node may not read and leaves `out` untouched
    /// on failure.
    ///
    /// Returns `Result`, where upstream returns `void` and throws: no exceptions
    /// here. An uninitialised publisher answers `NotInitialized` and
    /// sends nothing. In freestanding code `Result` is `[[nodiscard]]`, so a
    /// dropped one warns. On the std surface (ported code) the result may be
    /// dropped, as upstream's `void` is, and a failure is logged instead
    /// (`detail::PublishResult`).
#if defined(NROS_CPP_STD) // hosted-family: ported-publish
    ::rclcpp::detail::PublishResult publish(const M& msg) const {
        const Result r = initialized_ ? Result(M::ffi_publish(storage_, &msg))
                                      : Result(::rclcpp::ErrorCode::NotInitialized);
        if (!r.ok()) ::rclcpp::detail::report_failed_publish<M>(get_topic_name(), r.raw());
        return r;
    }
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    /// Upstream's `publish(std::unique_ptr<M, D>)` (ros2/demos
    /// `composition`'s talker: `pub_->publish(std::move(msg));`). Upstream hands
    /// the message to intra-process delivery without a copy; here every publish
    /// serializes, so this publishes `*msg` and the message is freed when the
    /// call returns, as it would be after upstream's call. A null pointer, which
    /// upstream throws on, is refused with `InvalidArgument` and logged.
    template <typename D>
    ::rclcpp::detail::PublishResult publish(::std::unique_ptr<M, D> msg) const {
        if (!msg) {
            const Result r(::rclcpp::ErrorCode::InvalidArgument);
            ::rclcpp::detail::report_failed_publish<M>(get_topic_name(), r.raw());
            return r;
        }
        return publish(static_cast<const M&>(*msg));
    }
#endif
#else
    Result publish(const M& msg) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(M::ffi_publish(storage_, &msg));
    }
#endif

    /// Publish CDR bytes — rclcpp's `publish(const SerializedMessage&)`.
    ///
    /// Renamed from `publish_raw`, so the transmit verb reads as
    /// the receive side's `take_serialized` does. ADOPT-BOUNDED: the payload
    /// is a `(data, len)` pair, not an `rclcpp::SerializedMessage`, which owns
    /// a growable buffer through an allocator this API does not have.
    Result publish_serialized(const uint8_t* data, size_t len) const {
        // Past the type's stated bound: refused here, before
        // the transport, rather than lost at every receiver sized from it.
        // First, because it is a property of the bytes alone.
        if (::rclcpp::detail::publish_limit<M>::value != 0 &&
            len > ::rclcpp::detail::publish_limit<M>::value) {
            return Result(::rclcpp::ErrorCode::ExceedsBound);
        }
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_publish_raw(storage_, data, len));
    }

    /// Renamed to `publish_serialized`; kept one release.
    NROS_CPP_DEPRECATED_MSG("renamed to publish_serialized; call that instead")
    Result publish_raw(const uint8_t* data, size_t len) const {
        return publish_serialized(data, len);
    }

    /// Streamed publish.
    ///
    /// `total_len` declares the full payload size; `writer` is
    /// invoked one or more times with a writable chunk and must
    /// return the bytes written. The runtime/backend allocates
    /// `total_len` bytes (in the outbound buffer when the backend
    /// natively streams, otherwise in a stack staging buffer
    /// capped at ~4 KiB) and drains the closure until full.
    ///
    /// `writer` signature: `size_t(uint8_t* chunk, size_t cap)`.
    template <typename W> Result publish_streamed(size_t total_len, W&& writer) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        struct Ctx {
            W writer;
            size_t total;
        } ctx{static_cast<W&&>(writer), total_len};
        auto size_cb = [](size_t* out_total, void* user) {
            auto* c = static_cast<Ctx*>(user);
            *out_total = c->total;
        };
        auto chunk_cb = [](uint8_t* out_buf, size_t cap, size_t* out_written, void* user) {
            auto* c = static_cast<Ctx*>(user);
            *out_written = c->writer(out_buf, cap);
        };
        return Result(nros_cpp_publisher_publish_streamed(storage_, size_cb, chunk_cb,
                                                          static_cast<void*>(&ctx)));
    }

    // ====================================================================
    // Zero-copy publish (loan / commit / discard)
    // ====================================================================

    /// Writable slot returned by `Publisher::loan`. RAII:
    /// `commit(actual_len)` sends + consumes; `discard()` abandons + consumes;
    /// `Drop` without either calls discard automatically.
    class Loan {
      public:
        Loan() : pub_(nullptr), buf_(nullptr), cap_(0), token_(nullptr) {}
        Loan(Loan&& o) : pub_(o.pub_), buf_(o.buf_), cap_(o.cap_), token_(o.token_) {
            o.pub_ = nullptr;
            o.token_ = nullptr;
        }
        Loan& operator=(Loan&& o) {
            if (this != &o) {
                release();
                pub_ = o.pub_;
                buf_ = o.buf_;
                cap_ = o.cap_;
                token_ = o.token_;
                o.pub_ = nullptr;
                o.token_ = nullptr;
            }
            return *this;
        }
        Loan(const Loan&) = delete;
        Loan& operator=(const Loan&) = delete;
        ~Loan() { release(); }

        /// Writable view of the loaned bytes.
        uint8_t* data() { return buf_; }
        const uint8_t* data() const { return buf_; }
        size_t capacity() const { return cap_; }

        bool is_valid() const { return token_ != nullptr; }

        /// Send `actual_len` bytes. Consumes the loan.
        Result commit(size_t actual_len) {
            if (!token_) return Result(::rclcpp::ErrorCode::NotInitialized);
            nros_cpp_ret_t ret = nros_cpp_publisher_commit(pub_, token_, actual_len);
            pub_ = nullptr;
            token_ = nullptr;
            buf_ = nullptr;
            cap_ = 0;
            return Result(ret);
        }

        /// Abandon without sending. Consumes the loan.
        Result discard() {
            if (!token_) return Result::success();
            nros_cpp_ret_t ret = nros_cpp_publisher_discard(pub_, token_);
            pub_ = nullptr;
            token_ = nullptr;
            buf_ = nullptr;
            cap_ = 0;
            return Result(ret);
        }

        /// Internal constructor — callers use `Publisher::loan()` not
        /// this directly.
        Loan(void* pub, uint8_t* buf, size_t cap, void* token)
            : pub_(pub), buf_(buf), cap_(cap), token_(token) {}

      private:
        void release() {
            if (token_ && pub_) {
                nros_cpp_publisher_discard(pub_, token_);
                token_ = nullptr;
            }
        }

        void* pub_;
        uint8_t* buf_;
        size_t cap_;
        void* token_;
    };

    /// Loan a writable slot of at least `requested_len` bytes. The returned
    /// `Loan` is RAII: call `commit(actual_len)` to send, `discard()` to
    /// abandon, or let it drop (auto-discard).
    ///
    /// Zero-copy only where the backend lends, which is zenoh alone; on
    /// Cyclone, XRCE and uORB this returns an error, permanently and in every
    /// build — publish with `publish()` or `publish_streamed()`
    /// there.
    ::rclcpp::ResultOf<Loan> loan(size_t requested_len) {
        if (!initialized_)
            return ::rclcpp::ResultOf<Loan>::error(Result(::rclcpp::ErrorCode::NotInitialized));
        uint8_t* buf = nullptr;
        size_t cap = 0;
        void* token = nullptr;
        nros_cpp_ret_t ret = nros_cpp_publisher_loan(storage_, requested_len, &buf, &cap, &token);
        if (ret != 0) return ::rclcpp::ResultOf<Loan>::error(Result(ret));
        return ::rclcpp::ResultOf<Loan>::ok(Loan{storage_, buf, cap, token});
    }

    /// Get the topic name.
    const char* get_topic_name() const { return initialized_ ? topic_name_ : ""; }

    /// The QoS profile this publisher is ACTUALLY running.
    ///
    /// `rclcpp::Publisher::get_actual_qos`: what the BACKEND GRANTED, which
    /// differs from what `create_publisher` was handed whenever the backend
    /// serves something else — zenoh clamps history depth to its receive
    /// ring, DDS negotiates, and a launch-lowered QoS override has already
    /// been folded in before either. That difference is what answers "why is
    /// nothing arriving": a RELIABLE reader does not match a BEST_EFFORT
    /// writer, and a clamped depth drops samples the caller believed kept.
    ///
    /// **Per policy, and a policy the backend cannot report is an ABSENCE** —
    /// `ReliabilityPolicy::Unknown`, `DurabilityPolicy::Unknown`, ... — not your request
    /// echoed back. A backend with no read-back at all (XRCE) answers
    /// `Unknown` in every field. So compare field by field and check for the
    /// sentinel first; agreement you did not check for may be silence.
    ///
    /// Free: read once at create and retained on the handle, so this never
    /// re-enters the transport and is safe from a callback. An uninitialized
    /// publisher answers the all-absent profile.
    ::rclcpp::QoS get_actual_qos() const {
        nros_cpp_qos_t f{};
        if (!initialized_ || nros_cpp_publisher_get_actual_qos(storage_, &f) != 0) {
            return ::rclcpp::detail::qos_all_unknown();
        }
        return ::rclcpp::detail::qos_from_ffi(f);
    }

    /// `rclcpp::PublisherBase::is_durability_transient_local()` (Jazzy) --
    /// whether this publisher keeps samples for late-joining subscribers.
    ///
    /// Read off `get_actual_qos()`, as upstream reads it off
    /// `rcl_publisher_get_actual_qos`: the GRANTED durability, not the
    /// requested one. Its envelope is that accessor's: a backend that cannot
    /// report durability (XRCE) answers `DurabilityPolicy::Unknown`, and
    /// Unknown is not TRANSIENT_LOCAL, so this reads `false` there -- an
    /// absence, never your request echoed back. An uninitialized publisher
    /// answers `false`.
    bool is_durability_transient_local() const {
        return get_actual_qos().durability() == ::rclcpp::DurabilityPolicy::TransientLocal;
    }

    /// How many subscriptions are on this publisher's topic, RIGHT NOW —
    /// rclcpp's `Publisher::get_subscription_count`.
    ///
    /// **A WEAKER QUESTION THAN UPSTREAM'S, and it is stated here rather than
    /// discovered.** Upstream counts the subscriptions MATCHED to THIS
    /// publisher — peers whose QoS is compatible with it. This counts every
    /// subscription DISCOVERED on the topic, matched or not, because that is
    /// what the graph can answer and a backend with no QoS negotiation cannot
    /// tell the two apart at all.
    ///
    /// Non-inverting, and in the safe direction: a topic nobody subscribes to
    /// still reads `0`, so the use this exists for — skip the work when nobody
    /// is listening — is answered exactly. An INCOMPATIBLE peer makes it read
    /// `1` where upstream reads `0`, i.e. you do work nobody receives. Never
    /// the reverse.
    ///
    /// **This form takes the executor and an out-parameter**, neither of which
    /// upstream does. The executor because we open ONE transport session per
    /// image and it owns the session, so the graph is the executor's to read —
    /// the same receiver difference as every `Executor::get_*` graph verb.
    /// The out-parameter because the C++ API has no exceptions, so the
    /// error has to be the return value. It is the form to call when the error
    /// matters.
    ///
    /// Upstream's zero-argument form is below too, because ported code calls
    /// it unchanged (Autoware's `PublishedTimePublisher`). An earlier version
    /// of this comment kept only this form, on the ground that a porter should
    /// notice the difference; ported call sites compiling unchanged decided
    /// otherwise.
    ///
    /// Reports what has been DISCOVERED and never blocks, so a small answer
    /// right after startup is "not seen yet", never "not there"; a backend
    /// that cannot read the graph returns an error, which is a DIFFERENT
    /// answer from `0` and leaves `*out_count` untouched.
    Result get_subscription_count(::rclcpp::Executor& executor, size_t* out_count) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return executor.count_subscribers(topic_name_, out_count);
    }

    /// Upstream's form, `size_t get_subscription_count() const`, reading the
    /// graph of the executor this publisher's node was created on. The same
    /// weaker question as the explicit form above (discovered, not matched).
    ///
    /// Upstream's cannot fail and ours can: a backend that cannot read the
    /// graph, or a publisher that was never created. Then this answers `1`,
    /// never `0`, because the use it exists for is "skip the work when nobody
    /// is listening", and reporting fewer listeners than there may be would
    /// silently drop work someone receives. The error is said once through
    /// nros_log at error level. A caller that needs the error itself uses the
    /// explicit form.
    ///
    /// The same on every target: it needs only the executor handle the node
    /// already holds, no hosted facility.
    size_t get_subscription_count() const {
        size_t count = 0;
        if (initialized_ && executor_ != nullptr &&
            nros_cpp_executor_count_subscribers(executor_, topic_name_, &count) == 0) {
            return count;
        }
        ::rclcpp::detail::say_subscription_count_unknown_once();
        return 1;
    }

    /// Check if the publisher is initialized and valid.
    bool is_valid() const { return initialized_; }

    /// Destructor — releases publisher resources.
    ~Publisher() {
        if (initialized_) {
            nros_cpp_publisher_destroy(storage_);
            initialized_ = false;
        }
    }

    // Move semantics (non-copyable). Relocation goes through the
    // `nros_cpp_publisher_relocate` runtime call.
    Publisher(Publisher&& other)
        : gid_(other.gid_), executor_(other.executor_), initialized_(other.initialized_) {
        if (other.initialized_) {
            nros_cpp_publisher_relocate(other.storage_, storage_);
            ::memcpy(topic_name_, other.topic_name_, sizeof(topic_name_));
            other.initialized_ = false;
        }
    }

    Publisher& operator=(Publisher&& other) {
        if (this != &other) {
            if (initialized_) {
                nros_cpp_publisher_destroy(storage_);
                initialized_ = false;
            }
            if (other.initialized_) {
                nros_cpp_publisher_relocate(other.storage_, storage_);
                ::memcpy(topic_name_, other.topic_name_, sizeof(topic_name_));
                gid_ = other.gid_;
                executor_ = other.executor_;
                initialized_ = true;
                other.initialized_ = false;
            }
        }
        return *this;
    }

    /// Default constructor — creates an uninitialized publisher.
    /// Use `Node::create_publisher()` to initialize.
    Publisher() : storage_(), topic_name_{}, gid_(), executor_(nullptr), initialized_(false) {}

    // ====================================================================
    // Status events
    // ====================================================================

    /// Register a callback for liveliness-lost events on this publisher —
    /// rclcpp's `PublisherEventCallbacks::liveliness_callback`.
    /// `cb(storage, count status, user_context)`, observed on this
    /// publisher's poll points (`publish`, `assert_liveliness()`).
    /// `ErrorCode::Unsupported` on a backend that does not generate the event
    /// (XRCE-DDS, uORB); `ErrorCode::Full` when the process-wide event-slot
    /// table (16 registrations, C and C++ together) is full.
    Result on_liveliness_lost(nros_cpp_publisher_count_cb_t cb, void* user_context = nullptr) {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_publisher_set_liveliness_lost(storage_, cb, user_context));
    }

    /// Register a callback for offered-deadline-missed events on this
    /// publisher — rclcpp's `PublisherEventCallbacks::deadline_callback`.
    /// `deadline_ms` reaches the backend's registration: zenoh uses it when
    /// the QoS states no deadline, Cyclone DDS takes the QoS deadline. Same
    /// returns as `on_liveliness_lost`.
    Result on_offered_deadline_missed(uint32_t deadline_ms, nros_cpp_publisher_count_cb_t cb,
                                      void* user_context = nullptr) {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_publisher_set_offered_deadline_missed(storage_, deadline_ms, cb,
                                                                     user_context));
    }

    /// rclcpp's `PublisherEventCallbacks::matched_callback`:
    /// `cb(storage, MatchedInfo, user_context)` when a subscription starts or
    /// stops matching this publisher.
    ///
    /// Observed on this publisher's poll points — `publish` and
    /// `assert_liveliness()` — on both backends that carry it (Cyclone DDS,
    /// zenoh); a publisher waiting for a listener calls `assert_liveliness()`
    /// in its wait loop. `ErrorCode::Unsupported` on XRCE-DDS and uORB.
    /// Registering again replaces the earlier callback; the registration
    /// follows the publisher across a move.
    Result on_matched(PublisherMatchedCallbackType cb, void* user_context = nullptr) {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_publisher_set_matched(storage_, cb, user_context));
    }

    /// rclcpp's
    /// `PublisherEventCallbacks::incompatible_type_callback`: a subscription
    /// on this topic NAME with a different type was seen.
    Result on_incompatible_type(IncompatibleTypeCallbackType cb, void* user_context = nullptr) {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_publisher_set_incompatible_type(storage_, cb, user_context));
    }

    /// Manually assert liveliness. Required for
    /// publishers configured with `LivelinessPolicy::ManualByTopic` /
    /// `ManualByNode`; nothing to assert for `Automatic` / `None`, which
    /// answer `Ok` on every backend.
    ///
    /// **`ErrorCode::Unsupported` under a manual kind on a backend with no
    /// per-topic lease** — zenoh-pico, XRCE-DDS, uORB.
    /// The entity is fine; the assertion
    /// simply did not reach a peer, which is the one thing a caller uses this
    /// for. cyclonedds performs it for real.
    Result assert_liveliness() const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_publisher_assert_liveliness(storage_));
    }

    /// This publisher's own global identifier — `rclcpp::PublisherBase::get_gid`.
    ///
    /// Fills `out_gid` with
    /// [`GID_SIZE`](GID_SIZE) bytes on `Ok`, and writes nothing otherwise.
    ///
    /// Upstream returns `const rmw_gid_t &` and cannot fail. Ours can — a
    /// backend may have no identity for this publisher — and the C++ API has
    /// no exceptions to say so with, so the value leaves through a reference
    /// to a caller-placed array and the verdict through the `Result`. An
    /// array REFERENCE rather than a pointer is what makes the width a
    /// compile-time fact at every call site.
    ///
    /// **Three bounds, each of which a caller will otherwise assume away:**
    ///
    /// * **How many of the bytes MEAN anything is a backend property.** A
    ///   backend whose identity is narrower zero-extends into the tail, so
    ///   two gids naming one entity compare equal. Gids produced by two
    ///   different backends in one image are never comparable.
    /// * **Comparable with the gid on a RECEIVED sample** on zenoh and
    ///   Cyclone, which derive both from one source: a
    ///   subscriber's `MessageInfo` names this publisher by these bytes.
    /// * **An all-zero gid is never handed back as an answer.** A backend
    ///   with no identity for this publisher reports
    ///   `ErrorCode::Unsupported`, because all-zero is what an unwritten
    ///   buffer holds and the two must not read alike.
    Result get_gid(uint8_t (&out_gid)[GID_SIZE]) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_publisher_get_gid(storage_, out_gid, GID_SIZE));
    }

    /// Upstream's form, `const rmw_gid_t& get_gid() const`, which ported code
    /// keys maps on (Autoware's `PublishedTimePublisher`).
    ///
    /// Read once when the publisher is created and kept with it, so the
    /// reference stays valid as long as the publisher and every call returns
    /// the same bytes.
    ///
    /// Upstream's cannot fail. Where the backend has no identity for this
    /// publisher (the buffer form's `Unsupported`), this one returns a LOCAL
    /// gid instead: unique among this image's publishers, never all-zero, and
    /// marked by `implementation_identifier == LOCAL_GID_IDENTIFIER`
    /// (`"nros_local"`). It keeps two publishers apart in a map, which an
    /// all-zero answer would not. It is unique within ONE image only, so two
    /// images can mint the same one: never compare it with a gid that came
    /// from the wire (a received sample's, a graph query's). A backend gid has
    /// a null identifier, as on a received sample. A caller that needs to know
    /// the backend has none uses the buffer form, which still answers
    /// `Unsupported`.
    const ::rmw_gid_t& get_gid() const { return gid_; }

  private:
    Publisher(const Publisher&) = delete;
    Publisher& operator=(const Publisher&) = delete;

    friend class ::rclcpp::Node;

    // The handle plus the monitor cell pointer and the node's lifecycle gate
    // the runtime stores beside it (`NROS_CPP_PUBLISHER_STORAGE_SIZE`, whose
    // other half is `CppPublisher`'s compile-time assert in publisher.rs).
    //
    // `mutable`: sending through the publisher does not change the publisher,
    // so `publish` is const, as ported code calls it from a const method
    // through the handle (`void f() const { pub_->publish(m); }`), which
    // upstream's shallow-const `shared_ptr` allows. The bytes are the
    // runtime's, which it mutates under its own locking either way.
    alignas(8) mutable uint8_t storage_[NROS_CPP_PUBLISHER_STORAGE_SIZE];
    char topic_name_[::rclcpp::PUBLISHER_TOPIC_NAME_MAX];
    // What `get_gid()` returns: filled by `cache_gid()` at creation.
    ::rmw_gid_t gid_;
    // The node's executor, recorded at creation: the graph the zero-argument
    // `get_subscription_count()` reads.
    void* executor_;
    bool initialized_;

    // Read the backend's gid into `gid_`, once, right after creation. Where
    // the backend has none, mint a local one (see `get_gid()`).
    void cache_gid() {
        gid_ = ::rmw_gid_t();
        uint8_t buf[GID_SIZE] = {};
        if (get_gid(buf).ok()) {
            ::memcpy(gid_.data, buf, sizeof(buf));
        } else if (nros_cpp_publisher_local_gid(gid_.data, GID_SIZE) == 0) {
            gid_.implementation_identifier = LOCAL_GID_IDENTIFIER;
        }
    }
};

} // namespace rclcpp

// Out-of-line definition of Node::create_publisher<M>().
// Placed here so consumers only pay for this template when they actually
// use publishers — including `rclcpp/node.hpp` alone no longer drags in
// every entity's code path.
#include "rclcpp/node.hpp"

namespace rclcpp {} // namespace rclcpp

namespace rclcpp {
template <typename M>
Result Node::create_publisher(Publisher<M>& out, const char* topic, const ::rclcpp::QoS& qos) {
    // One image, one backend, one encoding. Compile-time, so a
    // message the linked backend cannot encode never reaches the wire.
    NROS_CPP_ASSERT_MESSAGE_FORMAT(M);
    if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
    nros_cpp_qos_t ffi_qos = ::rclcpp::detail::qos_to_ffi(qos);
    nros_cpp_ret_t ret = nros_cpp_publisher_create(&handle_, topic, M::TYPE_NAME, M::TYPE_HASH,
                                                   ffi_qos, out.storage_);
    if (ret == 0) {
        // Topic name lives C++-side; copy + null-terminate into the
        // fixed-size buffer. Truncation is silent.
        ::rclcpp::detail::assign_entity_name(out.topic_name_, topic);
        out.initialized_ = true;
        out.executor_ = executor_handle_;
        out.cache_gid();
    }
    return Result(ret);
}
} // namespace rclcpp

namespace rclcpp {

/// Named-options overload. `PublisherOptions` is a
/// reserved/empty struct (a publisher has no callback ⇒ no sched-context
/// or message-info axis), so this simply forwards to the qos-only create.
/// It exists for rclcpp symmetry and as the seam for future intra-process
/// / loaned-message knobs.
} // namespace rclcpp

namespace rclcpp {
template <typename M>
Result Node::create_publisher(Publisher<M>& out, const char* topic, const ::rclcpp::QoS& qos,
                              const ::rclcpp::PublisherOptions& options) {
    (void)options; // reserved — no live fields today
    return create_publisher<M>(out, topic, qos);
}
} // namespace rclcpp

namespace rclcpp {

/// Value-returning publisher factory. Wraps the
/// out-param `Node::create_publisher` in `ResultOf<Publisher<M>>`
/// so users can write
/// `auto pub = rclcpp::create_publisher<Int32>(node, "/chatter");`
/// in the rclcpp-style.
///
/// Returns `ResultOf<Publisher<M>>`, not upstream's `std::shared_ptr<Publisher<M>>`:
/// a freestanding target has no `shared_ptr` and nothing here throws, so the
/// value carries the error. Check it — a discarded result loses the failure.
template <typename M>
inline ResultOf<Publisher<M>> create_publisher(::rclcpp::Node& node, const char* topic,
                                               const QoS& qos = QoS::default_profile()) {
    Publisher<M> p;
    Result r = node.create_publisher<M>(p, topic, qos);
    if (!r.ok()) return ResultOf<Publisher<M>>::error(r);
    return ResultOf<Publisher<M>>::ok(::rclcpp::tr::forward_rvalue(p));
}

} // namespace rclcpp

#endif // NROS_RCLCPP_PUBLISHER_HPP
