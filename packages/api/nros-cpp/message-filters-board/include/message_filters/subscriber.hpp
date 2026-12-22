// message_filters::Subscriber on a board image: a filter fed by a nano-ros
// subscription, handing each message on as `const M&` with no copy.

#ifndef NROS_MESSAGE_FILTERS_SUBSCRIBER_HPP
#define NROS_MESSAGE_FILTERS_SUBSCRIBER_HPP

#include <rclcpp/rclcpp.hpp>

#include "message_filters/detail/board.hpp"

namespace message_filters {

/// Upstream's `Subscriber<M, NodeType>`. The subscription's callback captures
/// the Subscriber, so a Subscriber must not move once subscribed; hold it as a
/// member, as Autoware does.
template <class M, class NodeType = ::rclcpp::Node> class Subscriber : public SimpleFilter<M> {
  public:
    Subscriber() = default;
    Subscriber(NodeType* node, const char* topic,
               const rmw_qos_profile_t qos = rmw_qos_profile_default) {
        subscribe(node, topic, qos);
    }
    Subscriber(NodeType* node, const char* topic, const rmw_qos_profile_t qos,
               ::rclcpp::SubscriptionOptions options) {
        subscribe(node, topic, qos, options);
    }
#if defined(NROS_CPP_HAS_STD_STRING) // hosted-family: string-interop
    Subscriber(NodeType* node, const ::std::string& topic,
               const rmw_qos_profile_t qos = rmw_qos_profile_default) {
        subscribe(node, topic.c_str(), qos);
    }
    void subscribe(NodeType* node, const ::std::string& topic,
                   const rmw_qos_profile_t qos = rmw_qos_profile_default) {
        subscribe(node, topic.c_str(), qos);
    }
#endif
#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
    Subscriber(::std::shared_ptr<NodeType> node, const char* topic,
               const rmw_qos_profile_t qos = rmw_qos_profile_default) {
        subscribe(node.get(), topic, qos);
    }
    void subscribe(::std::shared_ptr<NodeType> node, const char* topic,
                   const rmw_qos_profile_t qos = rmw_qos_profile_default) {
        subscribe(node.get(), topic, qos);
    }
#endif
    Subscriber(const Subscriber&) = delete;
    Subscriber& operator=(const Subscriber&) = delete;

    void subscribe(NodeType* node, const char* topic,
                   const rmw_qos_profile_t qos = rmw_qos_profile_default) {
        subscribe(node, topic, qos, ::rclcpp::SubscriptionOptions());
    }
    void subscribe(NodeType* node, const char* topic, const rmw_qos_profile_t qos,
                   ::rclcpp::SubscriptionOptions options) {
        unsubscribe();
        if (topic == nullptr || topic[0] == '\0') {
            return;
        }
        copy_topic(topic);
        node_ = node;
        qos_ = qos;
        options_ = options;
        ::rclcpp::QoS rclcpp_qos(::rclcpp::QoSInitialization::from_rmw(qos), qos);
        sub_ = node->template create_subscription<M>(
            topic_, rclcpp_qos, [this](const M& m) { this->signalMessage(m); }, options);
    }
    /// Subscribes again with what the last `subscribe` was given.
    void subscribe() {
        if (node_ != nullptr && topic_[0] != '\0') {
            subscribe(node_, topic_, qos_, options_);
        }
    }
    void unsubscribe() { sub_.reset(); }

    const char* getTopic() const { return topic_; }
    const typename ::rclcpp::Subscription<M>::SharedPtr& getSubscriber() const { return sub_; }

  private:
    void copy_topic(const char* topic) {
        size_t n = 0;
        if (topic != topic_) {
            while (n + 1 < sizeof(topic_) && topic[n] != '\0') {
                topic_[n] = topic[n];
                ++n;
            }
            topic_[n] = '\0';
        }
    }

    typename ::rclcpp::Subscription<M>::SharedPtr sub_;
    NodeType* node_ = nullptr;
    rmw_qos_profile_t qos_ = rmw_qos_profile_default;
    ::rclcpp::SubscriptionOptions options_;
    char topic_[256] = {};
};

} // namespace message_filters

#endif // NROS_MESSAGE_FILTERS_SUBSCRIBER_HPP
