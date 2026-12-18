// nros-cpp: Duration — a signed span of time
// Freestanding C++ — no exceptions, no STL required

/**
 * @file duration.hpp
 * @ingroup grp_clock
 * @brief `rclcpp::Duration` — a signed nanosecond span, mirroring upstream's.
 *
 * The value surface already existed in C (`rcl_duration_t`,
 * `rclc_time_add`, `rclc_time_sub`) and in Rust (`Duration`, `TimerDuration`);
 * this is the C++ face over it, so a ported rclcpp node that builds a duration
 * or stamps a header compiles here.
 *
 * Two members of upstream's `rclcpp::Duration` are deliberately absent, both already
 * recorded under `docs/reference/api-parity-ledger/timer/`:
 *   * `to_chrono` — `<chrono>` is not available on the freestanding targets.
 *   * `from_rmw_time` / `to_rmw_time` — the RMW seam is not a user-facing type
 *     here; a user writes nanoseconds or milliseconds.
 */

#ifndef NROS_RCLCPP_DURATION_HPP
#define NROS_RCLCPP_DURATION_HPP

#include <cstdint>
// Freestanding C++ (`-ffreestanding`) is only required to put the fixed-width
// types and their limit macros in the GLOBAL namespace via `<stdint.h>`;
// `INT32_MAX` below is spelled unqualified for that reason.
#include <stdint.h>

// `rclc_duration_from_nanoseconds` — the C entry point `to_msg` decomposes
// through. `nros_generated.h` carries its own `extern "C"` guard.
#include "rclc/types.h"

namespace rclcpp {

/// Nanoseconds in one second. Named once here; `time.hpp` reuses it.
///
/// Stays in `rclcpp::` deliberately: the namespace flip is about the nine TYPES,
/// and this is an implementation constant of two of them, not a name upstream
/// declares. `rclcpp::Duration` and `rclcpp::Time` reach it qualified.
constexpr int64_t NANOSECONDS_PER_SECOND = 1000000000LL;

} // namespace rclcpp

namespace rclcpp {
namespace detail {

/// Constant-expression C-string equality, for matching a generated message's
/// `TYPE_NAME` at compile time.
constexpr bool type_name_eq(const char* a, const char* b) {
    return *a == *b && (*a == '\0' || type_name_eq(a + 1, b + 1));
}

/// Whether `M` is the generated `builtin_interfaces/msg/Duration`. Matched by its `TYPE_NAME`, not
/// by shape: a generated `Time` has the same `{sec, nanosec}` members, and converting one to a
/// `Duration` would make `now() - msg.header.stamp` ambiguous between `Time - Time` and `Time -
/// Duration`. Matched by name, not by naming the type, because this header cannot include a
/// generated package.
template <typename M, typename = void> struct is_duration_msg {
    static constexpr bool value = false;
};
template <typename M> struct is_duration_msg<M, decltype(static_cast<void>(M::TYPE_NAME))> {
    static constexpr bool value =
        type_name_eq(M::TYPE_NAME, "builtin_interfaces::msg::dds_::Duration_");
};
template <bool B> struct enable_if_c {};
template <> struct enable_if_c<true> {
    using type = void;
};

} // namespace detail
} // namespace rclcpp

// ============================================================================
// `rclcpp::Duration` — DEFINED here (rclcpp:: is the home)
// ============================================================================
//
// The definition moved from `nros::` to `rclcpp::`. The ROS 2 spelling
// is the name this project ships; `nros::Duration` was
// the migration alias, now deleted. A ported
// `rclcpp::Duration d = …;` and in-tree code name one type with one contract.
namespace rclcpp {

/// A signed span of time, held as nanoseconds.
///
/// Mirrors upstream `rclcpp::Duration`'s user-facing surface. Every accessor and every
/// operator is `constexpr`, so a period or a deadline can be computed at
/// compile time and baked into an image.
///
/// Usage:
/// ```cpp
/// auto period = rclcpp::Duration::from_seconds(0.1);
/// auto budget = rclcpp::Duration::from_nanoseconds(500000);
/// if (elapsed > period) { /* overrun */ }
/// ```
class Duration {
  public:
    /// Zero. (`rclcpp::Duration` has no default constructor; a freestanding
    /// value type that can live in a static array needs one.)
    constexpr Duration() : ns_(0) {}

    /// Seconds + nanoseconds, the `rclcpp::Duration(int32_t, uint32_t)` shape.
    constexpr Duration(int32_t seconds, uint32_t nanoseconds)
        : ns_(static_cast<int64_t>(seconds) * ::rclcpp::NANOSECONDS_PER_SECOND +
              static_cast<int64_t>(nanoseconds)) {}

