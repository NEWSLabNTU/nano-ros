// nros-cpp: the ONE parameter facade every C++ node type wears
// Freestanding C++ — no exceptions, no STL required, no heap

/**
 * @file node_parameters.hpp
 * @ingroup grp_parameter
 * @brief `rclcpp::detail::node_param_*` — typed forwarders from a C++ node onto
 *        the executor's parameter store, across the
 *        `nros_cpp_node_declare_param_*` family of FFI calls.
 *
 * ## Why this header exists
 *
 * Three stores existed for one concept: the executor's `nros_params` table —
 * the one the six `rcl_interfaces/srv/...` servers read and therefore the one
 * `ros2 param get` sees — plus an inline `nros::ParameterServer` on
 * `rclcpp::Node` and another on `nros::ComponentNode`. A parameter declared
 * through either C++ facade was invisible to `ros2 param get`, and two nodes in
 * one image could not see each other's. That is not a missing feature; it is a
 * second implementation of one, which the thin-wrapper discipline forbids and the
 * adoption rule closes.
 *
 * Both C++ members are gone. Both facades call the functions below, which are
 * the same call in both languages: the storage, the typing, the read-only and
 * range rules and the node keying all live in Rust
 * (`nros_params::ParameterServer`), and this header is the call-shape adapter
 * the thin-wrapper discipline permits a wrapper to be.
 *
 * ## What a node's parameters are keyed by
 *
 * The `nros_cpp_node_t*` — its `node_id` IS the key. So two
 * nodes on one executor may declare the same name with different values, and
 * `ros2 param list` enumerates per node. Pass a node's `ffi_handle()`; a null
 * handle (an `rclcpp::Node` that was never opened) is an error, never a silent
 * write to some other node's parameters.
 *
 * ## Freestanding
 *
 * `<cstdint>` / `<cstddef>`, `rclcpp/parameter.hpp` (`Seq<T, N>`, a value with
 * no STL in it) and the FFI header, nothing more. The `std::string` and
 * `std::vector<T>` overloads are behind `NROS_CPP_STD`, so a `-nostdinc++`
 * build gets the scalar set, the `Seq` array set and no parse error. Nothing
 * here declares a MEMBER of anything, so no capability probe can move a
 * layout (`check-cpp-capability-layout`).
 *
 * ## Availability
 *
 * The FFI entry points are defined whatever `nros-cpp` was built with. Where
 * the bringup declares no `param_services` capability there is no store, and
 * every call answers `rclcpp::ErrorCode::Unsupported` — a code a facade can
 * report, never a default that pretends to have been stored.
 */

#ifndef NROS_RCLCPP_NODE_PARAMETERS_HPP
#define NROS_RCLCPP_NODE_PARAMETERS_HPP

#include <cstddef>
#include <cstdint>
// Freestanding C++ often only puts `size_t` in the global namespace via
// `<stddef.h>`; include it so `::size_t` is always resolvable (parameter.hpp
// precedent).
#include <stddef.h>

#include "rclcpp/detail/declared_params.hpp" // `rclcpp::param_type`
#include "rclcpp/parameter.hpp"              // `rclcpp::Seq<T, N>`
#include "rclcpp/fixed_string.hpp"           // `rclcpp::FixedString<N>`
#include "rclcpp/result.hpp"
#include "rclcpp/detail/traits.hpp" // `enable_if` without <type_traits>
#include "rclcpp/detail/nros_cpp_ffi.h"

#ifdef NROS_CPP_STD // hosted-family: container-interop
#include <memory>   // std::unique_ptr -- the std::vector<bool> forms
#include <string>
#include <vector>
#endif

/// Stack buffer for reading a string parameter back across the FFI.
///
/// The store's own bound is `NROS_CPP_PARAMS_MAX_STRING_VALUE_BYTES`, which the
/// per-build header states as this build resolved it, and the FFI keeps the
/// terminating NUL inside the buffer, so the buffer is one byte larger. A
/// stored value longer than this comes back TRUNCATED with `ErrorCode::Full`
/// rather than silently short. It sizes a LOCAL only — no member anywhere
/// depends on it, so overriding it cannot change a layout.
// This was once a hand-copied 256, the store's DEFAULT capacity without the
// NUL: a full-length value at the default came back as 255 bytes,
// and a board that raised the capacity got every longer value cut.
#include "rclcpp/detail/nros_cpp_config_generated.h"
#ifndef NROS_NODE_PARAM_STRING_BUF
#define NROS_NODE_PARAM_STRING_BUF (NROS_CPP_PARAMS_MAX_STRING_VALUE_BYTES + 1)
#endif
// AFTER the `#endif`, deliberately, and not inside the block above. Both other
// placements are broken and neither is obvious:
//
//   * BEFORE the `#define`, the preprocessor reads an undefined macro as 0, so
//     `< 1` is true on every build that does not `-D` it — the guard fires
//     always and the header never compiles.
//   * INSIDE the `#ifndef`, a `-D NROS_NODE_PARAM_STRING_BUF=0` skips the whole
//     block and takes the guard with it — it is absent for exactly the input it
//     exists to catch.
//
// Here it sees whatever value actually reached the translation unit, from
// either source. `check-c-array-guard-probe` compiles this both ways.
#if NROS_NODE_PARAM_STRING_BUF < 1
// A zero here sizes a C array to nothing.
#error "NROS_NODE_PARAM_STRING_BUF must be >= 1: it sizes a C array"
#endif

