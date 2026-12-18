// nros-cpp: msg_array — the type of a generated message's fixed-size array field
// Freestanding C++14 — `<array>` only on the porting surface (`NROS_CPP_STD`)

/**
 * @file msg_array.hpp
 * @ingroup grp_support
 * @brief `rclcpp::msg_array<T, N>` — a message's fixed-size array field.
 *
 * rosidl spells a fixed-size array field `std::array<T, N>`, and ported code
 * uses it as one: `msg.covariance.size()`, `std::fill(m.k.begin(), m.k.end(), 0)`,
 * `pose.covariance = other;`, a function taking `std::array<double, 36>&`.
 * Generated messages here used to spell it `T name[N]`, which has none of
 * that.
 *
 * On the porting surface, the one a ported file asks for with `NROS_CPP_STD`
 * (see `detail/std_detect.hpp`), `msg_array<T, N>` IS `std::array<T, N>`, so
 * every upstream spelling compiles. Elsewhere a freestanding build has no
 * `<array>`, and `msg_array` is an aggregate with the same members
 * `std::array` has and the same layout, `T[N]`: one spelling in the generated
 * header, one API on both surfaces.
 *
 * Layout: the Rust FFI mirror of a message declares the field `[T; N]`. Both
 * forms hold exactly `T[N]` with nothing before or after it, which the
 * `static_assert`s below check, so the C++ struct and its mirror agree on
 * every offset.
 *
 * Like `std::array`, it does not decay to a pointer: `memcpy(msg.key, ...)`
 * is written `memcpy(msg.key.data(), ...)`, as upstream code writes it.
 */

#ifndef NROS_RCLCPP_MSG_ARRAY_HPP
#define NROS_RCLCPP_MSG_ARRAY_HPP

#include <cstddef>

#include "rclcpp/detail/std_detect.hpp"

#if defined(NROS_CPP_STD) // hosted-family: array-interop
#include <array>
#endif

namespace rclcpp {

#if defined(NROS_CPP_STD) // hosted-family: array-interop

template <typename T, size_t N> using msg_array = ::std::array<T, N>;

#else

/// The freestanding form: an aggregate with `std::array`'s members.
template <typename T, size_t N> struct msg_array {
    T elems_[N];

    using value_type = T;
    using size_type = size_t;
    using difference_type = ptrdiff_t;
    using reference = T&;
    using const_reference = const T&;
    using pointer = T*;
    using const_pointer = const T*;
    using iterator = T*;
    using const_iterator = const T*;

    /// No bounds check, as `std::array::operator[]`.
    T& operator[](size_t i) { return elems_[i]; }
    const T& operator[](size_t i) const { return elems_[i]; }
    /// Bounds-checked. `std::array::at` throws `std::out_of_range`; with no
    /// exceptions here an out-of-range index traps at the call.
    T& at(size_t i) {
        if (i >= N) __builtin_trap();
        return elems_[i];
    }
    const T& at(size_t i) const {
        if (i >= N) __builtin_trap();
        return elems_[i];
    }
    T& front() { return elems_[0]; }
    const T& front() const { return elems_[0]; }
    T& back() { return elems_[N - 1]; }
    const T& back() const { return elems_[N - 1]; }
    T* data() { return elems_; }
    const T* data() const { return elems_; }

    T* begin() { return elems_; }
    T* end() { return elems_ + N; }
    const T* begin() const { return elems_; }
    const T* end() const { return elems_ + N; }
    const T* cbegin() const { return elems_; }
    const T* cend() const { return elems_ + N; }

    static constexpr size_t size() { return N; }
    static constexpr size_t max_size() { return N; }
    static constexpr bool empty() { return N == 0; }

    void fill(const T& value) {
        for (size_t i = 0; i < N; ++i)
            elems_[i] = value;
    }
};

#endif

namespace detail {
/// The layout the Rust FFI mirror (`[T; N]`) relies on.
template <typename T, size_t N> struct msg_array_layout_check {
    static_assert(sizeof(msg_array<T, N>) == sizeof(T[N]),
                  "rclcpp::msg_array<T, N> must hold exactly T[N]");
    static_assert(alignof(msg_array<T, N>) == alignof(T),
                  "rclcpp::msg_array<T, N> must align as T");
    static constexpr bool value = true;
};
} // namespace detail

} // namespace rclcpp

#endif // NROS_RCLCPP_MSG_ARRAY_HPP
