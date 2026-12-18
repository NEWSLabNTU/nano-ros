// GitHub #7115 -- a package that groups its interface files
// (`<pkg>/status/msg/`, `<pkg>/routing/srv/`) gets its Cyclone descriptors
// through the per-message hook. The hook took the package root as "the parent
// of msg/", which is the group folder here, and the converter stopped on a
// missing `package.xml`. Building this test is most of the check; running it
// asks the registry for one type of each kind.

#include <cstdio>
#include <cstring>

#include <dds/dds.h>

extern "C" const dds_topic_descriptor_t *
nros_rmw_cyclonedds_find_descriptor(const char *type_name);

int main() {
    const char *names[] = {
        "grouped_msgs::msg::dds_::Status_",
        "grouped_msgs::srv::dds_::SetRoute_Request_",
        "grouped_msgs::srv::dds_::SetRoute_Response_",
    };
    for (const char *type_name : names) {
        const dds_topic_descriptor_t *desc =
            nros_rmw_cyclonedds_find_descriptor(type_name);
        if (desc == nullptr) {
            std::fprintf(stderr, "registry returned NULL for %s\n", type_name);
            return 1;
        }
        if (std::strcmp(desc->m_typename, type_name) != 0) {
            std::fprintf(stderr, "descriptor m_typename=%s, expected %s\n",
                         desc->m_typename, type_name);
            return 2;
        }
        std::printf("OK %s\n", desc->m_typename);
    }
    return 0;
}