namespace rclcpp {
namespace detail {

// --- the ONE type table -----------------------------------------------------
//
// The contract type a `declare_parameter<T>` declares, as the
// rcl_interfaces code the declared-parameter table carries: `bool`, any other
// integer, a floating-point type, and a string. `Node::declare_parameter`
// passes it to `Node::check_declared_param`.
//
// It is ALSO what selects the store call below. The table used to
// sit after a separate overload set (`bool`, `int`, `int64_t`, `double`,
// `const char*`) and claim more than that set took -- `long long`, `unsigned`,
// `short`, `float` were INTEGER / DOUBLE here and bound to no call, and which
// integers did bind depended on the data model (`int64_t` is `long` on LP64,
// `long long` on ILP32), so `declare_parameter<long long>` compiled on a
// Cortex-M and was ambiguous on the host. Keying the calls on this table makes
// "the contract accepts T" and "the store takes T" one fact.
//
// Spelled as explicit specializations, not `std::is_integral` & co.: this
// header is parsed under `-nostdinc++` (the ThreadX shim probe in
// `check-cpp`), where `<type_traits>` is not available. Anything not listed
// is a string, which is also what the `const char*` overload stores.
template <typename T> struct node_param_type {
    static constexpr int value = ::rclcpp::param_type::STRING;
};
#define NROS_NODE_PARAM_TYPE_(T, CODE)                                                             \
    template <> struct node_param_type<T> {                                                        \
        static constexpr int value = ::rclcpp::param_type::CODE;                                   \
    }
NROS_NODE_PARAM_TYPE_(bool, BOOL);
NROS_NODE_PARAM_TYPE_(char, INTEGER);
NROS_NODE_PARAM_TYPE_(signed char, INTEGER);
NROS_NODE_PARAM_TYPE_(unsigned char, INTEGER);
NROS_NODE_PARAM_TYPE_(short, INTEGER);
NROS_NODE_PARAM_TYPE_(unsigned short, INTEGER);
NROS_NODE_PARAM_TYPE_(int, INTEGER);
NROS_NODE_PARAM_TYPE_(unsigned int, INTEGER);
NROS_NODE_PARAM_TYPE_(long, INTEGER);
NROS_NODE_PARAM_TYPE_(unsigned long, INTEGER);
NROS_NODE_PARAM_TYPE_(long long, INTEGER);
NROS_NODE_PARAM_TYPE_(unsigned long long, INTEGER);
NROS_NODE_PARAM_TYPE_(float, DOUBLE);
NROS_NODE_PARAM_TYPE_(double, DOUBLE);
NROS_NODE_PARAM_TYPE_(long double, DOUBLE);
#undef NROS_NODE_PARAM_TYPE_

// --- conversions between a caller's scalar and the store's slot -------------
//
// The store has three numeric slots: `bool`, `int64_t`, `double`. Every other
// type the table classifies converts at this boundary, and the conversion is
// CHECKED where it can lose a value: an integer read back into a narrower `T`
// must fit, and an unsigned value above INT64_MAX is refused rather than
// wrapped to a negative number. Refusal is `NROS_CPP_RET_INVALID_ARGUMENT`,
// with the caller's `out` left untouched -- a wrapped integer is a plausible
// wrong answer, which is worse than a visible failure. Floating point narrows
// by `static_cast` (an out-of-range `double` becomes an infinity, which IS
// visible), as rclcpp's own `get_value<float>` does.

template <typename T> struct node_param_is_unsigned {
    static constexpr bool value = false;
};
#define NROS_NODE_PARAM_UNSIGNED_(T)                                                               \
    template <> struct node_param_is_unsigned<T> {                                                 \
        static constexpr bool value = true;                                                        \
    }
NROS_NODE_PARAM_UNSIGNED_(unsigned char);
NROS_NODE_PARAM_UNSIGNED_(unsigned short);
NROS_NODE_PARAM_UNSIGNED_(unsigned int);
NROS_NODE_PARAM_UNSIGNED_(unsigned long);
NROS_NODE_PARAM_UNSIGNED_(unsigned long long);
#undef NROS_NODE_PARAM_UNSIGNED_

/// Does the stored `v` read back into `T` without changing value? The round
/// trip catches every narrowing except same-width sign reinterpretation
/// (`-1` -> `uint64_t` -> `-1`), which the sign test catches.
template <typename T> constexpr bool node_param_fits(int64_t v) {
    return static_cast<int64_t>(static_cast<T>(v)) == v &&
           !(node_param_is_unsigned<T>::value && v < 0);
}
/// Does a caller's `v` reach the `int64_t` slot without changing value? Only
/// an unsigned 64-bit value above INT64_MAX does not.
template <typename T> constexpr bool node_param_widens(T v) {
    return !(node_param_is_unsigned<T>::value && static_cast<int64_t>(v) < 0);
}

/// The store's slot type for a NUMERIC scalar `T` -- what an array of `T`
/// crosses the FFI as. A string array crosses as NUL-terminated text, not as a
/// slot, so a string names no type here: its array forms are separate, more
/// specialized overloads below (`Seq<const char*, N>`, `Seq<FixedString<M>, N>`,
/// `std::vector<std::string>`), which overload resolution prefers to the
/// numeric templates, so those never ask this for a string's slot.
template <int Code> struct node_param_slot_of {};
template <> struct node_param_slot_of<::rclcpp::param_type::BOOL> {
    using type = bool;
};
template <> struct node_param_slot_of<::rclcpp::param_type::INTEGER> {
    using type = int64_t;
};
template <> struct node_param_slot_of<::rclcpp::param_type::DOUBLE> {
    using type = double;
};
template <typename T>
using node_param_slot = typename node_param_slot_of<node_param_type<T>::value>::type;

/// One stored slot value into a caller's `T`, refusing a narrowing that would
/// change the value. Overloaded on the slot type, which every caller passes
/// exactly (an element of a slot-typed buffer), so the set cannot be ambiguous.
template <typename T> inline bool node_param_narrow(int64_t v, T& out) {
    if (!node_param_fits<T>(v)) {
        return false;
    }
    out = static_cast<T>(v);
    return true;
}
template <typename T> inline bool node_param_narrow(double v, T& out) {
    out = static_cast<T>(v);
    return true;
}
template <typename T> inline bool node_param_narrow(bool v, T& out) {
    out = v;
    return true;
}

/// `Result`, for a `T` the table classifies as `Code`; no overload otherwise.
template <typename T, int Code>
using node_param_if_kind =
    typename ::rclcpp::tr::enable_if<node_param_type<T>::value == Code, Result>::type;

// --- declare ----------------------------------------------------------------
//
// Overloads on the SLOT types, then ONE template per numeric kind for every
// other type the table names. Not a template chain with `if constexpr`: this
// header must parse at C++14 (`just check cpp` compiles ~15 probes at
// `-std=c++14`, and PX4 modules build `-std=gnu++14 -Werror`). A slot overload
// is an exact non-template match, so it wins over the template for its own
// type; any other type reaches the template, where it is an exact match too —
// so no call is left to a conversion ranking, and none can be ambiguous on
// either data model.

inline Result node_param_declare(const nros_cpp_node_t* node, const char* name, bool v) {
    return Result(nros_cpp_node_declare_param_bool(node, name, v));
}
inline Result node_param_declare(const nros_cpp_node_t* node, const char* name, int64_t v) {
    return Result(nros_cpp_node_declare_param_integer(node, name, v));
}
inline Result node_param_declare(const nros_cpp_node_t* node, const char* name, double v) {
    return Result(nros_cpp_node_declare_param_double(node, name, v));
}
inline Result node_param_declare(const nros_cpp_node_t* node, const char* name, const char* v) {
    return Result(nros_cpp_node_declare_param_string(node, name, v));
}
/// Any other integer -- `int` (what a ported node writes), `long long` on
/// LP64, `long` on ILP32, `short`, the unsigned types -- widens to the
/// `int64_t` slot.
template <typename T>
inline node_param_if_kind<T, ::rclcpp::param_type::INTEGER>
node_param_declare(const nros_cpp_node_t* node, const char* name, T v) {
    if (!node_param_widens<T>(v)) {
        return Result(NROS_CPP_RET_INVALID_ARGUMENT);
    }
    return Result(nros_cpp_node_declare_param_integer(node, name, static_cast<int64_t>(v)));
}
/// `float` / `long double` go through the `double` slot.
template <typename T>
inline node_param_if_kind<T, ::rclcpp::param_type::DOUBLE>
node_param_declare(const nros_cpp_node_t* node, const char* name, T v) {
    return Result(nros_cpp_node_declare_param_double(node, name, static_cast<double>(v)));
}

// --- get --------------------------------------------------------------------

inline Result node_param_get(const nros_cpp_node_t* node, const char* name, bool& out) {
    return Result(nros_cpp_node_get_param_bool(node, name, &out));
}
inline Result node_param_get(const nros_cpp_node_t* node, const char* name, int64_t& out) {
    return Result(nros_cpp_node_get_param_integer(node, name, &out));
}
inline Result node_param_get(const nros_cpp_node_t* node, const char* name, double& out) {
    return Result(nros_cpp_node_get_param_double(node, name, &out));
}
/// Any other integer reads the `int64_t` slot, then narrows -- refused, with
/// `out` untouched, when the stored value does not fit `T`.
template <typename T>
inline node_param_if_kind<T, ::rclcpp::param_type::INTEGER>
node_param_get(const nros_cpp_node_t* node, const char* name, T& out) {
    int64_t v = 0;
    Result r(nros_cpp_node_get_param_integer(node, name, &v));
    if (!r.ok()) {
        return r;
    }
    if (!node_param_fits<T>(v)) {
        return Result(NROS_CPP_RET_INVALID_ARGUMENT);
    }
    out = static_cast<T>(v);
    return r;
}
template <typename T>
inline node_param_if_kind<T, ::rclcpp::param_type::DOUBLE>
node_param_get(const nros_cpp_node_t* node, const char* name, T& out) {
    double v = 0.0;
    Result r(nros_cpp_node_get_param_double(node, name, &v));
    if (r.ok()) {
        out = static_cast<T>(v);
    }
    return r;
}
/// Read a string parameter into a caller buffer, null-terminated.
inline Result node_param_get(const nros_cpp_node_t* node, const char* name, char* out,
                             ::size_t max_len) {
    return Result(nros_cpp_node_get_param_string(node, name, out, max_len));
}

// --- set --------------------------------------------------------------------
//
// Every one of these routes through `ParameterServer::apply` on the Rust side,
// i.e. through the same read-only / type / range / undeclared rules a remote
// `ros2 param set` gets. A facade that wrote a slot directly would be a second
// answer to "may this set happen", which is the class this wave removes.

inline Result node_param_set(const nros_cpp_node_t* node, const char* name, bool v) {
    return Result(nros_cpp_node_set_param_bool(node, name, v));
}
inline Result node_param_set(const nros_cpp_node_t* node, const char* name, int64_t v) {
    return Result(nros_cpp_node_set_param_integer(node, name, v));
}
inline Result node_param_set(const nros_cpp_node_t* node, const char* name, double v) {
    return Result(nros_cpp_node_set_param_double(node, name, v));
}
inline Result node_param_set(const nros_cpp_node_t* node, const char* name, const char* v) {
    return Result(nros_cpp_node_set_param_string(node, name, v));
}
template <typename T>
inline node_param_if_kind<T, ::rclcpp::param_type::INTEGER>
node_param_set(const nros_cpp_node_t* node, const char* name, T v) {
    if (!node_param_widens<T>(v)) {
        return Result(NROS_CPP_RET_INVALID_ARGUMENT);
    }
    return Result(nros_cpp_node_set_param_integer(node, name, static_cast<int64_t>(v)));
}
template <typename T>
inline node_param_if_kind<T, ::rclcpp::param_type::DOUBLE>
node_param_set(const nros_cpp_node_t* node, const char* name, T v) {
    return Result(nros_cpp_node_set_param_double(node, name, static_cast<double>(v)));
}

// --- has --------------------------------------------------------------------

inline bool node_param_has(const nros_cpp_node_t* node, const char* name) {
    return nros_cpp_node_has_param(node, name);
}

// --- array values, the shared half ------------------------------------------
//
// The three `*_array` FFI entry points, as an overload set on the ELEMENT
// type. Two value types ride on them and they are available in different
// builds, which is why this block sits OUTSIDE `NROS_CPP_STD`:
//
//   * `Seq<T, N>` (`rclcpp/parameter.hpp`) - freestanding, fixed capacity, no
//     heap. This is what `nros::ParameterServer<Cap>` used to
//     serve out of an inline bump pool, moved onto the one store so a
//     sequence parameter is visible to `ros2 param get` like every scalar.
//   * `std::vector<T>` - hosted, below, behind `NROS_CPP_STD`. A ported
//     `declare_parameter<std::vector<double>>` (the vendored ASI weight
//     matrix) is the caller, and the reason the array half of the FFI exists:
//     deleting the C++ store without it would have turned a working weight
//     matrix into a silently defaulted one.
//
// The store OWNS the elements (`heapless::Vec` in its slot), so there is no
// pool to keep alive here and no borrow for the caller to outlive - which is
// what `nros::ParameterServer`'s ~~`seq_pool_`~~ existed to provide and why it
// left with the class. `std::vector<bool>` is absent for the reason it was
// absent before: it has no `data()`. `Seq<bool, N>` is NOT - its storage is a
// plain `bool[N]`, so it has one.

inline nros_cpp_ret_t node_param_declare_array_ffi(const nros_cpp_node_t* node, const char* name,
                                                   const double* d, ::size_t len) {
    return nros_cpp_node_declare_param_double_array(node, name, d, len);
}
inline nros_cpp_ret_t node_param_declare_array_ffi(const nros_cpp_node_t* node, const char* name,
                                                   const int64_t* d, ::size_t len) {
    return nros_cpp_node_declare_param_integer_array(node, name, d, len);
}
inline nros_cpp_ret_t node_param_declare_array_ffi(const nros_cpp_node_t* node, const char* name,
                                                   const bool* d, ::size_t len) {
    return nros_cpp_node_declare_param_bool_array(node, name, d, len);
}

inline nros_cpp_ret_t node_param_get_array_ffi(const nros_cpp_node_t* node, const char* name,
                                               double* out, ::size_t cap, ::size_t* len) {
    return nros_cpp_node_get_param_double_array(node, name, out, cap, len);
}
inline nros_cpp_ret_t node_param_get_array_ffi(const nros_cpp_node_t* node, const char* name,
                                               int64_t* out, ::size_t cap, ::size_t* len) {
    return nros_cpp_node_get_param_integer_array(node, name, out, cap, len);
}
inline nros_cpp_ret_t node_param_get_array_ffi(const nros_cpp_node_t* node, const char* name,
                                               bool* out, ::size_t cap, ::size_t* len) {
    return nros_cpp_node_get_param_bool_array(node, name, out, cap, len);
}

inline nros_cpp_ret_t node_param_set_array_ffi(const nros_cpp_node_t* node, const char* name,
                                               const double* d, ::size_t len) {
    return nros_cpp_node_set_param_double_array(node, name, d, len);
}
inline nros_cpp_ret_t node_param_set_array_ffi(const nros_cpp_node_t* node, const char* name,
                                               const int64_t* d, ::size_t len) {
    return nros_cpp_node_set_param_integer_array(node, name, d, len);
}
inline nros_cpp_ret_t node_param_set_array_ffi(const nros_cpp_node_t* node, const char* name,
                                               const bool* d, ::size_t len) {
    return nros_cpp_node_set_param_bool_array(node, name, d, len);
}

// --- element conversion for the array calls ---------------------
//
// The FFI carries an array as its SLOT type (`bool`, `int64_t`, `double`), and
// `node_param_type` calls `Seq<int, N>` / `std::vector<float>` INTEGER_ARRAY /
// DOUBLE_ARRAY just as it calls their scalars INTEGER / DOUBLE. So an element
// type that is not its slot type converts here, element by element and with
// the scalar rules: a value that would change is refused
// (`NROS_CPP_RET_INVALID_ARGUMENT`), never wrapped. An element type that IS
// its slot type crosses as it is, with no copy.

template <typename S>
using node_param_array_in_fn = nros_cpp_ret_t (*)(const nros_cpp_node_t*, const char*, const S*,
                                                  ::size_t);

/// The elements ARE the slot type: pass them through; `scratch` is unused.
template <typename S>
inline Result node_param_array_in(const nros_cpp_node_t* node, const char* name, const S* d,
                                  ::size_t len, S* /*scratch*/, node_param_array_in_fn<S> fn) {
    return Result(fn(node, name, d, len));
}
/// Any other element type widens into `scratch[len]` first.
template <typename T, typename S>
inline Result node_param_array_in(const nros_cpp_node_t* node, const char* name, const T* d,
                                  ::size_t len, S* scratch, node_param_array_in_fn<S> fn) {
    for (::size_t i = 0; i < len; ++i) {
        if (!node_param_widens<T>(d[i])) {
            return Result(NROS_CPP_RET_INVALID_ARGUMENT);
        }
        scratch[i] = static_cast<S>(d[i]);
    }
    return Result(fn(node, name, scratch, len));
}

// --- Seq<T, N> values --------------------------------------------------------
//
// Freestanding, so no `#ifdef`: this is the array surface a `-nostdinc++`
// node has. `Seq` is a VALUE - the store copies the elements in on declare
// and out on get, and the caller's `Seq` need not outlive either call.

/// Scratch capacity a `Seq<T, N>` needs to cross as its slot type: none when
/// `T` already is it (one element, never touched), `N` otherwise.
template <typename T, ::size_t N> struct node_param_seq_scratch {
    static constexpr ::size_t value =
        ::rclcpp::tr::is_same<T, node_param_slot<T>>::value ? ::size_t(1) : N;
};

template <typename T, ::size_t N>
inline Result node_param_declare(const nros_cpp_node_t* node, const char* name,
                                 const ::rclcpp::Seq<T, N>& v) {
    using S = node_param_slot<T>;
    S scratch[node_param_seq_scratch<T, N>::value];
    return node_param_array_in(
        node, name, v.data(), v.size(), scratch,
        static_cast<node_param_array_in_fn<S>>(&node_param_declare_array_ffi));
}

template <typename T, ::size_t N>
inline Result node_param_set(const nros_cpp_node_t* node, const char* name,
                             const ::rclcpp::Seq<T, N>& v) {
    using S = node_param_slot<T>;
    S scratch[node_param_seq_scratch<T, N>::value];
    return node_param_array_in(node, name, v.data(), v.size(), scratch,
                               static_cast<node_param_array_in_fn<S>>(&node_param_set_array_ffi));
}

/// Read an array parameter into a `Seq<T, N>`.
///
/// A stored array LONGER than `N` is refused (`ErrorCode::Full`) and `out` is
/// left cleared, never truncated: a short weight matrix is a plausible wrong
/// answer rather than a visible failure, which is the same reason the
/// `std::vector` read below asks for the length first. An element that does
/// not fit `T` is refused the same way (`InvalidArgument`, `out` cleared).
template <typename T, ::size_t N>
inline Result node_param_get(const nros_cpp_node_t* node, const char* name,
                             ::rclcpp::Seq<T, N>& out) {
    node_param_slot<T> buf[N];
    ::size_t len = 0;
    Result r(node_param_get_array_ffi(node, name, buf, N, &len));
    out.clear();
    if (!r.ok()) {
        return r;
    }
    for (::size_t i = 0; i < len; ++i) {
        T e = T();
        if (!node_param_narrow(buf[i], e)) {
            out.clear();
            return Result(NROS_CPP_RET_INVALID_ARGUMENT);
        }
        (void)out.push_back(e);
    }
    return r;
}

// --- string arrays ----------------------------------------------------------
//
// A string array crosses the FFI as text, not as a slot: in as `len` borrowed
// NUL-terminated pointers, which the store copies, and out as ONE packed
// buffer, each element followed by its NUL, written by a single read of the
// store. The store bounds the element count (`max_string_array_len`) and each
// element's length (`max_string_value_bytes`) and refuses a value past either
// with `ErrorCode::Full`; nothing is truncated on the way in or out.

inline Result node_param_declare(const nros_cpp_node_t* node, const char* name,
                                 const char* const* data, ::size_t len) {
    return Result(nros_cpp_node_declare_param_string_array(node, name, data, len));
}
inline Result node_param_set(const nros_cpp_node_t* node, const char* name, const char* const* data,
                             ::size_t len) {
    return Result(nros_cpp_node_set_param_string_array(node, name, data, len));
}

/// Declare a string-array parameter from borrowed C strings. The store copies
/// them, so they need only outlive the call.
template <::size_t N>
inline Result node_param_declare(const nros_cpp_node_t* node, const char* name,
                                 const ::rclcpp::Seq<const char*, N>& v) {
    return node_param_declare(node, name, v.data(), v.size());
}
template <::size_t N>
inline Result node_param_set(const nros_cpp_node_t* node, const char* name,
                             const ::rclcpp::Seq<const char*, N>& v) {
    return node_param_set(node, name, v.data(), v.size());
}
/// A `Seq<const char*, N>` cannot be READ into: its pointers would borrow
/// storage nobody owns once the call returns. Read into
/// `Seq<FixedString<M>, N>` instead.
template <::size_t N>
Result node_param_get(const nros_cpp_node_t* node, const char* name,
                      ::rclcpp::Seq<const char*, N>& out) = delete;

/// Declare a string-array parameter from fixed-capacity strings.
template <::size_t M, ::size_t N>
inline Result node_param_declare(const nros_cpp_node_t* node, const char* name,
                                 const ::rclcpp::Seq<::rclcpp::FixedString<M>, N>& v) {
    const char* ptrs[N > 0 ? N : 1];
    for (::size_t i = 0; i < v.size(); ++i) {
        ptrs[i] = v[i].c_str();
    }
    return node_param_declare(node, name, ptrs, v.size());
}
template <::size_t M, ::size_t N>
inline Result node_param_set(const nros_cpp_node_t* node, const char* name,
                             const ::rclcpp::Seq<::rclcpp::FixedString<M>, N>& v) {
    const char* ptrs[N > 0 ? N : 1];
    for (::size_t i = 0; i < v.size(); ++i) {
        ptrs[i] = v[i].c_str();
    }
    return node_param_set(node, name, ptrs, v.size());
}

/// Read a string-array parameter into fixed-capacity strings.
///
/// More than `N` elements, or an element longer than `M - 1` characters, is
/// refused (`ErrorCode::Full`) and `out` is left cleared, never truncated: a
/// dropped plugin name is a plausible wrong answer rather than a visible
/// failure. The packed text is read into a local of `N * M` bytes, which holds
/// every value `out` can.
template <::size_t M, ::size_t N>
inline Result node_param_get(const nros_cpp_node_t* node, const char* name,
                             ::rclcpp::Seq<::rclcpp::FixedString<M>, N>& out) {
    char buf[N * M > 0 ? N * M : 1];
    ::size_t count = 0;
    ::size_t bytes = 0;
    Result r(nros_cpp_node_get_param_string_array(node, name, buf, N * M, &count, &bytes));
    out.clear();
    if (!r.ok()) {
        return r;
    }
    if (count > N) {
        return Result(NROS_CPP_RET_FULL);
    }
    const char* p = buf;
    for (::size_t i = 0; i < count; ++i) {
        ::size_t len = 0;
        while (p[len] != '\0') {
            ++len;
        }
        if (len + 1 > M) {
            out.clear();
            return Result(NROS_CPP_RET_FULL);
        }
        ::rclcpp::FixedString<M> e;
        e = p;
        (void)out.push_back(e);
        p += len + 1;
    }
    return r;
}

#ifdef NROS_CPP_STD // hosted-family: container-interop

// --- std::string values -----------------------------------------------------

inline Result node_param_declare(const nros_cpp_node_t* node, const char* name,
                                 const ::std::string& v) {
    return node_param_declare(node, name, v.c_str());
}
inline Result node_param_set(const nros_cpp_node_t* node, const char* name,
                             const ::std::string& v) {
    return node_param_set(node, name, v.c_str());
}
inline Result node_param_get(const nros_cpp_node_t* node, const char* name, ::std::string& out) {
    char buf[NROS_NODE_PARAM_STRING_BUF];
    buf[0] = '\0';
    Result r = node_param_get(node, name, buf, sizeof(buf));
    if (r.ok()) {
        out.assign(buf);
    }
    return r;
}

// --- std::vector<std::string> values ----------------------------------------
//
// Non-templates, so they win over the `std::vector<T>` forms below, whose
// bodies would ask `node_param_slot` for a string's slot. This is what
// `declare_parameter<std::vector<std::string>>("plugins")` reaches.

/// Borrow `v`'s elements as C strings into `ptrs`. `false` when an element
/// holds a NUL: its C string would be a shorter value than the one written.
inline bool node_param_string_ptrs(const ::std::vector<::std::string>& v,
                                   ::std::vector<const char*>& ptrs) {
    ptrs.clear();
    ptrs.reserve(v.size());
    for (const ::std::string& s : v) {
        if (s.find('\0') != ::std::string::npos) {
            return false;
        }
        ptrs.push_back(s.c_str());
    }
    return true;
}

inline Result node_param_declare(const nros_cpp_node_t* node, const char* name,
                                 const ::std::vector<::std::string>& v) {
    ::std::vector<const char*> ptrs;
    if (!node_param_string_ptrs(v, ptrs)) {
        return Result(NROS_CPP_RET_INVALID_ARGUMENT);
    }
    return node_param_declare(node, name, ptrs.data(), ptrs.size());
}
inline Result node_param_set(const nros_cpp_node_t* node, const char* name,
                             const ::std::vector<::std::string>& v) {
    ::std::vector<const char*> ptrs;
    if (!node_param_string_ptrs(v, ptrs)) {
        return Result(NROS_CPP_RET_INVALID_ARGUMENT);
    }
    return node_param_set(node, name, ptrs.data(), ptrs.size());
}
/// Read a string-array parameter into a `std::vector<std::string>`.
///
/// TWO calls, as the numeric `std::vector` read: the first asks only for the
/// packed size (capacity 0, answered with `Full` and both counts), the second
/// copies the whole value in one read of the store. `out` is replaced only on
/// success.
inline Result node_param_get(const nros_cpp_node_t* node, const char* name,
                             ::std::vector<::std::string>& out) {
    ::size_t count = 0;
    ::size_t bytes = 0;
    nros_cpp_ret_t probe =
        nros_cpp_node_get_param_string_array(node, name, nullptr, 0, &count, &bytes);
    if (probe != NROS_CPP_RET_OK && probe != NROS_CPP_RET_FULL) {
        return Result(probe);
    }
    ::std::unique_ptr<char[]> buf(new char[bytes + 1]);
    nros_cpp_ret_t r =
        nros_cpp_node_get_param_string_array(node, name, buf.get(), bytes, &count, &bytes);
    if (r != NROS_CPP_RET_OK) {
        return Result(r);
    }
    ::std::vector<::std::string> values;
    values.reserve(count);
    const char* p = buf.get();
    for (::size_t i = 0; i < count; ++i) {
        values.emplace_back(p);
        p += values.back().size() + 1;
    }
    out.swap(values);
    return Result(r);
}

template <typename T>
inline Result node_param_declare(const nros_cpp_node_t* node, const char* name,
                                 const ::std::vector<T>& v) {
    using S = node_param_slot<T>;
    ::std::vector<S> scratch(::rclcpp::tr::is_same<T, S>::value ? 0 : v.size());
    return node_param_array_in(
        node, name, v.data(), v.size(), scratch.data(),
        static_cast<node_param_array_in_fn<S>>(&node_param_declare_array_ffi));
}

/// Set a declared array parameter from a `std::vector<T>`.
///
/// The hosted twin of the `Seq` setter. It was missing with
/// the rest of the array setters, so `set_parameter<std::vector<double>>` did
/// not compile while `declare_parameter<std::vector<double>>` did: an ASI
/// weight matrix could be declared and never updated.
template <typename T>
inline Result node_param_set(const nros_cpp_node_t* node, const char* name,
                             const ::std::vector<T>& v) {
    using S = node_param_slot<T>;
    ::std::vector<S> scratch(::rclcpp::tr::is_same<T, S>::value ? 0 : v.size());
    return node_param_array_in(node, name, v.data(), v.size(), scratch.data(),
                               static_cast<node_param_array_in_fn<S>>(&node_param_set_array_ffi));
}

/// Read an array parameter into a `std::vector<T>`.
///
/// TWO calls, deliberately: the first asks only for the LENGTH (capacity 0,
/// which the FFI answers with `Full` and the count), the second copies. The
/// alternative — a fixed guess at the capacity — is how a longer-than-expected
/// array comes back truncated, and a truncated weight matrix is a plausible
/// wrong answer rather than a visible failure.
///
/// An element type that is not its slot type (`std::vector<int>`) reads into a
/// slot-typed vector and narrows each element, refusing one that does not fit
/// (`InvalidArgument`, `out` untouched).
template <typename S>
inline Result node_param_get_vector(const nros_cpp_node_t* node, const char* name,
                                    ::std::vector<S>& out, ::rclcpp::tr::true_type /*T is S*/) {
    ::size_t len = 0;
    nros_cpp_ret_t probe = node_param_get_array_ffi(node, name, static_cast<S*>(nullptr), 0, &len);
    if (probe != NROS_CPP_RET_OK && probe != NROS_CPP_RET_FULL) {
        return Result(probe);
    }
    out.assign(len, S());
    if (len == 0) {
        return Result(NROS_CPP_RET_OK);
    }
    return Result(node_param_get_array_ffi(node, name, out.data(), out.size(), &len));
}
template <typename T>
inline Result node_param_get_vector(const nros_cpp_node_t* node, const char* name,
                                    ::std::vector<T>& out, ::rclcpp::tr::false_type /*T is S*/) {
    ::std::vector<node_param_slot<T>> slots;
    Result r = node_param_get_vector(node, name, slots, ::rclcpp::tr::true_type());
    if (!r.ok()) {
        return r;
    }
    ::std::vector<T> converted(slots.size(), T());
    for (::size_t i = 0; i < slots.size(); ++i) {
        if (!node_param_narrow(slots[i], converted[i])) {
            return Result(NROS_CPP_RET_INVALID_ARGUMENT);
        }
    }
    out.swap(converted);
    return r;
}
template <typename T>
inline Result node_param_get(const nros_cpp_node_t* node, const char* name, ::std::vector<T>& out) {
    return node_param_get_vector(
        node, name, out,
        ::rclcpp::tr::integral_constant<bool,
                                        ::rclcpp::tr::is_same<T, node_param_slot<T>>::value>());
}

// --- std::vector<bool> ------------------------------------------
//
// `std::vector<bool>` is a bit-packed specialization with no `data()`, so the
// templates above did not compile for it: `declare_parameter<std::vector<bool>>`
// was an error inside this header. These cross through a contiguous `bool`
// copy. Non-templates, so they win over the `std::vector<T>` forms.

inline Result node_param_declare(const nros_cpp_node_t* node, const char* name,
                                 const ::std::vector<bool>& v) {
    ::std::unique_ptr<bool[]> flat(new bool[v.size() + 1]);
    for (::size_t i = 0; i < v.size(); ++i) {
        flat[i] = v[i];
    }
    return Result(node_param_declare_array_ffi(node, name, flat.get(), v.size()));
}
inline Result node_param_set(const nros_cpp_node_t* node, const char* name,
                             const ::std::vector<bool>& v) {
    ::std::unique_ptr<bool[]> flat(new bool[v.size() + 1]);
    for (::size_t i = 0; i < v.size(); ++i) {
        flat[i] = v[i];
    }
    return Result(node_param_set_array_ffi(node, name, flat.get(), v.size()));
}
inline Result node_param_get(const nros_cpp_node_t* node, const char* name,
                             ::std::vector<bool>& out) {
    ::size_t len = 0;
    nros_cpp_ret_t probe =
        node_param_get_array_ffi(node, name, static_cast<bool*>(nullptr), 0, &len);
    if (probe != NROS_CPP_RET_OK && probe != NROS_CPP_RET_FULL) {
        return Result(probe);
    }
    ::std::unique_ptr<bool[]> flat(new bool[len + 1]);
    nros_cpp_ret_t r = node_param_get_array_ffi(node, name, flat.get(), len, &len);
    if (r == NROS_CPP_RET_OK) {
        out.assign(flat.get(), flat.get() + len);
    }
    return Result(r);
}

#endif // NROS_CPP_STD

// --- descriptors, undeclare, listing and the on-set hook ----
//
// Forwarders onto the same one store. TEXT crosses the FFI as a borrowed
// `const char*` in and a caller-owned `char*` out; there is no descriptor
// STRUCT, because one would either carry a pointer into the store or an inline
// buffer, and the second would make `NROS_PARAMS_MAX_DESCRIPTION_BYTES` a layout
// (`check-cpp-capability-layout`: a probe may gate a METHOD, never a `sizeof`).
// Nothing below declares a member of anything.

inline Result node_param_add_description(const nros_cpp_node_t* node, const char* name,
                                         const char* description,
                                         const char* additional_constraints) {
    return Result(
        nros_cpp_node_add_param_description(node, name, description, additional_constraints));
}

inline Result node_param_set_read_only(const nros_cpp_node_t* node, const char* name,
                                       bool read_only) {
    return Result(nros_cpp_node_set_param_read_only(node, name, read_only));
}

inline Result node_param_add_range(const nros_cpp_node_t* node, const char* name, int64_t from,
                                   int64_t to, int64_t step) {
    return Result(nros_cpp_node_add_param_constraint_integer(node, name, from, to, step));
}

inline Result node_param_add_range(const nros_cpp_node_t* node, const char* name, double from,
                                   double to, double step) {
    return Result(nros_cpp_node_add_param_constraint_double(node, name, from, to, step));
}

inline Result node_param_undeclare(const nros_cpp_node_t* node, const char* name) {
    return Result(nros_cpp_node_undeclare_param(node, name));
}

inline Result node_param_get_type(const nros_cpp_node_t* node, const char* name, int32_t& out) {
    return Result(nros_cpp_node_get_param_type(node, name, &out));
}

inline Result node_param_describe(const nros_cpp_node_t* node, const char* name,
                                  char* out_description, ::size_t description_len,
                                  char* out_constraints, ::size_t constraints_len,
                                  bool* out_read_only, int32_t* out_type) {
    return Result(nros_cpp_node_describe_param(node, name, out_description, description_len,
                                               out_constraints, constraints_len, out_read_only,
                                               out_type));
}

inline Result node_param_get_range(const nros_cpp_node_t* node, const char* name, int64_t* from,
                                   int64_t* to, int64_t* step) {
    return Result(nros_cpp_node_get_param_integer_range(node, name, from, to, step));
}

inline Result node_param_get_range(const nros_cpp_node_t* node, const char* name, double* from,
                                   double* to, double* step) {
    return Result(nros_cpp_node_get_param_double_range(node, name, from, to, step));
}

inline Result node_param_list(const nros_cpp_node_t* node, const char* prefix, char* out_names,
                              ::size_t name_stride, ::size_t max_names, ::size_t* out_count) {
    return Result(
        nros_cpp_node_list_params(node, prefix, out_names, name_stride, max_names, out_count));
}

} // namespace detail
} // namespace rclcpp

