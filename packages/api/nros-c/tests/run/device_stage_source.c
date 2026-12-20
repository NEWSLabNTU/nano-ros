/*
 * The C device API (<nros/device.h>), run: a worker port and a source port
 * written in C, driven from a C node through the exported Rust device logic.
 *
 * What it asserts, each against a control:
 *   1. a worker opens once; a second open of the same table, a table of
 *      another ABI version and a table without `take` are refused;
 *   2. a stage's submit reaches the port, the result reaches the stage's
 *      callback with the output the port wrote and BOTH capture times the job
 *      was submitted with, and nothing runs before the completion is spun;
 *   3. a submit while the worker is running a job is refused with
 *      RCLC_RET_TRY_AGAIN, and accepted again once its result has arrived;
 *   4. a port's refusal of a job comes back as RCLC_RET_REJECTED;
 *   5. a source delivers every item the port has ready on one completion, in
 *      order, and `nros_source_stop` reaches the port;
 *   6. each registration claims one executor handle.
 *
 * Same stub backend and archive as the other run probes: no router, no network.
 */

#include "stub_rmw_backend.h"

#include <nros/device.h>
#include <rclc/rclc.h>

#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* The registration hook every C image owes `rclc_support_init`. */
void nros_app_register_backends(void);
void nros_app_register_backends(void) {
    (void)nros_stub_rmw_register();
}

static int s_failures = 0;

#define CHECK(cond, msg)                                                                           \
    do {                                                                                           \
        if (!(cond)) {                                                                             \
            fprintf(stderr, "FAIL: %s (%s:%d)\n", (msg), __FILE__, __LINE__);                      \
            s_failures++;                                                                          \
        }                                                                                          \
    } while (0)

#define CHECK_RET(expr, expected, msg)                                                             \
    do {                                                                                           \
        rcl_ret_t _r = (expr);                                                                     \
        if (_r != (expected)) {                                                                    \
            fprintf(stderr, "FAIL: %s -- got %d, expected %d (%s:%d)\n", (msg), (int)_r,           \
                    (int)(expected), __FILE__, __LINE__);                                          \
            s_failures++;                                                                          \
        }                                                                                          \
    } while (0)

/* ---- A worker port: upper-cases its input into its output ---------------- */

static struct {
    nros_completion_t done;
    nros_device_job_t job;
    bool finished;
    bool reject_next;
    int submits;
} s_npu;

static nros_device_ret_t npu_submit(void* ud, const nros_device_job_t* job,
                                    nros_completion_t done) {
    (void)ud;
    s_npu.submits++;
    if (s_npu.reject_next) {
        s_npu.reject_next = false;
        return NROS_DEVICE_RET_REJECTED;
    }
    s_npu.done = done;
    s_npu.job = *job;
    s_npu.finished = false;
    return NROS_DEVICE_RET_OK;
}

static nros_device_ret_t npu_take(void* ud, nros_device_result_t* out) {
    (void)ud;
    if (!s_npu.finished) {
        return NROS_DEVICE_RET_PENDING;
    }
    const char* in = (const char*)s_npu.job.input.data;
    char* o = (char*)s_npu.job.output.data;
    size_t n =
        s_npu.job.input.size < s_npu.job.output.size ? s_npu.job.input.size : s_npu.job.output.size;
    for (size_t i = 0; i < n; i++) {
        o[i] = (in[i] >= 'a' && in[i] <= 'z') ? (char)(in[i] - 'a' + 'A') : in[i];
    }
    out->output = s_npu.job.output;
    out->length = n;
    out->status = NROS_DEVICE_RET_OK;
    return NROS_DEVICE_RET_OK;
}

/* The device finishing: its interrupt handler's work, from a thread here. */
static void npu_finish(void) {
    s_npu.finished = true;
    nros_completion_signal(s_npu.done);
}

static const nros_worker_port_ops_t npu_ops = {
    NROS_DEVICE_PORT_ABI_V1, 0, NULL, npu_submit, npu_take, NULL};
static const nros_worker_port_ops_t npu_ops_v2 = {
    NROS_DEVICE_PORT_ABI_V1 + 1, 0, NULL, npu_submit, npu_take, NULL};
static const nros_worker_port_ops_t npu_ops_no_take = {
    NROS_DEVICE_PORT_ABI_V1, 0, NULL, npu_submit, NULL, NULL};

/* ---- A source port: a FIFO of numbered items ------------------------------ */

