// message_filters on a board image: upstream's API and pairing rules, with every
// queued message held in one fixed block per synchronizer.
//
// Upstream message_filters 4.3.20 keeps each queued message as a heap
// `shared_ptr` in a `std::deque` per input, behind a `std::mutex`. A board image
// does neither: each delivery (`const M&`, no copy on the way in) is copied
// once into a slot of the synchronizer's block, and the block's size is a
// build-time number, `(NROS_MESSAGE_FILTERS_QUEUE_SIZE + 1) * sizeof(M)` per
// input. The `+ 1` is the message being delivered: upstream pushes it before it
// drops the oldest, so an input briefly holds one more than its queue.
//
// The pairing code below is upstream's ApproximateTime and ExactTime, step for
// step, over slot indices instead of `MessageEvent`s; nano-ros's
// `rclcpp::Time` and `rclcpp::Duration` do the arithmetic on both kinds of
// image, so a board pairs exactly what a Linux image pairs.
//
// Freestanding C++14: no heap, no exceptions, no STL containers.

#ifndef NROS_MESSAGE_FILTERS_BOARD_HPP
#define NROS_MESSAGE_FILTERS_BOARD_HPP

#include <stddef.h>
#include <stdint.h>

#include <new>

#include <rclcpp/detail/traits.hpp>
#include <rclcpp/duration.hpp>
#include <rclcpp/inplace_fn.hpp>
#include <rclcpp/size_bound.hpp>
#include <rclcpp/time.hpp>
#include <rclcpp/logging.hpp>

#ifndef NROS_MESSAGE_FILTERS_QUEUE_SIZE
#error                                                                                             \
    "message_filters on a board image needs NROS_MESSAGE_FILTERS_QUEUE_SIZE: the largest queue_size a synchronizer in this image is given (find_package(message_filters) sets it from the CMake variable of that name)"
#endif

#if NROS_MESSAGE_FILTERS_QUEUE_SIZE < 1 || NROS_MESSAGE_FILTERS_QUEUE_SIZE > 1000
#error "NROS_MESSAGE_FILTERS_QUEUE_SIZE must be between 1 and 1000"
#endif

namespace message_filters {

/// How many callbacks one filter or synchronizer holds. Autoware registers one.
constexpr uint32_t kMaxCallbacks = 4;

namespace detail {

namespace tr = ::rclcpp::tr;

/// The queue a synchronizer's block is sized for.
constexpr uint32_t kQueue = NROS_MESSAGE_FILTERS_QUEUE_SIZE;
/// Slots per input: the queue, plus the message being delivered.
constexpr uint32_t kSlots = kQueue + 1;
/// Upstream's input limit, and its "no pivot" value.
constexpr uint32_t kMaxInputs = 9;

// ---- small type machinery --------------------------------------------------

template <uint32_t... I> struct Seq {};
template <uint32_t N, uint32_t... I> struct MakeSeq : MakeSeq<N - 1, N - 1, I...> {};
template <uint32_t... I> struct MakeSeq<0, I...> {
    using type = Seq<I...>;
};

template <uint32_t I, class... Ms> struct At;
template <class M0, class... R> struct At<0, M0, R...> {
    using type = M0;
};
template <uint32_t I, class M0, class... R> struct At<I, M0, R...> {
    using type = typename At<I - 1, R...>::type;
};

template <class... Ms> struct SumSizeof;
template <> struct SumSizeof<> {
    static constexpr size_t value = 0;
};
template <class M0, class... R> struct SumSizeof<M0, R...> {
    static constexpr size_t value = sizeof(M0) + SumSizeof<R...>::value;
};

template <class...> struct AllBounded;
template <> struct AllBounded<> {
    static constexpr bool value = true;
};
template <class M0, class... R> struct AllBounded<M0, R...> {
    static constexpr bool value =
        ::rclcpp::detail::shape_of<M0>() != ::rclcpp::detail::bound_shape::unbounded &&
        AllBounded<R...>::value;
};

/// The message's ROS type name, where it states one.
template <class M, class = void> struct TypeName {
    static const char* get() { return "a message type"; }
};
template <class M> struct TypeName<M, ::rclcpp::detail::void_t<decltype(M::TYPE_NAME)>> {
    static const char* get() { return M::TYPE_NAME; }
};

/// `true` iff `F` can be called with `(const Ms&...)`.
template <class F, class Args, class = void> struct CallableWith : tr::false_type {};
template <class... Ms> struct Pack {};
template <class F, class... Ms>
struct CallableWith<F, Pack<Ms...>,
                    ::rclcpp::detail::void_t<decltype(static_cast<F&>(*static_cast<F*>(nullptr))(
                        *static_cast<const Ms*>(nullptr)...))>> : tr::true_type {};

#define NROS_MESSAGE_FILTERS_REFUSE_CALLBACK_SHAPE                                                 \
    "on a board image a message_filters callback takes each message as `const M&`, as a board "    \
    "subscription callback does; there is no shared_ptr to hand it, because no message is on "     \
    "the heap. Change the parameters from `const M::ConstSharedPtr&` to `const M&` (and `msg->` "  \
    "to `msg.`)"

// ---- a fixed index deque and vector ----------------------------------------

/// What a policy keeps per queued message: its slot and its stamp.
struct Entry {
    uint16_t slot;
    ::rclcpp::Time t;
};

struct EntryDeque {
    Entry e[kSlots];
    uint32_t head = 0;
    uint32_t n = 0;

