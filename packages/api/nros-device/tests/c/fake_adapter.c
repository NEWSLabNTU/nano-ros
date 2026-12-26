/*
 * A fake worker port written in C, over <nros/device_port.h> alone: the
 * adapter a board package writes, minus the hardware. It holds one job.
 * `submit` keeps the job and signals its completion at once, from thread
 * context; the next `take` answers it with status OK, the input copied to the
 * output, and the input's length as the result length.
 */
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#include <nros/device_port.h>

static nros_device_job_t pending;
static int has_pending;

static nros_device_ret_t fake_submit(void* user_data, const nros_device_job_t* job,
                                     nros_completion_t done) {
    (void)user_data;
    if (has_pending) {
        return NROS_DEVICE_RET_REJECTED;
    }
    pending = *job;
    has_pending = 1;
    nros_completion_signal(done);
    return NROS_DEVICE_RET_OK;
}

static nros_device_ret_t fake_take(void* user_data, nros_device_result_t* out) {
    (void)user_data;
    if (!has_pending) {
        return NROS_DEVICE_RET_PENDING;
    }
    has_pending = 0;
    size_t n = pending.input.size;
    if (n > pending.output.size) {
        n = pending.output.size;
    }
    if (n > 0) {
        memcpy(pending.output.data, pending.input.data, n);
    }
    out->output = pending.output;
    out->length = pending.input.size;
    out->status = NROS_DEVICE_RET_OK;
    return NROS_DEVICE_RET_OK;
}

/* The operation table the Rust test opens with `WorkerHandle::from_c`. */
const nros_worker_port_ops_t nros_device_fake_adapter_ops = {
    .abi_version = NROS_DEVICE_PORT_ABI_V1,
    ._reserved = 0,
    .user_data = NULL,
    .submit = fake_submit,
    .take = fake_take,
    .cancel = NULL,
};
