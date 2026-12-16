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

    /// Default constructor — empty sequence.
    FixedSequence() : size_(0), data{} {}

    /// Append an element. Returns false if the sequence is full.
    bool push_back(const T& val) {
        if (size_ >= N) return false;
        data[size_++] = val;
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