namespace rclcpp {

/// `rclcpp::ParameterType` — the `rcl_interfaces/msg/ParameterType` codes,
/// under upstream's own name and with upstream's own enumerator spellings.
///
/// C had `rclc_parameter_type_t` and Rust had
/// `ParameterType`, both mirroring the same message, and C++ named neither, so
/// a ported file that wrote `rclcpp::ParameterType::PARAMETER_DOUBLE` did not
/// compile and no C++ accessor could have returned one.
///
/// An `enum` and not an `enum class`, matching upstream: rclcpp's is a plain
/// enum whose enumerators carry the `PARAMETER_` prefix, so
/// `rclcpp::ParameterType::PARAMETER_DOUBLE` and the bare
/// `rclcpp::PARAMETER_DOUBLE` both resolve there, and both resolve here.
/// The values are `rclcpp::param_type`'s, which is where the codes live; this
/// enum NAMES them rather than restating them, so the two cannot drift.
enum ParameterType {
    PARAMETER_NOT_SET = 0,
    PARAMETER_BOOL = ::rclcpp::param_type::BOOL,
    PARAMETER_INTEGER = ::rclcpp::param_type::INTEGER,
    PARAMETER_DOUBLE = ::rclcpp::param_type::DOUBLE,
    PARAMETER_STRING = ::rclcpp::param_type::STRING,
    PARAMETER_BYTE_ARRAY = ::rclcpp::param_type::BYTE_ARRAY,
    PARAMETER_BOOL_ARRAY = ::rclcpp::param_type::BOOL_ARRAY,
    PARAMETER_INTEGER_ARRAY = ::rclcpp::param_type::INTEGER_ARRAY,
    PARAMETER_DOUBLE_ARRAY = ::rclcpp::param_type::DOUBLE_ARRAY,
    PARAMETER_STRING_ARRAY = ::rclcpp::param_type::STRING_ARRAY,
};

/// The proposed write an on-set-parameters callback sees.
///
/// rclcpp hands the callback a `std::vector<rclcpp::Parameter>` and takes a
/// `rcl_interfaces::msg::SetParametersResult` back. Neither type exists here —
/// both are generated messages, and the vector needs an allocator — so the
/// callback sees ONE write at a time as scalars, and answers with a `bool`
/// whose `false` is upstream's `successful = false`.
using ParameterWrite = ::nros_cpp_param_write_t;

/// `bool (*)(const ParameterWrite*, void* context)`. A plain function pointer
/// with a context, not a `std::function`: there is no allocator to hold a
/// closure, and the freestanding lane has no `<functional>`.
using OnSetParametersCallbackType = ::nros_cpp_param_callback_t;

/// `rclcpp::ParameterDescriptor` — a parameter's metadata, as a value a
/// freestanding C++ TU can build and read.
///
/// Upstream's is `rcl_interfaces::msg::ParameterDescriptor`, a generated
/// message whose strings own their storage. Ours BORROWS its text: the
/// pointers are read during the call that consumes the descriptor (the store
/// copies into its own slot) and never retained, so a descriptor can be a
/// string-literal aggregate on the stack with no allocator anywhere.
///
/// Reading one back needs the mirror of that: `Node::describe_parameter` takes
/// a caller-owned text buffer and points the two `const char*` at it. There is
/// no way around it — a returned descriptor that owned its strings would need
/// the allocator this type exists to avoid.
struct ParameterDescriptor {
    /// Human-readable description; NULL or "" for none.
    const char* description;
    /// Free-text extra constraints, which `ros2 param describe` prints.
    const char* additional_constraints;
    /// Refuse every write after the declaration.
    bool read_only;
    /// A range applies. `integer_range` picks which of the two below is read,
    /// from the parameter's own type.
    bool has_range;
    /// The range bounds, read as integers for an integer parameter and as
    /// doubles for a double one. Two representations rather than a union
    /// because a union in a freestanding aggregate cannot have a default
    /// member initialiser at C++14, and this type must be brace-initialisable.
    int64_t integer_from, integer_to, integer_step;
    /// @see integer_from
    double double_from, double_to, double_step;
};

/// A `ParameterDescriptor` with nothing set — the C++14-friendly way to build
/// one field at a time (`auto d = rclcpp::parameter_descriptor(); d.read_only
/// = true;`), since designated initialisers are C++20.
inline ParameterDescriptor parameter_descriptor() {
    ParameterDescriptor d = {nullptr, nullptr, false, false, 0, 0, 0, 0.0, 0.0, 0.0};
    return d;
}

/// The token the token form of `add_on_set_parameters_callback` writes and
/// `remove_on_set_parameters_callback(token)` takes.
///
/// rclcpp returns an owning `OnSetParametersCallbackHandle` shared_ptr whose
/// destruction unregisters; the hosted overload here does too
/// (`node_interfaces::OnSetParametersCallbackHandle`). The token form has no
/// allocator, so there is nothing to own: this is a plain slot id and
/// unregistering is explicit. A nano-ros name: `rclcpp::ParameterCallbackHandle`
/// is upstream's `ParameterEventHandler` handle.
using OnSetParametersCallbackToken = uint16_t;

} // namespace rclcpp

