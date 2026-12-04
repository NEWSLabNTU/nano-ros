#pragma once

#include <rclcpp/rclcpp.hpp>

namespace dl_cam_pkg {

/// Issue 3030 -- calls the vendor library only from its timer, so the host
/// metadata probe constructs it with a stub in place of the library.
class Camera : public ::rclcpp::NodeWithTimers<1> {
    void on_timer();

  public:
    explicit Camera(::rclcpp::NodeHandle h);
};

} // namespace dl_cam_pkg
