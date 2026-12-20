// Owned slots from the core slot pool, for C++.
//
// A slot is a fixed-size buffer from one of the pool's two size classes.
// `nros_slot::Slot` owns one: it cannot be copied, moving it hands ownership on
// and leaves the source empty, and the slot goes back to the pool when its
// owner is destroyed, wherever that is. Using an empty `Slot` (moving from it
// or reading its data) is a bug, counted in every build
// (`nros_slot::Slot::misuses()`). C++ counts it rather than asserting, as C and
// Rust debug builds do, because Zephyr's minimal C++ library has no <cassert>.
//
// This is an extension surface for board code and the device companion
// package, not part of the ROS user API. Size each class with the image's
// `[image.<id>.knobs.slot]` knobs; a class whose count is 0 (the default) has
// no slot to claim.
#ifndef NROS_SLOT_HPP
#define NROS_SLOT_HPP

#include <cstddef>
#include <cstdint>

#include "rclcpp/detail/nros_cpp_ffi.h"

namespace nros_slot {

/// The size class a slot is claimed from.
enum class SlotClass : uint32_t {
    Small = 0,
    Large = 1,
};

/// One claimed slot, owned. Move-only; released on destruction.
class Slot {
  public:
    /// The empty slot.
    Slot() noexcept = default;

    /// Claim a slot of `cls` into `*out`. From thread context only. Returns
    /// NROS_CPP_RET_OK; NROS_CPP_RET_SLOT_EXHAUSTED when the class has no free
    /// slot, or NROS_CPP_RET_SLOT_CONTENDED when one was free and every attempt
    /// lost a race, which the caller may retry. Never blocks or allocates. On
    /// any error `*out` is left empty.
    static nros_cpp_ret_t claim(SlotClass cls, Slot& out) noexcept {
        out.reset();
        uint32_t index = 0;
        const nros_cpp_ret_t ret = nros_cpp_slot_claim(static_cast<uint32_t>(cls), &index);
        if (ret == NROS_CPP_RET_OK) {
            out.class_ = static_cast<uint32_t>(cls);
            out.index_ = index;
        }
        return ret;
    }

    Slot(const Slot&) = delete;
    Slot& operator=(const Slot&) = delete;

    Slot(Slot&& other) noexcept : class_(other.class_), index_(other.index_) {
        if (other.class_ == kNone) {
            nros_cpp_slot_released_empty();
        }
        other.class_ = kNone;
        other.index_ = kNone;
    }

    Slot& operator=(Slot&& other) noexcept {
        if (this != &other) {
            reset();
            class_ = other.class_;
            index_ = other.index_;
            other.class_ = kNone;
            other.index_ = kNone;
        }
        return *this;
    }

    ~Slot() { reset(); }

    /// Release the slot now; the `Slot` is empty afterwards. Safe from an
    /// interrupt handler. Releasing an empty `Slot` does nothing.
    void reset() noexcept {
        if (class_ != kNone) {
            nros_cpp_slot_release(class_, index_);
            class_ = kNone;
            index_ = kNone;
        }
    }

    /// Whether this `Slot` owns a slot.
    explicit operator bool() const noexcept { return class_ != kNone; }

    /// The slot's bytes; nullptr when empty, which is counted as a misuse.
    /// Valid until the slot is released.
    void* data() const noexcept {
        if (class_ == kNone) {
            nros_cpp_slot_released_empty();
            return nullptr;
        }
        return nros_cpp_slot_data(class_, index_);
    }

    /// The slot's size in bytes (its class's slot size); 0 when empty.
    std::size_t size() const noexcept { return class_ != kNone ? nros_cpp_slot_size(class_) : 0u; }

    /// Claims of `cls` refused because the class had no free slot.
    static uint32_t refusals(SlotClass cls) noexcept {
        return nros_cpp_slot_refusals(static_cast<uint32_t>(cls));
    }

    /// Claims of `cls` refused because every attempt lost a race.
    static uint32_t contended(SlotClass cls) noexcept {
        return nros_cpp_slot_contended(static_cast<uint32_t>(cls));
    }

    /// Releases of something not held, over both classes.
    static uint32_t misuses() noexcept { return nros_cpp_slot_misuses(); }

  private:
    static constexpr uint32_t kNone = UINT32_MAX;
    uint32_t class_ = kNone;
    uint32_t index_ = kNone;
};

} // namespace nros_slot

#endif // NROS_SLOT_HPP
