// nros-cpp: Node class
// Freestanding C++ — no exceptions, no STL required

/**
 * @file node.hpp
 * @ingroup grp_node
 * @brief `rclcpp::Node` and global session helpers.
 */

#ifndef NROS_RCLCPP_NODE_HPP
#define NROS_RCLCPP_NODE_HPP

#include <cstdint>
#include <cstddef>
#include <type_traits>                             // SFINAE on the callback-style create_service
#if defined(NROS_CPP_STD) || (__STDC_HOSTED__ + 0) // hosted-family: hosted-console
#include <cstdlib>                                 // getenv — env-aware init
#if defined(NROS_CPP_STD) || (__STDC_HOSTED__ + 0) // hosted-family: hosted-console
// <stdio.h> + unqualified `::fprintf`: `<cstdio>` need not put
// the C names in `std` on a freestanding libstdc++, and `std::fprintf` then fails.
#include <stdio.h>
#endif
#endif

// `<map>` is `NROS_CPP_STD` ONLY, and the `|| __STDC_HOSTED__` arm above is
// exactly what it must not have.
//
// It used to sit in that block beside `<cstdlib>`/`<cstdio>`, which is
// safe for THOSE: Zephyr's minimal libcpp ships `cstdlib` and `cstdio`, so the
// hosted arm can be satisfied. It ships no `map`. And `__STDC_HOSTED__` is 1 on
// Zephyr — the compiler is hosted, the include path is not — so the arm fired
// and the header failed to open. MEASURED, `g++ -nostdinc++ -I zephyr/cxx-compat`:
//
//     node.hpp:18:10: fatal error: map: No such file or directory
//
// That is one half of the both-probes rule, which the repo records:
// `__STDC_HOSTED__` alone is a claim about the COMPILER and the question is
// about the INCLUDE PATH.
//
// The fix is not `__has_include(<map>)`. It is to guard the include with the
// same condition as the only code that needs it. Both consumers —
// `Node::declare_parameters` below and `lifecycle.hpp`'s twin, which includes
// no `<map>` of its own and relies on this one — sit inside
// `NROS_CPP_HAS_STD_STRING`, which implies `NROS_CPP_STD`
// because every capability probe is `#if defined(NROS_CPP_STD)`. So this is the
// narrowest guard that still covers every use, and it restores the property
// the block below states as the rule: a hosted STL include lives inside an
// `NROS_CPP_STD` region, never one an `||` arm can reach from a freestanding
// board.
#if defined(NROS_CPP_STD) // hosted-family: container-interop
#include <map>            // rclcpp::Node::declare_parameters<T>'s argument
#endif

// ffi.h MUST come before qos.hpp so qos.hpp's
// `#ifndef NROS_CPP_FFI_H` guard sees the canonical types and skips
// its local redefinitions.
#include "rclcpp/detail/nros_cpp_ffi.h"

#include "rclcpp/detail/traits.hpp"
#include "rclcpp/handle.hpp" // `Node::SharedPtr`
#include "rclcpp/result.hpp"
#include "rclcpp/owned.hpp" // The return type of the poll `create_service`
#include "rclcpp/detail/hosted_block.hpp"
#include "rclcpp/detail/nros_cpp_config_generated.h"
// `rclcpp::init` below reads `NROS_ENTRY_LOCATOR` /
// `NROS_ENTRY_DOMAIN_ID`, so the ladder that derives them from Kconfig must be
// visible in EVERY TU that calls it, not only in one that also includes
// `<rclcpp/detail/main.hpp>`. A ported `main.cpp` includes `<rclcpp/rclcpp.hpp>` and
// nothing else: on a Zephyr guest it compiled with the macro undefined, passed
// a null locator, and the backend's default dialled the GUEST's own loopback
// (`ConnectionFailed`, then `create_publisher`'s abort). Where nothing bakes a
// locator the header yields `""`, which `nros_cpp_init` reads as absent — the
// same answer a null gave.
#include "rclc/detail/entry_config.h"
#include "rclcpp/qos.hpp"
// rclcpp-style named-options structs
// (`SubscriptionOptions` / `PublisherOptions`) used by the 4-arg
// `create_subscription` / `create_publisher` overloads below.
#include "rclcpp/options.hpp"
// Heavy entity headers (publisher / subscription / service /
// client / action_server / action_client) are no longer pulled in here.
// Each entity header provides the out-of-line definition of its
// corresponding `Node::create_X<T>()` template and includes `node.hpp`
// itself. Consumers that #include `rclcpp/rclcpp.hpp` (the umbrella) still
// get every entity + every create method via that path; consumers that
// only want lightweight Node access can include this header directly
// and pay for only the light entities (timer, guard_condition,
// executor) below.
#include "rclcpp/timer.hpp"
// `Node::get_clock()` / `Node::now()`. `clock.hpp` pulls in
// `time.hpp` and `duration.hpp`, so a node that stamps a header needs no
// further include.
#include "rclcpp/clock.hpp"
// `ComponentNode` is merged into `Node`, so the two things its
// header pulled in for the merged members come here with them:
//   * `log.hpp`  — `NROS_ERROR`, the OVERRIDABLE sink `report_component_failure`
//     routes through so a freestanding image can be given a boot diagnostic.
//   * `declared_qos.hpp` — `rclcpp::declared_depth` + `DECLARED_DEPTH_UNDECLARED`,
//     read by `Node::check_declared_depth`.
// Neither includes a nano-ros header of its own, so neither can close a cycle
// back onto `node.hpp`. `component.hpp` — which DOES include this file — is why
// the member-pointer `create_subscription_in` / `create_subscription_in_group`
// family is DECLARED here and DEFINED there.
#include "rclcpp/detail/declared_qos.hpp"
#include "rclcpp/detail/declared_params.hpp" // Each node's DECLARED parameters
// `rclcpp::ParameterType`, `ParameterDescriptor`,
// `ParameterWrite` and the on-set callback types, which the parameter methods
// below name. Freestanding (`<cstdint>`, `const char*`, the FFI header) and it
// includes nothing that includes this file. `nros.hpp` included it already;
// the declarations here are why it moves onto node.hpp's own include list.
#include "rclcpp/node_parameters.hpp"
// `rclcpp::ParameterValue` / `rclcpp::Parameter`, which the
// hosted parameter overloads below take and return. It includes
// `node_parameters.hpp` and the traits header only, so no cycle.
#include "rclcpp/parameter_value.hpp"
#include "rclcpp/logging.hpp"
#include "rclcpp/guard_condition.hpp"
#include "rclcpp/executor.hpp"
// `rclcpp::TopicEndpointInfo` and the visitor
// typedef used by the graph forwarders below.
#include "rclcpp/graph.hpp"
// Callback-group token (value type, no heap).
#include "rclcpp/callback_group.hpp"
// The parameter facade is declared here; the store it read
// is gone. The hosted block no longer holds a `ParameterServer` — the
// facade forwards to the EXECUTOR's store — so this header needs
// `parameter.hpp` for nothing of its own. It is kept because what that header
// still holds (`rclcpp::Seq<T, N>`) is a public surface a consumer reaches
// through the node header, and `parameter.hpp` depends on `result.hpp` and
// `<nros/parameter.h>` only,
// so there is no cycle.
#include "rclcpp/parameter.hpp"

// `<chrono>` is the one capability whose predicate is not the uniform one —
// it needs `<ratio>` as a prerequisite too. The three measured corrections that
// established that live with the predicate, at the one detection site.
#include "rclcpp/detail/std_detect.hpp"

// Named by `Node::register_service_`'s request-id overload;
// DEFINED in `rclcpp/service.hpp` (under the guard the RMW ABI and
// `<rclc/detail/request_id.h>` share).
struct rmw_request_id_t;

// The hosted-node macro (`NROS_CPP_` + ~~`NODE_HOSTED`~~) IS GONE. It was the
// conjunction of all four capability probes, wrapped around every hosted-shape member at once. Each
// member now names the ONE capability its signature actually uses: the `std::string`-keyed
// forwarders `NROS_CPP_HAS_STD_STRING`, the `std::shared_ptr` spellings `NROS_CPP_HAS_SHARED_PTR`,
// and nothing needs
// `<vector>` or `<functional>` any more. The rule it served is unchanged: a
// probe gates METHODS, never a member.

// ~~`NROS_RCLCPP_MAX_PARAMS`~~ IS GONE. It sized an inline
// `nros::ParameterServer` on the merged node's hosted block — a SECOND
// parameter store, node-local, which `ros2 param get` could not see and a
// sibling node did not share. The member is deleted and the facade forwards to
// the executor's store (`rclcpp/node_parameters.hpp`), so there is no per-node
// arena left for a number to bound.
//
// The image's one parameter arena is now `NROS_PARAMS_MAX_PARAMETERS` on
// `nros-params` (default 32, a build knob), and it is shared across every node
// on the executor rather than multiplied by the node count. Do not reintroduce
// a per-facade capacity: a second number is how a second store starts.

// No per-backend `nros_rmw_<x>_register()`
// declarations here. Nothing in these headers called them: registration is the
// generated strong `nros_app_register_backends()`, and a caller that registers
// by hand includes its backend's own header.

// Pin (cross-space, C++-FFI half): ErrorCode must stay
// value-identical to the NROS_CPP_RET_* codes (nros_cpp_ffi.h, included
// above) that every shim below feeds into Result().
static_assert(NROS_CPP_RET_NOT_FOUND == -4 && NROS_CPP_RET_ALREADY_EXISTS == -5 &&
                  NROS_CPP_RET_FULL == -6 && NROS_CPP_RET_NOT_INIT == -7 &&
                  NROS_CPP_RET_TRY_AGAIN == -14 && NROS_CPP_RET_REENTRANT == -15 &&
                  NROS_CPP_RET_UNSUPPORTED == -16 && NROS_CPP_RET_EXCEEDS_BOUND == -23,
              "nros_cpp_ret_t diverged from the shared numbering: NROS_CPP_RET_* must "
              "keep the rcl_ret_t values");

// Forward declarations of the heavy entity class
// templates. Full definitions live in the corresponding `*.hpp`,
// which also provide the out-of-line `Node::create_X<>` template
// bodies — consumers only pay for the entities they #include.
//
// Six of them are DECLARED in the upstream namespace,
// because that is where their definition now lives, and this header names them
// that way. (Each also had an `nros::` migration alias, declared beside its
// type in that type's own header; they are deleted.)
namespace rclcpp {
// The node itself, defined further down in this header. Forward
// declared up here because the `rclcpp::` free functions BELOW take it by
// reference and are named by `Node`'s own qualified friend declarations, which
// require a prior declaration of the function AND of its parameter type.
class Node;
template <typename M> class Publisher;
template <typename M> class Subscription;
template <typename S> class Service;
template <typename S> class Client;
class GenericPublisher;    // `rclcpp/generic.hpp`
class GenericSubscription; // `rclcpp/generic.hpp`
template <typename M> class SubscriptionHandle;
} // namespace rclcpp

namespace rclcpp_action {
template <typename A> class Server;
template <typename A> class Client;
} // namespace rclcpp_action

namespace rclcpp {

// L1 polling-mode action wrappers.
template <typename A> class PollingActionServer;
template <typename A> class PollingActionClient;
// The two poll-side subscribers (`polling_subscription.hpp`).
template <typename M> class PollSubscription;
template <typename M> class PollingSubscription;
// The poll-side service server (`polling_service.hpp`).
template <typename S> class PollService;
// The poll-side (future-style) service client
// (`polling_client.hpp`), and the dispatch client's handle
// (`client_handle.hpp`).
template <typename S> class PollClient;
template <typename S> class ClientHandle;

class Node;
class Context;

namespace detail {
/// A declaration the parameter store refused (`code` is the FFI's answer):
/// boot-fatal through `set_error`, named by `code`. Defined in `rclcpp.hpp`,
/// after `Node` is complete.
inline void refuse_param_declare(Node& node, int32_t code);
} // namespace detail

/// upstream's node-interface slices, as HANDLES ON THE ONE NODE.
///
/// rclcpp splits a node into ~10 `node_interfaces::Node*Interface` objects so
/// `rclcpp_action::create_server` / `create_client` (a separate package) can
/// take the parts they need. nano-ros has no slices: a node is one object,
/// and each `get_node_*_interface()` returns a non-owning handle naming it,
/// whose only use is to be passed to those factories. That keeps the stock
/// call `rclcpp_action::create_server<A>(this->get_node_base_interface(), ...)`
/// compiling as written. Of upstream's interface members the handle has only
/// `get_context()`; calling any other is a compile error.
namespace node_interfaces {

/// One slice's handle; `Tag` only keeps the five spellings distinct types.
template <int Tag> class NodeInterfaceHandle {
  public:
    /// Upstream's `Node*Interface::SharedPtr` — the handle itself (no allocator).
    using SharedPtr = NodeInterfaceHandle;
    NodeInterfaceHandle() : node_(nullptr) {}
    explicit NodeInterfaceHandle(Node* node) : node_(node) {}
    /// The node this handle names (null for a default-constructed one).
    Node* node() const { return node_; }
    explicit operator bool() const { return node_ != nullptr; }
    /// `->` reaches the handle itself, so `get_node_base_interface()->...`
    /// spells as upstream's does.
    const NodeInterfaceHandle* operator->() const { return this; }
    /// `NodeBaseInterface::get_context()` (Nav2's lifecycle node
    /// registers its pre-shutdown hook through it): the context of the
    /// executor the node was created on. Defined in `rclcpp.hpp`.
    inline Context get_context() const;

  private:
    Node* node_;
};

using NodeBaseInterface = NodeInterfaceHandle<0>;
using NodeClockInterface = NodeInterfaceHandle<1>;
using NodeGraphInterface = NodeInterfaceHandle<2>;
using NodeLoggingInterface = NodeInterfaceHandle<3>;
using NodeWaitablesInterface = NodeInterfaceHandle<4>;

#ifdef NROS_CPP_STD // hosted-family: parameter-interop
/// Upstream's `NodeParametersInterface`, as a VIEW of one node.
///
/// Upstream's is a slice object reached through a `shared_ptr`; helper
/// libraries take it (Nav2's `nav2_util::declare_or_get_parameter`) and call
/// `declare_parameter` / `has_parameter` / `get_parameter` through `->`. Ours
/// is the node-interface handle shape above with those methods on it: each
/// forwards to the `rclcpp::Node` it names, so there is still one store.
/// `SharedPtr` is the view itself and `->` reaches it, so
/// `NodeParametersInterface::SharedPtr p = node->get_node_parameters_interface();
/// p->has_parameter(name)` compiles as written.
///
/// `get_parameter_overrides()` lists the `-p` / `--params-file` overrides
/// that apply to this node, each typed as a declaration with no
/// default types its text. Like upstream's it returns a reference to the
/// node's copy, so two calls return the same map and Nav2's
/// `get_parameter_overrides().find(n) == get_parameter_overrides().end()`
/// compares iterators of one map. The copy is re-read at each call and kept
/// when nothing changed, so a reference stays valid until the overrides do.
class NodeParametersInterface {
  public:
    using SharedPtr = NodeParametersInterface;
    NodeParametersInterface() : node_(nullptr) {}
    explicit NodeParametersInterface(Node* node) : node_(node) {}
    NodeParametersInterface* operator->() { return this; }
    const NodeParametersInterface* operator->() const { return this; }
    explicit operator bool() const { return node_ != nullptr; }
    Node* node() const { return node_; }

    inline bool has_parameter(const ::std::string& name) const;
    inline ParameterValue declare_parameter(const ::std::string& name,
                                            const ParameterValue& default_value);
    template <typename D>
    inline ParameterValue declare_parameter(const ::std::string& name,
                                            const ParameterValue& default_value,
                                            const D& descriptor);
    inline bool get_parameter(const ::std::string& name, Parameter& out) const;
    inline Parameter get_parameter(const ::std::string& name) const;
    inline const ::std::map<::std::string, ParameterValue>& get_parameter_overrides() const;

  private:
    Node* node_;
};

/// The owning handle `add_on_set_parameters_callback(f)` returns.
///
/// Destroying it unregisters the callback, as upstream's does when the last
/// `shared_ptr` goes. `remove_on_set_parameters_callback(handle.get())`
/// unregisters it early.
///
/// It names its node by the node's FFI handle, so it must not outlive the
/// node: release it first. A member of the node's own subclass does (members
/// are destroyed before the base), which is how upstream code holds one.
struct OnSetParametersCallbackHandle {
    using SharedPtr = ::std::shared_ptr<OnSetParametersCallbackHandle>;
    using WeakPtr = ::std::weak_ptr<OnSetParametersCallbackHandle>;
    /// The callback, adapted to the store's accept/reject vote. Upstream's
    /// member returns a `SetParametersResult`; its `reason` has nowhere to go
    /// here, since the store's hook answers with a `bool`.
    using OnParametersSetCallbackType = ::std::function<bool(const ::std::vector<Parameter>&)>;

    OnSetParametersCallbackHandle() : node(nullptr), token(0), registered(false) {}
    OnSetParametersCallbackHandle(const OnSetParametersCallbackHandle&) = delete;
    OnSetParametersCallbackHandle& operator=(const OnSetParametersCallbackHandle&) = delete;
    ~OnSetParametersCallbackHandle() { unregister(); }

    /// Remove the registration; idempotent.
    void unregister() {
        if (registered) {
            (void)::rclcpp::detail::node_param_remove_on_set_callback(node, token);
            registered = false;
        }
    }

    /// The store's hook: one proposed write, as a one-element vector.
    static bool trampoline(const ParameterWrite* write, void* context) {
        auto* self = static_cast<OnSetParametersCallbackHandle*>(context);
        if (write == nullptr || self == nullptr || !self->callback) {
            return true;
        }
        ::std::vector<Parameter> params;
        params.push_back(Parameter::from_write(*write));
        return self->callback(params);
    }

    OnParametersSetCallbackType callback;
    const nros_cpp_node_t* node;
    OnSetParametersCallbackToken token;
    bool registered;
};
#endif // NROS_CPP_STD

} // namespace node_interfaces

/// Executor-bound node handle the generated entry hands to a node constructor
/// (merged onto `Node`).
///
/// Carries the opaque executor handle the node is created against — the same
/// pointer `rclcpp::global_handle()` / `Node::executor_handle()` expose. The entry
/// obtains it post-`init` and placement-news the component with it.
///
/// This was `nros::ComponentNode`'s ctor parameter. `ComponentNode` is gone; the
/// handle is not, because construction against an EXPLICIT executor is a real
/// capability and the generated entry is its caller. It is the second of the
/// type's TWO constructors — "one component, several named nodes"
/// does not exist (a component owns exactly one node; what the subnode packages
/// exercise is several named CALLBACK GROUPS), so there is no third.
///
/// It also carries the node's LAUNCH-DECLARED IDENTITY, and that
/// is what makes an `rclcpp`-shape component reachable from a launch file at
/// all. That shape constructs its own node (Comp(h) : Node(h, "talker")), so
/// the entry has no `create_node` call to pass a name and a namespace to — the
/// only thing it hands the component is this handle. Measured before the fix,
/// on a real bus, for a plan declaring `name="alpha" namespace="/island"`:
/// `ros2 node list` answered `/rclcpp_class_name` and the component's relative
/// topics resolved at the ROOT, beside a `configure`-shape sibling in the SAME
/// image answering `/island/beta`.
///
/// This is the `NodeOptions` seam, in the one place this API has for it.
/// Upstream's component container passes the launch identity into a component
/// through `rclcpp::NodeOptions` (`--ros-args -r __node:=… -r __ns:=…`), where
/// the remap OUTRANKS the name the class's constructor writes; the handle is
/// the value our entry hands a component, so the identity rides here and
/// `Node`'s handle constructor applies the same precedence. **No user
/// component's signature changes** — `explicit Comp(rclcpp::NodeHandle)` is
/// still the one shape, and a handle built the 1-argument way declares
/// nothing.
///
/// `nullptr` is "the launch file declared none", NOT the empty name or the
/// root: it keeps meaning what it means everywhere else in this header, and
/// the class's own literal stands. `""` says the same thing, because an empty
/// C string cannot be told apart from "unset" at this edge (the rule
/// `rclcpp::init`'s `node_namespace` already states for the session).
struct NodeHandle {
    void* executor;
    /// Launch-declared node name, or `nullptr`/`""` when the launch file named
    /// none. Must outlive the node's construction; the generated entry emits a
    /// string literal.
    const char* launch_name;
    /// Launch-declared namespace, same contract.
    const char* launch_namespace;
    /// The node's baked QoS override table (the plan's
    /// `qos_overrides.<topic>.<role>.<policy>` parameters, lowered by
    /// `nros_orchestration_ir::qos_override`), or `nullptr` when it has none.
    /// The `configure` and `c` shapes get theirs from the entry's own
    /// `set_qos_overrides` call after `create_node`; this shape constructs its
    /// node AND its entities in the component's constructor, before the entry
    /// could make that call, so the table rides on the handle and `Node`'s
    /// handle constructor installs it right after the node opens -- before
    /// the derived constructor creates anything. Must outlive the node; the
    /// generated entry passes a `static const` array.
    const nros_cpp_qos_override_t* qos_overrides;
    /// Entries in `qos_overrides`; `0` = none.
    size_t qos_override_count;

    constexpr NodeHandle()
        : executor(nullptr), launch_name(nullptr), launch_namespace(nullptr),
          qos_overrides(nullptr), qos_override_count(0) {}
    explicit constexpr NodeHandle(void* exec)
        : executor(exec), launch_name(nullptr), launch_namespace(nullptr), qos_overrides(nullptr),
          qos_override_count(0) {}
    /// The generated entry's constructor: the executor plus whatever the
    /// launch file DECLARED. Pass `nullptr` for a half it did not.
    constexpr NodeHandle(void* exec, const char* name, const char* ns)
        : executor(exec), launch_name(name), launch_namespace(ns), qos_overrides(nullptr),
          qos_override_count(0) {}
    /// The same, plus the node's baked QoS override table. The
    /// generated entry writes this form only for a node whose plan carries
    /// overrides, so an entry without any reads exactly as before.
    constexpr NodeHandle(void* exec, const char* name, const char* ns,
                         const nros_cpp_qos_override_t* overrides, size_t override_count)
        : executor(exec), launch_name(name), launch_namespace(ns), qos_overrides(overrides),
          qos_override_count(override_count) {}
    constexpr bool valid() const { return executor != nullptr; }

