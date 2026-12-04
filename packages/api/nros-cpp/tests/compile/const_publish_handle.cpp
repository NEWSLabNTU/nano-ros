// issue 3114 (W3c) -- a const method publishes through its publisher handle.
//
// The usual Autoware shape is a `const` helper that publishes:
//
//     void publish_status() const { pub_->publish(msg); }
//
// Upstream's handle is a `std::shared_ptr`, which is shallow-const, so that
// compiles there. Ours is `rclcpp::Owned<Publisher<M>>`, deep-const by design,
// so `operator-> const` gives a `const Publisher<M>*` and `publish` must be
// callable on it. Sending does not change the publisher, so `publish` (every
// form), `publish_serialized`, `publish_streamed` and `assert_liveliness`
// are const.
//
// Compile-only, on the freestanding surface and on the hosted one (`just
// check cpp-headers` builds it both ways): the defect was "discards
// qualifiers", which a compiler answers without running anything.

#include <cstddef>
#include <cstdint>
#include <cstring>

#include <rclcpp/rclcpp.hpp>

namespace {

struct Status {
    int32_t data = 0;
    static constexpr const char* TYPE_NAME = "demo_msgs::msg::dds_::Status_";
    static constexpr const char* TYPE_HASH = "RIHS01_stub_status";
    static constexpr size_t SERIALIZED_SIZE_MAX = 8;
    static int ffi_publish(void* handle, const void* m) {
        uint8_t buf[8] = {0x00, 0x01, 0x00, 0x00, 0, 0, 0, 0};
        std::memcpy(buf + 4, &static_cast<const Status*>(m)->data, 4);
        return nros_cpp_publish_raw(handle, buf, sizeof(buf));
    }
    static int ffi_serialize(const void*, uint8_t*, size_t, size_t*) { return -1; }
    static int ffi_deserialize(const uint8_t*, size_t, void*) { return -1; }
};

class Reporter {
  public:
    rclcpp::Owned<rclcpp::Publisher<Status>> pub_;

    // Each of these is a const method reaching the publisher through the
    // handle, as ported code does.
    void publish_status() const {
        Status msg;
        msg.data = 1;
        (void)pub_->publish(msg);
    }
    void publish_bytes() const {
        const uint8_t bytes[8] = {0x00, 0x01, 0x00, 0x00, 1, 0, 0, 0};
        (void)pub_->publish_serialized(bytes, sizeof(bytes));
    }
    void publish_in_chunks() const {
        (void)pub_->publish_streamed(8, [](uint8_t* chunk, size_t cap) -> size_t {
            const size_t n = cap < 8 ? cap : 8;
            std::memset(chunk, 0, n);
            return n;
        });
    }
    void still_alive() const { (void)pub_->assert_liveliness(); }
};

} // namespace

// The const view of a publisher has the send verbs.
void const_publish_probe(const Reporter& r) {
    r.publish_status();
    r.publish_bytes();
    r.publish_in_chunks();
    r.still_alive();
}
