// Issue 3030 -- see Npu.hpp.

#include "dl_npu_pkg/Npu.hpp"

#include <vendor.h>

namespace dl_npu_pkg {

Npu::Npu(::rclcpp::NodeHandle h) : ::rclcpp::NodeWithTimers<1>(h, "dl_npu") {
    channel_ = vendor_media_open(0);
    create_wall_timer_in<Npu, &Npu::on_timer>(100);
}

} // namespace dl_npu_pkg