    /// The launch name if one was declared, else `fallback` — the component
    /// class's own literal. See the type comment for why launch wins.
    constexpr const char* resolve_name(const char* fallback) const {
        return (launch_name != nullptr && launch_name[0] != '\0') ? launch_name : fallback;
    }
    /// The launch namespace if one was declared, else `fallback`.
    constexpr const char* resolve_namespace(const char* fallback) const {
        return (launch_namespace != nullptr && launch_namespace[0] != '\0') ? launch_namespace
                                                                            : fallback;
    }
};

namespace detail {
/// The launch's handle for a component that takes upstream's
/// `X(const rclcpp::NodeOptions&)` instead of `X(rclcpp::NodeHandle)`.
///
/// Such a class reaches its `Node` base through `Node(name, options)`, which
/// knows nothing of the image. So the constructor of the component
/// (`detail::construct_component`) installs the handle here, and the first
/// `Node(name, ns)` constructed under it takes the handle and clears the
/// scope: the component's own node opens on the entry's executor, with the
/// launch's name, namespace and QoS overrides, exactly as `Node(handle,
/// name)` would. A node the component constructs later (a member node)
/// opens as it would anywhere else.
///
/// A function-local static of POINTER type is constant-initialised, so it
/// needs no guard and no runtime, which a freestanding target requires. Boot
/// constructs components one at a time on one thread.
inline const ::rclcpp::NodeHandle*& component_handle_scope() {
    static const ::rclcpp::NodeHandle* scope = nullptr;
    return scope;
}
} // namespace detail

/// Pass as `domain_id` to request an EXPLICIT domain 0. Plain
/// `0` is the UNSET sentinel (defers to `ROS_DOMAIN_ID` env on hosted, then
/// the baked `NROS_ENTRY_DOMAIN_ID` macro, then the default — the precedence
/// ladder), so a literal domain 0 is otherwise unreachable once the
/// image bakes a nonzero domain. Valid domains cap at 232, so 255 is
/// unambiguous. Mirrors `NROS_DOMAIN_ID_EXPLICIT_ZERO` in the C API
/// (nros_generated.h); hosted env still overrides it under model A.
// `constexpr` at namespace scope is implicitly const, so it already has internal
// linkage per TU — `inline` bought nothing and cost C++14 compatibility, which
// nano-ros otherwise keeps (see `just check cpp`'s freestanding c++14 syntax
// gate). PX4 builds every module with -std=gnu++14 -Werror, so an inline
// variable here made <rclcpp/rclcpp.hpp> uncompilable in a PX4 module.
constexpr uint8_t kDomainIdExplicitZero = 255;

namespace detail {

/// Boot-failure diagnostic (moved off
/// `ComponentNode` onto `Node`).
///
/// A failed entity/param creation in a node constructor is unrecoverable on
/// firmware (boot is all-or-nothing) — but the constructor does not abort. It
/// records the `ok()` latch and the generated entry / single-node carrier checks
/// it post-construct, then halts boot **naming the failing node** via this
/// helper. Hosted builds also print to `stderr`; freestanding builds get the
/// overridable sink, whose default is `nros_log`. NOT `[[noreturn]]` — the caller
/// decides how to halt.
inline void report_component_failure(const char* node_name, const char* what, int32_t code) {
    // Route through the OVERRIDABLE sink first, so a freestanding image can
    // see this at all. A bisect once ran aground here: on Zephyr both
    // arms below compile to nothing, so a component that failed to register
    // halted SILENTLY -- the board printed only the Zephyr banner, identical
    // to a healthy boot, and "is it broken?" had no answer on the target where
    // it mattered. An earlier fix closed exactly this class for the Rust side; the
    // C++ side still had it.
    NROS_ERROR("node \"%s\": FAILED at %s (code=%d)", (node_name != nullptr) ? node_name : "?",
               (what != nullptr) ? what : "?", static_cast<int>(code));
#if defined(NROS_CPP_STD) || (__STDC_HOSTED__ + 0) // hosted-family: hosted-console
    ::fprintf(stderr, "[nros] FATAL: node \"%s\" failed to construct at %s (code=%d)\n",
              (node_name != nullptr) ? node_name : "?", (what != nullptr) ? what : "?",
              static_cast<int>(code));
#endif
}

/// The code `set_error` records when a subscription's QoS
/// depth disagrees with the depth its system's contract declared.
///
/// Named after the phase rather than borrowed from `nros_cpp_ret_t`: this is
/// not a backend failure, it is the image contradicting its own manifest, and a
/// code that also means "the RMW said no" would send the reader to the wrong
/// half of the tree.
constexpr int32_t DECLARED_DEPTH_MISMATCH = -403;

/// The boot-time diagnostic for that disagreement — the runtime twin of the
/// `static_assert`, and it prints the same three facts: the topic, the depth
/// the declaration states, and the depth the code passed.
inline void report_declared_depth_mismatch(const char* node_name, const char* topic, int declared,
                                           int passed) {
    NROS_ERROR("node \"%s\": topic \"%s\" DECLARED depth %d but the QoS "
               "passed states %d. Depth multiplies the executor arena, so they must agree.",
               (node_name != nullptr) ? node_name : "?", (topic != nullptr) ? topic : "?", declared,
               passed);
#if defined(NROS_CPP_STD) || (__STDC_HOSTED__ + 0) // hosted-family: hosted-console
    ::fprintf(stderr,
              "[nros] FATAL: node \"%s\": topic \"%s\" was DECLARED depth %d in "
              "the contract sidecar (<stem>.contract.yaml) but the QoS passed to "
              "create_subscription_in states depth %d. Depth multiplies the executor "
              "arena (cost is (depth+1)*bound per subscription), so the two must agree. "
              "Fix the contract row or the call site.\n",
              (node_name != nullptr) ? node_name : "?", (topic != nullptr) ? topic : "?", declared,
              passed);
#else
    (void)node_name;
    (void)topic;
    (void)declared;
    (void)passed;
#endif
}

/// The boot-time diagnostic for a callback group the code and
/// the registration's `CALLBACK_GROUPS` disagree on. `how` is `"created"` (the
/// code made a group the keyword did not declare) or `"declared"` (the keyword
/// declared one the constructor never made). Names both sides: the group, and
/// the declared list it was checked against. `name` is not NUL-terminated at
/// `len` when it points into that list.
inline void report_callback_group_mismatch(const char* node_name, const char* how, const char* name,
                                           int len, const char* list) {
    const char* node = (node_name != nullptr) ? node_name : "?";
    const char* group = (name != nullptr) ? name : "?";
    const char* declared = (list != nullptr) ? list : "";
    // "created": the code made a group the keyword never declared.
    // "declared": the keyword declared a group the constructor never made.
    const bool created = (how != nullptr && how[0] == 'c');
    if (created) {
        NROS_ERROR("node \"%s\": created callback group \"%.*s\", not in CALLBACK_GROUPS \"%s\"",
                   node, len, group, declared);
    } else {
        NROS_ERROR("node \"%s\": CALLBACK_GROUPS \"%s\" declares \"%.*s\", never created", node,
                   declared, len, group);
    }
#if defined(NROS_CPP_STD) || (__STDC_HOSTED__ + 0) // hosted-family: hosted-console
    ::fprintf(stderr,
              created ? "[nros] FATAL: node \"%s\" created callback group \"%.*s\", which its "
                        "registration's CALLBACK_GROUPS \"%s\" does not declare.\n"
                      : "[nros] FATAL: node \"%s\" never created callback group \"%.*s\", which "
                        "its registration's CALLBACK_GROUPS \"%s\" declares.\n",
              node, len, group, declared);
    ::fprintf(
        stderr,
        "      The sched task derivation ranks the declared list and the executor binds what the "
        "code creates, so the two must name the same groups (ONE declared group and none "
        "created is node-level placement, and is allowed). Fix the "
        "nano_ros_node_register(... CALLBACK_GROUPS ...) line or the create_callback_group "
        "call.\n");
#endif
}

/// The code `set_error` records when a subscription's QoS
/// RELIABILITY or DURABILITY disagrees with what its contract declared. The
/// same number as @ref DECLARED_DEPTH_MISMATCH: both are the image contradicting
/// its own contract, and the FFI seam reports either as `-403`. The diagnostic
/// printed beside it names which policy.
constexpr int32_t DECLARED_QOS_MISMATCH = DECLARED_DEPTH_MISMATCH;

/// The boot-time diagnostic for a POLICY disagreement. `policy` is
/// `"reliability"` or `"durability"`; `declared` and `passed` are the contract's
/// own spellings (`"best_effort"`, `"transient_local"`, ...).
inline void report_declared_policy_mismatch(const char* node_name, const char* topic,
                                            const char* policy, const char* declared,
                                            const char* passed) {
    NROS_ERROR("node \"%s\": topic \"%s\" DECLARED %s %s but the QoS passed states %s. An "
               "incompatible-QoS match never delivers, so they must agree.",
               (node_name != nullptr) ? node_name : "?", (topic != nullptr) ? topic : "?", policy,
               declared, passed);
#if defined(NROS_CPP_STD) || (__STDC_HOSTED__ + 0) // hosted-family: hosted-console
    ::fprintf(stderr,
              "[nros] FATAL: node \"%s\": topic \"%s\" was DECLARED %s %s in the contract "
              "sidecar (<stem>.contract.yaml) but the QoS passed to create_subscription_in "
              "states %s. Fix the contract row or the call site.\n",
              (node_name != nullptr) ? node_name : "?", (topic != nullptr) ? topic : "?", policy,
              declared, passed);
#else
    (void)node_name;
    (void)topic;
    (void)policy;
    (void)declared;
    (void)passed;
#endif
}

/// The contract spelling of a reliability ordinal, for the report above.
inline const char* declared_reliability_spelling(int ordinal) {
    return ordinal == static_cast<int>(::rclcpp::ReliabilityPolicy::Reliable) ? "reliable"
           : ordinal == static_cast<int>(::rclcpp::ReliabilityPolicy::BestEffort)
               ? "best_effort"
               : "system_default";
}

/// The contract spelling of a durability ordinal, for the report above.
inline const char* declared_durability_spelling(int ordinal) {
    return ordinal == static_cast<int>(::rclcpp::DurabilityPolicy::Volatile) ? "volatile"
           : ordinal == static_cast<int>(::rclcpp::DurabilityPolicy::TransientLocal)
               ? "transient_local"
               : "system_default";
}

/// The code `set_error` records when a node declares a
/// parameter its contract does not declare, or with another type.
constexpr int32_t DECLARED_PARAM_MISMATCH = -446;

/// The boot-time diagnostic for that disagreement. It names the node, the
/// parameter and the contract, and for a type mismatch both types, because
/// `set_error` records one `const char*` and a boot failure that says only
/// "parameter disagrees" leaves the reader to grep two files for the pair.
inline void report_declared_param_mismatch(const char* fqn, const char* param, const char* contract,
                                           int declared, int passed) {
    const char* f = (fqn != nullptr) ? fqn : "?";
    const char* p = (param != nullptr) ? param : "?";
    const char* c = (contract != nullptr) ? contract : "?";
    if (declared == ::rclcpp::DECLARED_PARAM_UNDECLARED) {
        NROS_ERROR("node \"%s\": parameter \"%s\" is not declared in its contract (%s).", f, p, c);
    } else {
        NROS_ERROR("node \"%s\": parameter \"%s\" is declared %s in its contract (%s) but the "
                   "code declares it as %s.",
                   f, p, ::rclcpp::declared_param_type_name(declared), c,
                   ::rclcpp::declared_param_type_name(passed));
    }
#if defined(NROS_CPP_STD) || (__STDC_HOSTED__ + 0) // hosted-family: hosted-console
    if (declared == ::rclcpp::DECLARED_PARAM_UNDECLARED) {
        ::fprintf(stderr,
                  "[nros] FATAL: node \"%s\": parameter \"%s\" is not declared in its "
                  "contract (%s, `params:`). The parameter store is sized from that "
                  "declaration, so a parameter it does not name has no slot. Declare it "
                  "there with its type, or stop declaring it in the code.\n",
                  f, p, c);
    } else {
        ::fprintf(stderr,
                  "[nros] FATAL: node \"%s\": parameter \"%s\" is declared `%s` in its "
                  "contract (%s) but the code declares it as `%s`. Fix the contract or "
                  "the code so they state one type.\n",
                  f, p, ::rclcpp::declared_param_type_name(declared), c,
                  ::rclcpp::declared_param_type_name(passed));
    }
#endif
}

/// The code `set_error` records when a parameter the code declares was
/// already declared, by a launch or YAML value, with ANOTHER type, so the value
/// in effect cannot be read back as the type the code asked for.
constexpr int32_t PARAM_VALUE_TYPE_MISMATCH = -447;

/// The `set_error` text for a declaration the parameter store refused because
/// it is FULL. One literal, because `set_error` records the pointer.
// This used to be a silent `return default_value`.
constexpr const char* PARAM_STORE_FULL_WHAT =
    "declare_parameter: parameter store full; raise `max_parameters` under [knobs.params] "
    "(NROS_PARAMS_MAX_PARAMETERS / CONFIG_NROS_PARAMS_MAX_PARAMETERS)";

/// The `set_error` text for any other refusal of a declaration.
constexpr const char* PARAM_DECLARE_REFUSED_WHAT =
    "declare_parameter: the parameter store refused it, so its launch/YAML value is not applied";

/// The `set_error` text for a declaration whose value in effect has another type.
constexpr const char* PARAM_VALUE_TYPE_MISMATCH_WHAT =
    "declare_parameter: its launch/YAML value has another type than the code declares (the "
    "line above says what to write)";

// ~~`detail::NodeHosted`~~ IS GONE. It was the lazily allocated
// block behind `Node::hosted_`, and by W3 it held one member:
// `rclcpp::NodeOptions`, a type with no data members (every accessor is a
// REFUSE-LOUD template, `options.hpp`). Allocating a heap block to store an
// empty object bought nothing, so `get_node_options()` answers a constant and
// the block, the member and the `operator new` go. (Later
// `NodeOptions` gained one real field, `clock_type`, kept inline on the node.)

} // namespace detail

/// Initialize an nros session.
///
/// Opens a middleware connection. Must be called before creating nodes.
/// Call `shutdown()` to clean up.
///
/// @param locator  Middleware locator (e.g., "tcp/127.0.0.1:7447"), or nullptr for default.
/// @param domain_id  ROS domain ID (0-232). `0` = unset (env > baked macro >
///                   default decide); `rclcpp::kDomainIdExplicitZero` (255) =
///                   explicitly domain 0.
/// @return Result indicating success or failure.
inline Result init_in(const char* locator = nullptr, uint8_t domain_id = 0);

/// Initialize the nros session with an explicit session name.
///
/// `session_name` is the *process-wide* identifier used by the
/// XRCE-DDS RMW backend to derive a unique session key. Two
/// processes connecting to the same XRCE Agent MUST use distinct
/// session names — otherwise the agent treats them as the same
/// client and topic publishes don't cross-route. For zenoh / DDS
/// backends the value is informational only.
///
/// Pick a name that's stable for the process and distinct from
/// every other nros process you intend to share an agent with.
/// Typical choice: the process's primary node name (e.g.
/// `"talker"`, `"listener"`).
///
/// @param locator       Middleware locator, or nullptr for default.
/// @param domain_id     ROS domain ID (0-232); `0` = unset,
///                      `rclcpp::kDomainIdExplicitZero` = explicit domain 0.
/// @param session_name  Per-process session identifier. Must not be nullptr.
/// @return Result indicating success or failure.
inline Result init_in(const char* locator, uint8_t domain_id, const char* session_name);

/// [`init`] with the primary session's NAMESPACE.
///
/// `nros_cpp_init` has always taken a namespace; no `rclcpp::init` overload had
/// one, so every C++ entry passed `nullptr` and a launch-declared namespace
/// reached the blob and stopped there. This is the overload the generated
/// entry's `run_components` call reaches, with
/// `nros_boot_config_namespace(&NROS_BOOT_CONFIG)`.
///
/// `node_namespace` is the BAKED rung of the boot-config precedence ladder, exactly
/// like `session_name` beside it: on a hosted target `$NROS_NODE_NAMESPACE`
/// still wins. `nullptr` means the image declares none — NOT the empty
/// namespace — and resolves to the root the same way the 3-arg overload does
/// today. Passing `""` is the same statement, because an empty C string cannot
/// be told apart from "unset" at this edge.
///
/// Additive rather than a fourth parameter on the 3-arg overload: that one is
/// called by user code and by every board adapter in `<rclcpp/detail/main.hpp>`, and a
/// defaulted parameter would make the two declarations ambiguous.
inline Result init_in(const char* locator, uint8_t domain_id, const char* session_name,
                      const char* node_namespace);

/// `init` with an explicit RMW backend name.
///
/// `rmw` is the BAKED rung of the boot-config precedence ladder: a hosted
/// `$NROS_RMW` still wins over it, and `nullptr` (or `""`) means "this image
/// names no backend", which resolves only when exactly one is registered.
///
/// Use it when the image knows which backend it wants and the registry cannot
/// be trusted to contain only that one. On a hosted target it cannot: a Rust
/// backend compiled into `libnros_cpp.a` registers from its `.init_array` ctor,
/// which runs BEFORE `main` and therefore before the generated
/// `nros_app_register_backends()` — so an archive carrying a backend the image
/// never declared registers first. That is how a PX4 module declaring
/// `BACKENDS uorb` came to open zenoh.
///
/// The plain `init` overloads reach this automatically when the build bakes
/// `NROS_ENTRY_RMW` (`nano_ros_entry(... RMW <name>)`); call it directly only
/// to choose at run time.
inline Result init_with_rmw(const char* rmw, const char* locator = nullptr, uint8_t domain_id = 0,
                            const char* session_name = "node");

/// Initialize an nros session, honouring `--ros-args` — the `Result`-returning
/// twin of `rclcpp::init(argc, argv)`, which has nowhere to put a refusal and
/// aborts instead.
///
/// Reads the domain id, locator and RMW choice from the environment
/// (`ROS_DOMAIN_ID`, `NROS_LOCATOR`, `RMW_IMPLEMENTATION` / `NROS_RMW`), as
/// the 2-arg `init_in` does. No launch file is read here: a launch tree
/// reaches an image at BUILD time — `nros configure` resolves it into the
/// SystemModel and the generated entry (`nano_ros_entry(... LAUNCH ...)`)
/// installs its node identities, remaps and parameters.
///
/// `argc` / `argv` are parsed as `--ros-args` with rcl's grammar, exactly as
/// Rust's `nros::Context::new` does: `-r`/`--remap` rules are installed as the
/// FALLBACK beneath the launch rules the generated entry declares; `-p` and
/// `--params-file` are installed as parameter overrides when the image has a
/// parameter store; and any other ROS argument (`__node`,
/// `--log-level`, an unknown token, or `-p` with no store) makes this return
/// `ErrorCode::InvalidArgument` BEFORE a session opens, naming the token. `(0, nullptr)` — what
/// every RTOS board passes — is a no-op.
///
/// `session_name` falls back to `"nros_cpp"` when null (matches the
/// 2-arg `init_in` overload).
inline Result init_in(int argc, char const* const* argv, const char* session_name = nullptr);

/// Shut down the nros session.
///
/// Closes the middleware connection and frees all resources.
inline Result shutdown_in();

// The remaining `rclcpp::` free functions `Node` befriends. A
// QUALIFIED friend declaration (`friend Result(::rclcpp::ok)();`) names an
// existing entity; it cannot introduce one. These four live in `nros.hpp`,
// which includes this header, so without these declarations the friendship
// would be unresolvable and the private `executor_handle_` unreachable from the
// functions whose whole job is to set it. Default arguments stay on the
// definitions — a default may be added by a later declaration, never repeated.
inline bool ok();
inline Result create_node(::rclcpp::Node& out, const char* name, const char* ns);
inline Result create_node_on(::rclcpp::Node& out, void* executor_handle, const char* name,
                             const char* ns);
inline Result spin_once(int32_t timeout_ms);
inline Result spin_in();
inline Result spin_in(uint32_t duration_ms, int32_t poll_ms);
inline void* global_handle();

} // namespace rclcpp

// ============================================================================
// rclcpp:: — the HOME of the C++ node type (not an alias onto
// `nros::`). The direction was flipped:
// the class was DEFINED here and `nros::Node` became the migration alias, the
// same shape the other nine types already carried (`clock.hpp`, `duration.hpp`,
// `time.hpp`, `publisher.hpp`, `subscription.hpp`, `client.hpp`, `service.hpp`,
// `action_client.hpp`, `action_server.hpp`). The aliases are deleted;
// `rclcpp::` is now the only namespace.
//
// `Node` was the TENTH and was held back because two pending changes were stacked
// on this header. Both merged. The measurement that blocked it before — the
// parity extractor rooting our native surface at `{"nros"}` alone, so a class
// defined here re-bucketed ~60 members to `theirs-only` — is gone too:
// `scripts/api-parity.py` roots every C++ TU at `OUR_CPP_ROOTS`, both halves of
// the vocabulary we ship.
//
// The ours-only names the body below reaches (`ErrorCode`, `detail::*`,
// `NodeHandle`, `SchedContext`, the polling entity templates) are spelled
// `::rclcpp::`-qualified. That qualifier used to be `::nros::` and
// told an adopted name from an ours-only one; the namespace no longer carries
// that distinction.
// ============================================================================
namespace rclcpp {
/// The node — `rclcpp::Node`, ONE TYPE. The primary interface for creating ROS
/// entities: publishers, subscriptions, services, timers are all created through it, and it holds a
/// reference to the parent executor session.
///
/// Usage:
/// ```cpp
/// rclcpp::Node node;
/// RCLCPP_TRY(rclcpp::Node::create(node, "my_node"));
/// ```
///
/// Three shapes collapsed here: the freestanding out-ref node, the hosted
/// `shared_ptr` node that used to be a separate `rclcpp::Node` in `nros.hpp`,
/// and the derivable component base, so there is exactly one
/// set of entities, one arena registration path and one parameter facade.
///
/// THE CLASS IS DEFINED HERE, in `rclcpp::` — `rclcpp::` is
/// the HOME, not an alias onto `nros::`, and this is the tenth and last type of the
/// flip (`nros::Node` was an alias for a while). It was held back for two
/// reasons, both now gone: two landed reviews were stacked on
/// this header, and `scripts/api-parity.py` rooted our NATIVE C++ surface at
/// `{"nros"}` alone, so a class defined here re-bucketed ~60 members to
/// `theirs-only` with no ledger row. The tool was the thing that had to change
/// and did: `OUR_CPP_ROOTS` now names both halves of the vocabulary we ship.
///
/// LAYOUT IS PROBE-INDEPENDENT (gate
/// `check-cpp-capability-layout`). Every member below is unconditional, and
/// there is no hosted-only state at all. A capability probe may gate a
/// METHOD — and many below are gated — but it may never change `sizeof`. Two
/// TUs of one image disagreeing about `<memory>` is a SUPPORTED state here
/// (px4 sets `-DNROS_CPP_STD` on one module; the Zephyr cyclone module adds a
/// `cxx-compat` include dir for some targets only), and the shim's
/// `std::vector<std::shared_ptr<detail::WallTimer>> timers_` already shipped
/// that bug once.
class Node {
  public:
    /// Default constructor — creates an uninitialized node. Pair with
    /// [`init`].
    Node() : handle_(), initialized_(false), executor_handle_(nullptr), clock_(RCL_ROS_TIME) {}

    // ==== construction ====================================================
    //
    // Upstream constructs a node from a name and THROWS on failure. The C++ API
    // has no exceptions, so the constructor is kept [clause 2] and the
    // failure channel changes [clause 1]: the node records the failure and
    // `ok()` reports it.

    /// `rclcpp::Node("talker")` — upstream's shape, no allocator, every target.
    ///
    /// Opens on the GLOBAL executor `rclcpp::init()` created (one
    /// session per image). ADOPT-BOUNDED: upstream throws where this leaves
    /// `ok()` false, which is weaker, so it has to be LOUD by other means —
    /// the generated entry checks `ok()` and halts naming the node,
    /// and a hand-written `main` must check it. The book says so; the
    /// compiler cannot.
    explicit Node(const char* name, const char* ns = nullptr)
        : handle_(), initialized_(false), executor_handle_(nullptr), clock_(RCL_ROS_TIME) {
        // A stock NodeOptions component built by the image entry: open on
        // the entry's handle, as `Node(handle, name, ns)` does.
        if (const ::rclcpp::NodeHandle* handle = ::rclcpp::detail::component_handle_scope()) {
            ::rclcpp::detail::component_handle_scope() = nullptr;
            this->bind_handle_(*handle, name, ns);
            return;
        }
        (void)this->init(name, ns);
#if defined(NROS_AMENT_START_PARAMETER_SERVICES)
        // Upstream starts the six parameter services in every node
        // (`NodeOptions::start_parameter_services` defaults to true). The ament
        // verbs define this when the runtime carries `param_services`, so a
        // ported node gets them with no call of ours; elsewhere the entry or
        // the user calls `start_parameter_services()`. Idempotent per executor.
        if (initialized_) (void)this->start_parameter_services();
#endif
    }

    /// Explicit-code construction — the channel a `-fno-exceptions` target
    /// needs in place of a throwing constructor. Pair with `Node()`.
    ///
    /// Re-initialising an already-initialised node is `AlreadyExists` rather
    /// than a silent re-open.
    Result init(const char* name, const char* ns = nullptr) {
        if (initialized_) return Result(::rclcpp::ErrorCode::AlreadyExists);
        if (!Node::global_initialized()) return Result(::rclcpp::ErrorCode::NotInitialized);
        executor_handle_ = Node::global_storage();
        return Node::create(*this, name, ns);
    }

