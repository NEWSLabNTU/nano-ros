// PassThrough on a board image: a filter that hands each message on.

#ifndef NROS_MESSAGE_FILTERS_PASS_THROUGH_HPP
#define NROS_MESSAGE_FILTERS_PASS_THROUGH_HPP

#include "message_filters/detail/board.hpp"

namespace message_filters {

/// Upstream's `PassThrough<M>`.
template <class M> class PassThrough : public SimpleFilter<M> {
  public:
    PassThrough() = default;
    template <class F> explicit PassThrough(F& f) { connectInput(f); }

    template <class F> void connectInput(F& f) {
        incoming_.disconnect();
        incoming_ = f.registerCallback([this](const M& m) { this->add(m); });
    }
    void add(const M& msg) { this->signalMessage(msg); }

  private:
    Connection incoming_;
};

} // namespace message_filters

#endif // NROS_MESSAGE_FILTERS_PASS_THROUGH_HPP
