// phase-427 W4 — the ours-only `create_*` family carries `_in` NAMES, and this
// file is the proof that the rename was load-bearing rather than cosmetic.
//
// THE COLLISION THE MERGE WOULD HAVE MANUFACTURED
//
// `nros::ComponentNode::create_publisher<M>(const char*, const QoS&)` returned a
// publisher BY VALUE and reported failure through an `ok()` latch. Upstream's
// `rclcpp::Node::create_publisher<M>(const std::string&, …)` returns a
// `shared_ptr` and throws. Those are two different types, two different
// lifetimes and two different failure channels — and as OVERLOADS on the one
// merged type they differ only in SIGNATURE, which C++ resolves silently.
//
// So the ours-only family took a different NAME instead. That is the third
// application of the rule in this campaign, after the reordered C node
// initialiser and the clock-taking C timer verb: where a difference would be
// settled silently by overload resolution, change the name, not the signature.
//
// WHAT WAS MEASURED, AND HOW IT CORRECTED THE WORK ITEM
//
// The item predicted that `create_publisher<M>("chatter", 10)` — the integer
// depth — would bind OURS, reasoning that array-to-pointer decay is a standard
// conversion while `std::string` needs a user-defined one. Compiled against the
// real headers (gcc 13, `-std=c++17`), the merged shape actually does this:
//
//   create_publisher<M>("chatter", 10)               -> UPSTREAM (shared_ptr).
//       `10 -> size_t` is a standard conversion and rescues upstream's second
//       parameter, so ours is not better in every argument and does not win.
//
//   create_publisher<M>("chatter", rclcpp::QoS(10))  -> OURS (by value).
//       Here upstream needs a user-defined conversion on the topic, so ours
//       wins the first argument, while upstream is exact on the QoS and ours
//       needs a derived-to-base conversion, so upstream wins the second.
//       Neither is better on every argument: under ISO the call is AMBIGUOUS,
//       and clang rejects it. gcc accepts it, with only a note that ISO calls
//       it ambiguous, and binds OURS. So the defect was SILENT ON GCC and
//       ill-formed (ambiguous) under ISO, which clang enforces. It is the
//       spelling a ported rclcpp file is most likely to carry.
//
// So the collision is real and it is silent, but the trigger is the explicit-QoS
// spelling rather than the integer one. `pre_rename_negative_control` below
// pins that measurement, so the next person reads the behaviour instead of the
// prediction.
//
// WHAT THIS FILE PROVES
//   1. On the REAL merged type, every ported `create_publisher` spelling reaches
//      UPSTREAM's overload — there is no ours-only candidate left to win.
//   2. The ours-only verbs answer only to their `_in` names.
//   3. NEGATIVE CONTROL: the pre-rename shape, reconstructed exactly, binds the
//      WRONG overload. Without this the file would pass just as well if the
//      collision had never existed, which is the failure mode this campaign
//      keeps hitting — a gate whose subject disappeared.
//   4. `_in` and `_in_group` are TWO suffixes, not one. W4's `_in` collided with
//      the one RFC-0047 had used since phase 273 for "in a callback group", so
//      one class carried two families under one name. The rule now is that a
//      creation verb whose FIRST parameter is a callback group ends `_in_group`
//      — and section (4) below asserts both directions, with its own negative
//      control reconstructing the pre-split shape.

#include <rclcpp/rclcpp.hpp>

#include <cstddef>
#include <cstdint>
#include <memory>
#include <string>
#include <type_traits>

