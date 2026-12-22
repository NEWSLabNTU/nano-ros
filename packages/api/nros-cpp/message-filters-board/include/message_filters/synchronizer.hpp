// message_filters::Synchronizer on a board image: upstream's API, with the
// queued messages in a fixed block inside the synchronizer object.
//
// THE BLOCK IS INSIDE THE OBJECT. `sizeof(Synchronizer<Policy>)` is
// `(NROS_MESSAGE_FILTERS_QUEUE_SIZE + 1) * (sizeof(M0) + sizeof(M1) + ...)` plus
// a few hundred bytes, which for sensor messages is kilobytes to megabytes.
// Hold a synchronizer as a member of the node or through a setup-time
// `make_shared`, as Autoware does; never as a local variable, which puts the
// whole block on a task stack.

#ifndef NROS_MESSAGE_FILTERS_SYNCHRONIZER_HPP
#define NROS_MESSAGE_FILTERS_SYNCHRONIZER_HPP

#include "message_filters/detail/board.hpp"

namespace message_filters {

namespace detail {

/// Appends `src` to `dst` (capacity `cap`), truncating.
inline void append(char* dst, size_t cap, const char* src) {
    size_t n = 0;
    while (n < cap && dst[n] != '\0') {
        ++n;
    }
    while (n + 1 < cap && *src != '\0') {
        dst[n++] = *src++;
    }
    if (n < cap) {
        dst[n] = '\0';
    }
}

template <class... Ms> struct TypeNames;
template <> struct TypeNames<> {
    static void put(char*, size_t, bool) {}
};
template <class M0, class... R> struct TypeNames<M0, R...> {
    static void put(char* dst, size_t cap, bool first) {
        if (!first) {
            append(dst, cap, sizeof...(R) == 0 ? " and " : ", ");
        }
        append(dst, cap, TypeName<M0>::get());
        TypeNames<R...>::put(dst, cap, false);
    }
};

} // namespace detail

namespace detail {

/// The block cap. The compiler's "in instantiation of BlockCap<Needed, Max>"
/// line names both numbers, which a static_assert message alone cannot.
template <size_t Needed, size_t Max> struct BlockCap {
    static_assert(Needed <= Max,
                  "this synchronizer's message block, BlockCap's first number "
                  "((NROS_MESSAGE_FILTERS_QUEUE_SIZE + 1) x the sum of its input types' sizeof), "
                  "is larger than NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES, its second. Lower "
                  "NROS_MESSAGE_FILTERS_QUEUE_SIZE or the input types' bounds, raise the cap, or "
                  "keep this synchronizer on a Linux image");
    static constexpr bool ok = true;
};

/// The synchronizer's body, for `Policy` over `Ms...`.
template <class Policy, class... Ms>
class SynchronizerImpl : public Policy,
                         public Policy::template Engine<SynchronizerImpl<Policy, Ms...>> {
    using Engine = typename Policy::template Engine<SynchronizerImpl<Policy, Ms...>>;
    friend Engine;
    static constexpr uint32_t N = sizeof...(Ms);
    static_assert(N >= 2 && N <= kMaxInputs,
                  "a synchronizer takes 2 to 9 inputs, as upstream's does");

  public:
    /// Bytes of queued-message storage this synchronizer carries:
    /// `(NROS_MESSAGE_FILTERS_QUEUE_SIZE + 1) * (sizeof(M0) + ...)`.
    static constexpr size_t kBlockBytes = kSlots * SumSizeof<Ms...>::value;

#ifdef NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES
    static_assert(
        BlockCap<kBlockBytes, static_cast<size_t>(NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES)>::ok,
        "see BlockCap above");
#endif

    explicit SynchronizerImpl(const Policy& policy) : Policy(policy) {
        const uint32_t q = this->queue_size_;
        if (q == 0 || q > kQueue) {
            disabled_ = true;
            char names[256] = {};
            TypeNames<Ms...>::put(names, sizeof(names), true);
            if (q == 0) {
                RCLCPP_ERROR(::rclcpp::get_logger("message_filters"),
                             "queue_size 0 asks for an unbounded queue, which a board "
                             "image cannot hold, so this synchronizer pairs nothing: "
                             "give it at most %u (NROS_MESSAGE_FILTERS_QUEUE_SIZE). "
                             "Its inputs: %s",
                             static_cast<unsigned>(kQueue), names);
            } else {
                RCLCPP_ERROR(::rclcpp::get_logger("message_filters"),
                             "queue_size %u is more than NROS_MESSAGE_FILTERS_QUEUE_SIZE "
                             "(%u), the queue its block holds, so this synchronizer "
                             "pairs nothing: raise NROS_MESSAGE_FILTERS_QUEUE_SIZE to "
                             "%u. Its inputs: %s",
                             static_cast<unsigned>(q), static_cast<unsigned>(kQueue),
                             static_cast<unsigned>(q), names);
            }
        }
    }
    SynchronizerImpl(const SynchronizerImpl&) = delete;
    SynchronizerImpl& operator=(const SynchronizerImpl&) = delete;

    /// Connects one filter per input, in order: each must offer
    /// `registerCallback` with `const M&` (a `Subscriber`, a `PassThrough`).
    template <class... F> void connectInput(F&... filters) {
        static_assert(sizeof...(F) == N, "connectInput takes one filter per input");
        connect_impl(typename MakeSeq<N>::type(), filters...);
    }

    template <class C> Connection registerCallback(const C& callback) {
        static_assert(CallableWith<const C, Pack<Ms...>>::value,
                      NROS_MESSAGE_FILTERS_REFUSE_CALLBACK_SHAPE);
        return connect(Fn(callback));
    }
    template <class T> Connection registerCallback(void (T::*callback)(const Ms&...), T* t) {
        return connect(Fn([t, callback](const Ms&... m) { (t->*callback)(m...); }));
    }
    template <class T> Connection registerCallback(void (T::*callback)(const Ms&...) const, T* t) {
        return connect(Fn([t, callback](const Ms&... m) { (t->*callback)(m...); }));
    }

    Policy* getPolicy() { return this; }
    const char* getName() const { return name_; }
    void setName(const char* name) { name_ = name; }

    /// Delivers a message to input `I`: copied into the block, then paired.
    template <uint32_t I> void add(const typename At<I, Ms...>::type& m) {
        using M = typename At<I, Ms...>::type;
        if (disabled_) {
            return;
        }
        const int32_t s = pool_at<I>(pools_).put(m);
        if (s < 0) {
            RCLCPP_ERROR(::rclcpp::get_logger("message_filters"),
                         "input %u of a synchronizer has no free slot; the message is "
                         "dropped",
                         static_cast<unsigned>(I));
            return;
        }
        Engine::add(I, static_cast<uint16_t>(s), message_traits::TimeStamp<M>::value(m));
    }

  private:
    using Fn = ::rclcpp::InplaceFn<void(const Ms&...)>;

    template <class F, uint32_t I> void connect_one(F& f) {
        using M = typename At<I, Ms...>::type;
        f.registerCallback([this](const M& m) { this->template add<I>(m); });
    }
    template <uint32_t... I, class... F> void connect_impl(Seq<I...>, F&... filters) {
        int dummy[] = {(connect_one<F, I>(filters), 0)...};
        (void)dummy;
    }

    Connection connect(Fn&& fn) {
        const int32_t k = callbacks_.add(static_cast<Fn&&>(fn));
        return Connection(this, k, [](void* self, int32_t slot) {
            static_cast<SynchronizerImpl*>(self)->callbacks_.remove(slot);
        });
    }

    void release(uint32_t i, uint16_t s) { pools_.release(i, s); }
    void emit(const uint16_t* slots) { emit_impl(slots, typename MakeSeq<N>::type()); }
    template <uint32_t... I> void emit_impl(const uint16_t* slots, Seq<I...>) {
        callbacks_.call(pool_at<I>(pools_).at(slots[I])...);
    }

    PoolSet<0, Ms...> pools_;
    Callbacks<void(const Ms&...)> callbacks_;
    const char* name_ = "";
    bool disabled_ = false;
};

template <class Policy, class Pk> struct ImplOf;
template <class Policy, class... Ms> struct ImplOf<Policy, Pack<Ms...>> {
    using type = SynchronizerImpl<Policy, Ms...>;
};

} // namespace detail

/// Upstream's `Synchronizer<Policy>`: connects N input filters to a policy and
/// calls its callbacks with each paired set, one `const M&` per input.
template <class Policy>
class Synchronizer : public detail::ImplOf<Policy, typename Policy::Messages>::type {
    using Base = typename detail::ImplOf<Policy, typename Policy::Messages>::type;

  public:
    explicit Synchronizer(const Policy& policy) : Base(policy) {}
    template <class... F> Synchronizer(const Policy& policy, F&... filters) : Base(policy) {
        this->connectInput(filters...);
    }
};
} // namespace message_filters

#endif // NROS_MESSAGE_FILTERS_SYNCHRONIZER_HPP
