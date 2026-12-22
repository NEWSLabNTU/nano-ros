// sync_policies::ExactTime on a board image: upstream's pairing rule
// (detail/board.hpp), over the synchronizer's fixed block.

#ifndef NROS_MESSAGE_FILTERS_SYNC_EXACT_TIME_HPP
#define NROS_MESSAGE_FILTERS_SYNC_EXACT_TIME_HPP

#include "message_filters/synchronizer.hpp"

namespace message_filters {
namespace sync_policies {

/// Upstream's `ExactTime<M0, ..., M8>`. Construct it with the queue size, at
/// most `NROS_MESSAGE_FILTERS_QUEUE_SIZE` on a board image; 0, upstream's
/// "unbounded", is refused there.
template <class... Ms> struct ExactTime {
    using Messages = detail::Pack<Ms...>;
    template <class Owner> using Engine = detail::ExactEngine<Owner, sizeof...(Ms)>;

    explicit ExactTime(uint32_t queue_size) : queue_size_(queue_size) {}

    uint32_t queue_size_;
};

} // namespace sync_policies
} // namespace message_filters

#endif // NROS_MESSAGE_FILTERS_SYNC_EXACT_TIME_HPP