static struct {
    nros_completion_t ready;
    int queued[8];
    int head, tail;
    bool started, stopped;
} s_cam;

static nros_device_ret_t cam_start(void* ud, nros_completion_t ready) {
    (void)ud;
    s_cam.ready = ready;
    s_cam.started = true;
    return NROS_DEVICE_RET_OK;
}

static nros_device_ret_t cam_take(void* ud, nros_device_result_t* out) {
    (void)ud;
    if (s_cam.head == s_cam.tail) {
        return NROS_DEVICE_RET_PENDING;
    }
    int v = s_cam.queued[s_cam.head++];
    out->length = (size_t)v;
    out->captured_at_ns = 1000 + v;
    out->captured_stamp_ns = 5000 + v;
    out->status = NROS_DEVICE_RET_OK;
    return NROS_DEVICE_RET_OK;
}

static void cam_stop(void* ud) {
    (void)ud;
    s_cam.stopped = true;
}

static const nros_source_port_ops_t cam_ops = {
    NROS_DEVICE_PORT_ABI_V1, 0, NULL, cam_start, cam_take, cam_stop};

/* ---- The node's side -------------------------------------------------------- */

static nros_device_t s_dev;
static nros_device_t s_dev_twice, s_dev_v2, s_dev_no_take;
static nros_stage_t s_stage;
static nros_source_t s_src;

static int s_results;
static nros_device_result_t s_last;
static void* s_last_ctx;
static int s_stage_ctx_tag;

static void on_result(const nros_device_result_t* r, void* ctx) {
    s_results++;
    s_last = *r;
    s_last_ctx = ctx;
}

static int s_items[8];
static int s_item_count;

static void on_item(const nros_device_result_t* item, void* ctx) {
    (void)ctx;
    if (s_item_count < 8) {
        s_items[s_item_count] = (int)item->length;
    }
    if (item->captured_at_ns != 1000 + (int64_t)item->length ||
        item->captured_stamp_ns != 5000 + (int64_t)item->length) {
        s_failures++;
        fprintf(stderr, "FAIL: an item's capture times did not come through\n");
    }
    s_item_count++;
}

static void spin_a_few(rclc_executor_t* executor) {
    for (int i = 0; i < 3; i++) {
        (void)rclc_executor_spin_some(executor, 0);
    }
}

