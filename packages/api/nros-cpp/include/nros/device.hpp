// Device ports for C++ nodes: accelerators, cameras and other devices that do
// work on their own and report completion, as executor event sources.
//
// The C++ face of <nros/device.h>. A worker is opened on an executor and runs
// jobs submitted through stages; a source produces items on its own clock. A
// device is named by the operation table its board exports, whatever language
// its port is written in. Results and items run on the executor as ordinary
// callbacks, at the priority of the sched context their handle is bound to.
//
// Every object here holds the device state in place, so none of them can be
// copied or moved, and each must outlive the executor's spinning: declare
// them as statics or as members of something that does. Open them before the
// first spin. The header uses no standard library.
#ifndef NROS_DEVICE_HPP
#define NROS_DEVICE_HPP

#include <stddef.h>
#include <stdint.h>

#include "rclcpp/executor.hpp"
#include "rclcpp/result.hpp"

#include <nros/device.h>
#include <nros/slot.hpp>

namespace nros_device {

/// The C executor a C++ executor carries, which the device calls take.
inline rclc_executor_t* c_executor(::rclcpp::Executor& executor) {
    return static_cast<rclc_executor_t*>(nros_cpp_device_executor(executor.handle()));
}

/// A worker device, opened on an executor. Stages submit jobs to it.
class Worker {
  public:
    Worker() : device_() {}
    Worker(const Worker&) = delete;
    Worker& operator=(const Worker&) = delete;

    /// Open the worker whose port is `ops` on `executor`. A device has one
    /// owner: a second open of the same table is refused.
    ::rclcpp::Result open(::rclcpp::Executor& executor, const nros_worker_port_ops_t& ops) {
        rclc_executor_t* exec = c_executor(executor);
        if (exec == nullptr) return ::rclcpp::Result(::rclcpp::ErrorCode::NotInitialized);
        return ::rclcpp::Result(nros_device_register_worker(exec, &ops, &device_));
    }

    /// The C device, for nros_stage_init.
    nros_device_t* c_device() { return &device_; }

  private:
    nros_device_t device_;
};

/// A stage: jobs go to a worker, and each result runs a handler on the
/// executor.
class Stage {
  public:
    Stage() : stage_() {}
    Stage(const Stage&) = delete;
    Stage& operator=(const Stage&) = delete;

    /// Open the stage on `worker`; each finished job's result runs
    /// `callback(result, context)`.
    ::rclcpp::Result open(Worker& worker, nros_stage_callback_t callback, void* context) {
        return ::rclcpp::Result(nros_stage_init(&stage_, worker.c_device(), callback, context));
    }

    /// Open the stage on `worker`; each finished job's result runs
    /// `handler(result)`, with `result` a `const nros_device_result_t&`.
    /// `handler` must outlive the executor's spinning.
    template <typename Handler>::rclcpp::Result open(Worker& worker, Handler& handler) {
        return open(worker, &Stage::trampoline<Handler>, &handler);
    }

    /// Submit `job`, with the monotonic time its input was captured and the
    /// wall clock read at the same instant (nanoseconds since the epoch). Both
    /// reach the result. Returns at once; the job's buffers must stay valid
    /// until the result arrives. TryAgain while the worker runs a job.
    ::rclcpp::Result submit(const nros_device_job_t& job, int64_t captured_at_ns,
                            int64_t captured_stamp_ns) const {
        return ::rclcpp::Result(
            nros_stage_submit(&stage_, &job, captured_at_ns, captured_stamp_ns));
    }

    /// The stage's handle, for binding it to a sched context.
    size_t handle() const { return nros_stage_handle(&stage_); }

  private:
    template <typename Handler>
    static void trampoline(const nros_device_result_t* result, void* context) {
        (*static_cast<Handler*>(context))(*result);
    }

    nros_stage_t stage_;
};

/// A source device: each item it produces runs a handler on the executor.
class Source {
  public:
    Source() : source_() {}
    Source(const Source&) = delete;
    Source& operator=(const Source&) = delete;

    /// Register the source whose port is `ops` on `executor` and start it;
    /// each item runs `callback(item, context)`.
    ::rclcpp::Result open(::rclcpp::Executor& executor, const nros_source_port_ops_t& ops,
                          nros_source_callback_t callback, void* context) {
        rclc_executor_t* exec = c_executor(executor);
        if (exec == nullptr) return ::rclcpp::Result(::rclcpp::ErrorCode::NotInitialized);
        return ::rclcpp::Result(nros_source_init(&source_, exec, &ops, callback, context));
    }

    /// Register and start the source; each item runs `handler(item)`, with
    /// `item` a `const nros_device_result_t&`. `handler` must outlive the
    /// executor's spinning.
    template <typename Handler>
    ::rclcpp::Result open(::rclcpp::Executor& executor, const nros_source_port_ops_t& ops,
                          Handler& handler) {
        return open(executor, ops, &Source::trampoline<Handler>, &handler);
    }

    /// Stop the source producing.
    ::rclcpp::Result stop() const { return ::rclcpp::Result(nros_source_stop(&source_)); }

    /// The source's handle, for binding it to a sched context.
    size_t handle() const { return nros_source_handle(&source_); }

  private:
    template <typename Handler>
    static void trampoline(const nros_device_result_t* item, void* context) {
        (*static_cast<Handler*>(context))(*item);
    }

    nros_source_t source_;
};

/// A buffer view of the slot `slot` owns, for a job or a result: its bytes
/// and their size. The slot keeps ownership, so the view is valid until the
/// slot is released or moved from. An empty slot gives `{nullptr, 0}` and is
/// counted as a misuse, as `Slot::data()` is.
inline nros_device_buffer_t slot_view(const ::nros_slot::Slot& slot) noexcept {
    nros_device_buffer_t view;
    view.data = slot.data();
    view.size = slot.size();
    return view;
}

} // namespace nros_device

#endif // NROS_DEVICE_HPP