    /// Construct on an EXPLICIT executor handle rather than the global one —
    /// what a generated entry writes, and what `nros::ComponentNode`'s
    /// `NodeHandle` constructor used to be (construction is not
    /// identity).
    Result init_on(void* executor_handle, const char* name, const char* ns = nullptr) {
        if (initialized_) return Result(::rclcpp::ErrorCode::AlreadyExists);
        if (executor_handle == nullptr) return Result(::rclcpp::ErrorCode::NotInitialized);
        executor_handle_ = executor_handle;
        return Node::create(*this, name, ns);
    }

    /// Construct against an EXPLICIT executor-bound handle — what a generated
    /// entry writes, and what `nros::ComponentNode(NodeHandle, name)` was
    /// before it merged here.
    ///
    /// This is the SECOND of the type's two constructors. On a null handle or a
    /// creation failure it latches the error rather than aborting: the entry
    /// checks `ok()` post-construct and halts naming this node.
    ///
    /// **Precedence, per HALF of the identity and stated rather
    /// than emergent:**
    ///
    ///   launch-declared (on the handle)  >  this constructor's argument  >
    ///   the type's own default (`name` is required; `ns` defaults to UNSET,
    ///   which means the EXECUTOR's namespace, not the root)
    ///
    /// So a component whose class hardcodes a DIFFERENT name than the launch
    /// file declares is named by the LAUNCH FILE, which is the only answer that
    /// lets one component class be instantiated twice in one launch file: two
    /// Comp(h) : Node(h, "talker") objects would otherwise both be `/talker`.
    /// It is upstream's order too — `-r __node:=alpha` outranks the literal an
    /// `rclcpp::Node` subclass passes its base.
    ///
    /// The halves are independent: a launch file declaring only a namespace
    /// leaves the class's name standing (`/island/talker`), and one declaring
    /// neither changes nothing at all. The class's literal is a DEFAULT, never
    /// dead — which is what keeps a hand-written `main` constructing the same
    /// component (no entry, no handle identity) working unchanged.
    explicit Node(::rclcpp::NodeHandle handle, const char* name, const char* ns = nullptr)
        : handle_(), initialized_(false), executor_handle_(nullptr), clock_(RCL_ROS_TIME) {
        this->bind_handle_(handle, name, ns);
    }

  private:
    /// The body of the handle constructor, shared with `Node(name, ns)` when
    /// the image entry builds a NodeOptions component
    /// (`detail::component_handle_scope`).
    void bind_handle_(const ::rclcpp::NodeHandle& handle, const char* name, const char* ns) {
        if (!handle.valid()) {
            this->set_error("ctor (null executor handle)", -1);
            return;
        }
        Result r =
            this->init_on(handle.executor, handle.resolve_name(name), handle.resolve_namespace(ns));
        if (!r.ok()) {
            this->set_error("node create", r.raw());
            return;
        }
        // The launch's QoS overrides, installed before the
        // derived constructor body creates a single entity (a base is fully
        // constructed before the derived body runs), which is the ordering
        // the `configure` shape gets from the entry's own call.
        if (handle.qos_overrides != nullptr && handle.qos_override_count != 0) {
            nros_cpp_ret_t qrc = ::nros_cpp_node_set_qos_overrides(&handle_, handle.qos_overrides,
                                                                   handle.qos_override_count);
            if (qrc != NROS_CPP_RET_OK) {
                this->set_error("set_qos_overrides", static_cast<int32_t>(qrc));
            }
        }
    }

  public:
    /// `rclcpp::ok()`'s spelling, asked of one node: did this node come up?
    ///
    /// Replaces upstream's throw. See the constructor for the envelope.
    ///
    /// This now answers for the LATCH as well as for creation.
    /// A node whose `create_*` failed after a successful open is not ok, which
    /// is what the generated entry's post-construct check has always meant.
    ///
    /// SMP safety. The failure state is tracked as a `has_error_`
    /// flag whose HEALTHY value is the zero-initialized default, so a reader on
    /// a different core than the constructing one (ASI FVP SMP-4) always sees a
    /// correct "ok" even before the constructor's stores propagate — no spurious
    /// "failed at ? (code=0)" boot line. A real failure is published with a
    /// **release** store and read here with an **acquire** load, so the
    /// dangerous direction (silently MISSING a failure) is closed too.
    bool ok() const { return initialized_ && !__atomic_load_n(&has_error_, __ATOMIC_ACQUIRE); }

    /// The site of the first failure (`"create_publisher_in"`, `"node create"`,
    /// …), or `nullptr` when no failure was latched. For the boot diagnostic.
    const char* error_what() const {
        // Acquire-fence on the flag so a standalone call (not preceded by
        // ok()) still sees the released `error_what_` write.
        (void)__atomic_load_n(&has_error_, __ATOMIC_ACQUIRE);
        return error_what_;
    }
    /// The raw error code of the first latched failure, or `0`.
    int32_t error_code() const {
        (void)__atomic_load_n(&has_error_, __ATOMIC_ACQUIRE);
        return error_code_;
    }

    // ==== the HOSTED shape ================================================
    //
    // Upstream's own signatures, verbatim, on the same type. Everything below
    // is spelled in `std::shared_ptr` / `std::string` / `std::vector` /
    // `std::function`, so where those are absent the SIGNATURES are absent with
    // them — a gate on METHODS, never on a member.
    //
    // ONE NAME, TWO SIGNATURES. The out-ref
    // family above and the `shared_ptr` family below are OVERLOADS, and the
    // compiler separates them without ambiguity because the hosted forms put
    // `M` only in the return type — so a call that passes an out-param deduces
    // nothing for them and they drop out, while an explicit
    // `create_publisher<M>("chatter", 10)` cannot bind an out-ref parameter to
    // a string literal. On a FREESTANDING target the hosted overload does not
    // exist at all, so that same ported line fails to compile naming the
    // out-ref overload — mechanical, which is what clause 2 asks for.
    //
    // Each member below is gated on the ONE capability its
    // signature uses, not on a conjunction of all four.

    /// Upstream's `(name, options)` constructor, freestanding. The one option
    /// `NodeOptions` carries, `clock_type()`, picks the node's
    /// clock; every other option refuses at its call site (`options.hpp`).
    Node(const char* name, const ::rclcpp::NodeOptions& options) : Node(name, nullptr) {
        apply_options_(options);
    }

    /// Upstream's `(name, namespace, options)` constructor, freestanding. No
    /// default for `options` here: `Node(name, ns)` is the two-argument
    /// constructor above, and a default would make that call ambiguous.
    Node(const char* name, const char* ns, const ::rclcpp::NodeOptions& options) : Node(name, ns) {
        apply_options_(options);
    }

    /// `rclcpp::Node::get_node_options()` -- the options this node was
    /// constructed with (the default `NodeOptions{}` for a constructor that
    /// took none). Freestanding: the stored object is one `rcl_clock_type_t`.
    const ::rclcpp::NodeOptions& get_node_options() const { return options_; }

#ifdef NROS_CPP_HAS_STD_STRING // hosted-family: string-interop
    /// `std::make_shared<rclcpp::Node>("talker")` — upstream's constructor.
    explicit Node(const ::std::string& name) : Node(name.c_str(), nullptr) {}

    /// Upstream's `(name, options)` constructor.
    Node(const ::std::string& name, const ::rclcpp::NodeOptions& options)
        : Node(name.c_str(), options) {}

    /// Upstream's `(name, namespace, options)` constructor.
    Node(const ::std::string& name, const ::std::string& ns,
         const ::rclcpp::NodeOptions& options = ::rclcpp::NodeOptions())
        : Node(name.c_str(), ns.c_str(), options) {}
#endif // NROS_CPP_HAS_STD_STRING

    /// `rclcpp::Node::SharedPtr`.
    ///
    /// A copyable, non-owning `rclcpp::Handle<Node>` on EVERY target, the model of
    /// the entity handles (phases 456/476). It was `std::shared_ptr<Node>`
    /// behind `NROS_CPP_HAS_SHARED_PTR`, so a freestanding port could not spell
    /// the type its class body stores and passes. A node is constructed by a
    /// generated entry or by `main` and outlives everything it is handed to,
    /// which is the lifetime a handle states.
    ///
    /// Hosted interop is in `rclcpp::Handle`: an lvalue `std::shared_ptr<MyNode>`
    /// converts, a TEMPORARY one is a compile error (it would dangle), and the
    /// spin verbs take `const std::shared_ptr<N>&` so
    /// `rclcpp::spin(std::make_shared<MyNode>())` is unchanged.
    using SharedPtr = ::rclcpp::Handle<Node>;
    /// `rclcpp::Node::ConstSharedPtr`.
    using ConstSharedPtr = ::rclcpp::Handle<const Node>;
    /// `Node::WeakPtr` — the same non-owning handle; `lock()` hands
    /// it back. See `rclcpp::Handle::lock` for what it cannot detect.
    using WeakPtr = ::rclcpp::Handle<Node>;
    /// Const spelling of `WeakPtr`.
    using ConstWeakPtr = ::rclcpp::Handle<const Node>;

    /// `rclcpp::Node::shared_from_this()`.
    ///
    /// ADOPT-BOUNDED. Upstream gets this from
    /// `std::enable_shared_from_this<Node>`, a BASE CLASS carrying a
    /// `std::weak_ptr`, 16 bytes of layout that exist only where `<memory>`
    /// does. So there is no base; the verb is a method, and it returns a
    /// handle that OBSERVES `this`. It does not extend the node's lifetime
    /// where upstream's shares ownership, and it never throws `bad_weak_ptr`.
    /// It used to return an aliasing `std::shared_ptr` with an
    /// EMPTY owner, which was the same observe-only contract under a hosted
    /// type; it is freestanding now.
    SharedPtr shared_from_this() { return SharedPtr(this); }
    /// Const overload of [`shared_from_this`].
    ConstSharedPtr shared_from_this() const { return ConstSharedPtr(this); }

    /// upstream's node-interface getters, for
    /// `rclcpp_action::create_server` / `create_client`. Each returns a
    /// non-owning handle naming THIS node (see `rclcpp::node_interfaces`);
    /// nothing else takes one.
    ::rclcpp::node_interfaces::NodeBaseInterface::SharedPtr get_node_base_interface() {
        return ::rclcpp::node_interfaces::NodeBaseInterface(this);
    }
    /// See `get_node_base_interface`.
    ::rclcpp::node_interfaces::NodeClockInterface::SharedPtr get_node_clock_interface() {
        return ::rclcpp::node_interfaces::NodeClockInterface(this);
    }
    /// See `get_node_base_interface`.
    ::rclcpp::node_interfaces::NodeGraphInterface::SharedPtr get_node_graph_interface() {
        return ::rclcpp::node_interfaces::NodeGraphInterface(this);
    }
    /// See `get_node_base_interface`.
    ::rclcpp::node_interfaces::NodeLoggingInterface::SharedPtr get_node_logging_interface() {
        return ::rclcpp::node_interfaces::NodeLoggingInterface(this);
    }
    /// See `get_node_base_interface`.
    ::rclcpp::node_interfaces::NodeWaitablesInterface::SharedPtr get_node_waitables_interface() {
        return ::rclcpp::node_interfaces::NodeWaitablesInterface(this);
    }

#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    /// `rclcpp::Node::make_shared(args...)` — ADOPT, hosted.
    ///
    /// Upstream's `RCLCPP_SMART_PTR_DEFINITIONS` factory, and exactly
    /// `std::make_shared<rclcpp::Node>(args...)`, which a ported `main` could
    /// already write in this same configuration — so this is a spelling, not a
    /// new allocation. It returns the OWNING `std::shared_ptr<Node>`, as
    /// upstream's does, not `SharedPtr` (a non-owning handle): `auto node =
    /// rclcpp::Node::make_shared("x");` keeps the node alive for as long as
    /// `node` lives. Assigning the TEMPORARY straight to a `Node::SharedPtr`
    /// (`g_node = rclcpp::Node::make_shared("x");`) stays a compile error, for
    /// the reason `rclcpp::Handle` gives — nothing would own the node.
    ///
    /// Absent on a freestanding build, where there is no `<memory>`; the node
    /// is a value there (`rclcpp::Node node("x");`).
    template <typename... Args> static ::std::shared_ptr<Node> make_shared(Args&&... args) {
        return ::std::make_shared<Node>(static_cast<Args&&>(args)...);
    }

    /// `rclcpp::Node::make_unique(args...)` — see [`make_shared`].
    template <typename... Args> static ::std::unique_ptr<Node> make_unique(Args&&... args) {
        return ::std::unique_ptr<Node>(new Node(static_cast<Args&&>(args)...));
    }
#endif // NROS_CPP_HAS_SHARED_PTR

    /// The shim's own `initialized()` — the same answer as [`ok`] and
    /// [`is_valid`]. Kept so a file written against the pre-merge
    /// `rclcpp::Node` still compiles.
    bool initialized() const { return initialized_; }

    /// The shim's `nros_node()` escape hatch. There is one node type now, so
    /// this is the identity; kept for the same reason `initialized()` is.
    Node& nros_node() { return *this; }
    /// Const overload of [`nros_node`].
    const Node& nros_node() const { return *this; }

#ifdef NROS_CPP_HAS_STD_STRING // hosted-family: string-interop
    // -- entity creation, upstream's signatures (bodies in `nros.hpp`) -------

    /// `create_publisher<M>(topic, qos)` — upstream's shape, `std::string` key.
    ///
    /// A forwarder to the `const char*` overload declared OUTSIDE this block,
    /// which is the one a ported `create_publisher<M>("chatter", 10)` binds.
    /// This one exists for a caller that already holds a `std::string`.
    template <typename M>
    typename ::rclcpp::Publisher<M>::SharedPtr create_publisher(const ::std::string& topic,
                                                                const ::rclcpp::QoS& qos);

    /// `create_publisher<M>(topic, depth)` — the integer-depth spelling.
    template <typename M>
    typename ::rclcpp::Publisher<M>::SharedPtr create_publisher(const ::std::string& topic,
                                                                ::size_t depth);

    /// `create_subscription<M>(topic, qos, callback)` — upstream's shape.
    /// Accepts ANY callable; the executor dispatches it.
    template <typename M, typename Cb>
    typename ::rclcpp::Subscription<M>::SharedPtr
    create_subscription(const ::std::string& topic, const ::rclcpp::QoS& qos, Cb cb);

    /// `create_subscription<M>(topic, depth, callback)`.
    template <typename M, typename Cb>
    typename ::rclcpp::Subscription<M>::SharedPtr create_subscription(const ::std::string& topic,
                                                                      ::size_t depth, Cb cb);

    /// `create_subscription<M>(topic, qos, callback, options)`.
    template <typename M, typename Cb>
    typename ::rclcpp::Subscription<M>::SharedPtr
    create_subscription(const ::std::string& topic, const ::rclcpp::QoS& qos, Cb cb,
                        const ::rclcpp::SubscriptionOptions& options) {
        return this->create_subscription<M>(topic.c_str(), qos, ::rclcpp::tr::forward_rvalue(cb),
                                            options);
    }

    /// `create_subscription<M>(topic, depth, callback, options)`.
    template <typename M, typename Cb>
    typename ::rclcpp::Subscription<M>::SharedPtr
    create_subscription(const ::std::string& topic, ::size_t depth, Cb cb,
                        const ::rclcpp::SubscriptionOptions& options) {
        return this->create_subscription<M>(topic.c_str(), depth, ::rclcpp::tr::forward_rvalue(cb),
                                            options);
    }

    /// Poll-style service server (`create_service<S>(name, qos)`). Not an
    /// upstream signature — upstream requires a callback — so it claims
    /// nothing. Drain with `service->take_request(...)`.
    ///
    /// Returns `rclcpp::Owned<rclcpp::PollService<S>>`, which is the
    /// poll server BY VALUE with an `operator->` so the drain spelling above
    /// keeps working. It is deliberately NOT `Service<S>::SharedPtr`: that
    /// alias is a dispatch handle now, and one alias cannot be both a handle
    /// and a pointer to a poll object. W3 recorded that collision as the
    /// blocker on the flip; splitting the poll half out is its removal.
    template <typename S>
    ::rclcpp::Owned<::rclcpp::PollService<S>>
    create_service(const ::std::string& name, const ::rclcpp::QoS& qos = ::rclcpp::QoS::services());

    /// Callback-style service server (`void(const S::Request&, S::Response&)`).
    template <typename S, typename F,
              typename = typename std::enable_if<std::is_convertible<
                  F, void (*)(const typename S::Request&, typename S::Response&)>::value>::type>
    typename ::rclcpp::Service<S>::SharedPtr
    create_service(const ::std::string& name, F callback,
                   const ::rclcpp::QoS& qos = ::rclcpp::QoS::services());

    /// Every handler that is not the reference shape. On a hosted
    /// build upstream's `shared_ptr` shape (`[header,] request, response`, as a
    /// function pointer or capture-less lambda) is TAKEN here, lent from the
    /// dispatch frame with no heap; anything else — a handler with state — is
    /// refused with `NROS_RCLCPP_REFUSE_SERVICE_CALLBACK_SHAPE`.
    template <typename S, typename F,
              typename = typename std::enable_if<
                  !::rclcpp::detail::is_qos_arg<F>::value &&
                  !std::is_convertible<F, void (*)(const typename S::Request&,
                                                   typename S::Response&)>::value>::type,
              typename = void>
    typename ::rclcpp::Service<S>::SharedPtr
    create_service(const ::std::string&, F, const ::rclcpp::QoS& = ::rclcpp::QoS::services());

    /// `create_service<S>(name, callback, qos, group)`.
    template <typename S, typename F>
    typename ::rclcpp::Service<S>::SharedPtr create_service(const ::std::string& name, F callback,
                                                            const ::rclcpp::QoS& qos,
                                                            const ::rclcpp::CallbackGroup* group) {
        return this->template create_service<S>(name.c_str(),
                                                ::rclcpp::tr::forward_rvalue(callback), qos, group);
    }

    /// Future-style service client (`create_client<S>(name, qos)`) — pair with
    /// `spin_until_future_complete`.
    ///
    /// Returns `rclcpp::Owned<rclcpp::PollClient<S>>`, which is the
    /// future-style client BY VALUE with an `operator->` so
    /// `client->send_request(...)` keeps working. It is deliberately NOT
    /// `Client<S>::SharedPtr`: that alias is a dispatch handle now, and one alias
    /// cannot be both a handle and a pointer to a caller-owned object. W3
    /// recorded that collision as the blocker on the flip and W6 costed it;
    /// splitting the future-style half out is its removal.
    ///
    /// DIVERGENCE from upstream, unlike the poll `create_service` beside it:
    /// upstream DOES have `create_client<S>(name)` with no handler and it returns
    /// `Client<S>::SharedPtr`, on a client you then `async_send_request` for a
    /// future. Ours hands back the future-style client instead, because our two
    /// roads are two registrations. Ledgered at `cpp:Node::create_client`.
    template <typename S>
    ::rclcpp::Owned<::rclcpp::PollClient<S>>
    create_client(const ::std::string& name, const ::rclcpp::QoS& qos = ::rclcpp::QoS::services());

    /// `create_client<S>(name, qos, group)`; see the `const char*` overload.
    template <typename S>
    ::rclcpp::Owned<::rclcpp::PollClient<S>> create_client(const ::std::string& name,
                                                           const ::rclcpp::QoS& qos,
                                                           const ::rclcpp::CallbackGroup* group) {
        return this->template create_client<S>(name.c_str(), qos, group);
    }

    /// Callback-style service client (`void(const S::Response&)`).
    template <typename S, typename F,
              typename = typename std::enable_if<
                  std::is_convertible<F, void (*)(const typename S::Response&)>::value>::type>
    typename ::rclcpp::Client<S>::SharedPtr
    create_client(const ::std::string& name, F callback,
                  const ::rclcpp::QoS& qos = ::rclcpp::QoS::services());

    /// **REFUSED** — upstream's `shared_ptr` handler shape.
    template <typename S, typename F,
              typename = typename std::enable_if<
                  !::rclcpp::detail::is_qos_arg<F>::value &&
                  !std::is_convertible<F, void (*)(const typename S::Response&)>::value>::type,
              typename = void>
    typename ::rclcpp::Client<S>::SharedPtr
    create_client(const ::std::string&, F, const ::rclcpp::QoS& = ::rclcpp::QoS::services());

#endif // NROS_CPP_HAS_STD_STRING

    // -- the ported publisher line, on EVERY target ---------------------------
    //
    // OUTSIDE the hosted gate (now deleted), and that is the point
    // rather than a placement detail. `create_publisher<M>("chatter", 10)` is the single most
    // copied line in the porting corpus, and it used to be gated: the return
    // type was `std::shared_ptr<Publisher<M>>`, so on a minimal freestanding
    // libcpp the overload did not exist and the line did not compile.
    // `ported_create_publisher_freestanding_probe.cpp` asserted exactly that,
    // and the lane's own error text named the reason — "the hosted overload
    // returns std::shared_ptr and there is no allocator here".
    //
    // The return type is `Publisher<M>::SharedPtr` = `rclcpp::SharedPublisher<Publisher<M>>`
    // now, which needs no allocator and exists everywhere, so the reason is
    // gone and the gate goes with it. ONE API, byte-for-byte the
    // same shape on every target, reached by removing what made it differ.
    //
    // The `const char*` key is what makes it freestanding — a `std::string`
    // parameter would have re-imposed the gate through the argument instead of
    // the return. A string literal binds here exactly (array-to-pointer), so a
    // ported call reaches this overload on a hosted target too; the
    // `std::string` forwarders above stay for a caller that already holds one.

    /// `create_publisher<M>(topic, qos)` — available on every target.
    template <typename M>
    typename ::rclcpp::Publisher<M>::SharedPtr
    create_publisher(const char* topic,
                     const ::rclcpp::QoS& qos = ::rclcpp::QoS::default_profile());

    /// `create_publisher<M>(topic, depth)` — the integer-depth spelling.
    template <typename M>
    typename ::rclcpp::Publisher<M>::SharedPtr create_publisher(const char* topic, ::size_t depth);

    // The DISPATCH verbs join it, for the same reason. Their
    // results have been freestanding handles for a while (the arena holds
    // the subscription, the server, the client and the callable), so the
    // `std::string` key was the only thing still keeping them hosted. The
    // `std::string` overloads in the hosted block forward here.

    /// `create_subscription<M>(topic, qos, callback)` — any callable; the
    /// executor dispatches it. Available on every target.
    template <typename M, typename Cb>
    typename ::rclcpp::Subscription<M>::SharedPtr
    create_subscription(const char* topic, const ::rclcpp::QoS& qos, Cb cb);

    /// `create_subscription<M>(topic, depth, callback)`.
    template <typename M, typename Cb>
    typename ::rclcpp::Subscription<M>::SharedPtr create_subscription(const char* topic,
                                                                      ::size_t depth, Cb cb);

    /// `create_subscription<M>(topic, qos, callback, options)` — upstream's
    /// four-argument shape. `options.callback_group` is the
    /// anonymous group token and selects the node default, as everywhere else.
    /// The other `SubscriptionOptions` fields are read by the caller-placed
    /// overload only; on this one a set `sched_context` is refused rather than
    /// dropped.
    template <typename M, typename Cb>
    typename ::rclcpp::Subscription<M>::SharedPtr
    create_subscription(const char* topic, const ::rclcpp::QoS& qos, Cb cb,
                        const ::rclcpp::SubscriptionOptions& options);

    /// `create_subscription<M>(topic, depth, callback, options)`.
    template <typename M, typename Cb>
    typename ::rclcpp::Subscription<M>::SharedPtr
    create_subscription(const char* topic, ::size_t depth, Cb cb,
                        const ::rclcpp::SubscriptionOptions& options);

