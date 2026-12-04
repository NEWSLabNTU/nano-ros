// nano-ros C++ API: one slice of a wait that may be running inside a callback.
#ifndef NROS_RCLCPP_DETAIL_WAIT_SLICE_HPP
#define NROS_RCLCPP_DETAIL_WAIT_SLICE_HPP

#include <cstdint>

#include "rclcpp/detail/nros_cpp_ffi.h" // nros_cpp_spin_once, NROS_CPP_RET_REENTRANT

namespace rclcpp {
namespace detail {

/// One slice of a reply wait (`Future::wait_for`, `DrivenSharedFuture::wait_for`
/// and `get()`): spin `executor` for up to `slice_ms`, and say whether the wait
/// still drives it.
///
/// Inside a callback of `executor` the spin is refused (REENTRANT): that
/// executor is already dispatching, so no other callback of it can run until
/// this one returns. From then on the wait only POLLS its future, by
/// deliberate exception to the rule that a blocking helper refuses there.
/// A server on the client's own level can therefore never answer, but one on
/// a more urgent level, which preempts this one, or in another image still can,
/// because its reply reaches the client without this executor.
///
/// The caller stops calling this once it returns false, and reports only when
/// the outcome is a failure (a bounded wait that ran out) or may never end (an
/// unbounded one), so a wait that is answered stays silent.
inline bool wait_slice(void* executor, int32_t slice_ms) {
    return nros_cpp_spin_once(executor, slice_ms) != NROS_CPP_RET_REENTRANT;
}

} // namespace detail
} // namespace rclcpp

#endif // NROS_RCLCPP_DETAIL_WAIT_SLICE_HPP
