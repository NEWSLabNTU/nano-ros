// nros-cpp: FixedSequence — fixed-capacity sequence container
// Freestanding C++14 — no exceptions, no STL required
//
// Memory layout is repr(C) compatible: identical to { uint32_t size; T data[N]; }.
// Used by codegen-generated message structs for sequence fields.

/**
 * @file fixed_sequence.hpp
 * @ingroup grp_support
 * @brief `rclcpp::FixedSequence<T,N>` — fixed-capacity sequence container.
 */

#ifndef NROS_RCLCPP_FIXED_SEQUENCE_HPP
#define NROS_RCLCPP_FIXED_SEQUENCE_HPP

#include <cstddef>
#include <cstdint>

namespace rclcpp {

/// Fixed-capacity sequence container.
///
/// Wraps a `uint32_t size` + `T data[N]` pair with push/access methods.
/// Memory layout is identical to `struct { uint32_t size; T data[N]; }`,
/// so the type is C-ABI compatible with the runtime.
///
/// Usage:
/// ```cpp
/// rclcpp::FixedSequence<int32_t, 64> values;
/// values.push_back(42);
/// values.push_back(7);
/// for (uint32_t i = 0; i < values.length(); ++i) {
///     printf("values[%u] = %d\n", i, values[i]);
/// }
/// ```
template <typename T, size_t N> struct FixedSequence {
    uint32_t size_;
    T data[N];

    /// `std::vector`'s member types, which ported code names
    /// (`decltype(msg.points)::value_type`).
    using value_type = T;
    using size_type = size_t;
    using difference_type = ptrdiff_t;
    using reference = T&;
    using const_reference = const T&;
    using pointer = T*;
    using const_pointer = const T*;
    using iterator = T*;
    using const_iterator = const T*;

    /// Default constructor — empty sequence.
    FixedSequence() : size_(0), data{} {}

    /// Append an element. Returns false if the sequence is full.
    bool push_back(const T& val) {
        if (size_ >= N) return false;
        data[size_++] = val;
        return true;
    }
    /// Append by move (`push_back(T&&)`); refused past the capacity as above.
    bool push_back(T&& val) {
        if (size_ >= N) return false;
        data[size_++] = static_cast<T&&>(val);
        return true;
    }

    /// Access element by index (no bounds check).
    T& operator[](size_t i) { return data[i]; }
    const T& operator[](size_t i) const { return data[i]; }

    /// Current number of elements.
    uint32_t length() const { return size_; }

    /// `std::vector::size()`, the spelling ported code reads
    /// (`if (msg.items.size() == 0)`). The element count is the `size_` member,
    /// whose position in the struct is the C layout the runtime shares.
    size_t size() const { return static_cast<size_t>(size_); }
    /// `std::vector::empty()`.
    bool empty() const { return size_ == 0; }
    /// `std::vector::at(i)`: bounds-checked. Upstream throws
    /// `std::out_of_range`; with no exceptions here an out-of-range index
    /// stops the program at the call (a trap), never reads past the end.
    T& at(size_t i) {
        if (i >= size_) __builtin_trap();
        return data[i];
    }
    const T& at(size_t i) const {
        if (i >= size_) __builtin_trap();
        return data[i];
    }
    /// `std::vector::front()` / `back()`, checked as `at()` is: on an empty
    /// sequence they trap rather than read an element that is not there.
    T& front() { return at(0); }
    const T& front() const { return at(0); }
    T& back() { return at(size_ - 1); }
    const T& back() const { return at(size_ - 1); }
    /// `std::vector::clear()`: no elements; the storage is inline, so nothing is freed and
    /// `max_size()` is unchanged.
    void clear() { size_ = 0; }

    /// Upstream's bounded-sequence `resize(n)` (Nav2 writes
    /// `descriptor.floating_point_range.resize(1)`). New elements are
    /// value-initialized. A length past the capacity is refused: the sequence
    /// is unchanged and the answer is `false`, where rosidl's `BoundedVector`
    /// throws `std::length_error`.
    bool resize(size_t n) {
        if (n > N) return false;
        for (size_t i = size_; i < n; ++i)
            data[i] = T();
        size_ = static_cast<uint32_t>(n);
        return true;
    }

    /// `std::vector::emplace_back(args...)`: constructs the new
    /// last element from `args` and returns a reference to it, as upstream
    /// does from C++17. Past the capacity there is no element to return:
    /// upstream's bounded vector throws `std::length_error`, and with no
    /// exceptions here the call traps, as `at()` does. A caller that must not
    /// stop checks `size() < max_size()` first, or uses `push_back`, which
    /// answers `false` instead.
    template <typename... Args> T& emplace_back(Args&&... args) {
        if (size_ >= N) __builtin_trap();
        data[size_] = T(static_cast<Args&&>(args)...);
        return data[size_++];
    }

    /// `std::vector::reserve(n)`. The storage is inline and
    /// already holds `N` elements, so nothing is allocated: up to `N` this
    /// does nothing and answers `true`. Past `N` it is refused, the sequence is
    /// unchanged and the answer is `false`, as for `resize` (rosidl's bounded
    /// vector throws `std::length_error`).
    bool reserve(size_t n) const { return n <= N; }

    /// `std::vector::capacity()`: the inline capacity, `N`.
    static constexpr size_t capacity() { return N; }

    /// Maximum capacity.
    static constexpr size_t max_size() { return N; }

    /// Iterator support.
    T* begin() { return data; }
    T* end() { return data + size_; }
    const T* begin() const { return data; }
    const T* end() const { return data + size_; }
};

} // namespace rclcpp

#endif // NROS_RCLCPP_FIXED_SEQUENCE_HPP