    // -- generic (type-erased) pub/sub ----------------------------------------
    //
    // Bodies in `rclcpp.hpp`, types in `rclcpp/generic.hpp`. rclcpp's name-only
    // spellings are REFUSE-LOUD; the hash-taking ones are the nano-ros form.

    /// `create_generic_publisher(topic, type, type_hash, qos)` — publishes CDR
    /// bytes under `type` (`M::TYPE_NAME`'s spelling) and its RIHS01
    /// `type_hash` (`M::TYPE_HASH`). Aborts on failure, as `create_publisher`
    /// does.
    ::rclcpp::Owned<::rclcpp::GenericPublisher>
    create_generic_publisher(const char* topic, const char* type, const char* type_hash,
                             const ::rclcpp::QoS& qos = ::rclcpp::QoS::default_profile());

    /// `create_generic_subscription(topic, type, type_hash, qos, callback)` —
    /// `callback(const uint8_t* data, size_t len)` receives each message's CDR
    /// bytes during spin. The callback is copied into the arena.
    template <typename Cb>
    ::rclcpp::SubscriptionHandle<::rclcpp::GenericSubscription>
    create_generic_subscription(const char* topic, const char* type, const char* type_hash,
                                const ::rclcpp::QoS& qos, Cb callback);

    /// **REFUSED** — rclcpp's `create_generic_publisher(topic, type, qos[, options])`.
    /// A type NAME is not enough here; see `NROS_RCLCPP_REFUSE_GENERIC_BY_NAME`.
    template <typename A, typename B, typename... R>
    void create_generic_publisher(const A& topic, const B& type, const ::rclcpp::QoS& qos,
                                  const R&...) {
        (void)topic;
        (void)type;
        (void)qos;
        static_assert(::rclcpp::detail::refuse<A>::value, NROS_RCLCPP_REFUSE_GENERIC_BY_NAME);
    }

    /// **REFUSED** — rclcpp's `create_generic_subscription(topic, type, qos,
    /// callback[, options])`; see `NROS_RCLCPP_REFUSE_GENERIC_BY_NAME`.
    template <typename A, typename B, typename Cb, typename... R>
    void create_generic_subscription(const A& topic, const B& type, const ::rclcpp::QoS& qos,
                                     Cb&& callback, const R&...) {
        (void)topic;
        (void)type;
        (void)qos;
        (void)callback;
        static_assert(::rclcpp::detail::refuse<A>::value, NROS_RCLCPP_REFUSE_GENERIC_BY_NAME);
    }

    /// Poll-style service server (`create_service<S>(name, qos)`). Not an
    /// upstream signature; see the `std::string` overload's note.
    template <typename S>
    ::rclcpp::Owned<::rclcpp::PollService<S>>
    create_service(const char* name, const ::rclcpp::QoS& qos = ::rclcpp::QoS::services());

    /// Callback-style service server (`void(const S::Request&, S::Response&)`).
    template <typename S, typename F,
              typename = typename ::rclcpp::tr::enable_if<::rclcpp::tr::is_convertible<
                  F, void (*)(const typename S::Request&, typename S::Response&)>::value>::type>
    typename ::rclcpp::Service<S>::SharedPtr
    create_service(const char* name, F callback,
                   const ::rclcpp::QoS& qos = ::rclcpp::QoS::services());

    /// Every handler that is not the reference shape. On a hosted
    /// build upstream's `shared_ptr` shape (`[header,] request, response`, as a
    /// function pointer or capture-less lambda) is TAKEN here, lent from the
    /// dispatch frame with no heap; anything else — a handler with state — is
    /// refused with `NROS_RCLCPP_REFUSE_SERVICE_CALLBACK_SHAPE`.
    template <typename S, typename F,
              typename = typename ::rclcpp::tr::enable_if<
                  !::rclcpp::detail::is_qos_arg<F>::value &&
                  !::rclcpp::tr::is_convertible<F, void (*)(const typename S::Request&,
                                                            typename S::Response&)>::value>::type,
              typename = void>
    typename ::rclcpp::Service<S>::SharedPtr
    create_service(const char*, F, const ::rclcpp::QoS& = ::rclcpp::QoS::services());

    /// `create_service<S>(name, callback, qos, group)` — upstream's trailing
    /// callback group. `group` is upstream's anonymous token, which
    /// reads as null (the node default); the call is otherwise the three-
    /// argument one. A NAMED group (`&create_callback_group("x")`) is refused at
    /// the call: a service cannot be bound to a group's context here, and
    /// dispatching it on the default would be a placement nobody asked for.
    template <typename S, typename F>
    typename ::rclcpp::Service<S>::SharedPtr create_service(const char* name, F callback,
                                                            const ::rclcpp::QoS& qos,
                                                            const ::rclcpp::CallbackGroup* group);

    /// Future-style service client (`create_client<S>(name, qos)`); see the
    /// `std::string` overload's note on the divergence.
    template <typename S>
    ::rclcpp::Owned<::rclcpp::PollClient<S>>
    create_client(const char* name, const ::rclcpp::QoS& qos = ::rclcpp::QoS::services());

    /// `create_client<S>(name, qos, group)` — upstream's trailing callback
    /// group, as `create_service` takes it. `group` is upstream's anonymous
    /// token, which reads as null (the node default); the call is otherwise the
    /// two-argument one. A NAMED group is refused at the call: this client is
    /// polled by whoever waits on its future, never dispatched on a group's
    /// context, so binding it to one would be a placement that does not happen.
    template <typename S>
    ::rclcpp::Owned<::rclcpp::PollClient<S>>
    create_client(const char* name, const ::rclcpp::QoS& qos, const ::rclcpp::CallbackGroup* group);

    /// Callback-style service client (`void(const S::Response&)`).
    template <typename S, typename F,
              typename = typename ::rclcpp::tr::enable_if<::rclcpp::tr::is_convertible<
                  F, void (*)(const typename S::Response&)>::value>::type>
    typename ::rclcpp::Client<S>::SharedPtr
    create_client(const char* name, F callback,
                  const ::rclcpp::QoS& qos = ::rclcpp::QoS::services());

    /// **REFUSED** — upstream's `shared_ptr` handler shape.
    template <
        typename S, typename F,
        typename = typename ::rclcpp::tr::enable_if<
            !::rclcpp::detail::is_qos_arg<F>::value &&
            !::rclcpp::tr::is_convertible<F, void (*)(const typename S::Response&)>::value>::type,
        typename = void>
    typename ::rclcpp::Client<S>::SharedPtr
    create_client(const char*, F, const ::rclcpp::QoS& = ::rclcpp::QoS::services());

    // -- parameters (bodies in `nros.hpp`) ----------------------------------
    //
    // Forwarders onto THE parameter store - the `nros_params::ParameterServer`
    // the EXECUTOR owns, reached across the FFI by `rclcpp/node_parameters.hpp`.
    // Declared here with the class and DEFINED in `nros.hpp` beside the other
    // out-of-line members, which is where the reasoning lives.
    //
    // These used to read an inline `ParameterServer` member on the
    // hosted block instead: a second store, node-local, that the six
    // `rcl_interfaces/srv/*` servers could not read - so a parameter declared
    // through this facade was invisible to `ros2 param get` and a sibling node
    // did not share it.
    //
    // OUTSIDE the hosted gate (now deleted), and that is part of the
    // one-store change rather than a tidy-up. The member leaving was "the last thing that made
    // the hosted gate decide whether a node HAS parameters rather than
    // whether it can spell them" - but the declarations stayed inside the gate,
    // so a freestanding node still had no parameter method, and
    // `nros::ParameterServer<Cap>` (deleted with this wave) was the only C++
    // parameter surface it had. Deleting that class while the gate stood would
    // have removed the capability from freestanding C++ instead of moving it,
    // which is what W4's ordering rule exists to prevent. The scalar FFI is
    // `<cstdint>` and a `const char*`; nothing about it needs the STL, and
    // `rclcpp::Seq<T, N>` gives the array form the same reach. Only the
    // `std::string`-KEYED overloads below need it, and they keep the gate - a
    // gate on METHODS, never on a member, which is what
    // `check-cpp-capability-layout` asks.

    /// `rclcpp::Node::declare_parameter<T>(name, default)`.
    template <typename T> T declare_parameter(const char* name, T default_value = T());
    /// `rclcpp::Node::get_parameter<T>(name, out)` — upstream's channel is
    /// `bool`, so ours is too (the adoption rule's error-channel clause, last row).
    template <typename T> bool get_parameter(const char* name, T& out) const;
    /// Value-returning read; `T()` when the name is undeclared.
    template <typename T> T get_parameter(const char* name) const;
    /// Set a declared parameter. NOT upstream's signature — upstream takes a
    /// single `rclcpp::Parameter` and returns a `SetParametersResult`, and
    /// neither type exists here (both are generated ROS messages).
    template <typename T> Result set_parameter(const char* name, T value);
    /// `rclcpp::Node::has_parameter(name)`.
    bool has_parameter(const char* name) const;

    // ---- the rest of rclcpp's parameter surface ---------------------------
    //
    // All of it forwards to the executor's ONE store through
    // `rclcpp/node_parameters.hpp`. OUTSIDE any capability gate for the same
    // reason the four above are: the FFI is `<cstdint>` and `const char*`, so
    // a freestanding node can spell every one of them, and a gate here would
    // decide whether a node HAS parameters rather than whether it can name
    // them.

    /// `rclcpp::Node::declare_parameter<T>(name, default, descriptor)`.
    ///
    /// Upstream's third argument is an `rcl_interfaces` message; ours is
    /// `rclcpp::ParameterDescriptor`, which borrows its text (see that type).
    /// Returns the value in effect, like the two-argument form; a descriptor
    /// that could not be attached leaves the parameter DECLARED with the value
    /// and reports nothing, which is upstream's behaviour for a descriptor
    /// whose range the default satisfies.
    template <typename T>
    T declare_parameter(const char* name, T default_value, const ParameterDescriptor& descriptor);

    /// `rclcpp::Node::get_parameter_or<T>(name, out, fallback)` — read with a
    /// caller-chosen fallback, where the value-returning `get_parameter<T>`
    /// falls back to `T()`.
    template <typename T> bool get_parameter_or(const char* name, T& out, T fallback) const;

    /// `rclcpp::Node::undeclare_parameter(name)`. Upstream returns `void` and
    /// throws; ours reports (the adoption rule's error-channel clause — there are no
    /// exceptions here).
    Result undeclare_parameter(const char* name);

    /// The declared TYPE of one parameter. `PARAMETER_NOT_SET` when the name
    /// is not declared on this node.
    ParameterType get_parameter_type(const char* name) const;

    /// `rclcpp::Node::get_parameter_types(names)`, into caller storage.
    ///
    /// Upstream takes a `std::vector<std::string>` and returns a
    /// `std::vector<ParameterType>`; both need an allocator, so ours takes the
    /// names as an array and writes `count` types into `out`. A name that is
    /// not declared gets `PARAMETER_NOT_SET`, as upstream's service does.
    Result get_parameter_types(const char* const* names, ::size_t count, ParameterType* out) const;

    /// `rclcpp::Node::describe_parameter(name)`, into caller storage.
    ///
    /// `text` holds both strings; `out.description` and
    /// `out.additional_constraints` point into it. It is split in half, so a
    /// 128-byte buffer gives each text 64 bytes, and `Result::FULL` says a
    /// text was truncated — the text is still there, cut at a character
    /// boundary. Pass `text = nullptr` to read only the flags and the range.
    Result describe_parameter(const char* name, ParameterDescriptor& out, char* text,
                              ::size_t text_len) const;

    /// `rclcpp::Node::list_parameters(prefixes, depth)`, into caller storage.
    ///
    /// Upstream returns a `ListParametersResult` message. Ours writes into a
    /// RECTANGLE of `max_names` rows of `name_stride` bytes and always reports
    /// the TOTAL that matched in `count`, so passing `max_names = 0` counts.
    /// One prefix rather than a vector, and no `depth`: our names have no
    /// separator semantics to recurse on.
    Result list_parameters(const char* prefix, char* out_names, ::size_t name_stride,
                           ::size_t max_names, ::size_t& count) const;

    /// `rclcpp::Node::set_parameters_atomically(parameters)` — all or nothing.
    ///
    /// We SERVED `~/set_parameters_atomically` and offered it in no language,
    /// so the only way to reach our own atomic set was over the wire.
    Result set_parameters_atomically(const ParameterWrite* writes, ::size_t count);

    /// `rclcpp::Node::add_on_set_parameters_callback(callback)`.
    ///
    /// The hook runs on every write that reaches the store — a remote
    /// `ros2 param set`, a local `set_parameter`, another language's setter —
    /// and AFTER the store's own read-only / type / range rules, so it never
    /// sees a write those already refused. `false` from the callback REFUSES
    /// the write.
    ///
    /// Upstream returns an owning handle whose destruction unregisters; with
    /// no allocator there is nothing to own, so `out_handle` receives a token
    /// and unregistering is explicit. `Result::FULL` when every slot is taken
    /// — a refusal, never a silent eviction of somebody else's hook.
    Result add_on_set_parameters_callback(OnSetParametersCallbackType callback, void* context,
                                          OnSetParametersCallbackToken& out_handle);

    /// `rclcpp::Node::remove_on_set_parameters_callback(handle)`.
    Result remove_on_set_parameters_callback(OnSetParametersCallbackToken handle);

#ifdef NROS_CPP_STD // hosted-family: parameter-interop
    // ---- upstream's value-object parameter surface ---------------------------
    //
    // Each of these dispatches on a `ParameterValue`'s tag to the typed form
    // above, so the store, the declared-parameter contract check and the
    // per-node keying are still reached through one implementation. Methods
    // only; nothing here is a member.

    /// `declare_parameter(name, ParameterValue)` — returns the value in effect
    /// (an override's, if one applies). A byte array, or a
    /// `PARAMETER_NOT_SET` value, has no store form: nothing is declared and
    /// the answer is `PARAMETER_NOT_SET`.
    ParameterValue declare_parameter(const char* name, const ParameterValue& default_value);
    /// The same with nano-ros's borrowed-text descriptor.
    ParameterValue declare_parameter(const char* name, const ParameterValue& default_value,
                                     const ParameterDescriptor& descriptor);
    /// The same with upstream's descriptor MESSAGE
    /// (`rcl_interfaces::msg::ParameterDescriptor`, generated in the user's
    /// build, so this is a template over its shape). Its strings are borrowed
    /// for the call; one range of each kind is read.
    template <typename D, typename = decltype(&D::floating_point_range)>
    ParameterValue declare_parameter(const char* name, const ParameterValue& default_value,
                                     const D& descriptor);
    /// Typed declare with upstream's descriptor message.
    template <typename T, typename D, typename = decltype(&D::floating_point_range)>
    T declare_parameter(const char* name, T default_value, const D& descriptor);
    ParameterValue declare_parameter(const ::std::string& name,
                                     const ParameterValue& default_value) {
        return this->declare_parameter(name.c_str(), default_value);
    }
    ParameterValue declare_parameter(const ::std::string& name, const ParameterValue& default_value,
                                     const ParameterDescriptor& descriptor) {
        return this->declare_parameter(name.c_str(), default_value, descriptor);
    }
    template <typename D, typename = decltype(&D::floating_point_range)>
    ParameterValue declare_parameter(const ::std::string& name, const ParameterValue& default_value,
                                     const D& descriptor) {
        return this->declare_parameter(name.c_str(), default_value, descriptor);
    }
    template <typename T, typename D, typename = decltype(&D::floating_point_range)>
    T declare_parameter(const ::std::string& name, T default_value, const D& descriptor) {
        return this->declare_parameter(name.c_str(), default_value, descriptor);
    }

    /// `get_parameter(name)` — the parameter as a `Parameter`;
    /// `PARAMETER_NOT_SET` when the name is not declared (upstream throws).
    Parameter get_parameter(const ::std::string& name) const;
    /// `get_parameter(name, out)` — `false` when the name is not declared.
    bool get_parameter(const char* name, Parameter& out) const;
    bool get_parameter(const ::std::string& name, Parameter& out) const {
        return this->get_parameter(name.c_str(), out);
    }
    /// `get_parameters(names)`.
    ::std::vector<Parameter> get_parameters(const ::std::vector<::std::string>& names) const;

    /// What `set_parameter(const Parameter&)` answers: upstream's
    /// `SetParametersResult` fields, which ported code reads by name. Not
    /// `[[nodiscard]]`, because upstream's is not and ported code calls the
    /// setter as a statement.
    struct SetParametersOutcome {
        bool successful;
        ::std::string reason;
    };
    /// `set_parameter(parameter)` — through the same store write a remote
    /// `ros2 param set` takes, so the on-set callbacks vote on it.
    SetParametersOutcome set_parameter(const Parameter& parameter);
    /// `set_parameters(parameters)` — one outcome per parameter, in order.
    ::std::vector<SetParametersOutcome> set_parameters(const ::std::vector<Parameter>& parameters);

    /// `add_on_set_parameters_callback(f)`, where `f` takes
    /// `const std::vector<rclcpp::Parameter>&` and returns anything with a
    /// `successful` member (upstream's `rcl_interfaces::msg::SetParametersResult`).
    ///
    /// The callback sees ONE write per call, because the store validates
    /// writes one at a time; `successful = false` refuses it. Its `reason` is
    /// dropped: the store's hook answers with a `bool`. Returns null when
    /// every hook slot is taken. Destroying the returned handle unregisters.
    template <typename F>
    node_interfaces::OnSetParametersCallbackHandle::SharedPtr
    add_on_set_parameters_callback(F callback);
    /// Upstream's `rclcpp::Node::OnSetParametersCallbackHandle`, the spelling a
    /// node's member declares (`rclcpp::Node::OnSetParametersCallbackHandle::
    /// SharedPtr handle_;`).
    using OnSetParametersCallbackHandle = node_interfaces::OnSetParametersCallbackHandle;
    /// `remove_on_set_parameters_callback(handle)` — unregister early.
    void
    remove_on_set_parameters_callback(const node_interfaces::OnSetParametersCallbackHandle* handle);

    /// `get_node_parameters_interface()` — a view of this node; see
    /// `rclcpp::node_interfaces::NodeParametersInterface`.
    node_interfaces::NodeParametersInterface::SharedPtr get_node_parameters_interface() {
        return node_interfaces::NodeParametersInterface(this);
    }
#endif // NROS_CPP_STD

#ifdef NROS_CPP_HAS_STD_STRING // hosted-family: string-interop
    /// `std::string`-keyed overloads. rclcpp keys on `std::string`, which does
    /// not implicitly convert to `const char*`, so a ported call site needs
    /// these to bind at all.
    template <typename T> T declare_parameter(const ::std::string& name, T default_value = T()) {
        return this->template declare_parameter<T>(name.c_str(), default_value);
    }
    template <typename T> bool get_parameter(const ::std::string& name, T& out) const {
        return this->template get_parameter<T>(name.c_str(), out);
    }
    template <typename T> T get_parameter(const ::std::string& name) const {
        return this->template get_parameter<T>(name.c_str());
    }
    template <typename T> Result set_parameter(const ::std::string& name, T value) {
        return this->template set_parameter<T>(name.c_str(), value);
    }
    bool has_parameter(const ::std::string& name) const {
        return this->has_parameter(name.c_str());
    }
    Result undeclare_parameter(const ::std::string& name) {
        return this->undeclare_parameter(name.c_str());
    }
    template <typename T>
    T declare_parameter(const ::std::string& name, T default_value,
                        const ParameterDescriptor& descriptor) {
        return this->template declare_parameter<T>(name.c_str(), default_value, descriptor);
    }
    template <typename T>
    bool get_parameter_or(const ::std::string& name, T& out, T fallback) const {
        return this->template get_parameter_or<T>(name.c_str(), out, fallback);
    }
    ParameterType get_parameter_type(const ::std::string& name) const {
        return this->get_parameter_type(name.c_str());
    }

    /// `rclcpp::Node::declare_parameters<T>(prefix, map)` — the bulk form.
    ///
    /// Hosted only, because upstream's argument IS a `std::map`, which needs
    /// an allocator. `prefix` is joined with `.` exactly as upstream does; an
    /// empty prefix declares the bare names. The first failure stops the run
    /// and is returned, so a half-applied map is visible rather than silent.
    ///
    /// Returns `Result`, NOT upstream's `std::vector<T>` of the values in effect.
    /// The two differ only where a launch seed already declared a name (the case
    /// that return exists for); read the value back with `get_parameter<T>`. A port
    /// that binds the vector does not compile; one that ignores it is unchanged.
    template <typename T>
    Result declare_parameters(const ::std::string& prefix, const ::std::map<::std::string, T>& m) {
        for (typename ::std::map<::std::string, T>::const_iterator it = m.begin(); it != m.end();
             ++it) {
            const ::std::string full = prefix.empty() ? it->first : (prefix + "." + it->first);
            const ::nros_cpp_node_t* h = this->ffi_handle();
            Result r = ::rclcpp::detail::node_param_declare(h, full.c_str(), it->second);
            if (!r.ok() && r.raw() != RCLC_RET_ALREADY_EXISTS) {
                // Returned AND latched, so a caller that drops
                // the `Result` still does not boot on the code defaults.
                ::rclcpp::detail::refuse_param_declare(*this, r.raw());
                return r;
            }
        }
        return Result(RCL_RET_OK);
    }
#endif // NROS_CPP_HAS_STD_STRING

    /// Create a new node.
    ///
    /// **`ns == nullptr` (or `""`) is UNSET, not the root.** The
    /// node INHERITS the executor's namespace, which is how a namespace given
    /// to `rclcpp::init_in(locator, domain, session, node_namespace)`
    /// reaches anything the image creates afterwards. To place a node at the
    /// ROOT of a namespaced executor, pass `"/"` — one character, and the
    /// spelling every generated C entry already emits. The two are different
    /// requests and this API keeps them apart; `nros_cpp_node_create` and
    /// `nros_cpp_node_create_ex` answer them identically.
    ///
    /// On an executor at the root the two are the same value, so an image that
    /// never names a session namespace is unaffected.
    ///
    /// @param out   Receives the initialized node.
    /// @param name  Node name (null-terminated).
    /// @param ns    Node namespace (null-terminated); nullptr or "" = unset
    ///              (inherit the executor's), "/" = the root.
    /// @return Result indicating success or failure.
    static Result create(Node& out, const char* name, const char* ns = nullptr) {
        if (!out.executor_handle_) {
            return Result(::rclcpp::ErrorCode::NotInitialized);
        }

        nros_cpp_ret_t ret = nros_cpp_node_create(out.executor_handle_, name, ns, &out.handle_);

        if (ret == 0) {
            out.initialized_ = true;
        }
        return Result(ret);
    }

    /// Get the node name.
    const char* get_name() const {
        if (!initialized_) return "";
        return nros_cpp_node_get_name(&handle_);
    }

    /// Get the node namespace.
    const char* get_namespace() const {
        if (!initialized_) return "";
        return nros_cpp_node_get_namespace(&handle_);
    }