    /// From a generated `builtin_interfaces/msg/Duration`, implicitly, as
    /// upstream's `Duration(const builtin_interfaces::msg::Duration&)` is:
    /// `rclcpp::Duration timeout = msg.timeout;`.
    template <typename DurationMsgT, typename = typename detail::enable_if_c<
                                         detail::is_duration_msg<DurationMsgT>::value>::type>
    // NOLINTNEXTLINE(google-explicit-constructor)
    constexpr Duration(const DurationMsgT& msg)
        : ns_(static_cast<int64_t>(msg.sec) * ::rclcpp::NANOSECONDS_PER_SECOND +
              static_cast<int64_t>(msg.nanosec)) {}

    /// Build from a raw signed nanosecond count.
    static constexpr Duration from_nanoseconds(int64_t nanoseconds) {
        return Duration(RawNanoseconds{nanoseconds});
    }

    /// Build from fractional seconds. Truncates toward zero, as rclcpp does.
    static constexpr Duration from_seconds(double seconds) {
        return Duration(RawNanoseconds{
            static_cast<int64_t>(seconds * static_cast<double>(::rclcpp::NANOSECONDS_PER_SECOND))});
    }

    /// The largest representable duration — `rclcpp::Duration::max()`'s value.
    static constexpr Duration max() { return Duration(INT32_MAX, 999999999u); }

    /// The span in nanoseconds.
    constexpr int64_t nanoseconds() const { return ns_; }

    /// The span in (fractional) seconds.
    constexpr double seconds() const {
        return static_cast<double>(ns_) / static_cast<double>(::rclcpp::NANOSECONDS_PER_SECOND);
    }

    // -- Arithmetic -------------------------------------------------------
    //
    // rclcpp raises `std::overflow_error` on wraparound. `-fno-exceptions`
    // leaves no way to report that from an operator, so these
    // saturate nothing and wrap like the underlying `int64_t`: at ~292 years
    // of nanoseconds the bound is not one an embedded node reaches.

    constexpr Duration operator+(const Duration& rhs) const {
        return Duration(RawNanoseconds{ns_ + rhs.ns_});
    }
    constexpr Duration operator-(const Duration& rhs) const {
        return Duration(RawNanoseconds{ns_ - rhs.ns_});
    }
    constexpr Duration operator-() const { return Duration(RawNanoseconds{-ns_}); }
    constexpr Duration operator*(double scale) const {
        return Duration(RawNanoseconds{static_cast<int64_t>(static_cast<double>(ns_) * scale)});
    }

    Duration& operator+=(const Duration& rhs) {
        ns_ += rhs.ns_;
        return *this;
    }
    Duration& operator-=(const Duration& rhs) {
        ns_ -= rhs.ns_;
        return *this;
    }

    // -- Comparison -------------------------------------------------------

    constexpr bool operator==(const Duration& rhs) const { return ns_ == rhs.ns_; }
    constexpr bool operator!=(const Duration& rhs) const { return ns_ != rhs.ns_; }
    constexpr bool operator<(const Duration& rhs) const { return ns_ < rhs.ns_; }
    constexpr bool operator<=(const Duration& rhs) const { return ns_ <= rhs.ns_; }
    constexpr bool operator>(const Duration& rhs) const { return ns_ > rhs.ns_; }
    constexpr bool operator>=(const Duration& rhs) const { return ns_ >= rhs.ns_; }

    /// Fill a generated `builtin_interfaces/msg/Duration` — anything with
    /// `sec` / `nanosec` members, which is the shape rosidl-codegen emits.
    ///
    /// rclcpp spells this as an implicit `operator builtin_interfaces::msg::
    /// Duration()`. nros-cpp is header-only and message types are generated
    /// per user package, so the client library cannot name one; a template
    /// that binds to the generated struct is the same conversion without the
    /// dependency.
    ///
    /// ```cpp
    /// rclcpp::Duration::from_seconds(0.1).to_msg(msg.lifespan);
    /// ```
    template <typename DurationMsgT> void to_msg(DurationMsgT& out) const {
        rcl_duration_t d = rclc_duration_from_nanoseconds(ns_);
        out.sec = d.sec;
        out.nanosec = d.nanosec;
    }

    /// Upstream's implicit `operator builtin_interfaces::msg::Duration()`:
    /// `msg.lifespan = rclcpp::Duration::from_seconds(0.1);`.
    /// Only the generated `Duration` message converts, as the constructor
    /// above, through `to_msg`.
    template <typename DurationMsgT, typename = typename detail::enable_if_c<
                                         detail::is_duration_msg<DurationMsgT>::value>::type>
    // NOLINTNEXTLINE(google-explicit-constructor)
    operator DurationMsgT() const {
        DurationMsgT out{};
        to_msg(out);
        return out;
    }

  private:
    /// Tag type so the raw-nanosecond constructor cannot be confused with the
    /// `(seconds, nanoseconds)` one. `from_nanoseconds` is the public spelling.
    struct RawNanoseconds {
        int64_t value;
    };
    explicit constexpr Duration(RawNanoseconds raw) : ns_(raw.value) {}

    int64_t ns_;
};

} // namespace rclcpp

#endif // NROS_RCLCPP_DURATION_HPP
