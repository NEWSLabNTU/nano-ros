// sync_policies::ApproximateTime on a board image: upstream's parameters and
// pairing rule (detail/board.hpp), over the synchronizer's fixed block.

#ifndef NROS_MESSAGE_FILTERS_SYNC_APPROXIMATE_TIME_HPP
#define NROS_MESSAGE_FILTERS_SYNC_APPROXIMATE_TIME_HPP

#include "message_filters/synchronizer.hpp"

namespace message_filters {
namespace sync_policies {

/// Upstream's `ApproximateTime<M0, ..., M8>`. Construct it with the queue size,
/// at most `NROS_MESSAGE_FILTERS_QUEUE_SIZE` on a board image.
template <class... Ms> struct ApproximateTime {
    using Messages = detail::Pack<Ms...>;
    template <class Owner> using Engine = detail::ApproximateEngine<Owner, sizeof...(Ms)>;

    explicit ApproximateTime(uint32_t queue_size) : queue_size_(queue_size) {}

    void setAgePenalty(double age_penalty) { age_penalty_ = age_penalty; }
    void setInterMessageLowerBound(int i, ::rclcpp::Duration lower_bound) {
        if (i >= 0 && static_cast<uint32_t>(i) < detail::kMaxInputs) {
            inter_message_lower_bounds_[i] = lower_bound;
        }
    }
    void setMaxIntervalDuration(::rclcpp::Duration max_interval_duration) {
        max_interval_duration_ = max_interval_duration;
    }

    uint32_t queue_size_;
    ::rclcpp::Duration max_interval_duration_{INT32_MAX, 999999999};
    double age_penalty_ = 0.1;
    ::rclcpp::Duration inter_message_lower_bounds_[detail::kMaxInputs];
};

} // namespace sync_policies
} // namespace message_filters

#endif // NROS_MESSAGE_FILTERS_SYNC_APPROXIMATE_TIME_HPP