    /// This node's fully-qualified name — `rclcpp::Node::get_fully_qualified_name`.
    ///
    /// Writes `<namespace>/<name>` into `buf`, null-terminated. The root
    /// namespace collapses, so a node named `talker` at `/` is `/talker` and
    /// never `//talker`.
    ///
    /// A buffer rather than rclcpp's returned string: rclcpp hands back a
    /// `const std::string &` it already stores, and there is no allocator here
    /// to build one with. `rclc_get_fully_qualified_name` (the C entry point) is
    /// the `std::string` spelling where `NROS_CPP_STD` is on.
    ///
    /// @param out_len Receives the length written, excluding the terminator —
    ///        or, when the buffer is too small, the length that WOULD be
    ///        written, so a caller can size a second attempt. May be nullptr.
    Result get_fully_qualified_name(char* buf, size_t buf_len, size_t* out_len = nullptr) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_node_get_fully_qualified_name(&handle_, buf, buf_len, out_len));
    }

    /// The serialization format this node's backend speaks
    /// (`"cdr"`, `"uorb"`), as its cross-image identity string.
    ///
    /// Per SESSION, not per image. A node created with an explicit
    /// `rmw` option sits on its own session, so an image linking two
    /// backends gets two answers here — the case where a compile-time
    /// constant has none.
    ///
    /// Returns `const char*`, deliberately, and never `std::string` or
    /// `std::string_view`: this header must compile against Zephyr's
    /// minimal libcpp, where `<string>` does not exist and `<string_view>`
    /// is not reliably there either (the `NROS_CPP_STD` guard exists for
    /// exactly that). The pointer is static storage owned by the backend;
    /// callers must NOT free it.
    ///
    /// Returns `nullptr` on an uninitialized node, or when the backend
    /// does not declare a format. `nullptr` does not mean `"cdr"`.
    const char* serialization_format() const {
        if (!initialized_) return nullptr;
        return nros_cpp_node_get_serialization_format(&handle_);
    }

    /// The RMW backend behind this node, by name — the per-node form of
    /// ROS 2's `rmw_get_implementation_identifier()`.
    ///
    /// The nano-ros backend name (`"zenoh"`, `"cyclonedds"`, `"xrce"`,
    /// `"uorb"`), never a stock `rmw_*_cpp` name: code that branches on the
    /// identifier is asking which implementation it runs on, and a zenoh image
    /// speaks `rmw_zenoh_cpp`'s wire without being that implementation. Per
    /// SESSION, as for `serialization_format()`. A backend that states no name
    /// answers the name it was registered under.
    ///
    /// `const char*`, static storage owned by the backend or the registry;
    /// callers must NOT free it. `nullptr` on an uninitialized node.
    const char* rmw_implementation_identifier() const {
        if (!initialized_) return nullptr;
        return nros_cpp_node_get_rmw_implementation_identifier(&handle_);
    }

    /// `rclcpp::Node::get_logger()` — the logger NAMED FOR THIS NODE.
    ///
    /// The two spellings used to collide on an identical
    /// signature: this one returned the real `nros_log::Logger` handle keyed on
    /// the node's name, while the shim's returned a `rclcpp::Logger` built from
    /// the hardcoded sentinel `"nros.compat"` — same name, same arity,
    /// different observable behaviour. The merged accessor takes ROS 2's
    /// behaviour, because a logger that cannot say which node emitted a record
    /// is worse than the one it replaced.
    ///
    /// ONE return type was forced by the merge (two `get_logger()` overloads
    /// differing only in return type are ill-formed), and the ported name keeps
    /// upstream's: `rclcpp::Logger`. That costs nothing at the call site —
    /// `rclcpp::Logger` converts implicitly to `rclc_logger_t` (`const void*`),
    /// so `RCLC_LOG_INFO(node.get_logger(), …)` and `logger == nullptr` both
    /// still compile and still carry the same opaque handle.
    ///
    /// The handle is `'static` and must NOT be freed; it is null on an
    /// uninitialized node.
    ///
    /// The returned logger is `rclcpp::Logger`'s bounded form: `get_name()`,
    /// `set_level()` and the `RCLCPP_*` macros work, `get_child()` does not compile
    /// (no allocator to build a child name), and the name is borrowed from the node.
    ::rclcpp::Logger get_logger() const {
        if (!initialized_) return ::rclcpp::Logger("", nullptr);
        return ::rclcpp::Logger(nros_cpp_node_get_name(&handle_),
                                nros_cpp_node_get_logger(&handle_));
    }

    /// The node's clock — `rclcpp::Node::get_clock()`.
    ///
    /// rclcpp hands back a `rclcpp::Clock::SharedPtr`. There is no allocator
    /// and no `shared_ptr` here, so the clock is a member of the
    /// node and this returns a pointer to it: `node.get_clock()->now()` and
    /// `node->get_clock()->now()` both keep their rclcpp spelling. The pointer
    /// is valid for as long as the node is.
    ///
    /// The clock is ROS time, as rclcpp's node clock is. See `rclcpp::Clock` for
    /// what ROS time does and does not yet do here.
    Clock* get_clock() { return &clock_; }
    /// Const overload of `get_clock()`.
    const Clock* get_clock() const { return &clock_; }

    /// The current time on the node's clock — `rclcpp::Node::now()`.
    ///
    /// Shorthand for `get_clock()->now()`, and the call a ported publisher
    /// makes to stamp a header:
    /// ```cpp
    /// node.now().to_msg(msg.header.stamp);
    /// ```
    Time now() const { return clock_.now(); }

    /// Check if the node is initialized and valid.
    bool is_valid() const { return initialized_; }

    /// Internal: the raw FFI node handle, for code that must
    /// call the FFI directly: the type-erased component glue in
    /// `<rclcpp/detail/component.hpp>` (entities arrive as descriptor
    /// *strings* — `type_name` / `type_hash` — with no message type `M` at
    /// the callsite, so it creates them through the raw
    /// `nros_cpp_{publisher,subscription}_create` FFI) and C interop such as
    /// `nros_cpp_node_bind_c`. It was written for the declarative
    /// ~~`NodeContextOps`~~ boundary, since retired. Not part of the public rclcpp-style
    /// surface — user code creates entities via the typed
    /// `create_publisher<M>` / `create_subscription<M>` templates.
    ///
    /// Returns `nullptr` on an uninitialized node.
    const nros_cpp_node_t* ffi_handle() const { return initialized_ ? &handle_ : nullptr; }

    /// Install the per-topic QoS override table the
    /// deploy plan lowered from `qos_overrides.<topic>.<role>.<policy>` launch
    /// params. Every publisher/subscription created on this node afterwards
    /// folds the matching `(topic, role)` entries into its QoS before the
    /// backend-compat check — the C++ mirror of Rust's
    /// `NodeHandle::set_qos_overrides`. Call once, before creating entities (a
    /// generated/hand-written entry does this before `configure(node)`).
    ///
    /// `overrides` must outlive the node (e.g. a `static` array in the entry).
    /// Pass `len == 0` to clear. No-op on an uninitialized node.
    void set_qos_overrides(const nros_cpp_qos_override_t* overrides, size_t len) {
        if (initialized_) {
            ::nros_cpp_node_set_qos_overrides(&handle_, overrides, len);
        }
    }

    /// The opaque executor handle this node was opened
    /// against (from `nros_cpp_init`). The component layer needs it for the raw
    /// FFI that is executor- rather than node-scoped (action server register /
    /// complete_goal / publish_feedback) — `Node::create_*` use it internally,
    /// but a stateful component binding those transports raw needs direct access.
    /// `nullptr` on an uninitialized node.
    void* executor_handle() const { return initialized_ ? executor_handle_ : nullptr; }

    /// Serve this node's parameters on the six `rcl_interfaces/srv/*`
    /// services under its fully-qualified name, so `ros2 param` reaches them.
    /// rclcpp starts them from `NodeOptions::start_parameter_services(true)`;
    /// that option is refused here (NodeOptions carries no runtime state), so
    /// this is the ours-only call a node makes instead (since 2026-10-13
    /// a user calls no `nros_cpp_*` FFI). Idempotent per executor.
    Result start_parameter_services() {
        return Result(nros_cpp_register_parameter_services(executor_handle()));
    }

    // ---- Graph queries ---------------------------------------
    //
    // rclcpp puts these on the node. `rclcpp::Executor` owns them here because
    // one session per image makes the executor the graph's receiver,
    // so each method below FORWARDS to the executor this node was
    // opened against and nothing else: no state, no loop, no caching, no name
    // construction. The behaviour is Rust's and stays there.
    //
    // The envelope every one of them shares (ADOPT-BOUNDED): they
    // report what has been DISCOVERED and never block, so an empty result
    // means "nobody seen yet" and never "nobody exists" — poll rather than
    // calling once and concluding. `ErrorCode::Unsupported`, which is what a
    // backend with no graph at all returns, is a DIFFERENT answer from an
    // empty one and must not be collapsed into zero.

    /// Every node on the graph, with its namespace — rclcpp's
    /// `Node::get_node_names()`.
    ///
    /// `visit(ctx, name, ns, enclave)` runs once per node; `enclave` is
    /// `nullptr` where the backend tracks none, which is what lets one call
    /// answer both `rmw_get_node_names` forms. Every string is BORROWED for
    /// the duration of the call; return `false` to stop early.
    ///
    /// rclcpp hands back a `std::vector<std::string>`. There is no allocator
    /// here, so the same enumeration streams through a visitor —
    /// a plain function pointer plus `ctx`, because these headers compile
    /// `-nostdinc++` against Zephyr's minimal libcpp, where `<functional>`
    /// does not exist.
    ///
    /// Reports what has been DISCOVERED and never blocks: an empty
    /// enumeration means "nobody seen yet", not "nobody exists", and
    /// `ErrorCode::Unsupported` from a backend with no graph stays distinct
    /// from it.
    Result get_node_names(nros_cpp_node_visit_fn visit, void* ctx) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_executor_get_node_names(executor_handle_, visit, ctx));
    }

    /// Every topic on the graph, with the types on it — rclcpp's
    /// `Node::get_topic_names_and_types()`.
    ///
    /// `visit(ctx, name, types, types_count)` runs once per distinct TOPIC: a
    /// topic carrying two types is one call with two entries, not two calls.
    /// `types_count` may legitimately be 0 on a partially discovered graph.
    /// Same discovery envelope as [`get_node_names`].
    Result get_topic_names_and_types(nros_cpp_names_and_types_visit_fn visit, void* ctx) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_executor_get_topic_names_and_types(executor_handle_, visit, ctx));
    }

    /// Every service on the graph, with its types — rclcpp's
    /// `Node::get_service_names_and_types()`. As
    /// [`get_topic_names_and_types`], over servers and clients.
    Result get_service_names_and_types(nros_cpp_names_and_types_visit_fn visit, void* ctx) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_executor_get_service_names_and_types(executor_handle_, visit, ctx));
    }

    /// How many publishers are visible on `topic_name` — rclcpp's
    /// `Node::count_publishers()`.
    ///
    /// `topic_name` is a ROS name (`"/chatter"`), used as given: it is not
    /// remapped and not expanded against this node's namespace, which is what
    /// rclcpp documents for this call too. The count reflects what has been
    /// DISCOVERED, so it can be low right after startup and a zero is never a
    /// proof of absence.
    Result count_publishers(const char* topic_name, size_t* out_count) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_executor_count_publishers(executor_handle_, topic_name, out_count));
    }

    /// How many subscribers are visible on `topic_name` — rclcpp's
    /// `Node::count_subscribers()`. See [`count_publishers`] for the caveats.
    Result count_subscribers(const char* topic_name, size_t* out_count) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_executor_count_subscribers(executor_handle_, topic_name, out_count));
    }

    /// How many service clients are visible on `service_name` — rclcpp's
    /// (Jazzy) `Node::count_clients()`. The name is used as given,
    /// like [`count_publishers`], with the same caveats; a backend with no
    /// graph answers `Unsupported`, never 0.
    Result count_clients(const char* service_name, size_t* out_count) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_executor_count_clients(executor_handle_, service_name, out_count));
    }

    /// How many service servers are visible on `service_name` — rclcpp's
    /// (Jazzy) `Node::count_services()`. See [`count_clients`].
    Result count_services(const char* service_name, size_t* out_count) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_executor_count_services(executor_handle_, service_name, out_count));
    }

    /// What one named node PUBLISHES, with the types — rclcpp's
    /// `NodeGraph::get_publisher_names_and_types_by_node()`. Same discovery
    /// envelope as [`get_node_names`].
    Result get_publisher_names_and_types_by_node(const char* node_name, const char* node_namespace,
                                                 nros_cpp_names_and_types_visit_fn visit,
                                                 void* ctx) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_executor_get_publisher_names_and_types_by_node(
            executor_handle_, node_name, node_namespace, visit, ctx));
    }

    /// What one named node SUBSCRIBES to, with the types.
    ///
    /// `subscription`, not `subscriber`: the C++ surface takes rclcpp's
    /// vocabulary (`create_subscription`, `Subscription<T>`,
    /// `get_subscriptions_info_by_topic`), and `rclcpp::Executor` spells it that
    /// way — this forwarder keeps our two spellings identical rather than
    /// introducing a third. The C surface says `subscriber` because rcl does,
    /// and the vtable slot because upstream rmw does.
    ///
    /// Same discovery envelope as [`get_node_names`].
    Result get_subscription_names_and_types_by_node(const char* node_name,
                                                    const char* node_namespace,
                                                    nros_cpp_names_and_types_visit_fn visit,
                                                    void* ctx) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_executor_get_subscription_names_and_types_by_node(
            executor_handle_, node_name, node_namespace, visit, ctx));
    }

    /// What services one named node SERVES, with the types — rclcpp's
    /// `Node::get_service_names_and_types_by_node()`. Servers only, not
    /// clients, as upstream. Same discovery envelope as [`get_node_names`].
    Result get_service_names_and_types_by_node(const char* node_name, const char* node_namespace,
                                               nros_cpp_names_and_types_visit_fn visit,
                                               void* ctx) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_executor_get_service_names_and_types_by_node(
            executor_handle_, node_name, node_namespace, visit, ctx));
    }

    /// What services one named node CALLS, with the types — rclcpp's
    /// `NodeGraph::get_client_names_and_types_by_node()`. Same discovery
    /// envelope as [`get_node_names`].
    Result get_client_names_and_types_by_node(const char* node_name, const char* node_namespace,
                                              nros_cpp_names_and_types_visit_fn visit,
                                              void* ctx) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_executor_get_client_names_and_types_by_node(
            executor_handle_, node_name, node_namespace, visit, ctx));
    }

    /// The publishers discovered on `topic_name`, one visit each — rclcpp's
    /// `Node::get_publishers_info_by_topic()`.
    ///
    /// The endpoint carries NO QoS profile: rclcpp's `qos_profile()` reports
    /// the GRANTED profile, no backend behind this API can read a remote's
    /// granted profile back, and reporting the remote's DECLARED one instead
    /// would be a confident wrong answer to the question ("why is nothing
    /// arriving?") the field exists to answer. See [`rclcpp::TopicEndpointInfo`].
    ///
    /// rclcpp also takes `no_mangle`; there is no such parameter here, because
    /// accepting one and ignoring it would silently drop configuration —
    /// exactly what the adoption rule forbids.
    ///
    /// Same discovery envelope as [`get_node_names`].
    Result get_publishers_info_by_topic(const char* topic_name,
                                        nros_cpp_endpoint_info_visit_fn visit, void* ctx) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_executor_get_publishers_info_by_topic(executor_handle_, topic_name,
                                                                     visit, ctx));
    }

    /// The publishers on `topic_name`, visited as [`rclcpp::TopicEndpointInfo`]
    /// — the rclcpp-shaped overload of the call above.
    ///
    /// A pure conversion over the same query: the visitor sees an endpoint
    /// with rclcpp's accessor names (`node_name()`, `endpoint_type()`,
    /// `endpoint_gid()`) instead of the raw C struct. Every caveat of the
    /// `nros_cpp_endpoint_info_visit_fn` overload applies unchanged, including
    /// the absent QoS profile and the borrowed strings.
    Result get_publishers_info_by_topic(const char* topic_name,
                                        ::rclcpp::TopicEndpointInfoVisitFn visit, void* ctx) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        ::rclcpp::detail::EndpointInfoTrampoline tramp{visit, ctx};
        return Result(nros_cpp_executor_get_publishers_info_by_topic(
            executor_handle_, topic_name, &::rclcpp::detail::EndpointInfoTrampoline::thunk,
            &tramp));
    }

    /// The subscriptions discovered on `topic_name`, one visit each —
    /// rclcpp's `Node::get_subscriptions_info_by_topic()`. See
    /// [`get_publishers_info_by_topic`] for the QoS, `no_mangle` and discovery
    /// envelopes.
    Result get_subscriptions_info_by_topic(const char* topic_name,
                                           nros_cpp_endpoint_info_visit_fn visit, void* ctx) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        return Result(nros_cpp_executor_get_subscriptions_info_by_topic(executor_handle_,
                                                                        topic_name, visit, ctx));
    }

    /// The subscriptions on `topic_name`, visited as
    /// [`rclcpp::TopicEndpointInfo`] — the rclcpp-shaped overload of the call
    /// above.
    Result get_subscriptions_info_by_topic(const char* topic_name,
                                           ::rclcpp::TopicEndpointInfoVisitFn visit,
                                           void* ctx) const {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        ::rclcpp::detail::EndpointInfoTrampoline tramp{visit, ctx};
        return Result(nros_cpp_executor_get_subscriptions_info_by_topic(
            executor_handle_, topic_name, &::rclcpp::detail::EndpointInfoTrampoline::thunk,
            &tramp));
    }

    /// Create a publisher for a topic.
    ///
    /// @tparam M  Message type (must define TYPE_NAME and TYPE_HASH).
    /// @param out    Receives the initialized publisher.
    /// @param topic  Topic name (null-terminated).
    /// @param qos    QoS profile (default: reliable, keep-last(10)).
    template <typename M>
    Result create_publisher(::rclcpp::Publisher<M>& out, const char* topic,
                            const ::rclcpp::QoS& qos = ::rclcpp::QoS::default_profile());

    /// Create a publisher with rclcpp-style named options.
    ///
    /// `options` sits alongside `qos` (rclcpp convention). `PublisherOptions`
    /// is currently a reserved/empty struct, so this overload is observably
    /// identical to the `qos`-only form — it exists for API symmetry and as
    /// the seam for future intra-process / loaned-message knobs.
    ///
    /// @tparam M  Message type (must define TYPE_NAME and TYPE_HASH).
    /// @param out      Receives the initialized publisher.
    /// @param topic    Topic name (null-terminated).
    /// @param qos      QoS profile.
    /// @param options  Named publisher options.
    template <typename M>
    Result create_publisher(::rclcpp::Publisher<M>& out, const char* topic,
                            const ::rclcpp::QoS& qos, const ::rclcpp::PublisherOptions& options);

    /// Create a POLL subscription for a topic — the caller owns the subscriber
    /// and drains it with `take()`; nothing dispatches.
    ///
    /// The out parameter is `rclcpp::PollSubscription<M>`, not
    /// `Subscription<M>`. Defined in `rclcpp/polling_subscription.hpp`, beside
    /// the type it creates.
    ///
    /// @tparam M  Message type (must define TYPE_NAME and TYPE_HASH).
    /// @param out    Receives the initialized subscription.
    /// @param topic  Topic name (null-terminated).
    /// @param qos    QoS profile (default: reliable, keep-last(10)).
    template <typename M>
    Result create_subscription(::rclcpp::PollSubscription<M>& out, const char* topic,
                               const ::rclcpp::QoS& qos = ::rclcpp::QoS::default_profile());

    /// Create a subscription with rclcpp-style named options.
    ///
    /// `options` sits alongside `qos` (rclcpp convention) and carries the
    /// non-QoS creation axes. NEITHER reaches a poll subscription:
    /// `sched_context` binds an executor `HandleId` and a poll subscription
    /// registers no arena entry, and `message_info` is reserved (M3.4). See
    /// `SubscriptionOptions`, and the definition in
    /// `rclcpp/polling_subscription.hpp` for why the split makes the first
    /// one structural instead of a branch that could never be taken.
    ///
    /// @tparam M  Message type (must define TYPE_NAME and TYPE_HASH).
    /// @param out      Receives the initialized subscription.
    /// @param topic    Topic name (null-terminated).
    /// @param qos      QoS profile.
    /// @param options  Named subscription options.
    template <typename M>
    Result create_subscription(::rclcpp::PollSubscription<M>& out, const char* topic,
                               const ::rclcpp::QoS& qos,
                               const ::rclcpp::SubscriptionOptions& options);

    /// Create a **callback-style** subscription (rclcpp dispatch model; Phase
    /// 189.M3.x). The executor arena owns the subscriber and invokes `callback`
    /// during `spin_once()` on each new sample, so `options.sched_context` is
    /// functional (poll-style subscriptions have no dispatched callback to
    /// schedule). `callback` must be convertible to `void(const M&)` (a plain
    /// function pointer or empty-capture lambda); the SFINAE guard keeps the
    /// poll-style overloads unambiguous (a `QoS` is not convertible to the
    /// handler type).
    ///
    /// CONSTRAINT: do not move `out` after this returns — the executor arena
    /// holds `&out` as the dispatch context.
    ///
    /// **ARGUMENT ORDER IS UPSTREAM'S: `(out, topic, qos, callback, options)`**
    /// It used to be
    /// `(out, topic, callback, qos = default, options)`, for no
    /// platform reason: the only force was the C++ rule that a defaulted
    /// parameter cannot precede a non-defaulted one, and upstream answers it
    /// by making `qos` MANDATORY, which is what we do now. The proof it was a
    /// preference and not a constraint was in this same header — the
    /// `rclcpp::Node` adapter at `nros.hpp` has always used upstream's order,
    /// so both orders coexisted, and `log.hpp`'s own abort advisory told
    /// readers to write `node.create_subscription(sub, topic, qos, cb)`,
    /// which did not compile. The divergence catalog does not allow recording an ordering
    /// preference as a divergence, and the adoption rule says not to trade
    /// one away.
    ///
    /// COST, stated: the three-argument convenience
    /// `create_subscription(sub, "chatter", cb)` is gone. Write
    /// `create_subscription(sub, "chatter", ::rclcpp::QoS(10), cb)`.
    ///
    /// @tparam M  Message type (must define TYPE_NAME, TYPE_HASH, ffi_deserialize).
    /// @param out       Receives the initialized subscription (callback mode).
    /// @param topic     Topic name (null-terminated).
    /// @param qos       QoS profile. MANDATORY, as upstream's is.
    /// @param callback  Handler invoked as `callback(const M&)` per sample.
    /// @param options   Named subscription options (e.g. sched_context).
    ///
    /// CALLER-PLACED: fills `out` and returns `Result`, where upstream returns a
    /// `Subscription<M>::SharedPtr` and throws on failure (no
    /// exceptions, no heap). On a hosted build the ported spelling
    /// `create_subscription<M>(topic, qos, cb)` returns a `SharedPtr` and aborts,
    /// naming the topic, if the create fails.
    template <
        typename M, typename F,
        typename = typename std::enable_if<std::is_convertible<F, void (*)(const M&)>::value>::type>
    Result create_subscription(::rclcpp::Subscription<M>& out, const char* topic,
                               const ::rclcpp::QoS& qos, F callback,
                               const ::rclcpp::SubscriptionOptions& options = {});

    /// Create a **callback-style** subscription that also delivers each sample's
    /// wire **attachment** (the callback analogue of
    /// `Subscription::take_serialized_with_attachment`). Arena-registered like the
    /// callback overload above (so `options.sched_context` is functional), but the
    /// handler is invoked as `callback(const M&, const uint8_t* attachment, size_t
    /// attachment_len)`; `attachment_len == 0` means the sample carried none.
    /// Cross-RMW bridges read the bridge_origin tag from the attachment.
    ///
    /// Argument order follows the callback-style `create_subscription` above:
    /// `qos` before `callback`, and mandatory (the RMW gap
    /// study).
    template <typename M, typename F,
              typename = typename std::enable_if<
                  std::is_convertible<F, void (*)(const M&, const uint8_t*, size_t)>::value>::type>
    Result create_subscription_with_info(::rclcpp::Subscription<M>& out, const char* topic,
                                         const ::rclcpp::QoS& qos, F callback,
                                         const ::rclcpp::SubscriptionOptions& options = {});

