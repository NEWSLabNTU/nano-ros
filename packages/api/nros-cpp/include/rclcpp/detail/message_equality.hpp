// nros-cpp: field-wise equality for generated messages
// Freestanding C++ — no STL

/**
 * @file message_equality.hpp
 * @brief `rclcpp::detail::msg_field_eq` — what a generated message's
 *        `operator==` compares each field with.
 *
 * rosidl's generated C++ messages have `operator==` / `operator!=`, and ported
 * code compares them (Nav2's velocity smoother:
 * `last_cmd_.twist == geometry_msgs::msg::Twist()`). A nano-ros message's
 * fields are primitives, nested messages, C arrays, and the four containers
 * below. Each overload compares by VALUE (length, then elements), so two
 * containers holding the same text or elements are equal however much
 * capacity each has. Floating-point fields compare with `==`, as rosidl's do.
 */

#ifndef NROS_RCLCPP_DETAIL_MESSAGE_EQUALITY_HPP
#define NROS_RCLCPP_DETAIL_MESSAGE_EQUALITY_HPP

#include <stddef.h>

#include "rclcpp/fixed_sequence.hpp"
#include "rclcpp/fixed_string.hpp"
#include "rclcpp/heap_sequence.hpp"
#include "rclcpp/heap_string.hpp"
#include "rclcpp/msg_array.hpp"

namespace rclcpp {
namespace detail {

template <typename T> inline bool msg_field_eq(const T& a, const T& b);
template <typename T, size_t N>
inline bool msg_field_eq(const msg_array<T, N>& a, const msg_array<T, N>& b);
template <typename T, size_t N> inline bool msg_field_eq(const T (&a)[N], const T (&b)[N]);
template <size_t N> inline bool msg_field_eq(const FixedString<N>& a, const FixedString<N>& b);
inline bool msg_field_eq(const HeapString& a, const HeapString& b);
template <typename T, size_t N>
inline bool msg_field_eq(const FixedSequence<T, N>& a, const FixedSequence<T, N>& b);
template <typename T> inline bool msg_field_eq(const HeapSequence<T>& a, const HeapSequence<T>& b);

inline bool msg_text_eq(const char* a, size_t na, const char* b, size_t nb) {
    if (na != nb) return false;
    for (size_t i = 0; i < na; ++i)
        if (a[i] != b[i]) return false;
    return true;
}

/// A primitive or a nested message (whose own generated `operator==` this
/// reaches).
///
/// A float field compares with `==`, as upstream's generated `operator==`
/// does (NaN unequal to itself). The pragma is for builds that refuse that
/// spelling: PX4 compiles every module `-Werror -Wfloat-equal`, so without it
/// any PX4 module whose messages carry a float fails.
#if defined(__GNUC__) || defined(__clang__)
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wfloat-equal"
#endif
template <typename T> inline bool msg_field_eq(const T& a, const T& b) {
    return a == b;
}
#if defined(__GNUC__) || defined(__clang__)
#pragma GCC diagnostic pop
#endif
/// A fixed-size array field. Element-wise, so a float element
/// keeps upstream's `==` and a string element compares by text. Every array
/// field of a generated message reaches this from its `operator==`, which is
/// also where its layout against the Rust mirror's `[T; N]` is checked.
// A tree generated before codegen version 24 spells an array
// field `T name[N]`. Without this overload its `operator==` would take the
// generic one above and compare the arrays' addresses.
template <typename T, size_t N> inline bool msg_field_eq(const T (&a)[N], const T (&b)[N]) {
    for (size_t i = 0; i < N; ++i)
        if (!msg_field_eq(a[i], b[i])) return false;
    return true;
}
template <typename T, size_t N>
inline bool msg_field_eq(const msg_array<T, N>& a, const msg_array<T, N>& b) {
    static_assert(msg_array_layout_check<T, N>::value, "msg_array layout");
    for (size_t i = 0; i < N; ++i)
        if (!msg_field_eq(a[i], b[i])) return false;
    return true;
}
template <size_t N> inline bool msg_field_eq(const FixedString<N>& a, const FixedString<N>& b) {
    return msg_text_eq(a.c_str(), a.length(), b.c_str(), b.length());
}
inline bool msg_field_eq(const HeapString& a, const HeapString& b) {
    return msg_text_eq(a.c_str(), a.length(), b.c_str(), b.length());
}
template <typename T, size_t N>
inline bool msg_field_eq(const FixedSequence<T, N>& a, const FixedSequence<T, N>& b) {
    if (a.length() != b.length()) return false;
    for (size_t i = 0; i < a.length(); ++i)
        if (!msg_field_eq(a[i], b[i])) return false;
    return true;
}
template <typename T> inline bool msg_field_eq(const HeapSequence<T>& a, const HeapSequence<T>& b) {
    if (a.length() != b.length()) return false;
    for (size_t i = 0; i < a.length(); ++i)
        if (!msg_field_eq(a[i], b[i])) return false;
    return true;
}

} // namespace detail
} // namespace rclcpp

#endif // NROS_RCLCPP_DETAIL_MESSAGE_EQUALITY_HPP
