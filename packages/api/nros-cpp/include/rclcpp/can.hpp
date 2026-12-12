// nros-cpp: a C++ surface over the CAN frame driver (<nros/platform_can.h>)
// Freestanding C++14: no exceptions, no STL.

/**
 * @file can.hpp
 * @brief `rclcpp::can::Bus`, an RAII handle over the CAN frame driver, and
 *        `rclcpp::can::Status`, its result.
 *
 * The C ABI in `<nros/platform_can.h>` is five calls over caller storage.
 * rclcpp has no CAN API; this is a nano-ros extension that wraps those calls
 * for C++: one handle, close-before-open, the `NROS_PLATFORM_CAN_E*` code
 * turned into a name for a log line, and a loop for a multi-frame command.
 *
 * What it adds over the C calls, and nothing more:
 *
 *  - `Bus` owns the handle storage, zero-initialises it and closes it in its
 *    destructor. It neither copies nor moves: an open handle must not move
 *    (a backend may keep a kernel object inside it), so a `Bus` lives where
 *    it is declared (a member, a static).
 *  - `Status` carries the code, says whether it is OK, and names it
 *    (`"ENOTSUP"`); it is `NROS_NODISCARD`, so a dropped send result warns.
 *  - `send_batch` sends frames in order and stops at the first failure,
 *    reporting how many went out.
 *
 * The frame type is the C one (`rclcpp::can::Frame` is an alias), and frame
 * validity is the C header's single check (`nros_platform_can_frame_check`),
 * applied by every backend: this header does not restate either.
 *
 * Every image links some definition of the five calls, so this header always
 * links. Where the board has no CAN backend the definitions are fail-loud
 * defaults: `open` returns `NROS_PLATFORM_CAN_ENOTSUP`, which
 * `Status::no_backend()` reports.
 */

#ifndef NROS_RCLCPP_CAN_HPP
#define NROS_RCLCPP_CAN_HPP

#include <cstddef>
#include <cstdint>

#include <nros/platform_can.h>

#include "rclcpp/result.hpp" // NROS_NODISCARD

namespace rclcpp {
namespace can {

/// One CAN or CAN FD frame: the C ABI's frame, unchanged. `len` is the payload
/// in bytes, never a DLC.
using Frame = nros_platform_can_frame_t;

/// The result of a frame-driver call: an `NROS_PLATFORM_CAN_*` code.
class NROS_NODISCARD Status {
  public:
    constexpr explicit Status(int8_t code) noexcept : code_(code) {}

    /// The raw `NROS_PLATFORM_CAN_*` code (0 on success, negative otherwise).
    constexpr int8_t code() const noexcept { return code_; }
    constexpr bool ok() const noexcept { return code_ == NROS_PLATFORM_CAN_OK; }
    constexpr explicit operator bool() const noexcept { return ok(); }

    /// True when the image has no CAN backend for this device: the board's
    /// fail-loud default, or a backend without this call or flag.
    constexpr bool no_backend() const noexcept { return code_ == NROS_PLATFORM_CAN_ENOTSUP; }

    /// The code's name, for a log line: "OK", "EINVAL", ... ; "E?" for a code
    /// the C header does not define.
    const char* name() const noexcept { return name_of(code_); }

    static const char* name_of(int8_t code) noexcept {
        switch (code) {
        case NROS_PLATFORM_CAN_OK:
            return "OK";
        case NROS_PLATFORM_CAN_EINVAL:
            return "EINVAL";
        case NROS_PLATFORM_CAN_ENOTOPEN:
            return "ENOTOPEN";
        case NROS_PLATFORM_CAN_ENOFD:
            return "ENOFD";
        case NROS_PLATFORM_CAN_EAGAIN:
            return "EAGAIN";
        case NROS_PLATFORM_CAN_EBUSOFF:
            return "EBUSOFF";
        case NROS_PLATFORM_CAN_ENOTSUP:
            return "ENOTSUP";
        case NROS_PLATFORM_CAN_ENODEV:
            return "ENODEV";
        case NROS_PLATFORM_CAN_EIO:
            return "EIO";
        default:
            return "E?";
        }
    }