#if defined(NROS_SAFETY_E2E)
    /// Create a **callback-style** subscription that surfaces the
    /// sample's E2E integrity status (CRC + sequence gap/dup) alongside the typed
    /// message — the C++ component-callback analog of Rust's
    /// `create_subscription_…_with_safety` / `CallbackCtx::integrity()`.
    ///
    /// Arena-registered like the `create_subscription_with_info` overload above
    /// (so `options.sched_context` is functional). The handler is invoked as
    /// `callback(const M&, const ::rclcpp::IntegrityStatus&)` on each new sample.
    ///
    /// Requires `NROS_SAFETY_E2E=ON` (lowered from
    /// `[system].features = ["safety"]` via `NanoRosCapabilities.cmake`).
    ///
    /// CONSTRAINT: do not move `out` after this returns — the executor arena
    /// holds `&out` as the trampoline context.
    ///
    /// Argument order follows the callback-style `create_subscription` above:
    /// `qos` before `callback`, and mandatory (the RMW gap
    /// study).
    template <typename M, typename F,
              typename = typename std::enable_if<std::is_convertible<
                  F, void (*)(const M&, const ::nros_cpp_integrity_status_t&)>::value>::type>
    Result create_subscription_with_safety(::rclcpp::Subscription<M>& out, const char* topic,
                                           const ::rclcpp::QoS& qos, F callback,
                                           const ::rclcpp::SubscriptionOptions& options = {});
#endif // NROS_SAFETY_E2E

    /// Create a POLL-style service server.
    ///
    /// The out parameter is `rclcpp::PollService<S>`, not
    /// `rclcpp::Service<S>`. This overload creates a server the CALLER owns, in
    /// the caller's own storage, drained with `take_request()` /
    /// `send_response()`; the dispatch overload below registers a handler into
    /// the executor arena and the caller invokes nothing. One class used to be
    /// both, behind a ~~`callback_mode_`~~ flag, which meant `take_request()` was
    /// offered on objects whose storage the arena never filled.
    ///
    /// @tparam S  Service type (must define nested Request and Response with TYPE_NAME/TYPE_HASH).
    /// @param out           Receives the initialized service server.
    /// @param service_name  Service name (null-terminated).
    /// @param qos           QoS profile (default: services preset).
    template <typename S>
    Result create_service(::rclcpp::PollService<S>& out, const char* service_name,
                          const ::rclcpp::QoS& qos = ::rclcpp::QoS::services());

    /// Create a **callback-style** service server (rclcpp dispatch
    /// model). Unlike the poll-style overload above, this
    /// arena-registers the service so it owns a real executor handle and its
    /// request handler runs during `spin_once` — making `options.sched_context`
    /// functional. `callback` must be convertible to
    /// `void(const S::Request&, S::Response&)` (a plain function pointer or
    /// empty-capture lambda); it fills `response` from `request`. The SFINAE
    /// guard keeps the poll-style 3-arg overload unambiguous (a `QoS` is not
    /// convertible to the handler type).
    ///
    /// `out` is MOVABLE after this returns: the arena holds the
    /// HANDLER as its dispatch context, not `&out`, so nothing of the caller's
    /// is referenced after registration.
    template <typename S, typename F,
              typename = typename std::enable_if<std::is_convertible<
                  F, void (*)(const typename S::Request&, typename S::Response&)>::value>::type>
    Result create_service(::rclcpp::Service<S>& out, const char* service_name, F callback,
                          const ::rclcpp::QoS& qos = ::rclcpp::QoS::services(),
                          const ::rclcpp::ServiceOptions& options = {});

    /// Create a FUTURE-style service client.
    ///
    /// The out parameter is `rclcpp::PollClient<S>`, not
    /// `rclcpp::Client<S>`. This overload creates a client the CALLER owns, in
    /// the caller's own storage, drained with `send_request()` / `call()` /
    /// `call_polling()` and probed with `wait_for_service()`; the dispatch
    /// overload below registers a response handler into the executor arena and
    /// the caller's one verb is `async_send_request`. One class used to be both,
    /// behind a ~~`callback_mode_`~~ flag, which meant `wait_for_service()` was
    /// offered on objects whose storage the arena never filled.
    ///
    /// @tparam S  Service type (must define nested Request and Response with TYPE_NAME/TYPE_HASH).
    /// @param out           Receives the initialized service client.
    /// @param service_name  Service name (null-terminated).
    /// @param qos           QoS profile (default: services preset).
    template <typename S>
    Result create_client(::rclcpp::PollClient<S>& out, const char* service_name,
                         const ::rclcpp::QoS& qos = ::rclcpp::QoS::services());

    /// Create a **callback-style** service client (rclcpp async
    /// dispatch). Arena-registered, so it owns a real executor handle and
    /// its response handler runs during `spin_once` — making
    /// `options.sched_context` functional. `callback` must be convertible to
    /// `void(const S::Response&)`; send requests with
    /// `Client<S>::async_send_request`. The SFINAE guard keeps the future-style
    /// 3-arg overload unambiguous.
    ///
    /// `out` is MOVABLE after this returns: the arena holds the
    /// HANDLER as its response context, not `&out`. What the move carries is
    /// `{executor, handle_id}`, which is what `async_send_request` needs.
    template <typename S, typename F,
              typename = typename std::enable_if<
                  std::is_convertible<F, void (*)(const typename S::Response&)>::value>::type>
    Result create_client(::rclcpp::Client<S>& out, const char* service_name, F callback,
                         const ::rclcpp::QoS& qos = ::rclcpp::QoS::services(),
                         const ::rclcpp::ClientOptions& options = {});

    /// Create an action server.
    ///
    /// Goals are auto-accepted during spin_once(). Use try_recv_goal() to poll.
    ///
    /// @tparam A  Action type (must define nested Goal, Result, Feedback with TYPE_NAME/TYPE_HASH).
    /// @param out          Receives the initialized action server.
    /// @param action_name  Action name (null-terminated).
    /// @param qos          QoS profile (default: services preset).
    /// @param options      Named options; `options.sched_context` (M3.3.c) binds
    ///                     the goal-service dispatch onto a scheduling context.
    template <typename A>
    Result create_action_server(::rclcpp_action::Server<A>& out, const char* action_name,
                                const ::rclcpp::QoS& qos = ::rclcpp::QoS::services(),
                                const ::rclcpp::ActionServerOptions& options = {});

    /// Create an action client.
    ///
    /// @tparam A  Action type (must define nested Goal, Result, Feedback with TYPE_NAME/TYPE_HASH).
    /// @param out          Receives the initialized action client.
    /// @param action_name  Action name (null-terminated).
    /// @param qos          QoS profile (default: services preset).
    template <typename A>
    Result create_action_client(::rclcpp_action::Client<A>& out, const char* action_name,
                                const ::rclcpp::QoS& qos = ::rclcpp::QoS::services());

    /// Create an L1 polling-mode action server.
    /// Caller drives the lifecycle (no executor callback). See
    /// `polling_action_server.hpp` for usage.
    template <typename A>
    Result create_polling_action_server(::rclcpp::PollingActionServer<A>& out,
                                        const char* action_name);

    /// Create an L1 polling-mode action client.
    template <typename A>
    Result create_polling_action_client(::rclcpp::PollingActionClient<A>& out,
                                        const char* action_name);

    /// Create a latest-value polling subscription (the nano-ros
    /// analog of `autoware_utils::InterProcessPollingSubscriber`): a poll-mode
    /// subscription plus a retained last value, read repeatably via
    /// `PollingSubscription<M>::take_data()` / `take_new_data()`. See
    /// `polling_subscription.hpp`.
    template <typename M>
    Result create_polling_subscription(::rclcpp::PollingSubscription<M>& out, const char* topic,
                                       const ::rclcpp::QoS& qos = ::rclcpp::QoS::default_profile());

    /// Create a repeating timer on a CLOCK — `rclcpp::create_timer(node, clock,
    /// period, callback)`.
    ///
    /// `create_wall_timer` is the steady one: it advances with the executor's
    /// monotonic spin delta, so no simulator can slow it down. This one advances
    /// with `clock`, which is what a node in a simulation or a bag replay wants:
    /// a `RCL_ROS_TIME` timer stops while `/clock` is paused, tracks the
    /// replay rate, and restarts its period on a backwards jump rather than
    /// stalling for the length of it.
    ///
    /// With no `/clock` source installed a ROS-time clock reads system time, the
    /// same fallback `rclcpp::Clock` has — a node written for simulation still
    /// runs standalone.
    ///
    /// The node's own clock (`get_clock()`) is ROS time, as in rclcpp, so
    /// `node.create_timer(t, *node.get_clock(), 100, on_tick)` is the usual
    /// call.
    ///
    /// @param out        Receives the initialized timer.
    /// @param clock      The clock that advances the timer.
    /// @param period_ms  Timer period in milliseconds, ON THAT CLOCK.
    /// @param callback   C function pointer invoked on each tick.
    /// @param context    User context passed to the callback (may be nullptr).
    ///                   KEPT: see the "What a registration keeps" note in this class.
    Result create_timer(Timer& out, const Clock& clock, uint64_t period_ms,
                        nros_cpp_timer_callback_t callback, void* context = nullptr) {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        size_t handle_id = 0;
        nros_cpp_ret_t ret = nros_cpp_timer_create_on_clock(
            executor_handle_, static_cast<uint8_t>(clock.get_clock_type()), period_ms, callback,
            context, &handle_id);
        if (ret == 0) {
            out.executor_ = executor_handle_;
            out.handle_id_ = handle_id;
            out.initialized_ = true;
        }
        return Result(ret);
    }

    /// `create_wall_timer(period, callback)` — upstream's shape, FREESTANDING.
    ///
    /// Takes any callable (a capturing lambda, a `std::bind`
    /// result) and returns a two-word [`::rclcpp::TimerHandle`]; the callable is
    /// copied into the executor arena, which destroys it when the timer is
    /// released, so nothing here allocates and nothing needs `<memory>` or
    /// `<functional>`. The node owns the timer: destroying the node releases it.
    /// Body in `nros.hpp`.
    ///
    /// ADOPT-BOUNDED as before: the period is truncated to whole milliseconds,
    /// and a missed deadline catches up where rcl drops (see `rclcpp::Timer`).
    ///
    /// Jazzy's `(period, callback, group = nullptr, autostart =
    /// true)`. `group` is a `const rclcpp::CallbackGroup*` (our group is a
    /// value token, so a ported `nullptr` binds and `&group` names one);
    /// `autostart = false` creates the timer cancelled until `reset()`. A
    /// callback invocable as `void(const rclcpp::TimerInfo&)` receives the
    /// activation's expected and actual call times.
    template <typename Cb>
    ::rclcpp::TimerHandle create_wall_timer(::rclcpp::Duration period, Cb cb,
                                            const ::rclcpp::CallbackGroup* group = nullptr,
                                            bool autostart = true);

#ifdef NROS_CPP_HAS_STD_CHRONO // hosted-family: chrono-interop
    /// `create_wall_timer(500ms, callback)` — the `std::chrono` spelling a
    /// ported file writes. Conversion sugar over the `rclcpp::Duration` overload,
    /// which is the one that exists on every target.
    template <typename Rep, typename Period, typename Cb>
    ::rclcpp::TimerHandle create_wall_timer(::std::chrono::duration<Rep, Period> period, Cb cb,
                                            const ::rclcpp::CallbackGroup* group = nullptr,
                                            bool autostart = true);
