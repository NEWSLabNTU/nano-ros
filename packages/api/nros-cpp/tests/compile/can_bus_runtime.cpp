// Issue #6201 — `rclcpp::can::Bus` over the CAN frame driver, at run time.
//
// Built twice by `just check cpp-runtime`:
//   - against the C mock backend (`nros-can-mock/c/census_mock.c`): open
//     succeeds, the C header's frame check decides each send, recv is empty;
//   - with -DNROS_CAN_TEST_NO_BACKEND against the board's weak fail-loud
//     defaults (`nros-board-common/c/nros_board_can_unsupported.c`): open
//     reports ENOTSUP, which `Status::no_backend()` names.
// Either way the program exits 0 on success and 1 at the first failed check.

#include <cstdio>
#include <cstring>

#include "rclcpp/can.hpp"

namespace {

int failures = 0;

void check(bool cond, const char* what) {
    if (!cond) {
        std::printf("FAIL: %s\n", what);
        ++failures;
    }
}

} // namespace

int main() {
    using rclcpp::can::Bus;
    using rclcpp::can::Frame;
    using rclcpp::can::Status;

    // Names: every code the C header defines, and the fallback.
    check(std::strcmp(Status::name_of(NROS_PLATFORM_CAN_OK), "OK") == 0, "name OK");
    check(std::strcmp(Status::name_of(NROS_PLATFORM_CAN_ENOTSUP), "ENOTSUP") == 0, "name ENOTSUP");
    check(std::strcmp(Status::name_of(NROS_PLATFORM_CAN_EIO), "EIO") == 0, "name EIO");
    check(std::strcmp(Status::name_of(-100), "E?") == 0, "name of an unknown code");

    const uint8_t payload[8] = {1, 2, 3, 4, 5, 6, 7, 8};
    const Frame frames[3] = {
        rclcpp::can::classic_frame(0x100u, payload, 8u),
        rclcpp::can::classic_frame(0x101u, payload, 8u),
        rclcpp::can::classic_frame(0x102u, payload, 8u),
    };

    Bus bus;
    check(!bus.is_open(), "a new Bus is closed");

#ifdef NROS_CAN_TEST_NO_BACKEND
    const Status st = bus.open();
    check(!st.ok(), "open fails with no backend");
    check(st.no_backend(), "open reports no backend (ENOTSUP)");
    check(!bus.is_open(), "a failed open leaves the Bus closed");
    std::size_t sent = 99;
    const Status bs = bus.send_batch(frames, 3, 0, &sent);
    check(bs.no_backend() && sent == 0u, "send_batch with no backend sends nothing");
#else
    const Status st = bus.open(nullptr, false);
    check(st.ok(), "open succeeds on the mock");
    check(bus.is_open(), "an opened Bus is open");
    check(!bus.fd_active(), "a classic open has no FD");

    check(bus.send(frames[0], 1000u).ok(), "a valid classic frame is sent");

    std::size_t sent = 0;
    check(bus.send_batch(frames, 3, 1000u, &sent).ok() && sent == 3u, "a batch of three is sent");

    // The C header's single frame check decides validity.
    const Frame too_long = rclcpp::can::classic_frame(0x100u, payload, 9u);
    check(bus.send(too_long, 0u).code() == NROS_PLATFORM_CAN_EINVAL,
          "a 9-byte classic frame is EINVAL");
    Frame fd = frames[0];
    fd.flags = NROS_PLATFORM_CAN_FLAG_FD;
    check(bus.send(fd, 0u).code() == NROS_PLATFORM_CAN_ENOFD,
          "an FD frame on a classic handle is ENOFD");
    const Frame bad_id = rclcpp::can::classic_frame(0x800u, payload, 8u);
    check(bus.send(bad_id, 0u).code() == NROS_PLATFORM_CAN_EINVAL,
          "an 11-bit id above 0x7FF is EINVAL");
    check(rclcpp::can::classic_frame(0x800u, payload, 8u, true).flags == NROS_PLATFORM_CAN_FLAG_EXT,
          "extended sets the EXT flag");

    // A batch stops at its first failure and reports how many went out.
    const Frame mixed[3] = {frames[0], too_long, frames[2]};
    const Status ms = bus.send_batch(mixed, 3, 0u, &sent);
    check(ms.code() == NROS_PLATFORM_CAN_EINVAL && sent == 1u, "a batch stops at the bad frame");
    check(bus.send_batch(nullptr, 1, 0u, &sent).code() == NROS_PLATFORM_CAN_EINVAL && sent == 0u,
          "a null batch is EINVAL");
    check(bus.send_batch(nullptr, 0, 0u, &sent).ok() && sent == 0u, "an empty batch is OK");

    Frame in{};
    check(bus.recv(in, 0u).code() == NROS_PLATFORM_CAN_EAGAIN, "recv on the mock is EAGAIN");

    // Reopen with FD: open closes first.
    check(bus.open(nullptr, true).ok() && bus.fd_active(), "a reopen with FD carries FD");
    check(bus.send(fd, 0u).ok(), "an FD frame on an FD handle is sent");

    bus.close();
    check(!bus.is_open(), "close closes");
    check(bus.send(frames[0], 0u).code() == NROS_PLATFORM_CAN_ENOTOPEN,
          "send after close is ENOTOPEN");
    bus.close(); // idempotent
#endif

    if (failures != 0) {
        std::printf("can_bus_runtime: %d check(s) failed\n", failures);
        return 1;
    }
    std::printf("can_bus_runtime: OK\n");
    return 0;
}
