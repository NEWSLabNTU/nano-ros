// SPDX-License-Identifier: Apache-2.0
// <rclcpp_components/register_node_macro.hpp>
//
// nano-ros is single-binary: there is no runtime ComponentManager and no
// class-loader plugin index. Composition is modelled at build time instead:
// `rclcpp_components_register_node(<lib> PLUGIN <class> EXECUTABLE <bin>)` in
// `cmake/NanoRosAmentSurface.cmake` synthesises a `main()` that constructs the
// registered class and spins it.
//
// That `main()` cannot include the class's header: upstream's never does (it
// loads the class through class_loader), so a stock CMakeLists names nothing
// but the class's spelling. So the factory lives HERE, in the component's own
// translation unit where the class is complete: the macro defines an explicit
// specialization of `make_component<NodeClass>`, and the generated `main()`
// forward-declares the class and declares the same specialization. The linker
// joins them, and the reference also keeps the component's object in a static
// library. Found porting `autoware_external_cmd_selector`.
//
// A missing `RCLCPP_COMPONENTS_REGISTER_NODE(...)` for a class an EXECUTABLE
// names is a link error on `make_component<...>`.
//
// The macro also defines the factory an IMAGE entry constructs the component
// through, on every road, freestanding included: `construct_static<NodeClass>`
// places the class in a buffer of its own size, in this translation unit, and
// returns it as the node it is. The image entry, like the generated main,
// knows the class only by name, so it forward-declares the class
// and the specialization and calls it; a registration naming the class's
// HEADER is constructed by the entry itself instead. One buffer per class, so
// an image constructs one node of a class this way; the entry codegen refuses
// a second.
#ifndef NROS_RCLCPP_COMPONENTS_REGISTER_NODE_MACRO_HPP
#define NROS_RCLCPP_COMPONENTS_REGISTER_NODE_MACRO_HPP

#include <rclcpp/rclcpp.hpp>

namespace nros_ament_component_detail {

// The image entry's factory, declared once here for the entry's call and the
// component's specialization alike; defined per registered class by
// `RCLCPP_COMPONENTS_REGISTER_NODE`.
template <typename T>::rclcpp::Node* construct_static(const ::rclcpp::NodeHandle& handle);

} // namespace nros_ament_component_detail

// The storage is a trivial array: zero-initialized at load, with no dynamic
// initialization and therefore no static-init guard, which freestanding C++
// has no runtime for. The callback groups the registration declares
// (`NROS_DECLARED_CALLBACK_GROUPS`, defined on the component's own target)
// are held to the class here, as `NROS_COMPONENT` holds them.
#define _NROS_RCLCPP_COMPONENT_CONSTRUCT_STATIC(NodeClass)                                         \
    template <>                                                                                    \
    ::rclcpp::Node* nros_ament_component_detail::construct_static<NodeClass>(                      \
        const ::rclcpp::NodeHandle& handle) {                                                      \
        alignas(NodeClass) static unsigned char _nros_storage[sizeof(NodeClass)];                  \
        ::rclcpp::detail::DeclaredCallbackGroups _nros_groups{_NROS_COMP_DECLARED_GROUPS, 0u};     \
        ::rclcpp::detail::declared_callback_groups_scope() = &_nros_groups;                        \
        NodeClass* _nros_node =                                                                    \
            ::rclcpp::detail::construct_component<NodeClass>(_nros_storage, handle);               \
        ::rclcpp::detail::declared_callback_groups_scope() = nullptr;                              \
        ::rclcpp::detail::finish_declared_callback_groups(*_nros_node, _nros_groups);              \
        return _nros_node;                                                                         \
    }

// Components exist only on the std-shaped surface (the ament verbs ask for it),
// and the factory returns a `std::shared_ptr`.
#include "rclcpp/detail/std_detect.hpp"

#if defined(NROS_CPP_HAS_SHARED_PTR) // hosted-family: shared-ptr-interop
// `<memory>` and `<string>` come from `std_detect.hpp`, which defines the
// capability only after including them.
#include <type_traits>

namespace nros_ament_component_detail {

// Defined once per registered class by RCLCPP_COMPONENTS_REGISTER_NODE below.
template <typename T>
std::shared_ptr<rclcpp::Node> make_component(const rclcpp::NodeOptions& options, const char* name);

// Prefer the stock component constructor `T(const rclcpp::NodeOptions&)`, then
// the older nano-ros smoke shapes `T()` and `T(std::string)`, then the nano-ros
// component shape `T(rclcpp::NodeHandle)` on the global executor, so a class
// written for the image entry also builds where it carries this macro.
template <typename T>
typename std::enable_if<std::is_constructible<T, const rclcpp::NodeOptions&>::value,
                        std::shared_ptr<rclcpp::Node>>::type
construct(const rclcpp::NodeOptions& options, const char*) {
    return std::make_shared<T>(options);
}
template <typename T>
typename std::enable_if<!std::is_constructible<T, const rclcpp::NodeOptions&>::value &&
                            std::is_constructible<T>::value,
                        std::shared_ptr<rclcpp::Node>>::type
construct(const rclcpp::NodeOptions&, const char*) {
    return std::make_shared<T>();
}
template <typename T>
typename std::enable_if<!std::is_constructible<T, const rclcpp::NodeOptions&>::value &&
                            !std::is_constructible<T>::value &&
                            std::is_constructible<T, const std::string&>::value,
                        std::shared_ptr<rclcpp::Node>>::type
construct(const rclcpp::NodeOptions&, const char* name) {
    return std::make_shared<T>(std::string(name));
}
template <typename T>
typename std::enable_if<!std::is_constructible<T, const rclcpp::NodeOptions&>::value &&
                            !std::is_constructible<T>::value &&
                            !std::is_constructible<T, const std::string&>::value &&
                            std::is_constructible<T, rclcpp::NodeHandle>::value,
                        std::shared_ptr<rclcpp::Node>>::type
construct(const rclcpp::NodeOptions&, const char* name) {
    return std::make_shared<T>(rclcpp::NodeHandle(::rclcpp::global_handle(), name, nullptr));
}

} // namespace nros_ament_component_detail

#ifndef RCLCPP_COMPONENTS_REGISTER_NODE
#define RCLCPP_COMPONENTS_REGISTER_NODE(NodeClass)                                                 \
    template <>                                                                                    \
    std::shared_ptr<rclcpp::Node> nros_ament_component_detail::make_component<NodeClass>(          \
        const rclcpp::NodeOptions& options, const char* name) {                                    \
        return nros_ament_component_detail::construct<NodeClass>(options, name);                   \
    }                                                                                              \
    _NROS_RCLCPP_COMPONENT_CONSTRUCT_STATIC(NodeClass)
#endif

#else // freestanding: no allocator, so no `make_component` and no generated main.

#ifndef RCLCPP_COMPONENTS_REGISTER_NODE
#define RCLCPP_COMPONENTS_REGISTER_NODE(NodeClass)                                                 \
    _NROS_RCLCPP_COMPONENT_CONSTRUCT_STATIC(NodeClass)
#endif

#endif
#endif
