// TimeSynchronizer on a board image: upstream's shorthand for a synchronizer
// over the ExactTime policy.

#ifndef NROS_MESSAGE_FILTERS_TIME_SYNCHRONIZER_HPP
#define NROS_MESSAGE_FILTERS_TIME_SYNCHRONIZER_HPP

#include "message_filters/sync_policies/exact_time.hpp"

namespace message_filters {

/// Upstream's `TimeSynchronizer<M0, ..., M8>`.
template <class... Ms>
class TimeSynchronizer : public Synchronizer<sync_policies::ExactTime<Ms...>> {
    using Base = Synchronizer<sync_policies::ExactTime<Ms...>>;

  public:
    explicit TimeSynchronizer(uint32_t queue_size)
        : Base(sync_policies::ExactTime<Ms...>(queue_size)) {}
    template <class F0, class F1>
    TimeSynchronizer(F0& f0, F1& f1, uint32_t queue_size)
        : Base(sync_policies::ExactTime<Ms...>(queue_size)) {
        this->connectInput(f0, f1);
    }
    template <class F0, class F1, class F2>
    TimeSynchronizer(F0& f0, F1& f1, F2& f2, uint32_t queue_size)
        : Base(sync_policies::ExactTime<Ms...>(queue_size)) {
        this->connectInput(f0, f1, f2);
    }
    template <class F0, class F1, class F2, class F3>
    TimeSynchronizer(F0& f0, F1& f1, F2& f2, F3& f3, uint32_t queue_size)
        : Base(sync_policies::ExactTime<Ms...>(queue_size)) {
        this->connectInput(f0, f1, f2, f3);
    }
    template <class F0, class F1, class F2, class F3, class F4>
    TimeSynchronizer(F0& f0, F1& f1, F2& f2, F3& f3, F4& f4, uint32_t queue_size)
        : Base(sync_policies::ExactTime<Ms...>(queue_size)) {
        this->connectInput(f0, f1, f2, f3, f4);
    }
    template <class F0, class F1, class F2, class F3, class F4, class F5>
    TimeSynchronizer(F0& f0, F1& f1, F2& f2, F3& f3, F4& f4, F5& f5, uint32_t queue_size)
        : Base(sync_policies::ExactTime<Ms...>(queue_size)) {
        this->connectInput(f0, f1, f2, f3, f4, f5);
    }
    template <class F0, class F1, class F2, class F3, class F4, class F5, class F6>
    TimeSynchronizer(F0& f0, F1& f1, F2& f2, F3& f3, F4& f4, F5& f5, F6& f6, uint32_t queue_size)
        : Base(sync_policies::ExactTime<Ms...>(queue_size)) {
        this->connectInput(f0, f1, f2, f3, f4, f5, f6);
    }
    template <class F0, class F1, class F2, class F3, class F4, class F5, class F6, class F7>
    TimeSynchronizer(F0& f0, F1& f1, F2& f2, F3& f3, F4& f4, F5& f5, F6& f6, F7& f7,
                     uint32_t queue_size)
        : Base(sync_policies::ExactTime<Ms...>(queue_size)) {
        this->connectInput(f0, f1, f2, f3, f4, f5, f6, f7);
    }
    template <class F0, class F1, class F2, class F3, class F4, class F5, class F6, class F7,
              class F8>
    TimeSynchronizer(F0& f0, F1& f1, F2& f2, F3& f3, F4& f4, F5& f5, F6& f6, F7& f7, F8& f8,
                     uint32_t queue_size)
        : Base(sync_policies::ExactTime<Ms...>(queue_size)) {
        this->connectInput(f0, f1, f2, f3, f4, f5, f6, f7, f8);
    }
};

} // namespace message_filters

#endif // NROS_MESSAGE_FILTERS_TIME_SYNCHRONIZER_HPP