    bool empty() const { return n == 0; }
    uint32_t size() const { return n; }
    Entry& at(uint32_t k) { return e[(head + k) % kSlots]; }
    Entry& front() { return at(0); }
    Entry& back() { return at(n - 1); }
    void push_back(const Entry& x) {
        e[(head + n) % kSlots] = x;
        ++n;
    }
    void push_front(const Entry& x) {
        head = (head + kSlots - 1) % kSlots;
        e[head] = x;
        ++n;
    }
    void pop_front() {
        head = (head + 1) % kSlots;
        --n;
    }
};

struct EntryVec {
    Entry e[kSlots];
    uint32_t n = 0;

    bool empty() const { return n == 0; }
    uint32_t size() const { return n; }
    Entry& back() { return e[n - 1]; }
    void push_back(const Entry& x) { e[n++] = x; }
    void pop_back() { --n; }
};

// ---- the block: one slot pool per input ------------------------------------

/// `kSlots` messages of type `M`, copied in and destroyed in place.
template <class M> class Pool {
    static_assert(
        ::rclcpp::detail::shape_of<M>() != ::rclcpp::detail::bound_shape::unbounded,
        "a message_filters input type on a board image must have a bound: its queued "
        "messages are held in a block sized at build time from sizeof(M), and this type "
        "has an unbounded string or sequence, so it has no size to hold. State its "
        "bounds (the package's [types] bounds), or keep this synchronizer on a Linux image");

  public:
    Pool() {
        for (uint32_t k = 0; k < kSlots; ++k) {
            free_[k] = static_cast<uint16_t>(kSlots - 1 - k);
        }
        nfree_ = kSlots;
    }
    ~Pool() {
        for (uint32_t k = 0; k < kSlots; ++k) {
            if (used_[k]) {
                at(static_cast<uint16_t>(k)).~M();
            }
        }
    }
    Pool(const Pool&) = delete;
    Pool& operator=(const Pool&) = delete;

    /// A copy of `m` in a free slot, or -1 when every slot is taken (which the
    /// policies' own queue limits make unreachable).
    int32_t put(const M& m) {
        if (nfree_ == 0) {
            return -1;
        }
        const uint16_t s = free_[--nfree_];
        new (static_cast<void*>(&storage_[s])) M(m);
        used_[s] = true;
        return s;
    }
    void release(uint16_t s) {
        at(s).~M();
        used_[s] = false;
        free_[nfree_++] = s;
    }
    M& at(uint16_t s) { return *reinterpret_cast<M*>(&storage_[s]); }

  private:
    struct alignas(M) Raw {
        unsigned char b[sizeof(M)];
    };
    Raw storage_[kSlots];
    uint16_t free_[kSlots];
    uint32_t nfree_ = 0;
    bool used_[kSlots] = {};
};

template <uint32_t I, class... Ms> struct PoolSet;
template <uint32_t I> struct PoolSet<I> {
    void release(uint32_t, uint16_t) {}
};
template <uint32_t I, class M0, class... R> struct PoolSet<I, M0, R...> : PoolSet<I + 1, R...> {
    Pool<M0> pool;
    void release(uint32_t i, uint16_t s) {
        if (i == I) {
            pool.release(s);
        } else {
            PoolSet<I + 1, R...>::release(i, s);
        }
    }
};
template <uint32_t I, class M0, class... R> Pool<M0>& pool_at(PoolSet<I, M0, R...>& p) {
    return p.pool;
}

// ---- callbacks -------------------------------------------------------------

/// Up to `kMaxCallbacks` callables of one signature, each removable through
/// the `Connection` its registration returned.
template <class Sig> class Callbacks;
template <class... A> class Callbacks<void(A...)> {
  public:
    using Fn = ::rclcpp::InplaceFn<void(A...)>;

    /// The slot taken, or -1 when all are (logged by the caller's filter).
    int32_t add(Fn&& fn) {
        for (uint32_t k = 0; k < kMaxCallbacks; ++k) {
            if (!fns_[k].valid()) {
                fns_[k] = static_cast<Fn&&>(fn);
                return static_cast<int32_t>(k);
            }
        }
        RCLCPP_ERROR(::rclcpp::get_logger("message_filters"),
                     "a filter already holds %u callbacks, the most a board image "
                     "keeps; this registerCallback is not called",
                     static_cast<unsigned>(kMaxCallbacks));
        return -1;
    }
    void remove(int32_t k) {
        if (k >= 0 && static_cast<uint32_t>(k) < kMaxCallbacks) {
            fns_[k].clear();
        }
    }
    void call(A... a) const {
        for (uint32_t k = 0; k < kMaxCallbacks; ++k) {
            if (fns_[k].valid()) {
                fns_[k](a...);
            }
        }
    }

  private:
    Fn fns_[kMaxCallbacks];
};

} // namespace detail

/// Upstream's `Connection`: what `registerCallback` returns, to disconnect it.
class Connection {
  public:
    Connection() = default;
    Connection(void* owner, int32_t slot, void (*disconnect)(void*, int32_t))
        : owner_(owner), slot_(slot), disconnect_(disconnect) {}
    void disconnect() {
        if (disconnect_ != nullptr && slot_ >= 0) {
            disconnect_(owner_, slot_);
        }
        disconnect_ = nullptr;
    }