#endif

    /// Create a repeating WALL timer — `rclcpp::Node::create_wall_timer`.
    ///
    /// The callback fires during `spin_once()` at the specified period, measured
    /// on the platform's monotonic clock. For a timer that follows simulated
    /// time, see `create_timer` above.
    ///
    /// @param out        Receives the initialized timer.
    /// @param period_ms  Timer period in milliseconds.
    /// @param callback   C function pointer invoked on each tick.
    /// @param context    User context passed to the callback (may be nullptr).
    ///                   KEPT: see the "What a registration keeps" note in this class.
    Result create_wall_timer(Timer& out, uint64_t period_ms, nros_cpp_timer_callback_t callback,
                             void* context = nullptr) {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        size_t handle_id = 0;
        nros_cpp_ret_t ret =
            nros_cpp_timer_create(executor_handle_, period_ms, callback, context, &handle_id);
        if (ret == 0) {
            out.executor_ = executor_handle_;
            out.handle_id_ = handle_id;
            out.initialized_ = true;
        }
        return Result(ret);
    }

    // ==== member-function binding, on the upstream name ====================
    //
    // `nros::bind_timer<C, &C::m>(node, out, ms, self)` was a FREE function
    // with an invented name doing what `create_wall_timer` does. Folding it in
    // removes an invention by reusing an upstream name, which is what clause 2
    // asks for — and it is the shape a component actually writes, so the verb a
    // reader meets first is the one they need.
    //
    // NO ALLOCATION and NO `std::function`: the member pointer is a TEMPLATE
    // PARAMETER, so the trampoline is a capture-less lambda that converts to
    // the executor's raw `void(*)(void*)` and `self` is the context. That is
    // why this overload, unlike the `std::chrono` one, reaches every target.
    //
    // What a registration keeps. Every `create_*timer*` and
    // `create_guard_condition` form that takes a `C* self` or a `void* context`
    // stores that POINTER in the executor entry and hands it back on every
    // dispatch; nothing is copied. So:
    //   * the object it points to must OUTLIVE the registration: until the
    //     `Timer` is destroyed or cancelled, or the `GuardCondition` destroyed.
    //     Holding the `Timer` / `GuardCondition` as a member of that same
    //     object gives this for free (the handle's destructor runs before the
    //     object's storage goes);
    //   * the object must NOT MOVE while registered. Moving it (returning it
    //     by value, storing it in a growing container, `std::move` into
    //     another) moves the handle member with it but leaves the entry
    //     holding the OLD address, and the next tick calls into that. Register
    //     from the object's final home, or re-register after it moves.
    // No debug check stands behind this: a move of the owner is invisible to
    // the runtime, which sees only the pointer it was given.

    /// Bind a member `void C::on_tick()` as a wall-timer callback.
    ///
    /// ```cpp
    /// return node.create_wall_timer<Talker, &Talker::on_tick>(timer_, 1000, this);
    /// ```
    ///
    /// `self` is KEPT: it must outlive `out` and must not move while `out` is
    /// registered (see the "What a registration keeps" note in this class).
    template <class C, void (C::*Method)()>
    Result create_wall_timer(Timer& out, uint64_t period_ms, C* self) {
        return this->create_wall_timer(
            out, period_ms, [](void* ctx) { (static_cast<C*>(ctx)->*Method)(); }, self);
    }

    /// Bind a member `void C::on_tick()` as a timer on an explicit CLOCK —
    /// the member-binding half of `create_timer`.
    ///
    /// A `RCL_ROS_TIME` clock follows `/clock` and stops when the bag
    /// stops; a `RCL_STEADY_TIME` one does not. `create_wall_timer`
    /// above is the steady verb and is unaffected by simulated time.
    ///
    /// `self` is KEPT, as for `create_wall_timer<C, Method>`.
    template <class C, void (C::*Method)()>
    Result create_timer(Timer& out, const Clock& clock, uint64_t period_ms, C* self) {
        return this->create_timer(
            out, clock, period_ms, [](void* ctx) { (static_cast<C*>(ctx)->*Method)(); }, self);
    }

    /// Bind a member `void C::on_tick()` as a timer IN a callback group
    /// — the member-binding half of `create_timer_in_group`. `self` is KEPT,
    /// as for `create_wall_timer<C, Method>`.
    template <class C, void (C::*Method)()>
    Result create_timer_in_group(const ::rclcpp::CallbackGroup& group, Timer& out,
                                 uint64_t period_ms, C* self) {
        return this->create_timer_in_group(
            group, out, period_ms, [](void* ctx) { (static_cast<C*>(ctx)->*Method)(); }, self);
    }

    /// Create a one-shot timer.
    ///
    /// The callback fires once after the specified delay.
    ///
    /// @param out       Receives the initialized timer.
    /// @param delay_ms  Delay in milliseconds before the callback fires.
    /// @param callback  C function pointer invoked once.
    /// @param context   User context passed to the callback (may be nullptr).
    ///                  KEPT: see the "What a registration keeps" note in this class.
    Result create_timer_oneshot(Timer& out, uint64_t delay_ms, nros_cpp_timer_callback_t callback,
                                void* context = nullptr) {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        size_t handle_id = 0;
        nros_cpp_ret_t ret = nros_cpp_timer_create_oneshot(executor_handle_, delay_ms, callback,
                                                           context, &handle_id);
        if (ret == 0) {
            out.executor_ = executor_handle_;
            out.handle_id_ = handle_id;
            out.initialized_ = true;
        }
        return Result(ret);
    }

    // -- Callback-group API ------------------------------------

    /// Create a named callback-group token.
    ///
    /// The returned `CallbackGroup` may be passed to `create_timer_in_group`,
    /// `create_subscription_in_group`, or `create_publisher_in_group` to associate entities
    /// with the group's SchedContext (resolved via `group_sched_table`).
    ///
    /// @param name  Group name — must be a string literal or static-lifetime
    ///              string; the pointer is stored directly (no copy).
    ///
    /// Inside a component's construction, a name its
    /// registration's `CALLBACK_GROUPS` did not declare is a named boot failure
    /// (`DECLARED_CALLBACK_GROUP_MISMATCH`): the sched task derivation ranked the
    /// declared list, so an undeclared group would run on a sched task nobody ranked.
    /// The token is still returned, so the constructor's remaining calls are
    /// well-formed; the latch halts boot after it.
    ::rclcpp::CallbackGroup create_callback_group(const char* name) {
        if (!::rclcpp::detail::admit_callback_group(name)) {
            const ::rclcpp::detail::DeclaredCallbackGroups* g =
                ::rclcpp::detail::declared_callback_groups_scope();
            const char* list = (g != nullptr) ? g->list : nullptr;
            int len = 0;
            while (name[len] != '\0')
                ++len;
            ::rclcpp::detail::report_callback_group_mismatch(this->get_name(), "created", name, len,
                                                             list);
            this->set_error("create_callback_group: the group is not in this registration's "
                            "CALLBACK_GROUPS",
                            ::rclcpp::detail::DECLARED_CALLBACK_GROUP_MISMATCH);
        }
        return ::rclcpp::CallbackGroup{name};
    }

    /// `create_callback_group(rclcpp::CallbackGroupType, automatically_add)` —
    /// upstream's anonymous group. Returns a token that every
    /// group-taking verb reads as the node default: one executor task already
    /// keeps every callback mutually exclusive, so the kind asks for nothing
    /// that is not already true. `automatically_add_to_executor_with_node` is
    /// RECORDED on the token: `false` is upstream's way to own a subscription
    /// nothing dispatches and read it with `take()`, and a subscription created
    /// in such a group is exactly that (see `create_subscription`).
    /// Named groups (the sched task derivation's) are `create_callback_group("name")`.
    ::rclcpp::CallbackGroup::SharedPtr
    create_callback_group(::rclcpp::CallbackGroupType type,
                          bool automatically_add_to_executor_with_node = true) {
        return ::rclcpp::CallbackGroup::SharedPtr(type, automatically_add_to_executor_with_node);
    }

    /// Create a repeating timer **in** a callback group.
    ///
    /// Like `create_wall_timer` but associates the timer with `group` so the
    /// executor binds it to the group's SchedContext via `group_sched_table`.
    /// `group.get_name() == nullptr` or empty falls back to node default.
    ///
    /// @param group      Callback group (from `create_callback_group`).
    /// @param out        Receives the initialized timer.
    /// @param period_ms  Timer period in milliseconds.
    /// @param callback   C function pointer invoked on each tick.
    /// @param context    User context passed to the callback (may be nullptr).
    ///                   KEPT: see the "What a registration keeps" note in this class.
    Result create_timer_in_group(const ::rclcpp::CallbackGroup& group, Timer& out,
                                 uint64_t period_ms, nros_cpp_timer_callback_t callback,
                                 void* context = nullptr) {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        size_t handle_id = 0;
        nros_cpp_ret_t ret = nros_cpp_timer_create_in_group(
            executor_handle_, &handle_, period_ms, callback, context, group.get_name(), &handle_id);
        if (ret == 0) {
            out.executor_ = executor_handle_;
            out.handle_id_ = handle_id;
            out.initialized_ = true;
        }
        return Result(ret);
    }

    /// Create a **callback-style** subscription **in** a callback group.
    ///
    /// Like the callback-style `create_subscription` but associates the
    /// subscription with `group` so the executor binds it to the group's
    /// SchedContext via `group_sched_table`. Out-of-line definition in
    /// `subscription.hpp`.
    ///
    /// Argument order follows the callback-style `create_subscription` above:
    /// `qos` before `callback`, and mandatory (the RMW gap
    /// study — the siblings move together or the fix is
    /// the "fixed the reported site" failure).
    ///
    /// @tparam M  Message type (must define TYPE_NAME, TYPE_HASH, ffi_deserialize).
    /// @param group      Callback group.
    /// @param out        Receives the initialized subscription (callback mode).
    /// @param topic      Topic name (null-terminated).
    /// @param qos        QoS profile. MANDATORY, as upstream's is.
    /// @param callback   Handler invoked as `callback(const M&)` per sample.
    /// @param options    Named subscription options.
    template <
        typename M, typename F,
        typename = typename std::enable_if<std::is_convertible<F, void (*)(const M&)>::value>::type>
    Result create_subscription_in_group(const ::rclcpp::CallbackGroup& group,
                                        ::rclcpp::Subscription<M>& out, const char* topic,
                                        const ::rclcpp::QoS& qos, F callback,
                                        const ::rclcpp::SubscriptionOptions& options = {});

    /// Create a publisher **in** a callback group (API symmetry).
    ///
    /// Publishers have no dispatched callback — the group parameter is accepted
    /// for API symmetry but has no scheduling effect.
    ///
    /// @tparam M  Message type.
    /// @param group  Callback group (accepted for symmetry; no scheduling effect).
    /// @param out    Receives the initialized publisher.
    /// @param topic  Topic name.
    /// @param qos    QoS profile.
    template <typename M>
    Result create_publisher_in_group(const ::rclcpp::CallbackGroup& /* group */,
                                     ::rclcpp::Publisher<M>& out, const char* topic,
                                     const ::rclcpp::QoS& qos = ::rclcpp::QoS::default_profile()) {
        return create_publisher<M>(out, topic, qos);
    }

    /// Create a guard condition for cross-thread signaling.
    ///
    /// The callback fires during `spin_once()` when `guard.trigger()` is called.
    ///
    /// @param out       Receives the initialized guard condition.
    /// @param callback  C function pointer invoked when triggered.
    /// @param context   User context passed to the callback (may be nullptr).
    ///                  KEPT until `out` is destroyed, and passed to every
    ///                  dispatch: what it points to must outlive `out` and must
    ///                  not move while `out` is alive (see the "What a registration
    ///                  keeps" note in this class).
    Result create_guard_condition(::rclcpp::GuardCondition& out, nros_cpp_guard_callback_t callback,
                                  void* context = nullptr) {
        if (!initialized_) return Result(::rclcpp::ErrorCode::NotInitialized);
        size_t handle_id = 0;
        nros_cpp_ret_t ret = nros_cpp_guard_condition_create(executor_handle_, callback, context,
                                                             out.storage_, &handle_id);
        if (ret == 0) {
            out.initialized_ = true;
            out.executor_ = executor_handle_;
            out.handle_id_ = handle_id;
        }
        return Result(ret);
    }

    // ==== the ours-only family, under `_in` names ==========================
    //
    // These came off `nros::ComponentNode`. Every one of them is spelled with
    // an `_in` SUFFIX rather than upstream's bare verb, and the rename is the
    // whole point of the item.
    //
    // `ComponentNode::create_publisher<M>(const char*, const QoS&)` returned by
    // value and reported failure through the `ok()` latch; upstream's
    // `create_publisher<M>(const std::string&, …)` returns a `shared_ptr` and
    // throws. As OVERLOADS on one type those differ only in SIGNATURE, and C++
    // resolves a signature-only difference SILENTLY. Measured on the merged
    // shape before the rename, with gcc 13:
    //
    //   create_publisher<M>("chatter", 10)                -> UPSTREAM (shared_ptr)
    //   create_publisher<M>("chatter", rclcpp::QoS(10))    -> OURS (by value),
    //                                                         accepted with only
    //                                                         a -Wextra-ish note
    //                                                         that ISO calls it
    //                                                         ambiguous
    //
    // So a ported file compiles either way and gets a different type, lifetime
    // and failure channel depending on which spelling of the depth it used.
    // That is exactly the compile-and-differ the adoption rule forbids, and the merge is
    // what would have manufactured it. The fix is a different NAME, not a
    // cleverer signature — the third application of that rule in this campaign,
    // after the reordered C node initialiser and the clock-taking C timer verb.
    //
    // `tests/compile/one_node_type_ours_only_names.cpp` pins both halves: that
    // the ported spellings reach upstream's overload on the real type, and
    // (the negative control) that the pre-rename shape bound the wrong one.

    /// Create a publisher, returning it BY VALUE — the ours-only shape.
    ///
    /// Was `ComponentNode::create_publisher<M>(topic, qos)`. Move it into a
    /// member: `pub_ = create_publisher_in<M>("/topic")`. Latches `ok()=false`
    /// on failure instead of throwing.
    template <typename M>
    ::rclcpp::Publisher<M>
    create_publisher_in(const char* topic,
                        const ::rclcpp::QoS& qos = ::rclcpp::QoS::default_profile()) {
        ::rclcpp::Publisher<M> pub;
        Result r = this->create_publisher(pub, topic, qos);
        if (!r.ok()) {
            this->set_error("create_publisher_in", r.raw());
        }
        return pub;
    }

    /// Create a **typed member-callback** subscription — the ours-only shape.
    ///
    /// Was `ComponentNode::create_subscription<M, C, Method>(topic, qos)`.
    /// Registers a raw subscription on the executor keyed on `M::TYPE_NAME`
    /// with a no-alloc deserialize-then-dispatch trampoline; the executor arena
    /// owns the subscriber, so there is no `Subscription<M>` storage to supply
    /// and nothing to park.
    ///
    /// DECLARED here and DEFINED in `component.hpp`: the body calls
    /// `rclcpp::bind_subscription`, which lives there, and `component.hpp`
    /// includes THIS file — so defining it here would close an include cycle.
    /// `nros.hpp` pulls in `component.hpp`, so the definition is visible
    /// wherever the umbrella is.
    template <typename M, class C, void (C::*Method)(const M& msg)>
    void create_subscription_in(const char* topic,
                                const ::rclcpp::QoS& qos = ::rclcpp::QoS::default_profile());

    /// The same, **in** a callback group — the group's SchedContext
    /// is resolved via `group_sched_table`. Also defined in `component.hpp`.
    template <typename M, class C, void (C::*Method)(const M& msg)>
    void create_subscription_in_group(const ::rclcpp::CallbackGroup& group, const char* topic,
                                      const ::rclcpp::QoS& qos = ::rclcpp::QoS::default_profile());

    /// The BOOT-TIME half of the declared-depth check.
    ///
    /// The compile-time half (`NROS_SUBSCRIBE`'s `static_assert`) is the
    /// primary path and covers every call site whose topic is a string literal,
    /// which is all of them in this tree. It cannot cover two shapes: a topic
    /// built at runtime or forwarded through a variable (the lookup key is not
    /// a constant expression), and a caller that reaches the member directly
    /// rather than through the macro. Both get the same comparison here,
    /// against the same table, through the same `rclcpp::declared_depth`.
    ///
    /// A disagreement is a named boot failure: it goes through `set_error`,
    /// which makes the entry's post-construct `ok()` check halt boot. It does
    /// NOT create the subscription — an entity built at a depth its own image
    /// did not declare is exactly the arena mis-sizing this step prevents.
    ///
    /// Returns true when the subscription may be created.
    bool check_declared_depth(const char* type_name, const char* topic, const ::rclcpp::QoS& qos) {
        const int declared = ::rclcpp::declared_depth(type_name, topic);
        // Nobody declared this endpoint. Not an error: the image has not opted
        // in, and anything sizing from depth refuses rather than defaulting.
        if (declared == ::rclcpp::DECLARED_DEPTH_UNDECLARED) {
            return true;
        }
        if (declared == qos.depth()) {
            return true;
        }
        // The two NUMBERS and the TOPIC go out first: `set_error` records one
        // `const char*`, which cannot carry them.
        ::rclcpp::detail::report_declared_depth_mismatch(this->get_name(), topic, declared,
                                                         qos.depth());
        this->set_error(
            "create_subscription_in: ::rclcpp::QoS depth disagrees with the depth declared for "
            "this topic in the contract sidecar. Depth multiplies the arena, so the "
            "declaration and the code must state one number, not two.",
            ::rclcpp::detail::DECLARED_DEPTH_MISMATCH);
        return false;
    }

    /// The BOOT-TIME check of EVERY declared column: the depth
    /// (`check_declared_depth`), then the reliability and the durability.
    ///
    /// What `create_subscription_in` and `create_subscription_in_group` call. A
    /// reliability or durability disagreement is not a sizing fault, it is an
    /// INTEROP one -- an incompatible-QoS match never delivers -- and before
    /// this it was not checked at all. Same refusal shape as the depth: the
    /// node, the topic and both values are printed, `set_error` halts boot, and
    /// the subscription is NOT created. An undeclared column checks nothing.
    ///
    /// Returns true when the subscription may be created.
    bool check_declared_qos(const char* type_name, const char* topic, const ::rclcpp::QoS& qos) {
        if (!this->check_declared_depth(type_name, topic, qos)) {
            return false;
        }
        const int rel = ::rclcpp::declared_reliability(type_name, topic);
        if (rel != ::rclcpp::DECLARED_POLICY_UNDECLARED &&
            rel != static_cast<int>(qos.reliability())) {
            ::rclcpp::detail::report_declared_policy_mismatch(
                this->get_name(), topic, "reliability",
                ::rclcpp::detail::declared_reliability_spelling(rel),
                ::rclcpp::detail::declared_reliability_spelling(
                    static_cast<int>(qos.reliability())));
            this->set_error("create_subscription_in: ::rclcpp::QoS reliability disagrees with the "
                            "reliability declared for this topic in the contract sidecar.",
                            ::rclcpp::detail::DECLARED_QOS_MISMATCH);
            return false;
        }
        const int dur = ::rclcpp::declared_durability(type_name, topic);
        if (dur != ::rclcpp::DECLARED_POLICY_UNDECLARED &&
            dur != static_cast<int>(qos.durability())) {
            ::rclcpp::detail::report_declared_policy_mismatch(
                this->get_name(), topic, "durability",
                ::rclcpp::detail::declared_durability_spelling(dur),
                ::rclcpp::detail::declared_durability_spelling(static_cast<int>(qos.durability())));
            this->set_error("create_subscription_in: ::rclcpp::QoS durability disagrees with the "
                            "durability declared for this topic in the contract sidecar.",
                            ::rclcpp::detail::DECLARED_QOS_MISMATCH);
            return false;
        }
        return true;
    }

    /// The boot-time check that this node declares a parameter
    /// the way its contract does.
    ///
    /// The parameter store is sized from the contract's `params:`,
    /// so a name the contract does not declare has no slot counted for
    /// it, and a type that differs is a value the contract's reader (and
    /// play_launch's check of the launch file) would reject. Either one is a
    /// named boot failure through `set_error`, in the idiom
    /// `check_declared_depth` set: the node, the parameter and the contract
    /// are printed first, and the entry's post-construct `ok()` check halts
    /// boot. The parameter is NOT declared.
    ///
    /// A node whose contract has no `params:` is not checked, and neither are
    /// the names every node carries (`rclcpp::declared_param_exempt`). Runtime
    /// rather than `static_assert`: the key is the node's fully-qualified
    /// name, which is a constructor argument, not a constant expression.
    ///
    /// Returns true when the parameter may be declared.
    bool check_declared_param(const char* name, int passed_type) {
        const char* ns = this->get_namespace();
        const char* nn = this->get_name();
        if (name == nullptr || nn == nullptr) {
            return true;
        }
        const ::rclcpp::declared_params::Node* declaring =
            ::rclcpp::declared_param_node((ns != nullptr) ? ns : "", nn);
        if (declaring == nullptr || ::rclcpp::declared_param_exempt(name)) {
            return true;
        }
        const int declared = ::rclcpp::declared_param_type(declaring, name);
        if (declared == passed_type) {
            return true;
        }
        ::rclcpp::detail::report_declared_param_mismatch(declaring->fqn, name, declaring->contract,
                                                         declared, passed_type);
        this->set_error("declare_parameter: the code does not declare this parameter the way "
                        "its contract does (see the line above for the node, the parameter and "
                        "the contract). The parameter store is sized from the contract's "
                        "`params:`, so the two must state one name and one type.",
                        ::rclcpp::detail::DECLARED_PARAM_MISMATCH);
        return false;
    }

    /// Record the first creation failure. Idempotent on the
    /// *first* failure — later failures don't clobber the original diagnostic.
    ///
    /// PUBLIC rather than protected, unlike `ComponentNode::set_error`: the
    /// out-ref `create_*` family reports through `Result`, so a derived node
    /// that wires entities with it has no other way to join the same latch the
    /// entry's post-construct check reads.
    void set_error(const char* what, int32_t code) {
        // Relaxed read for the first-failure guard: set_error runs during
        // construction, on the constructing thread, never concurrently with a
        // reader.
        if (!__atomic_load_n(&has_error_, __ATOMIC_RELAXED)) {
            error_what_ = what;
            error_code_ = code;
            // RELEASE publishes the two plain writes above: a reader that
            // acquire-observes has_error_ == true is guaranteed to see them.
            __atomic_store_n(&has_error_, true, __ATOMIC_RELEASE);
            ::rclcpp::detail::report_component_failure(this->get_name(), what, code);
        }
    }

    /// Destructor — releases node resources.
    ///
    /// BYTE-IDENTICAL IN EVERY CONFIGURATION. It never names the
    /// hosted type: the block carries its own `destroy` function pointer, so a
    /// freestanding TU and a hosted TU of the same image emit the same inline
    /// destructor. A `#if`-gated `delete` here would be the ODR half of exactly
    /// the defect the layout rule exists to prevent.
    ~Node() {
        if (initialized_) {
            nros_cpp_node_destroy(&handle_);
            initialized_ = false;
        }
    }

    // Move semantics (non-copyable)
    Node(Node&& other)
        : handle_(other.handle_), initialized_(other.initialized_),
          executor_handle_(other.executor_handle_), clock_(other.clock_), options_(other.options_),
          // The latch travels with the node: a moved-from node's failure is
          // still this node's failure, and the entry checks `ok()` on whichever
          // object it ended up holding.
          has_error_(other.has_error_), error_what_(other.error_what_),
          error_code_(other.error_code_) {
        other.initialized_ = false;
        other.executor_handle_ = nullptr;
    }

    Node& operator=(Node&& other) {
        if (this != &other) {
            if (initialized_) {
                nros_cpp_node_destroy(&handle_);
            }
            handle_ = other.handle_;
            initialized_ = other.initialized_;
            executor_handle_ = other.executor_handle_;
            clock_ = other.clock_;
            options_ = other.options_;
            has_error_ = other.has_error_;
            error_what_ = other.error_what_;
            error_code_ = other.error_code_;
            other.initialized_ = false;
            other.executor_handle_ = nullptr;
        }
        return *this;
    }

  private:
    Node(const Node&) = delete;
    Node& operator=(const Node&) = delete;

    /// The ONE service registration both handler shapes share:
    /// the reference shape (`create_service(Service<S>&, name, cb)`) and the
    /// hosted `shared_ptr` shape (`create_service<S>(name, cb)`). They differ
    /// only in the trampoline that adapts the arena's bytes to the handler, so
    /// that is the parameter; everything the arena records is this body.
    ///
    /// A handler with STATE (`std::bind` over `this`, a capturing lambda) passes
    /// its bytes as `capture` instead of a `context` word: the arena copies them
    /// into the service's entry and dispatches with its own copy, and
    /// `capture_drop` destroys that copy when the service is released.
    template <typename S>
    Result register_service_(::rclcpp::Service<S>& out, const char* service_name,
                             bool (*trampoline)(const uint8_t*, size_t, uint8_t*, size_t, size_t*,
                                                void*),
                             void* context, const ::rclcpp::QoS& qos,
                             const ::rclcpp::ServiceOptions& options, const void* capture = nullptr,
                             size_t capture_len = 0, void (*capture_drop)(void*) = nullptr);

    /// `register_service_` for a trampoline that also receives
    /// the request's id (`nros_cpp_service_request_id_callback_t`): the hosted
    /// `shared_ptr` handlers, whose three-argument form hands it on as the
    /// request header.
    template <typename S>
    Result register_service_(::rclcpp::Service<S>& out, const char* service_name,
                             bool (*trampoline)(const uint8_t*, size_t, ::rmw_request_id_t*,
                                                uint8_t*, size_t, size_t*, void*),
                             void* context, const ::rclcpp::QoS& qos,
                             const ::rclcpp::ServiceOptions& options, const void* capture = nullptr,
                             size_t capture_len = 0, void (*capture_drop)(void*) = nullptr);

    /// The bookkeeping both `register_service_` forms share once the runtime
    /// answered.
    template <typename S>
    Result finish_register_service_(::rclcpp::Service<S>& out, const char* service_name,
                                    nros_cpp_ret_t ret, size_t handle);

    /// The hosted non-reference service handler, split by what holds
    /// it: `tag 0` a handler that converts to a function pointer (the context IS
    /// the pointer), `tag 1` one with state (copied into the arena entry). Two
    /// overloads rather than an `if`, because each body only compiles for its
    /// own kind of `F`. Defined in `rclcpp.hpp`'s hosted block.
    template <typename S, typename F>
    Result register_hosted_service_(::rclcpp::Service<S>& out, const char* name, F callback,
                                    const ::rclcpp::QoS& qos,
                                    ::rclcpp::tr::integral_constant<int, 0>);
    template <typename S, typename F>
    Result register_hosted_service_(::rclcpp::Service<S>& out, const char* name, F callback,
                                    const ::rclcpp::QoS& qos,
                                    ::rclcpp::tr::integral_constant<int, 1>);

    /// What the `(name, options)` constructors do with their
    /// options: keep them for `get_node_options()` and build the node clock
    /// from `clock_type()`. A type that is not a clock latches the error
    /// (`ok() == false`) where upstream's constructor throws, and leaves the
    /// clock at ROS time rather than reading zero forever.
    void apply_options_(const ::rclcpp::NodeOptions& options) {
        options_ = options;
        // The per-node opt-out C's `notify_changed_over_dds =
        // false` reaches. UNSUPPORTED on a build with no parameter services,
        // where no node publishes the topic: nothing to switch off.
        if (!options.start_parameter_event_publisher() && initialized_) {
            (void)nros_cpp_node_disable_parameter_events(&handle_);
        }
        Clock chosen(options.clock_type());
        if (!chosen.is_valid()) {
            this->set_error("NodeOptions::clock_type (not a clock)",
                            static_cast<int32_t>(::rclcpp::ErrorCode::InvalidArgument));
            return;
        }
        clock_ = chosen;
    }

    nros_cpp_node_t handle_;
    bool initialized_;
    void* executor_handle_; // Set by rclcpp::init() via friendship
    // The node's own clock, ROS time as in rclcpp. Constructing
    // it touches no platform service (only a steady clock records an epoch),
    // so a Node in static storage stays as cheap to create as it was.
    Clock clock_;
    // The options the node was constructed with, for
    // `get_node_options()`; `clock_` above is built from `clock_type()`.
    // Unconditional (one enum), so the layout stays probe-independent.
    ::rclcpp::NodeOptions options_;
    // `void* hosted_` and its lazy `hosted()` accessor are gone
    // with ~~`detail::NodeHosted`~~ (see there): the block's last member was an
    // empty `NodeOptions`. `sizeof(Node)` loses that pointer on EVERY target,
    // so the layout stays probe-independent.

    // The error latch, 24 UNCONDITIONAL bytes on every node.
    //
    // These did NOT go behind the old `hosted_` block, and the decision was deliberate rather
    // than an oversight the layout rule missed. This is the error channel a
    // `-fno-exceptions` target has INSTEAD of a throwing constructor: the
    // boot-halt mechanism (`NanoRosEntityInventory.cmake`) is
    // exactly what a freestanding image needs, and a latch reachable only on a
    // hosted target would leave the firmware case — the one that cannot throw —
    // with no channel at all. So every node pays 24 bytes, which is the price
    // of one node type whose failure story works on both.
    //
    // Inverted flag: the HEALTHY value is the zero-init default,
    // so a cross-core reader sees "ok" without waiting for any store. Accessed
    // via __atomic builtins (release in set_error, acquire in ok()/error_*) —
    // NOT `<atomic>`, which the Zephyr `-nostdinc++` minimal libcpp may lack
    // (a known class). All three fields are zero-init-safe.
    bool has_error_ = false;
    const char* error_what_ = nullptr;
    int32_t error_code_ = 0;

    // The class moved to `rclcpp::` while its friends were still
    // `nros::` free functions, so each friend is QUALIFIED. The friends
    // are in `rclcpp::` now too; the qualified form still names exactly
    // the declarations at the top of this header.
    //
    // The declarator-id is PARENTHESIZED, and that is not style. A
    // nested-name-specifier is parsed greedily, so `friend Result ::rclcpp::init`
    // reads as `Result::rclcpp::init` and fails with `'rclcpp' in 'using Result ='
    // does not name a type` — a diagnostic that names neither the friend nor
    // the namespace. `(::rclcpp::init)` closes the return type first.
    friend class ::rclcpp::Executor;
    friend class ::rclcpp::NodeBuilder;
    friend Result(::rclcpp::init_in)(const char* locator, uint8_t domain_id);
    friend Result(::rclcpp::init_in)(const char* locator, uint8_t domain_id,
                                     const char* session_name);
    // The namespaced overload. A friend declaration names ONE
    // signature, so an overload that reaches `global_storage()` needs its own
    // line; without it the new body compiles everywhere the class is not
    // instantiated and fails only where a TU actually calls it.
    friend Result(::rclcpp::init_in)(const char* locator, uint8_t domain_id,
                                     const char* session_name, const char* node_namespace);
    friend Result(::rclcpp::init_with_rmw)(const char* rmw, const char* locator, uint8_t domain_id,
                                           const char* session_name);
    friend Result(::rclcpp::shutdown_in)();
    friend bool(::rclcpp::ok)();
    friend Result(::rclcpp::create_node)(Node& out, const char* name, const char* ns);
    friend Result(::rclcpp::create_node_on)(Node& out, void* executor_handle, const char* name,
                                            const char* ns);
    friend Result(::rclcpp::spin_once)(int32_t timeout_ms);
    friend Result(::rclcpp::spin_in)();
    friend Result(::rclcpp::spin_in)(uint32_t duration_ms, int32_t poll_ms);
    friend void*(::rclcpp::global_handle)();

    // Global executor inline storage for init/shutdown free functions.
    //
    // Use a template-static-member trick instead of a function-local static.
    // Function-local statics need __cxa_guard_acquire/release on first-call
    // initialisation; on NuttX the resulting guard logic returns NULL for
    // the storage pointer (observed empirically with LTO on armv7a-nuttx-eabihf,
    // even with constant-initialisation `= {}`). A template static member is
    // emitted into .bss like a file-scope variable and gets COMDAT-folded by
    // the linker, sidestepping the guarded-init path entirely.
    template <int = 0> struct GlobalStorageHolder {
        alignas(8) static uint8_t storage[NROS_CPP_EXECUTOR_STORAGE_SIZE];
    };
    static uint8_t* global_storage() { return GlobalStorageHolder<>::storage; }

    /// DERIVED, not stored.
    ///
    /// This used to be a `static bool` beside the storage, set by `init` and
    /// cleared by `shutdown`. Two problems, one fix.
    ///
    /// It was a SECOND answer: the context's own tag already says whether the
    /// storage is live, and the flag was maintained by hand at four sites. They
    /// could disagree — a direct `nros_cpp_fini` (which `run_sched_tasks.c` does)
    /// tore the context down without touching the flag, so `ok()` kept saying
    /// yes over a dropped executor.
    ///
    /// And it was UNREACHABLE FROM C, being a C++ template static emitted by
    /// this header. That is what blocked a pure-C `run_components`: its spin
    /// loop's exit condition is `ok()`, and C had nothing to ask.
    ///
    /// Now both languages ask the same function. The call is not on any hot
    /// path — every `ok()` call site in the tree is a spin-loop condition
    /// paired with a millisecond-scale blocking `spin_once`, so a load became a
    /// call once per tick.
    static bool global_initialized() {
        return nros_cpp_context_is_live(GlobalStorageHolder<>::storage);
    }
};

// Out-of-class definitions for Node::GlobalStorageHolder<> — the template
// machinery means these get emitted as COMDAT symbols, so multiple TUs
// including this header all collapse to a single .bss allocation.
template <int N>
alignas(8) uint8_t Node::GlobalStorageHolder<N>::storage[NROS_CPP_EXECUTOR_STORAGE_SIZE] = {};

} // namespace rclcpp

namespace rclcpp {

// ==== the timer pool, as a TEMPLATE PARAMETER ===============================
//
// `ComponentNode` carried `Timer timers_[NROS_COMPONENT_MAX_TIMERS]` — 192
// unconditional bytes at the default depth of 8. Merging that onto `Node` would
// have charged every node in the tree for a pool most of them never touch, on
// targets chosen for having no memory to spare.
//
// So the depth is a template parameter and the DEFAULT IS ZERO: `Node` itself
// carries no pool and is unchanged in size by this half of the merge. A node
// that wants the storage-free timer verbs derives `NodeWithTimers<N>` and names
// the depth it needs.
//
// Why a derived template and not `template <size_t N> class Node` — measured,
// not preferred. `Node` has to stay ONE non-template type
// (`tests/compile/one_node_type.cpp`); 218 in-tree sites spell `Node` with
// no argument list, which a class template with a defaulted parameter does not
// permit; and every `Node&` parameter in the tree — `create_node(Node&)`,
// `Executor`, `spin` — would otherwise accept only ONE depth, so a component
// with a pool would not be a node the executor could take. Deriving keeps the
// IS-A that `ComponentNode` never had (it WRAPPED a node, which is the reason
// this merge exists at all) while keeping the bytes opt-in.
//
// `NodeWithTimers` is NOT a second node type. It adds storage and two verbs;
// it declares no identity, and every one of its instances IS-A `Node`.

/// Max timers a `NodeWithTimers` may own via the storage-free `create_*_in`
/// members. Overridable per build with a `#define` before including this
/// header; it is the DEFAULT depth, not a cap on what a node may ask for.
#ifndef NROS_COMPONENT_MAX_TIMERS
#define NROS_COMPONENT_MAX_TIMERS 8
#endif
/// The pool is a fixed inline C array, and zero is not a smaller
/// one: `Timer timers_[0]` is not ISO C++ (GCC/Clang accept it only as the
/// zero-length-array extension). A node that owns no timer does not derive this
/// template at all, which is the real zero.
///
/// Below the `#ifndef`, never above it: an undefined identifier reads as 0 in
/// `#if`, so a guard above its own default fires on every build.
#if NROS_COMPONENT_MAX_TIMERS < 1
// A zero here sizes a C array to nothing.
#error "NROS_COMPONENT_MAX_TIMERS must be >= 1: it sizes a C array"
#endif

/// A `Node` plus an inline pool of `MaxTimers` `rclcpp::Timer` slots.
///
/// `rclcpp::Timer`'s destructor cancels its timer, so a timer created in a
/// constructor must outlive the call. The out-ref `create_wall_timer(Timer&,
/// …)` / `create_timer_in_group(group, Timer&, …)` family on `Node` makes that the
/// caller's problem, which is the right default. This template is for the
/// component shape, where the storage-free spelling is the ergonomic one:
///
/// ```cpp
/// class Talker : public rclcpp::NodeWithTimers<1> {
///     rclcpp::Publisher<Int32> pub_;
///   public:
///     explicit Talker(rclcpp::NodeHandle h) : rclcpp::NodeWithTimers<1>(h, "talker") {
///         pub_ = create_publisher_in<Int32>("/chatter");
///         create_wall_timer_in<Talker, &Talker::on_tick>(500);
///     }
///     void on_tick();
/// };
/// ```
template <::size_t MaxTimers = NROS_COMPONENT_MAX_TIMERS>
class NodeWithTimers : public ::rclcpp::Node {
    static_assert(MaxTimers >= 1,
                  "NodeWithTimers<0> has no pool -- derive ::rclcpp::Node directly, or use "
                  "the out-ref create_wall_timer(Timer&, ...) family");