namespace nros_cpp_ours_only_names_test {

struct CounterMsg {
    int32_t data = 0;
    static const size_t SERIALIZED_SIZE_MAX = 16;
    static constexpr const char* TYPE_NAME = "std_msgs::msg::dds_::Int32_";
    static constexpr const char* TYPE_HASH = "RIHS01_int32_stub";
    static int ffi_publish(void*, const void*) { return 0; }
    static int ffi_serialize(const void*, uint8_t*, size_t, size_t* out) {
        if (out) *out = 0;
        return 0;
    }
    static int ffi_deserialize(const uint8_t*, size_t, void*) { return 0; }
};

// --- (1) the ported spellings reach UPSTREAM on the real type ----------------
//
// `decltype` on the call expression, not a comment: this asks the compiler
// which overload it PICKED, which is the only question that matters. A
// `Publisher<M>::SharedPtr` return means the ported family's; a bare
// `Publisher<M>` means an ours-only candidate survived the rename and is
// stealing ported calls again.
//
// phase-456 W5 — WHAT THESE TWO ASSERTIONS USED TO SAY, and why the change is
// not a weakening. They named `std::shared_ptr<Publisher<M>>` literally, which
// was the ported family's return type until W5 made it
// `rclcpp::Owned<Publisher<M>>` (`rclcpp::SharedPublisher` since GitHub #7083). The distinction
// this file exists to draw is between the PORTED family and the OURS-ONLY one, and both are still
// distinguishable by return type: the ported verb hands back a HOLDER
// (`::SharedPtr`), the `_in` verb hands back the publisher itself. Naming the
// alias rather than one of its spellings is what keeps that question asked
// after the alias moves — and the third assertion below, which pins the
// ours-only verb to the bare `Publisher<M>`, is what stops the pair collapsing
// into a tautology now that the two types are related.

void ported_spellings_bind_upstream(::rclcpp::Node& node) {
    using DepthCall = decltype(node.create_publisher<CounterMsg>(::std::string("chatter"), 10));
    static_assert(
        ::std::is_same<DepthCall, typename ::rclcpp::Publisher<CounterMsg>::SharedPtr>::value,
        "create_publisher(topic, depth) must reach the PORTED overload, which returns the "
        "Publisher<M>::SharedPtr holder");

    // The spelling that USED to bind ours — a string literal plus an explicit
    // QoS. This is the regression test proper: before the rename this exact
    // line returned `Publisher<CounterMsg>` by value.
    using QosCall = decltype(node.create_publisher<CounterMsg>("chatter", ::rclcpp::QoS(10)));
    static_assert(
        ::std::is_same<QosCall, typename ::rclcpp::Publisher<CounterMsg>::SharedPtr>::value,
        "create_publisher(\"literal\", QoS) must reach the PORTED overload -- if this fires, "
        "an ours-only create_publisher is back on the type and a ported file is silently "
        "getting a different type, lifetime and failure channel");
    // The two are still DIFFERENT types, which is what makes the pair above a
    // question rather than a tautology.
    static_assert(!::std::is_same<QosCall, ::rclcpp::Publisher<CounterMsg>>::value,
                  "the ported verb must not return the publisher by value -- that IS the "
                  "ours-only shape, and the collision is what the `_in` rename removed");

    // And the ours-only verb still exists, under its own name, returning by
    // value. `_in` is REACHABLE — the rename must not have deleted the
    // capability, only moved it off the colliding spelling.
    using OursCall = decltype(node.create_publisher_in<CounterMsg>("chatter"));
    static_assert(::std::is_same<OursCall, ::rclcpp::Publisher<CounterMsg>>::value,
                  "create_publisher_in<M>(topic) must return the publisher BY VALUE");
}

// --- (2) the ours-only verbs answer only to `_in` ----------------------------
//
// A pool-bearing node, which is where the storage-free timer verbs live now.
// `NodeWithTimers<N>` IS-A `Node`, so this also pins that the merge kept the
// IS-A relationship `ComponentNode` never had.

class PooledNode : public ::rclcpp::NodeWithTimers<2> {
  public:
    explicit PooledNode(::rclcpp::NodeHandle h) : ::rclcpp::NodeWithTimers<2>(h, "pooled") {
        pub_ = create_publisher_in<CounterMsg>("/chatter");
        create_wall_timer_in<PooledNode, &PooledNode::on_tick>(500);
        create_subscription_in<CounterMsg, PooledNode, &PooledNode::on_msg>("/chatter");

        ::rclcpp::CallbackGroup grp = create_callback_group("ctrl");
        create_timer_in_group<PooledNode, &PooledNode::on_tick>(grp, 10);
        create_subscription_in_group<CounterMsg, PooledNode, &PooledNode::on_msg>(grp, "/grouped");

        // The ERGONOMIC macros, instantiated. They moved from
        // `component_node.hpp` to `component.hpp` and their expansions changed
        // verb (`create_subscription` -> `create_subscription_in`,
        // `create_wall_timer` -> `create_wall_timer_in`), and a macro whose
        // expansion no longer names a member is a compile error only at a CALL
        // SITE — which is precisely how the `bind_timer` retirement rotted:
        // header-parse lanes never instantiate a template body.
        NROS_SUBSCRIBE(CounterMsg, on_msg, "/macro");
        NROS_SUBSCRIBE(CounterMsg, on_msg, "/macro-qos", ::rclcpp::QoS(10));
        NROS_CREATE_WALL_TIMER(250, on_tick);
    }

