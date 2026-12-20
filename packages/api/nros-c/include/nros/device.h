/*
 * Device ports for C nodes: accelerators, cameras and other devices that do
 * work on their own and report completion, as executor event sources.
 *
 * Two roles:
 *
 * - a worker takes a job and completes it (an NPU, a codec, a 2D engine). Open
 *   it on an executor with nros_device_register_worker, then initialise one or
 *   more stages on it with nros_stage_init and submit jobs with
 *   nros_stage_submit. Each finished job's result runs the stage's callback on
 *   the executor.
 * - a source produces data on its own clock (a camera, an IMU FIFO). Register
 *   it with nros_source_init; each item it produces runs the source's
 *   callback on the executor.
 *
 * A device is named by the operation table its board exports (for example
 * `<board>_npu0_ops`), whatever language the port is written in
 * (<nros/device_port.h>).
 *
 * A callback runs as an ordinary executor callback, at the priority of the
 * sched context its handle is bound to (nros_stage_handle, nros_source_handle,
 * rclc_executor_bind_handle_to_sched_context). The executor is never held
 * while the device works.
 *
 * Storage is the caller's: a file-scope static per device, stage and source.
 * It must stay valid, and in place, for the executor's life. Every call here is
 * made from a thread, before the first spin, except nros_stage_submit, which a
 * callback may also make. Errors are rcl_ret_t, like the rest of the C API.
 */
#ifndef NROS_DEVICE_H
#define NROS_DEVICE_H

#include <stddef.h>
#include <stdint.h>

#include <nros/device_port.h>
#include <nros/slot.h>
#include <rclc/rclc.h>

#ifdef __cplusplus
extern "C" {
#endif

/** The 8-byte words of a worker device's storage. */
#define NROS_DEVICE_OPAQUE_U64S 16
/** The 8-byte words of a stage's storage. */
#define NROS_STAGE_OPAQUE_U64S 8
/** The 8-byte words of a source's storage. */
#define NROS_SOURCE_OPAQUE_U64S 16

/** A worker device opened on an executor. */
typedef struct nros_device_s {
    uint64_t _opaque[NROS_DEVICE_OPAQUE_U64S];
} nros_device_t;

/** A stage: jobs go to a worker, results come back to a callback. */
typedef struct nros_stage_s {
    uint64_t _opaque[NROS_STAGE_OPAQUE_U64S];
} nros_stage_t;

/** A source device registered on an executor. */
typedef struct nros_source_s {
    uint64_t _opaque[NROS_SOURCE_OPAQUE_U64S];
} nros_source_t;

/**
 * A stage's result callback. `result->status` is the job's outcome,
 * `result->output` and `result->length` where it is, and
 * `result->captured_at_ns` / `result->captured_stamp_ns` the capture times its
 * job was submitted with. `result` is valid for the call.
 */
typedef void (*nros_stage_callback_t)(const nros_device_result_t* result, void* context);

/**
 * A source's item callback: one item the device produced, with the times the
 * device captured it. `item` is valid for the call.
 */
typedef void (*nros_source_callback_t)(const nros_device_result_t* item, void* context);

/**
 * Open the worker whose port is `ops` on `executor`, into `device`.
 *
 * A device has one owner: opening a table that is already open returns
 * RCLC_RET_ALREADY_EXISTS. A table whose `abi_version` this runtime does not
 * speak, or that lacks `submit` or `take`, returns RCL_RET_INVALID_ARGUMENT.
 * An image opens at most 16 devices whose ports are written in C; past that,
 * RCLC_RET_BAD_SEQUENCE. `ops` must stay valid for the executor's life.
 */
rcl_ret_t nros_device_register_worker(rclc_executor_t* executor, const nros_worker_port_ops_t* ops,
                                      nros_device_t* device);

/**
 * Initialise `stage` on `device`: each finished job's result runs `callback`
 * with `context`. Claims one of the executor's handles; RCLC_RET_FULL when
 * none is left.
 */
rcl_ret_t nros_stage_init(nros_stage_t* stage, nros_device_t* device,
                          nros_stage_callback_t callback, void* context);

/**
 * Submit `job` to the stage's worker. `captured_at_ns` is the monotonic time
 * its input was captured, which a data age is measured against;
 * `captured_stamp_ns` the wall clock read at the same instant, in nanoseconds
 * since the epoch, which a message header takes. Both reach the result.
 *
 * Returns at once. The job's buffers must stay valid until the result
 * arrives. One job runs at a time on a worker: RCLC_RET_TRY_AGAIN while one is
 * running. A port's refusal comes back as RCLC_RET_REJECTED,
 * RCL_RET_UNSUPPORTED, RCL_RET_TIMEOUT or RCL_RET_ERROR.
 */
rcl_ret_t nros_stage_submit(const nros_stage_t* stage, const nros_device_job_t* job,
                            int64_t captured_at_ns, int64_t captured_stamp_ns);

/** The stage's handle, for rclc_executor_bind_handle_to_sched_context. */
size_t nros_stage_handle(const nros_stage_t* stage);

/**
 * Register the source whose port is `ops` on `executor`, into `source`, and
 * start it: each item it produces runs `callback` with `context`. Claims one
 * of the executor's handles. Refusals as nros_device_register_worker; a table
 * must have `start`, `take` and `stop`.
 */
rcl_ret_t nros_source_init(nros_source_t* source, rclc_executor_t* executor,
                           const nros_source_port_ops_t* ops, nros_source_callback_t callback,
                           void* context);

/** Stop the source producing. */
rcl_ret_t nros_source_stop(const nros_source_t* source);

/** The source's handle, for rclc_executor_bind_handle_to_sched_context. */
size_t nros_source_handle(const nros_source_t* source);

/**
 * A buffer view of the slot `*slot` owns: its bytes and their size, for a job
 * or a result. The slot keeps ownership: the view is valid until the slot is
 * released, so release it only after the device is done with the buffer. An
 * empty handle gives `{NULL, 0}` (a debug build asserts, as nros_slot_data
 * does).
 */
nros_device_buffer_t nros_device_slot_view(const nros_slot_t* slot);

#ifdef __cplusplus
}
#endif

#endif /* NROS_DEVICE_H */