  private:
    void* owner_ = nullptr;
    int32_t slot_ = -1;
    void (*disconnect_)(void*, int32_t) = nullptr;
};

namespace message_traits {
/// The stamp a synchronizer pairs on: `header.stamp`, as upstream's default.
/// Specialize it, as upstream allows, for a type that keeps its stamp elsewhere.
template <class M> struct TimeStamp {
    static ::rclcpp::Time value(const M& m) { return ::rclcpp::Time(m.header.stamp, RCL_ROS_TIME); }
};
} // namespace message_traits

/// Upstream's `SimpleFilter<M>`: a filter that calls its callbacks with each
/// message. `Subscriber` and `PassThrough` are these.
template <class M> class SimpleFilter {
  public:
    SimpleFilter() = default;
    SimpleFilter(const SimpleFilter&) = delete;
    SimpleFilter& operator=(const SimpleFilter&) = delete;

    template <class C> Connection registerCallback(const C& callback) {
        static_assert(detail::CallableWith<const C, detail::Pack<M>>::value,
                      NROS_MESSAGE_FILTERS_REFUSE_CALLBACK_SHAPE);
        return connect(Fn(callback));
    }
    template <class T> Connection registerCallback(void (T::*callback)(const M&), T* t) {
        return connect(Fn([t, callback](const M& m) { (t->*callback)(m); }));
    }
    template <class T> Connection registerCallback(void (T::*callback)(const M&) const, T* t) {
        return connect(Fn([t, callback](const M& m) { (t->*callback)(m); }));
    }

    const char* getName() const { return name_; }
    void setName(const char* name) { name_ = name; }

  protected:
    void signalMessage(const M& m) { callbacks_.call(m); }

  private:
    using Fn = ::rclcpp::InplaceFn<void(const M&)>;
    Connection connect(Fn&& fn) {
        const int32_t k = callbacks_.add(static_cast<Fn&&>(fn));
        return Connection(this, k, [](void* self, int32_t slot) {
            static_cast<SimpleFilter*>(self)->callbacks_.remove(slot);
        });
    }
    detail::Callbacks<void(const M&)> callbacks_;
    const char* name_ = "";
};

namespace detail {

// ---- the pairing engines ---------------------------------------------------
//
// Each is upstream's policy body with `std::deque<MessageEvent>` replaced by
// `EntryDeque` and the message replaced by its slot. `Owner` supplies
// `release(i, slot)` (a message left the policy) and `emit(slots)` (a set paired).

/// Upstream's `ApproximateTime` (sync_policies/approximate_time.h), step for step.
template <class Owner, uint32_t N> class ApproximateEngine {
  public:
    void add(uint32_t i, uint16_t slot, const ::rclcpp::Time& t) {
        EntryDeque& deque = deques_[i];
        deque.push_back(Entry{slot, t});
        if (deque.size() == 1u) {
            ++num_non_empty_deques_;
            if (num_non_empty_deques_ == N) {
                process();
            }
        } else {
            checkInterMessageBound(i);
        }
        EntryVec& past = past_[i];
        if (deque.size() + past.size() > owner().queue_size_) {
            num_non_empty_deques_ = 0;
            for (uint32_t j = 0; j < N; ++j) {
                recover(j);
            }
            owner().release(i, deque.front().slot);
            deque.pop_front();
            has_dropped_messages_[i] = true;
            if (pivot_ != NO_PIVOT) {
                pivot_ = NO_PIVOT;
                process();
            }
        }
    }

  private:
    static constexpr uint32_t NO_PIVOT = kMaxInputs;

    Owner& owner() { return *static_cast<Owner*>(this); }

    void checkInterMessageBound(uint32_t i) {
        if (warned_about_incorrect_bound_[i]) {
            return;
        }
        EntryDeque& deque = deques_[i];
        EntryVec& v = past_[i];
        const ::rclcpp::Time msg_time = deque.back().t;
        ::rclcpp::Time previous_msg_time;
        if (deque.size() == 1u) {
            if (v.empty()) {
                return;
            }
            previous_msg_time = v.back().t;
        } else {
            previous_msg_time = deque.at(deque.size() - 2).t;
        }
        // Upstream warns once per input per policy type (its macro is in a
        // function templated on the input); these flags are that "once".
        static bool once_out_of_order[kMaxInputs] = {};
        static bool once_too_close[kMaxInputs] = {};
        if (msg_time < previous_msg_time) {
            if (!once_out_of_order[i]) {
                once_out_of_order[i] = true;
                RCLCPP_WARN(::rclcpp::get_logger("nros"),
                            "Messages of type %d arrived out of order (will print only once)",
                            static_cast<int>(i));
            }
            warned_about_incorrect_bound_[i] = true;
        } else if ((msg_time - previous_msg_time) < owner().inter_message_lower_bounds_[i]) {
            if (!once_too_close[i]) {
                once_too_close[i] = true;
                RCLCPP_WARN(
                    ::rclcpp::get_logger("nros"),

                    "Messages of type %d arrived closer (%lld) than the lower bound you provided "
                    "(%lld) (will print only once)",
                    static_cast<int>(i),
                    static_cast<long long>((msg_time - previous_msg_time).nanoseconds()),
                    static_cast<long long>(owner().inter_message_lower_bounds_[i].nanoseconds()));
            }
            warned_about_incorrect_bound_[i] = true;
        }
    }

    void dequeDeleteFront(uint32_t i) {
        EntryDeque& deque = deques_[i];
        owner().release(i, deque.front().slot);
        deque.pop_front();
        if (deque.empty()) {
            --num_non_empty_deques_;
        }
    }

    void dequeMoveFrontToPast(uint32_t i) {
        EntryDeque& deque = deques_[i];
        past_[i].push_back(deque.front());
        deque.pop_front();
        if (deque.empty()) {
            --num_non_empty_deques_;
        }
    }

    void clearPast(uint32_t i) {
        EntryVec& v = past_[i];
        for (uint32_t k = 0; k < v.n; ++k) {
            owner().release(i, v.e[k].slot);
        }
        v.n = 0;
    }

    void makeCandidate() {
        for (uint32_t j = 0; j < N; ++j) {
            candidate_[j] = deques_[j].front().slot;
        }
        for (uint32_t j = 0; j < N; ++j) {
            clearPast(j);
        }
    }

    void recover(uint32_t i, uint32_t num_messages) {
        EntryVec& v = past_[i];
        EntryDeque& q = deques_[i];
        while (num_messages > 0) {
            q.push_front(v.back());
            v.pop_back();
            num_messages--;
        }
        if (!q.empty()) {
            ++num_non_empty_deques_;
        }
    }

    void recover(uint32_t i) { recover(i, past_[i].size()); }

    void recoverAndDelete(uint32_t i) {
        EntryVec& v = past_[i];
        EntryDeque& q = deques_[i];
        while (!v.empty()) {
            q.push_front(v.back());
            v.pop_back();
        }
        owner().release(i, q.front().slot);
        q.pop_front();
        if (!q.empty()) {
            ++num_non_empty_deques_;
        }
    }

    void publishCandidate() {
        owner().emit(candidate_);
        pivot_ = NO_PIVOT;
        num_non_empty_deques_ = 0;
        for (uint32_t j = 0; j < N; ++j) {
            recoverAndDelete(j);
        }
    }

    void getCandidateBoundary(uint32_t& index, ::rclcpp::Time& time, bool end) {
        time = deques_[0].front().t;
        index = 0;
        for (uint32_t j = 1; j < N; ++j) {
            const ::rclcpp::Time tj = deques_[j].front().t;
            if ((tj < time) ^ end) {
                time = tj;
                index = j;
            }
        }
    }

    ::rclcpp::Time getVirtualTime(uint32_t i) {
        EntryVec& v = past_[i];
        EntryDeque& q = deques_[i];
        if (q.empty()) {
            const ::rclcpp::Time last_msg_time = v.back().t;
            const ::rclcpp::Time msg_time_lower_bound =
                last_msg_time + owner().inter_message_lower_bounds_[i];
            if (msg_time_lower_bound > pivot_time_) {
                return msg_time_lower_bound;
            }
            return pivot_time_;
        }
        return q.front().t;
    }

    void getVirtualCandidateBoundary(uint32_t& index, ::rclcpp::Time& time, bool end) {
        ::rclcpp::Time virtual_times[kMaxInputs];
        for (uint32_t j = 0; j < N; ++j) {
            virtual_times[j] = getVirtualTime(j);
        }
        time = virtual_times[0];
        index = 0;
        for (uint32_t j = 0; j < N; ++j) {
            if ((virtual_times[j] < time) ^ end) {
                time = virtual_times[j];
                index = j;
            }
        }
    }

    void process() {
        while (num_non_empty_deques_ == N) {
            ::rclcpp::Time end_time, start_time;
            uint32_t end_index, start_index;
            getCandidateBoundary(end_index, end_time, true);
            getCandidateBoundary(start_index, start_time, false);
            for (uint32_t i = 0; i < N; i++) {
                if (i != end_index) {
                    has_dropped_messages_[i] = false;
                }
            }
            if (pivot_ == NO_PIVOT) {
                if (end_time - start_time > owner().max_interval_duration_) {
                    dequeDeleteFront(start_index);
                    continue;
                }
                if (has_dropped_messages_[end_index]) {
                    dequeDeleteFront(start_index);
                    continue;
                }
                makeCandidate();
                candidate_start_ = start_time;
                candidate_end_ = end_time;
                pivot_ = end_index;
                pivot_time_ = end_time;
                dequeMoveFrontToPast(start_index);
            } else {
                if ((end_time - candidate_end_) * (1 + owner().age_penalty_) >=
                    (start_time - candidate_start_)) {
                    dequeMoveFrontToPast(start_index);
                } else {
                    makeCandidate();
                    candidate_start_ = start_time;
                    candidate_end_ = end_time;
                    dequeMoveFrontToPast(start_index);
                }
            }
            if (start_index == pivot_) {
                publishCandidate();
            } else if ((end_time - candidate_end_) * (1 + owner().age_penalty_) >=
                       (pivot_time_ - candidate_start_)) {
                publishCandidate();
            } else if (num_non_empty_deques_ < N) {
                uint32_t num_virtual_moves[kMaxInputs] = {};
                while (true) {
                    ::rclcpp::Time v_end_time, v_start_time;
                    uint32_t v_end_index, v_start_index;
                    getVirtualCandidateBoundary(v_end_index, v_end_time, true);
                    getVirtualCandidateBoundary(v_start_index, v_start_time, false);
                    if ((v_end_time - candidate_end_) * (1 + owner().age_penalty_) >=
                        (pivot_time_ - candidate_start_)) {
                        publishCandidate();
                        break;
                    }
                    if ((v_end_time - candidate_end_) * (1 + owner().age_penalty_) <
                        (v_start_time - candidate_start_)) {
                        num_non_empty_deques_ = 0;
                        for (uint32_t j = 0; j < N; ++j) {
                            recover(j, num_virtual_moves[j]);
                        }
                        break;
                    }
                    dequeMoveFrontToPast(v_start_index);
                    num_virtual_moves[v_start_index]++;
                }
            }
        }
    }

    EntryDeque deques_[N];
    EntryVec past_[N];
    uint32_t num_non_empty_deques_ = 0;
    uint16_t candidate_[N] = {};
    ::rclcpp::Time candidate_start_;
    ::rclcpp::Time candidate_end_;
    ::rclcpp::Time pivot_time_;
    uint32_t pivot_ = NO_PIVOT;
    bool has_dropped_messages_[kMaxInputs] = {};
    bool warned_about_incorrect_bound_[kMaxInputs] = {};
};

/// Upstream's `ExactTime` (sync_policies/exact_time.h), step for step: a set
/// per stamp, kept in stamp order as upstream's `std::map` keeps it.
template <class Owner, uint32_t N> class ExactEngine {
  public:
    void add(uint32_t i, uint16_t slot, const ::rclcpp::Time& t) {
        uint32_t k = 0;
        while (k < count_ && tuples_[k].t < t) {
            ++k;
        }
        if (k == count_ || !(tuples_[k].t == t)) {
            for (uint32_t m = count_; m > k; --m) {
                tuples_[m] = tuples_[m - 1];
            }
            tuples_[k] = Tuple();
            tuples_[k].t = t;
            ++count_;
        }
        Tuple& tup = tuples_[k];
        if (tup.has[i]) {
            owner().release(i, tup.slot[i]);
        }
        tup.slot[i] = slot;
        tup.has[i] = true;
        checkTuple(k);
    }

  private:
    struct Tuple {
        ::rclcpp::Time t;
        uint16_t slot[N] = {};
        bool has[N] = {};
    };

    Owner& owner() { return *static_cast<Owner*>(this); }

    void erase(uint32_t k) {
        for (uint32_t j = 0; j < N; ++j) {
            if (tuples_[k].has[j]) {
                owner().release(j, tuples_[k].slot[j]);
            }
        }
        for (uint32_t m = k; m + 1 < count_; ++m) {
            tuples_[m] = tuples_[m + 1];
        }
        --count_;
    }

    void checkTuple(uint32_t k) {
        bool full = true;
        for (uint32_t j = 0; j < N; ++j) {
            full = full && tuples_[k].has[j];
        }
        if (full) {
            owner().emit(tuples_[k].slot);
            last_signal_time_ = tuples_[k].t;
            erase(k);
            clearOldTuples();
        }
        if (owner().queue_size_ > 0) {
            while (count_ > owner().queue_size_) {
                erase(0);
            }
        }
    }

    void clearOldTuples() {
        while (count_ > 0 && tuples_[0].t <= last_signal_time_) {
            erase(0);
        }
    }

    Tuple tuples_[kSlots];
    uint32_t count_ = 0;
    ::rclcpp::Time last_signal_time_;
};

} // namespace detail
} // namespace message_filters

#endif // NROS_MESSAGE_FILTERS_BOARD_HPP