  private:
    int8_t code_;
};

/// An RAII handle on one CAN device. Not copyable, not movable.
class Bus {
  public:
    Bus() noexcept : handle_{} {}
    ~Bus() { close(); }

    Bus(const Bus&) = delete;
    Bus& operator=(const Bus&) = delete;
    Bus(Bus&&) = delete;
    Bus& operator=(Bus&&) = delete;

    /// Open `device` (nullptr: the image's device, the one its board stack
    /// names). `want_fd` asks for CAN FD; `fd_active()` says afterwards
    /// whether it is active. An open handle is closed first, so `open` also
    /// reopens.
    Status open(const char* device = nullptr, bool want_fd = false) noexcept {
        close();
        const int8_t rc = nros_platform_can_open(&handle_, device, want_fd ? 1u : 0u);
        open_ = (rc == NROS_PLATFORM_CAN_OK);
        return Status(rc);
    }

    /// True after a successful `open`, until `close`.
    bool is_open() const noexcept { return open_; }

    /// True when the handle was opened with `want_fd` and the device carries
    /// CAN FD.
    bool fd_active() const noexcept { return nros_platform_can_fd_active(&handle_) != 0u; }

    /// Send one frame, waiting at most `timeout_us` for the controller to take
    /// it (0: do not wait). OK means accepted; with
    /// `NROS_PLATFORM_CAN_SEND_WAIT_TX` in the frame's flags, sent.
    Status send(const Frame& frame, uint32_t timeout_us) noexcept {
        return Status(nros_platform_can_send(&handle_, &frame, timeout_us));
    }

    /// Send `count` frames in order, each with `timeout_us`, stopping at the
    /// first that fails; that failure is the result. `sent`, when not null,
    /// receives how many frames the controller took.
    Status send_batch(const Frame* frames, std::size_t count, uint32_t timeout_us,
                      std::size_t* sent = nullptr) noexcept {
        std::size_t n = 0;
        int8_t rc = NROS_PLATFORM_CAN_OK;
        if (frames == nullptr && count != 0u) {
            rc = NROS_PLATFORM_CAN_EINVAL;
        }
        while (rc == NROS_PLATFORM_CAN_OK && n < count) {
            rc = nros_platform_can_send(&handle_, &frames[n], timeout_us);
            if (rc == NROS_PLATFORM_CAN_OK) {
                ++n;
            }
        }
        if (sent != nullptr) {
            *sent = n;
        }
        return Status(rc);
    }

    /// Receive one frame, waiting at most `timeout_us` (0: poll). `EAGAIN`
    /// when nothing arrived; `ENOTSUP` on a backend without receive.
    Status recv(Frame& frame, uint32_t timeout_us) noexcept {
        return Status(nros_platform_can_recv(&handle_, &frame, timeout_us));
    }

    /// Close the handle. Idempotent.
    void close() noexcept {
        nros_platform_can_close(&handle_);
        open_ = false;
    }

    /// The C handle, for a call this class does not wrap.
    nros_platform_can_t* native_handle() noexcept { return &handle_; }

  private:
    nros_platform_can_t handle_;
    bool open_ = false;
};

/// A classic (non-FD) data frame with an 11-bit id, or a 29-bit one when
/// `extended`. Copies `len` bytes of `data` (at most 8; any more are not
/// copied and the length is kept, so the driver's frame check refuses it).
inline Frame classic_frame(uint32_t id, const uint8_t* data, uint8_t len,
                           bool extended = false) noexcept {
    Frame f{};
    f.id = id;
    f.flags =
        extended ? static_cast<uint8_t>(NROS_PLATFORM_CAN_FLAG_EXT) : static_cast<uint8_t>(0u);
    f.len = len;
    const uint8_t n = len <= NROS_PLATFORM_CAN_CLASSIC_MAX_LEN
                          ? len
                          : static_cast<uint8_t>(NROS_PLATFORM_CAN_CLASSIC_MAX_LEN);
    for (uint8_t i = 0; data != nullptr && i < n; ++i) {
        f.data[i] = data[i];
    }
    return f;
}

} // namespace can
} // namespace rclcpp

#endif // NROS_RCLCPP_CAN_HPP
