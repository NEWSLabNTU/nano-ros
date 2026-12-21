// nros-cpp: the shared publisher handle
// Freestanding C++ — no exceptions, no STL required

/**
 * @file shared_publisher.hpp
 * @ingroup grp_support
 * @brief `rclcpp::SharedPublisher<T>` — what a publisher's `X::SharedPtr` is.
 */

#ifndef NROS_RCLCPP_SHARED_PUBLISHER_HPP
#define NROS_RCLCPP_SHARED_PUBLISHER_HPP

#include <stddef.h>
#include <stdint.h>

#include "rclcpp/detail/config.hpp"
#include "rclcpp/detail/nros_cpp_ffi.h"
#include "rclcpp/detail/traits.hpp"

// Placement new without `<new>`, which a freestanding libcpp may not have.
// The tag type keeps it from colliding with the standard placement form.
namespace rclcpp {
namespace detail {
struct PublisherBlockTag {};
} // namespace detail
} // namespace rclcpp
inline void* operator new(size_t, void* p, ::rclcpp::detail::PublisherBlockTag) noexcept {
    return p;
}
inline void operator delete(void*, void*, ::rclcpp::detail::PublisherBlockTag) noexcept {}

namespace rclcpp {

/// A copyable, reference-counted handle to one publisher, as upstream's
/// `std::shared_ptr<rclcpp::Publisher<M>>` is.
///
/// Ported code copies a publisher handle into a helper that publishes for it
/// (Autoware's `TimeKeeper`), so the handle copies: every copy refers to the
/// SAME publisher, `use_count()` says how many there are, and the publisher is
/// destroyed when the last one goes. The count is atomic, so copies may be
/// made and dropped from several threads at once. The publisher itself is not
/// made thread-safe by this: publishing from two threads is as safe as the
/// backend's publish, the same as upstream.
///
/// WHERE THE PUBLISHER LIVES. In a block the runtime hands out: a heap
/// allocation on the native host, and on every other target a slot of a static
/// pool sized from the image's declared publisher count
/// (`[image.<id>.knobs.entity] max_publishers`, or the count the build derives
/// from its declarations). No heap is used there, the pool is visible to
/// `mem-report`, and creating more publishers than the image declares fails:
/// the handle is empty and `create_publisher` stops the program with a message
/// naming the setting, the same as any other failed creation. The out-ref
/// `Node::create_publisher(Publisher<M>&, ...)` uses no block at all.
///
/// HOW IT DIFFERS FROM `std::shared_ptr`. No `weak_ptr`, no aliasing
/// constructor, no custom deleter, and it holds only publishers.
/// Dereferencing an empty handle is undefined, as upstream.
template <typename T> class SharedPublisher {
    static_assert(tr::is_same<T, typename tr::remove_const<T>::type>::value,
                  "rclcpp::SharedPublisher<const T>: X::ConstSharedPtr is X::SharedPtr; for a "
                  "const view take a `const SharedPtr&`.");

  public:
    using element_type = T;

    SharedPublisher() : block_(nullptr), obj_(nullptr) {}
    /// Empty, spelled the way a ported file spells it.
    SharedPublisher(decltype(nullptr)) : block_(nullptr), obj_(nullptr) {}

    /// Move `v` into a new block. Empty when no block is available (the
    /// static pool is full, which the runtime reports once).
    explicit SharedPublisher(T&& v) : block_(nullptr), obj_(nullptr) {
        static_assert(sizeof(T) <= NROS_CPP_PUBLISHER_STORAGE_SIZE + NROS_CPP_PUBLISHER_BLOCK_EXTRA,
                      "a publisher object no longer fits a shared publisher block: raise "
                      "NROS_CPP_PUBLISHER_BLOCK_EXTRA in nros-cpp's publisher_block.rs");
        void* payload = nullptr;
        void* block = nros_cpp_publisher_block_acquire(sizeof(T), alignof(T), &payload);
        if (block == nullptr) {
            return;
        }
        obj_ = new (payload, ::rclcpp::detail::PublisherBlockTag{}) T(static_cast<T&&>(v));
        block_ = block;
    }

    SharedPublisher(const SharedPublisher& other) : block_(other.block_), obj_(other.obj_) {
        if (block_ != nullptr) {
            (void)nros_cpp_publisher_block_retain(block_);
        }
    }

    SharedPublisher(SharedPublisher&& other) : block_(other.block_), obj_(other.obj_) {
        other.block_ = nullptr;
        other.obj_ = nullptr;
    }

    SharedPublisher& operator=(const SharedPublisher& other) {
        SharedPublisher copy(other);
        swap(copy);
        return *this;
    }

    SharedPublisher& operator=(SharedPublisher&& other) {
        SharedPublisher taken(static_cast<SharedPublisher&&>(other));
        swap(taken);
        return *this;
    }

    SharedPublisher& operator=(decltype(nullptr)) {
        reset();
        return *this;
    }

    ~SharedPublisher() { reset(); }

    /// Drop this handle. The publisher is destroyed if it was the last one.
    void reset() {
        void* block = block_;
        T* obj = obj_;
        block_ = nullptr;
        obj_ = nullptr;
        if (block != nullptr && nros_cpp_publisher_block_release(block) == 0) {
            obj->~T();
            nros_cpp_publisher_block_free(block);
        }
    }

    void swap(SharedPublisher& other) {
        void* b = block_;
        T* o = obj_;
        block_ = other.block_;
        obj_ = other.obj_;
        other.block_ = b;
        other.obj_ = o;
    }

    T* operator->() const { return obj_; }
    T& operator*() const { return *obj_; }
    T* get() const { return obj_; }

    /// How many handles share this publisher; 0 when empty. A snapshot when
    /// other threads hold copies.
    long use_count() const {
        return block_ != nullptr ? static_cast<long>(nros_cpp_publisher_block_use_count(block_))
                                 : 0;
    }

    explicit operator bool() const { return obj_ != nullptr; }

  private:
    void* block_;
    T* obj_;
};

template <typename T> bool operator==(const SharedPublisher<T>& a, const SharedPublisher<T>& b) {
    return a.get() == b.get();
}
template <typename T> bool operator!=(const SharedPublisher<T>& a, const SharedPublisher<T>& b) {
    return a.get() != b.get();
}
template <typename T> bool operator==(const SharedPublisher<T>& a, decltype(nullptr)) {
    return !a;
}
template <typename T> bool operator!=(const SharedPublisher<T>& a, decltype(nullptr)) {
    return static_cast<bool>(a);
}
template <typename T> bool operator==(decltype(nullptr), const SharedPublisher<T>& a) {
    return !a;
}
template <typename T> bool operator!=(decltype(nullptr), const SharedPublisher<T>& a) {
    return static_cast<bool>(a);
}

} // namespace rclcpp

#endif // NROS_RCLCPP_SHARED_PUBLISHER_HPP