    void on_tick() {}
    void on_msg(const CounterMsg&) {}

  private:
    ::rclcpp::Publisher<CounterMsg> pub_;
};

static_assert(::std::is_base_of<::rclcpp::Node, PooledNode>::value,
              "a component IS-A Node now -- ComponentNode only ever wrapped one");

// The pool is opt-in, and that is the whole point of making its depth a
// template parameter: a plain `Node` must not carry the bytes.
static_assert(sizeof(::rclcpp::NodeWithTimers<2>) > sizeof(::rclcpp::Node),
              "NodeWithTimers<N> is the node PLUS a pool");

// --- (3) NEGATIVE CONTROL — the pre-rename shape binds the wrong overload ----
//
// Reconstructs the two families as the merge would have left them on ONE type,
// with the ours-only member under upstream's BARE name. If overload resolution
// had separated them safely, `MergedBeforeRename` would pick the shared_ptr
// form and these assertions would fail — which is exactly what makes this a
// control rather than a restatement.
//
// The stand-in return types are what let the assertion NAME the winner; the
// signatures are copied from the real headers.

template <typename M> struct ValuePub {};
template <typename M> struct SharedPub {};

template <class...> struct make_void_ {
    using type = void;
};
template <class... Ts> using void_t_ = typename make_void_<Ts...>::type;

// The two QoS classes as they were at the time: a base with an EXPLICIT `int`
// ctor (then `nros::QoS`) and a derived class adding the implicit depth ctor
// (then `rclcpp::QoS`). phase-483 W1 merged them into one `rclcpp::QoS`, so the
// control models the pair locally rather than naming types that no longer
// exist separately.
struct ThenBaseQoS {
    ThenBaseQoS() {}
    explicit ThenBaseQoS(int) {}
};
struct ThenPortedQoS : ThenBaseQoS {
    // NOLINTNEXTLINE(google-explicit-constructor)
    ThenPortedQoS(::size_t) {}
};

struct MergedBeforeRename {
    // OURS, under upstream's bare name — the shape W4 refused to ship.
    template <typename M>
    ValuePub<M> create_publisher(const char*, const ThenBaseQoS& = ThenBaseQoS());
    // UPSTREAM.
    template <typename M> SharedPub<M> create_publisher(const ::std::string&, const ThenPortedQoS&);
    template <typename M> SharedPub<M> create_publisher(const ::std::string&, ::size_t);
};

// Is the explicit-QoS ported call well-formed on `N`, and what does it bind?
template <class N, class = void> struct explicit_qos_call {
    static constexpr bool callable = false;
    using result = void;
};
template <class N>
struct explicit_qos_call<
    N, void_t_<decltype(::std::declval<N&>().template create_publisher<CounterMsg>(
           "chatter", ThenPortedQoS(10)))>> {
    static constexpr bool callable = true;
    using result = decltype(::std::declval<N&>().template create_publisher<CounterMsg>(
        "chatter", ThenPortedQoS(10)));
};

void pre_rename_negative_control(MergedBeforeRename& n) {
    // THE DEFECT, on every compiler: the ported explicit-QoS call does NOT
    // unambiguously reach UPSTREAM on the pre-rename shape. That is the
    // collision the positive assertions above depend on having existed.
    using Q = explicit_qos_call<MergedBeforeRename>;
    static_assert(!(Q::callable && ::std::is_same<Q::result, SharedPub<CounterMsg>>::value),
                  "NEGATIVE CONTROL: on the pre-rename shape the explicit-QoS call must not "
                  "cleanly reach UPSTREAM. If this fires, the collision this rename exists to "
                  "prevent no longer reproduces, and the positive assertions above have stopped "
                  "testing anything -- re-derive them before deleting this control.");
#if defined(__GNUC__) && !defined(__clang__)
    // gcc: its extension over the ISO ambiguity binds OURS, silently. A direct
    // `decltype`, not the detector: measured (gcc 11, C++14 and C++17), in a
    // SFINAE context gcc honours the ambiguity and reports "not callable".
    using Bad = decltype(n.create_publisher<CounterMsg>("chatter", ThenPortedQoS(10)));
    static_assert(::std::is_same<Bad, ValuePub<CounterMsg>>::value,
                  "NEGATIVE CONTROL (gcc): the pre-rename shape must silently bind OURS here");
#else
    // clang enforces ISO: the call is ambiguous, so it is not callable at all.
    static_assert(!Q::callable,
                  "NEGATIVE CONTROL (clang): the pre-rename explicit-QoS call must be ambiguous");
#endif

    // And the measured correction to the work item's prediction: the INTEGER
    // depth spelling was never the silent one. Pinned so the reasoning in the
    // header comment cannot rot into folklore.
    using Ok = decltype(n.create_publisher<CounterMsg>("chatter", 10));
    static_assert(::std::is_same<Ok, SharedPub<CounterMsg>>::value,
                  "NEGATIVE CONTROL: `(\"chatter\", 10)` binds UPSTREAM even before the rename -- "
                  "`10 -> size_t` is a standard conversion and rescues upstream's second argument");
}

// --- (4) `_in` is ours-only; `_in_group` is the callback-group form ----------
//
// phase-427 follow-on. Two suffixes had collapsed into one: `_in` meant "in a
// callback group" from phase 273 (RFC-0047) and, after W4, also "ours-only /
// storage-free". Both meanings sat on `rclcpp::Node`, and one overload —
// `create_subscription_in<M, C, &C::method>(group, topic, qos)` — was in both.
//
// The compiler was never confused: `const CallbackGroup&` and `const char*` do
// not convert to one another, so this was never W4's silent-collision hazard.
// The READER was. The rule that fixes it is mechanical, which is why it can be
// asserted here: a creation verb whose FIRST parameter is a callback group ends
// `_in_group`; `_in` names nothing about scheduling.
//
// Detection, not instantiation: these ask whether a call is WELL-FORMED, which
// is the only way to assert that a spelling is GONE. The `PreSplit*` types are
// the negative controls — each detector must fire on the shape the split
// removed, or it is reporting "absent" for the wrong reason and the assertions
// above it are vacuous.

// Does `create_publisher_in` — the SHORT name — accept a callback group first?
template <class N, class = void> struct pub_short_name_takes_group : ::std::false_type {};
template <class N>
struct pub_short_name_takes_group<
    N, void_t_<decltype(::std::declval<N&>().template create_publisher_in<CounterMsg>(
           ::std::declval<const ::rclcpp::CallbackGroup&>(),
           ::std::declval<::rclcpp::Publisher<CounterMsg>&>(), "t"))>> : ::std::true_type {};

// Does the LONG name exist?
template <class N, class = void> struct pub_has_group_verb : ::std::false_type {};
template <class N>
struct pub_has_group_verb<
    N, void_t_<decltype(::std::declval<N&>().template create_publisher_in_group<CounterMsg>(
           ::std::declval<const ::rclcpp::CallbackGroup&>(),
           ::std::declval<::rclcpp::Publisher<CounterMsg>&>(), "t"))>> : ::std::true_type {};

static_assert(!pub_short_name_takes_group<::rclcpp::Node>::value,
              "`create_publisher_in` must be the OURS-ONLY form only. A callback group as the "
              "first parameter is spelled `create_publisher_in_group` -- one suffix, one meaning "
              "(RFC-0089, \"The `_in` rule, amended\")");
static_assert(pub_has_group_verb<::rclcpp::Node>::value,
              "`create_publisher_in_group` must exist: the split renamed the group form, it did "
              "not delete the capability");

// The timer half, on the type where the two meanings actually overlapped: a
// pool-parked (storage-free) timer that also takes a group.
template <class N, class = void> struct timer_short_name_takes_group : ::std::false_type {};
template <class N>
struct timer_short_name_takes_group<N, void_t_<decltype(::std::declval<N&>().create_timer_in(
                                           ::std::declval<const ::rclcpp::CallbackGroup&>(),
                                           static_cast<uint64_t>(10), nullptr, nullptr))>>
    : ::std::true_type {};

template <class N, class = void> struct timer_has_group_verb : ::std::false_type {};
template <class N>
struct timer_has_group_verb<N, void_t_<decltype(::std::declval<N&>().create_timer_in_group(
                                   ::std::declval<const ::rclcpp::CallbackGroup&>(),
                                   static_cast<uint64_t>(10), nullptr, nullptr))>>
    : ::std::true_type {};

static_assert(!timer_short_name_takes_group<::rclcpp::NodeWithTimers<2>>::value,
              "`create_timer_in` is gone from the pool type -- the pool-parked group form is "
              "`create_timer_in_group`, and it is the overload that made the split necessary "
              "(storage-free AND in a group, so the short name could say neither)");
static_assert(timer_has_group_verb<::rclcpp::NodeWithTimers<2>>::value,
              "`create_timer_in_group` must be reachable on the pool type, including the plain "
              "callback + ctx form");

// NEGATIVE CONTROLS — the pre-split shapes. Each detector must report TRUE on
// the spelling the split removed. If one of these fires, the detector above it
// is answering "absent" for some reason other than the rename (a wrong argument
// list, a changed signature), and its `!` assertion has stopped testing the
// split.

struct PreSplitPublisherNode {
    // The group form, under the SHORT name -- what `rclcpp::Node` carried before.
    template <typename M>
    ::rclcpp::Result create_publisher_in(const ::rclcpp::CallbackGroup&, ::rclcpp::Publisher<M>&,
                                         const char*,
                                         const ::rclcpp::QoS& = ::rclcpp::QoS::default_profile());
    // The ours-only form, which keeps the short name after the split.
    template <typename M>
    ::rclcpp::Publisher<M>
    create_publisher_in(const char*, const ::rclcpp::QoS& = ::rclcpp::QoS::default_profile());
};

struct PreSplitTimerNode {
    void create_timer_in(const ::rclcpp::CallbackGroup&, uint64_t, nros_cpp_timer_callback_t,
                         void* = nullptr);
};

static_assert(pub_short_name_takes_group<PreSplitPublisherNode>::value,
              "NEGATIVE CONTROL: on the pre-split shape the SHORT publisher name must accept a "
              "group. If this fires the detector is broken, not the header, and the assertion "
              "that `rclcpp::Node` no longer accepts one is proving nothing");
static_assert(!pub_has_group_verb<PreSplitPublisherNode>::value,
              "NEGATIVE CONTROL: the pre-split shape had no `_in_group` spelling at all");
static_assert(timer_short_name_takes_group<PreSplitTimerNode>::value,
              "NEGATIVE CONTROL: on the pre-split shape the SHORT timer name must accept a group");
static_assert(!timer_has_group_verb<PreSplitTimerNode>::value,
              "NEGATIVE CONTROL: the pre-split shape had no `create_timer_in_group`");

} // namespace nros_cpp_ours_only_names_test
