// Issue 3030 -- see Camera.hpp.

#include "dl_cam_pkg/Camera.hpp"

#include <vendor.h>

namespace dl_cam_pkg {

Camera::Camera(::rclcpp::NodeHandle h) : ::rclcpp::NodeWithTimers<1>(h, "dl_cam") {
    create_wall_timer_in<Camera, &Camera::on_timer>(100);
}

void Camera::on_timer() { (void)vendor_frame_count(); }

} // namespace dl_cam_pkg