  public:
    using ::rclcpp::Node::Node;

    /// Create a **typed member** repeating wall timer parked in the pool.
    ///
    /// Was `ComponentNode::create_wall_timer<C, Method>(period_ms)`; `_in`
    /// because upstream's `create_wall_timer(duration, callback)` is a
    /// different shape on the same type and a signature-only difference is
    /// resolved silently. Latches `ok()=false` on failure or pool exhaustion.
    template <class C, void (C::*Method)()> void create_wall_timer_in(uint64_t period_ms) {
        Timer* slot = this->next_timer_slot("create_wall_timer_in");
        if (slot == nullptr) return;
        Result r = this->Node::template create_wall_timer<C, Method>(*slot, period_ms,
                                                                     static_cast<C*>(this));
        if (!r.ok()) {
            this->set_error("create_wall_timer_in", r.raw());
            return;
        }
        ++timer_count_;
    }

    /// The plain C callback + ctx escape hatch, parked in the pool.
    void create_wall_timer_in(uint64_t period_ms, nros_cpp_timer_callback_t callback,
                              void* context = nullptr) {
        Timer* slot = this->next_timer_slot("create_wall_timer_in");
        if (slot == nullptr) return;
        Result r = this->Node::create_wall_timer(*slot, period_ms, callback, context);
        if (!r.ok()) {
            this->set_error("create_wall_timer_in", r.raw());
            return;
        }
        ++timer_count_;
    }

    /// A **typed member** repeating timer **in** a callback group,
    /// parked in the pool. Was `ComponentNode::create_timer_in<C, Method>`.
    template <class C, void (C::*Method)()>
    void create_timer_in_group(const CallbackGroup& group, uint64_t period_ms) {
        Timer* slot = this->next_timer_slot("create_timer_in_group");
        if (slot == nullptr) return;
        Result r = this->Node::template create_timer_in_group<C, Method>(group, *slot, period_ms,
                                                                         static_cast<C*>(this));
        if (!r.ok()) {
            this->set_error("create_timer_in_group", r.raw());
            return;
        }
        ++timer_count_;
    }

    /// The plain C callback + ctx form, in a group, parked in the pool.
    void create_timer_in_group(const CallbackGroup& group, uint64_t period_ms,
                               nros_cpp_timer_callback_t callback, void* context = nullptr) {
        Timer* slot = this->next_timer_slot("create_timer_in_group");
        if (slot == nullptr) return;
        Result r = this->Node::create_timer_in_group(group, *slot, period_ms, callback, context);
        if (!r.ok()) {
            this->set_error("create_timer_in_group", r.raw());
            return;
        }
        ++timer_count_;
    }

    // The out-ref forms on `Node` share these names; bring them in so a derived
    // node can still spell `create_timer_in_group(group, my_timer_, 100, cb, ctx)`
    // without the pool overloads hiding the base by name lookup.
    using ::rclcpp::Node::create_timer_in_group;
    using ::rclcpp::Node::create_wall_timer;

  private:
    /// The next free pool slot, or `nullptr` after latching an exhaustion
    /// error. One place so all four verbs report it identically.
    Timer* next_timer_slot(const char* what) {
        if (timer_count_ >= MaxTimers) {
            this->set_error(what, -1);
            return nullptr;
        }
        return &timers_[timer_count_];
    }

    Timer timers_[MaxTimers];
    ::size_t timer_count_ = 0;
};

// -- Free function implementations --

inline Result init_in(const char* locator, uint8_t domain_id) {
    // Forward RAW to the 3-arg overload, which resolves the whole
    // ladder (baked `NROS_ENTRY_LOCATOR`/`NROS_ENTRY_DOMAIN_ID` rungs, hosted
    // default, then the env overlay in the Rust resolver behind `nros_cpp_init`).
    // This overload previously re-resolved the locator rung itself — a second,
    // partial copy of the same ladder (it never applied `NROS_ENTRY_DOMAIN_ID`),
    // duplicating what the 3-arg already does. Unified default session
    // name "node".
    return init_in(locator, domain_id, "node");
}

inline Result init_in(const char* locator, uint8_t domain_id, const char* session_name) {
    // Forward RAW to the 4-arg overload, exactly as the 2-arg
    // forwards here: one ladder, one body. `nullptr` is "this
    // image declares no namespace", which is what every caller of this
    // overload has always meant.
    return init_in(locator, domain_id, session_name, nullptr);
}

inline Result init_in(const char* locator, uint8_t domain_id, const char* session_name,
                      const char* node_namespace) {
    // NROS_CPP_RET_INVALID_ARGUMENT = -3 (defined in nros_cpp_ffi.h
    // which isn't included from this header — duplicate the value
    // inline; generated header is the source of truth).
    if (session_name == nullptr) {
        return Result(-3);
    }
#if defined(NROS_CPP_STD) || (__STDC_HOSTED__ + 0) // hosted-family: hosted-console
    // Apply the same `$NROS_LOCATOR` / `$ROS_DOMAIN_ID` env
    // fallback as the 2-arg `init()` when `locator` is null / `domain_id` is
    // 0. This makes `init_in(argc, argv)` (which delegates here with a
    // null locator) honor the env overlay instead of passing a null locator
    // to the backend → TransportError / degraded session.
    // The hard local default is GONE entirely (it was a zenoh
    // fact in an RMW-blind header); the backend now supplies it.
    // The env overlay (NROS_LOCATOR / ROS_DOMAIN_ID /
    // NROS_NODE_NAME) moved into the shared Rust resolver behind
    // nros_cpp_init (precedence model A: hosted env > this baked chain >
    // compiled default; malformed or >232 ROS_DOMAIN_ID is an init ERROR,
    // never a silent domain 0). This header only assembles the baked rung.
#endif
    // Compile-time connect defaults, so ONE portable source
    // works native + embedded. `NROS_ENTRY_LOCATOR` / `NROS_ENTRY_DOMAIN_ID`
    // are target compile definitions the embedded board gate bakes
    // (NanoRosEntry.cmake; Kconfig on Zephyr via <rclcpp/detail/main.hpp>), and
    // on a `linux` image the stated values; `""` / 0 when nothing
    // is stated. Precedence: env (hosted,
    // applied in the Rust resolver) > explicit arg > baked macro > default.
#ifdef NROS_ENTRY_LOCATOR
    if (locator == nullptr) {
        locator = NROS_ENTRY_LOCATOR;
    }
#endif
    // `""` is "not stated" (`<rclc/detail/entry_config.h>`
    // defines NROS_ENTRY_LOCATOR as `""` when nothing is baked, so it is
    // always defined), exactly as `<rclc/detail/baked_rmw.h>` reads it. Passed
    // on, it would arrive as a baked `Some("")` and the boot report would name
    // an unstated locator `baked`.
    if (locator != nullptr && locator[0] == '\0') {
        locator = nullptr;
    }
    // Only the UNSET sentinel (0) folds the baked macro in; an explicit
    // argument — including kDomainIdExplicitZero (255) for a literal
    // domain 0 — passes through untouched. The `_C_ABI` spelling carries a
    // STATED 0 as that explicit zero.
#if defined(NROS_ENTRY_DOMAIN_ID_C_ABI)
    if (domain_id == 0) {
        domain_id = static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI);
    }
#elif defined(NROS_ENTRY_DOMAIN_ID)
    if (domain_id == 0) {
        domain_id = static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID);
    }
#endif
    // There is deliberately NO hosted "tcp/127.0.0.1:7447"
    // fallback here. That value is a *zenoh* fact and this header is
    // RMW-blind; a cyclonedds or xrce build must not carry it. A null
    // locator flows through `nros_cpp_init` (→ `None` → the boot-config
    // resolver's empty bottom rung) to whichever backend is linked, and
    // that backend applies its own default (zenoh:
    // `nros_rmw_zenoh::DEFAULT_LOCATOR`; xrce: its agent default;
    // cyclonedds: ignores the locator). Precedence is otherwise unchanged:
    // hosted env > explicit arg > baked macro > backend default.

    // RMW-blind init. The selected
    // backend registers itself before `main` via its `.init_array` ctor,
    // and `nros_cpp_init` additionally calls the weak
    // `nros_app_register_backends()` board-override hook for RTOS targets
    // where `.init_array` ctors do not run. No `#ifdef NROS_RMW_*` chain
    // here, no CMake-driven fan-out — the user's
    // `target_link_libraries(... NanoRos::Rmw::<name>)` is the only
    // selector.
    // The RMW selector's BAKED rung. `NROS_ENTRY_RMW`
    // is a target compile definition the entry gate bakes, exactly like
    // `NROS_ENTRY_LOCATOR` / `NROS_ENTRY_DOMAIN_ID` above; undefined means the
    // image names no backend and the registry must contain exactly one.
    //
    // This is what the paragraph above could not express. "The user's
    // `target_link_libraries(... NanoRos::Rmw::<name>)` is the only selector"
    // is true of the LINK and false of the REGISTRY: a hosted archive
    // registers whatever it carries, from `.init_array`, before `main`.
#ifdef NROS_ENTRY_RMW
    const char* rmw = NROS_ENTRY_RMW;
#else
    const char* rmw = nullptr;
#endif
    // The namespace travels as the BAKED rung, like `rmw` above
    // and `session_name` beside it. `nullptr` reaches `nros_cpp_init_rmw`'s
    // own "unset" arm, which is the root; an EMPTY string is normalised here
    // rather than there, because a bake macro that did not resolve expands to
    // `""` and treating that as "the empty namespace" would be a configured
    // value where the image stated nothing (the same reasoning 1050 applied to
    // an empty `rmw` selector).
    if (node_namespace != nullptr && node_namespace[0] == '\0') {
        node_namespace = nullptr;
    }
    // The one refusal every executor-storage path takes: the
    // linked library says whether this TU's `NROS_CPP_EXECUTOR_STORAGE_SIZE`
    // (the header it was compiled against — on NuttX the committed snapshot)
    // is enough for the executor it builds. Refused rather than overrun.
    {
        nros_cpp_ret_t chk =
            nros_cpp_executor_storage_check(::rclcpp::Node::global_storage(),
                                            sizeof(::rclcpp::Node::GlobalStorageHolder<>::storage));
        if (chk != 0) {
            return Result(chk);
        }
    }
    nros_cpp_ret_t ret = nros_cpp_init_rmw(rmw, locator, domain_id, session_name, node_namespace,
                                           ::rclcpp::Node::global_storage());
    // No flag to set: `nros_cpp_init_rmw` stamps the context tag, and
    // `global_initialized()` reads it.
    return Result(ret);
}

inline Result init_with_rmw(const char* rmw, const char* locator, uint8_t domain_id,
                            const char* session_name) {
    // NROS_CPP_RET_INVALID_ARGUMENT = -3; see the 3-arg overload for why the
    // value is duplicated here rather than included.
    if (session_name == nullptr) {
        return Result(-3);
    }
#ifdef NROS_ENTRY_LOCATOR
    if (locator == nullptr) {
        locator = NROS_ENTRY_LOCATOR;
    }
#endif
#ifdef NROS_ENTRY_DOMAIN_ID
    if (domain_id == 0) {
        domain_id = static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID);
    }
#endif
    // No `NROS_ENTRY_RMW` fallback here: an explicit argument that resolves to
    // nullptr is the caller saying "no selector", and quietly substituting the
    // bake would make this overload unable to express that.
    // The one refusal every executor-storage path takes: the
    // linked library says whether this TU's `NROS_CPP_EXECUTOR_STORAGE_SIZE`
    // (the header it was compiled against — on NuttX the committed snapshot)
    // is enough for the executor it builds. Refused rather than overrun.
    {
        nros_cpp_ret_t chk =
            nros_cpp_executor_storage_check(::rclcpp::Node::global_storage(),
                                            sizeof(::rclcpp::Node::GlobalStorageHolder<>::storage));
        if (chk != 0) {
            return Result(chk);
        }
    }
    nros_cpp_ret_t ret = nros_cpp_init_rmw(rmw, locator, domain_id, session_name, nullptr,
                                           ::rclcpp::Node::global_storage());
    // No flag to set: `nros_cpp_init_rmw` stamps the context tag, and
    // `global_initialized()` reads it.
    return Result(ret);
}

inline Result shutdown_in() {
    if (!::rclcpp::Node::global_initialized()) {
        return Result::success();
    }
    // No flag to clear: `nros_cpp_fini` unstamps the tag, which is what
    // `global_initialized()` reads. One owner of the fact.
    return Result(nros_cpp_fini(::rclcpp::Node::global_storage()));
}

inline void* global_handle() {
    if (!::rclcpp::Node::global_initialized()) return nullptr;
    return ::rclcpp::Node::global_storage();
}

namespace detail {
/// Honour `--ros-args` through `nros_cpp_install_argv_remaps` — the ONE C++
/// spelling, used by `rclcpp::init(argc, argv)` and `rclcpp::init_in(argc, argv)`.
/// `executor == nullptr` validates only. Logs the refusal, naming the token,
/// and returns the FFI's code (0 on success).
inline int32_t apply_ros_args(void* executor, int argc, char const* const* argv) {
    // No `--ros-args` scope means nothing for the parser to read; skipping the
    // call keeps a plain `main(argc, argv)` off the FFI entirely.
    bool scoped = false;
    for (int i = 0; argv != nullptr && i < argc && !scoped; ++i) {
        const char* a = argv[i];
        const char* want = "--ros-args";
        while (a != nullptr && *a != '\0' && *a == *want) {
            ++a;
            ++want;
        }
        scoped = a != nullptr && *a == '\0' && *want == '\0';
    }
    // An image that baked arguments of its own has them to
    // apply whatever the command line holds (a board's is empty).
    if (!scoped && !nros_cpp_baked_ros_args_present()) {
        return 0;
    }
    char why[256] = {0};
    const int32_t rc = nros_cpp_install_argv_remaps(executor, argc, argv, why, sizeof(why));
    if (rc != 0) {
        // Two records through `nros_log`, each short enough for
        // its format buffer: the refused token (bounded here), then the fixed
        // text, whose length `say_refused` checks at compile time. As one
        // `NROS_ERROR` record it was over 870 bytes, which a real sink cannot
        // carry: the body is dropped and only an ellipsis is printed.
        RCLC_LOG_ERROR(::rclcpp::detail::log_handle(nullptr), "rclcpp::init: refused: %.120s",
                       why[0] != '\0' ? why : "invalid executor handle or argv");
        NROS_RCLCPP_SAY_REFUSED(NROS_RCLCPP_REFUSE_INIT_ARGV);
    }
    return rc;
}

/// Validate, open, install — so a refused vector never opens a session, and a
/// rule that does not fit closes the one it opened rather than leaving it
/// running without the remap.
inline Result init_honouring_ros_args(int argc, char const* const* argv, const char* name) {
    const int32_t checked = apply_ros_args(nullptr, argc, argv);
    if (checked != 0) {
        return Result(checked);
    }
    Result r = init_in(nullptr, 0, name);
    if (!r.ok()) {
        return r;
    }
    const int32_t installed = apply_ros_args(::rclcpp::global_handle(), argc, argv);
    if (installed != 0) {
        (void)shutdown_in();
        return Result(installed);
    }
    return r;
}
} // namespace detail

// -- init honouring --ros-args --
//
// `init_in(argc, argv)` delegates to the 3-arg `init_in`, which reads the
// environment. The session name falls back to `"nros_cpp"`.

inline Result init_in(int argc, char const* const* argv, const char* session_name) {
    const char* name = (session_name != nullptr) ? session_name : "nros_cpp";
    return detail::init_honouring_ros_args(argc, argv, name);
}

/// Check if the nros session is initialized — and, like `rclcpp::ok()`, not
/// asked to stop: it folds in a guarded SIGTERM / SIGINT, so every
/// `while (rclcpp::ok())` loop returns and its `rclcpp::shutdown()` closes the
/// session. The flag is only ever set where a hosted runner installed the
/// guard (`nros_cpp_termination_guard_install`).
inline bool ok() {
    return ::rclcpp::Node::global_initialized() && !::nros_cpp_termination_requested();
}

/// Create a node (convenience — uses the global executor).
///
/// This is the primary way to create nodes after calling `rclcpp::init()`.
///
/// @param out   Receives the initialized node.
/// @param name  Node name.
/// @param ns    Node namespace; nullptr or "" = unset (inherit the executor's),
///              "/" = the root. See `rclcpp::Node::create`.
inline Result create_node(::rclcpp::Node& out, const char* name, const char* ns = nullptr) {
    if (!::rclcpp::Node::global_initialized()) {
        return Result(ErrorCode::NotInitialized);
    }
    out.executor_handle_ = ::rclcpp::Node::global_storage();
    return ::rclcpp::Node::create(out, name, ns);
}

/// Create a node on an explicit executor handle.
///
/// Used by per-sched-task setup functions (emitted by `nros dev codegen entry --lang
/// cpp` for multi-sched-task workspaces) where each sched task's setup runs on the
/// sched task's borrowed executor, not the global one. The executor handle is the
/// `void*` passed to the sched task's `setup(void* executor)` callback.
///
/// @param out              Receives the initialized node.
/// @param executor_handle  Explicit executor handle (from a sched task setup param).
/// @param name             Node name.
/// @param ns               Node namespace; nullptr or "" = unset (inherit the
///                         executor's), "/" = the root.
inline Result create_node_on(::rclcpp::Node& out, void* executor_handle, const char* name,
                             const char* ns = nullptr) {
    if (executor_handle == nullptr) {
        return Result(ErrorCode::NotInitialized);
    }
    out.executor_handle_ = executor_handle;
    return ::rclcpp::Node::create(out, name, ns);
}

/// Value-returning factory. Wraps `create_node`
/// in the `ResultOf<Node>` envelope so users can write
/// `auto n = rclcpp::make_node("foo");` in the rclcpp-style.
inline ResultOf<::rclcpp::Node> make_node(const char* name, const char* ns = nullptr) {
    ::rclcpp::Node n;
    Result r = create_node(n, name, ns);
    if (!r.ok()) return ResultOf<::rclcpp::Node>::error(r);
    return ResultOf<::rclcpp::Node>::ok(::rclcpp::tr::forward_rvalue(n));
}

// -- Executor::create_node implementation (requires full Node definition) --

inline Result Executor::create_node(::rclcpp::Node& out, const char* name, const char* ns) {
    if (!initialized_) return Result(ErrorCode::NotInitialized);
    out.executor_handle_ = storage_;
    return ::rclcpp::Node::create(out, name, ns);
}

// -- NodeBuilder -----------------------------------------------------
//
// Mirrors Rust's `Executor::node_builder(name).rmw(...).locator(...).
// domain_id(...).namespace(...).sched(...).build()` chain. The C++
// wrapper is value-typed and stack-allocated; it accumulates options
// into an inline `nros_cpp_node_options_t` and ships it to
// `nros_cpp_node_create_ex` on `.build()`.
//
// Usage:
// ```cpp
// rclcpp::Node node;
// RCLCPP_TRY(executor.node_builder("egress")
//              .rmw("cyclonedds")
//              .domain_id(0)
//              .build(node));
// ```

class NodeBuilder {
  public:
    NodeBuilder(void* executor_handle, const char* name)
        : executor_handle_(executor_handle), name_(name),
          options_(nros_cpp_node_get_default_options()) {}

    /// Bind this Node to the named RMW backend. The name must match a
    /// backend registered with `nros_rmw_cffi_register_named` (or its
    /// auto-ctor equivalent). Empty/nullptr selects the first-
    /// registered backend — the single-backend convenience path.
    NodeBuilder& rmw(const char* name) {
        copy_bounded(name, options_.rmw_name, &options_.rmw_name_len, NROS_CPP_RMW_NAME_LEN);
        return *this;
    }

    /// Override the Node's locator (`tcp/...`, `udp/...`, `serial:...`).
    /// Empty/nullptr inherits the executor's locator.
    NodeBuilder& locator(const char* loc) {
        copy_bounded(loc, options_.locator, &options_.locator_len, NROS_CPP_LOCATOR_LEN);
        return *this;
    }

    /// Override the Node's domain ID. Pass `NROS_CPP_DOMAIN_ID_INHERIT`
    /// (the default) to inherit from the executor.
    NodeBuilder& domain_id(uint32_t id) {
        options_.domain_id_override = id;
        return *this;
    }

    /// Set the Node's namespace (mirrors `rclcpp::Node`'s ctor). Empty or
    /// nullptr leaves it UNSET, and an unset namespace INHERITS the
    /// executor's — the same vocabulary `rmw()`, `locator()` and
    /// `domain_id()` above already use for this struct's other fields.
    /// Pass `"/"` to place the Node at the root explicitly.
    NodeBuilder& namespace_(const char* ns) {
        copy_bounded(ns, options_.namespace_, &options_.namespace_len, NROS_CPP_NAMESPACE_LEN);
        return *this;
    }

    /// Bind every handle created via this Node to `sc_id` as its
    /// default SchedContext. 0 = executor default Fifo.
    NodeBuilder& sched(uint8_t sc_id) {
        options_.sched_context_id = sc_id;
        return *this;
    }

    /// Materialize the Node.
    Result build(::rclcpp::Node& out) const {
        if (!executor_handle_) return Result(ErrorCode::NotInitialized);
        out.executor_handle_ = executor_handle_;
        nros_cpp_ret_t ret =
            nros_cpp_node_create_ex(executor_handle_, name_, &options_, &out.handle_);
        if (ret == 0) {
            out.initialized_ = true;
        }
        return Result(ret);
    }

  private:
    static void copy_bounded(const char* src, uint8_t* dst, size_t* dst_len, size_t cap) {
        size_t n = 0;
        if (src != nullptr) {
            while (src[n] != '\0' && n < cap) {
                dst[n] = static_cast<uint8_t>(src[n]);
                ++n;
            }
        }
        // Zero out the tail so stale bytes don't leak across reuses.
        for (size_t i = n; i < cap; ++i) {
            dst[i] = 0;
        }
        *dst_len = n;
    }

    void* executor_handle_;
    const char* name_;
    nros_cpp_node_options_t options_;
};

inline NodeBuilder Executor::node_builder(const char* name) {
    return NodeBuilder(initialized_ ? handle() : nullptr, name);
}

namespace detail {
/// The post-constructor half: every declared group must have
/// been created (node-level placement — one declared, none created — is
/// allowed; see `first_uncreated_callback_group`). Called by BOTH constructors
/// of a component: the `NROS_COMPONENT` factory and the generated C++ entry,
/// which builds a workspace's components itself.
inline void finish_declared_callback_groups(::rclcpp::Node& node,
                                            const DeclaredCallbackGroups& groups) {
    const char* missing = nullptr;
    int len = 0;
    if (first_uncreated_callback_group(groups, &missing, &len)) {
        report_callback_group_mismatch(node.get_name(), "declared", missing, len, groups.list);
        node.set_error("a CALLBACK_GROUPS group was never created",
                       DECLARED_CALLBACK_GROUP_MISMATCH);
    }
}
} // namespace detail

} // namespace rclcpp

// The process-level verbs — `rclcpp::init()`, `rclcpp::ok()`,
// `rclcpp::shutdown()`, `rclcpp::spin_once()` — are declared in `nros.hpp`,
// which is where the free functions they name live. This header carries only
// what the node itself needs.

#endif // NROS_RCLCPP_NODE_HPP
