// nros-cpp: rclcpp::SyncParametersClient, a REFUSE-LOUD name.

/**
 * @file parameter_client.hpp
 * @ingroup grp_support
 * @brief `rclcpp::SyncParametersClient`, which exists so a header naming it
 *        parses, and refuses at build time any code that uses it.
 */

#ifndef NROS_RCLCPP_PARAMETER_CLIENT_HPP
#define NROS_RCLCPP_PARAMETER_CLIENT_HPP

#include <cstddef>
#include <cstdint>

#include "rclcpp/logging.hpp" // rclcpp::detail::refuse, NROS_RCLCPP_REFUSE_*

namespace rclcpp {

/// `rclcpp::SyncParametersClient`, the CLIENT half of the parameter services:
/// it reads or sets another node's parameters over `rcl_interfaces/srv/*`.
/// nano-ros serves its own parameters and ships no such client, and a client
/// that blocks on its own spin is the shape a single-threaded executor cannot
/// run.
///
/// The NAME exists because released ROS 2 packages name it in code nobody
/// calls. Autoware's `autoware_utils_rclcpp/parameter.hpp` has a
/// `[[deprecated]]` `wait_for_param` that upstream notes is unused, and an
/// uncalled function template must still parse. So every member is a template
/// whose body is a dependent `static_assert`: including the header compiles,
/// and any code that constructs one or calls a member fails to BUILD, with the
/// reason. It never compiles into something that answers empty at run time.
class SyncParametersClient {
  public:
    template <typename NodeT, typename NameT>
    SyncParametersClient(NodeT* /*node*/, const NameT& /*remote_node_name*/) {
        static_assert(detail::refuse<NodeT>::value, NROS_RCLCPP_REFUSE_PARAMETERS_CLIENT);
    }

    template <typename Rep, typename Period, template <typename, typename> class DurationT>
    bool wait_for_service(DurationT<Rep, Period> /*timeout*/) {
        static_assert(detail::refuse<Rep>::value, NROS_RCLCPP_REFUSE_PARAMETERS_CLIENT);
        return false;
    }

    template <typename NameT> bool has_parameter(const NameT& /*name*/) {
        static_assert(detail::refuse<NameT>::value, NROS_RCLCPP_REFUSE_PARAMETERS_CLIENT);
        return false;
    }

    template <typename T, typename NameT> T get_parameter(const NameT& /*name*/) {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_PARAMETERS_CLIENT);
        return T();
    }

    template <typename T, typename NameT> T get_parameter(const NameT& /*name*/, const T& value) {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_PARAMETERS_CLIENT);
        return value;
    }
};

} // namespace rclcpp

#endif // NROS_RCLCPP_PARAMETER_CLIENT_HPP