namespace rclcpp {
namespace detail {

inline Result node_param_add_on_set_callback(const nros_cpp_node_t* node,
                                             ::rclcpp::OnSetParametersCallbackType callback,
                                             void* context,
                                             ::rclcpp::OnSetParametersCallbackToken* out_handle) {
    return Result(nros_cpp_node_add_on_set_params_callback(node, callback, context, out_handle));
}

inline Result node_param_remove_on_set_callback(const nros_cpp_node_t* node,
                                                ::rclcpp::OnSetParametersCallbackToken handle) {
    return Result(nros_cpp_node_remove_on_set_params_callback(node, handle));
}

/// Each `-p` / `--params-file` override that applies to `node`,
/// handed to `callback` as a write; `out_count` may be NULL.
inline Result node_param_list_overrides(const nros_cpp_node_t* node,
                                        ::rclcpp::OnSetParametersCallbackType callback,
                                        void* context, ::size_t* out_count) {
    return Result(nros_cpp_node_list_param_overrides(node, callback, context, out_count));
}

inline Result node_params_set_atomically(const nros_cpp_node_t* node,
                                         const ::rclcpp::ParameterWrite* writes, ::size_t count) {
    return Result(nros_cpp_node_set_params_atomically(node, writes, count));
}

/// Attach a whole `ParameterDescriptor` to an ALREADY-DECLARED parameter.
///
/// Three FFI calls rather than a descriptor-carrying declare, deliberately:
/// the store's own verbs are rclc's post-declare mutators, so this is
/// composition rather than a fifth declare entry point per type. The executor
/// is single-threaded on every platform we ship, so nothing can observe the
/// parameter between the declare and these calls; on a platform where that
/// stopped being true, a descriptor-carrying declare would be the fix.
///
/// The first failing step wins, and the ones after it are not attempted —
/// a descriptor half applied is worse than one not applied.
inline Result node_param_apply_descriptor(const nros_cpp_node_t* node, const char* name,
                                          const ::rclcpp::ParameterDescriptor& d, int param_type) {
    Result r = node_param_add_description(node, name, d.description, d.additional_constraints);
    if (!r.ok()) {
        return r;
    }
    if (d.has_range) {
        r = (param_type == ::rclcpp::param_type::INTEGER)
                ? node_param_add_range(node, name, d.integer_from, d.integer_to, d.integer_step)
                : node_param_add_range(node, name, d.double_from, d.double_to, d.double_step);
        if (!r.ok()) {
            return r;
        }
    }
    // read_only LAST: it is the one flag that would refuse the writes above if
    // it were set first, which is the ordering bug this comment exists to
    // prevent someone re-introducing.
    if (d.read_only) {
        r = node_param_set_read_only(node, name, true);
    }
    return r;
}

/// The array code for a scalar code: `std::vector<T>` declares the array of
/// whatever `T` declares.
constexpr int node_param_array_type(int scalar) {
    return (scalar == ::rclcpp::param_type::BOOL)      ? ::rclcpp::param_type::BOOL_ARRAY
           : (scalar == ::rclcpp::param_type::INTEGER) ? ::rclcpp::param_type::INTEGER_ARRAY
           : (scalar == ::rclcpp::param_type::DOUBLE)  ? ::rclcpp::param_type::DOUBLE_ARRAY
                                                       : ::rclcpp::param_type::STRING_ARRAY;
}
template <typename T, ::size_t N> struct node_param_type<::rclcpp::Seq<T, N>> {
    static constexpr int value = node_param_array_type(node_param_type<T>::value);
};
#ifdef NROS_CPP_STD // hosted-family: container-interop
template <typename T, typename A> struct node_param_type<::std::vector<T, A>> {
    static constexpr int value = node_param_array_type(node_param_type<T>::value);
};
#endif

} // namespace detail
} // namespace rclcpp

#endif // NROS_RCLCPP_NODE_PARAMETERS_HPP