int main(void) {
    setenv("NROS_RMW", NROS_STUB_RMW_NAME, 1);

    struct rclc_support_t support = rclc_support_get_zero_initialized();
    CHECK_RET(rclc_support_init_rmw(&support, "stub://none", 45, "device_stage_source",
                                    NROS_STUB_RMW_NAME),
              RCL_RET_OK, "support opened on the stub backend");
    struct rclc_executor_t executor = rclc_executor_get_zero_initialized_executor();
    CHECK_RET(rclc_executor_init(&executor, &support.context, 8, NULL), RCL_RET_OK,
              "executor initialised");

    /* ---- 1. Opening a worker ---------------------------------------------- */
    CHECK_RET(nros_device_register_worker(&executor, &npu_ops, &s_dev), RCL_RET_OK,
              "the worker opens");
    CHECK_RET(nros_device_register_worker(&executor, &npu_ops, &s_dev_twice),
              RCLC_RET_ALREADY_EXISTS, "a device has one owner: the second open is refused");
    CHECK_RET(nros_device_register_worker(&executor, &npu_ops_v2, &s_dev_v2),
              RCL_RET_INVALID_ARGUMENT, "a table of another ABI version is refused");
    CHECK_RET(nros_device_register_worker(&executor, &npu_ops_no_take, &s_dev_no_take),
              RCL_RET_INVALID_ARGUMENT, "a table without take is refused");
    CHECK_RET(nros_device_register_worker(NULL, &npu_ops, &s_dev_twice), RCL_RET_INVALID_ARGUMENT,
              "a null executor is refused");

    /* ---- 6. Handles ---------------------------------------------------------- */
    const int handles_before = rclc_executor_get_handle_count(&executor);
    CHECK_RET(nros_stage_init(&s_stage, &s_dev, on_result, &s_stage_ctx_tag), RCL_RET_OK,
              "the stage initialises");
    CHECK(rclc_executor_get_handle_count(&executor) == handles_before + 1,
          "a stage claims one executor handle");
    CHECK(nros_stage_handle(&s_stage) != (size_t)-1, "the stage has a handle to bind");

    /* ---- 2. A job, through to its result ---------------------------------- */
    char in[] = "frame";
    char out[8] = {0};
    nros_device_job_t job = {NULL, {in, 5}, {out, sizeof out}};
    CHECK_RET(nros_stage_submit(&s_stage, &job, 111, 222), RCL_RET_OK, "the job is submitted");
    CHECK(s_npu.submits == 1, "the submit reached the port");
    spin_a_few(&executor);
    CHECK(s_results == 0, "control: nothing runs before the device completes");

    /* ---- 3. Busy ------------------------------------------------------------ */
    CHECK_RET(nros_stage_submit(&s_stage, &job, 0, 0), RCLC_RET_TRY_AGAIN,
              "a submit while the worker runs a job is refused");
    CHECK(s_npu.submits == 1, "the refused submit never reached the port");

    npu_finish();
    spin_a_few(&executor);
    CHECK(s_results == 1, "the result reached the stage's callback once");
    CHECK(s_last_ctx == &s_stage_ctx_tag, "the callback got the stage's context");
    CHECK(s_last.status == NROS_DEVICE_RET_OK, "the result's status is OK");
    CHECK(s_last.length == 5 && memcmp(out, "FRAME", 5) == 0, "the output is what the port wrote");
    CHECK(s_last.captured_at_ns == 111 && s_last.captured_stamp_ns == 222,
          "both capture times came through, unsplit");

    CHECK_RET(nros_stage_submit(&s_stage, &job, 333, 444), RCL_RET_OK,
              "the worker takes a job again once its result arrived");
    npu_finish();
    spin_a_few(&executor);
    CHECK(s_results == 2 && s_last.captured_at_ns == 333, "the second result arrived");

    /* ---- 4. A port's refusal -------------------------------------------- */
    s_npu.reject_next = true;
    CHECK_RET(nros_stage_submit(&s_stage, &job, 0, 0), RCLC_RET_REJECTED,
              "a port's refusal comes back as RCLC_RET_REJECTED");
    CHECK_RET(nros_stage_submit(&s_stage, &job, 555, 666), RCL_RET_OK,
              "a refused job does not leave the worker busy");
    npu_finish();
    spin_a_few(&executor);
    CHECK(s_results == 3, "the job after a refusal completed");

    /* ---- 5. A source ---------------------------------------------------------- */
    const int handles_src = rclc_executor_get_handle_count(&executor);
    CHECK_RET(nros_source_init(&s_src, &executor, &cam_ops, on_item, NULL), RCL_RET_OK,
              "the source registers");
    CHECK(s_cam.started, "registering a source starts it");
    CHECK(rclc_executor_get_handle_count(&executor) == handles_src + 1,
          "a source claims one executor handle");
    spin_a_few(&executor);
    CHECK(s_item_count == 0, "control: no item before the device has one ready");
    s_cam.queued[s_cam.tail++] = 7;
    s_cam.queued[s_cam.tail++] = 8;
    s_cam.queued[s_cam.tail++] = 9;
    nros_completion_signal(s_cam.ready);
    spin_a_few(&executor);
    CHECK(s_item_count == 3 && s_items[0] == 7 && s_items[1] == 8 && s_items[2] == 9,
          "one completion delivered every ready item, in order");
    CHECK_RET(nros_source_stop(&s_src), RCL_RET_OK, "the source stops");
    CHECK(s_cam.stopped, "stop reached the port");

    /* ---- 7. Slots, knob off ----------------------------------------------------- */
    /* This lane's archive is built with the default pool of 0 slots, so every
     * claim refuses and leaves the handle empty: the knob-off path, pinned.
     * Claims that succeed, and the view over a real slot, are slot_pool_sized.c
     * against an archive with a sized pool. */
    nros_slot_t slot = NROS_SLOT_NONE;
    CHECK_RET(nros_slot_claim(NROS_SLOT_CLASS_SMALL, &slot), RCLC_RET_SLOT_EXHAUSTED,
              "with no slots configured, a claim is refused");
    CHECK(nros_slot_is_none(&slot), "a refused claim leaves the handle empty");
    nros_device_buffer_t none = nros_device_slot_view(NULL);
    CHECK(none.data == NULL && none.size == 0, "a null handle pointer gives an empty view");

    (void)rclc_executor_fini(&executor);
    (void)rclc_support_fini(&support);

    if (s_failures != 0) {
        fprintf(stderr, "device_stage_source: %d failure(s)\n", s_failures);
        return 1;
    }
    printf("device_stage_source: OK\n");
    return 0;
}
