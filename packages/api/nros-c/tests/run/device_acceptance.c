/*
 * The device acceptance matrix's two cross-language legs, run on the stub
 * backend (the C-adapter legs driven by C and by C++ nodes are
 * device_stage_source.c and nros-cpp's device_stage_source_runtime.cpp):
 *
 *   A. a C adapter driven by a Rust node -- this file's C worker port, opened
 *      by its table with the Rust API (`WorkerHandle::from_c`, `Worker`,
 *      `Stage`) in the archive's `device-acceptance` half;
 *   B. a Rust adapter driven by a C node -- a worker port written in Rust,
 *      exported as the C table `nros_device_acceptance_rust_npu_ops`, opened
 *      with <nros/device.h>.
 *
 * Each leg asserts, against a control, that nothing arrives before the device
 * completes, and that the result carries what the adapter wrote and the
 * capture times the node submitted with.
 *
 * Linked against an nros-c archive built with the `device-acceptance` feature.
 */

#include "stub_rmw_backend.h"

#include <nros/device.h>
#include <rclc/rclc.h>

#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* The archive's Rust halves (packages/api/nros-c/src/device_acceptance.rs). */
extern const nros_worker_port_ops_t nros_device_acceptance_rust_npu_ops;
bool nros_device_acceptance_rust_npu_finish(void);
uint32_t nros_device_acceptance_rust_npu_submitted(void);
rcl_ret_t nros_device_acceptance_rust_node_open(rclc_executor_t* executor,
                                                const nros_worker_port_ops_t* ops);
rcl_ret_t nros_device_acceptance_rust_node_submit(const nros_device_job_t* job,
                                                  int64_t captured_at_ns,
                                                  int64_t captured_stamp_ns);
uint32_t nros_device_acceptance_rust_node_results(nros_device_result_t* out);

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

/* ---- Leg A's C adapter: upper-cases its input ----------------------------- */

static struct {
    nros_completion_t done;
    nros_device_job_t job;
    bool finished;
} s_c_npu;

static nros_device_ret_t c_npu_submit(void* ud, const nros_device_job_t* job,
                                      nros_completion_t done) {
    (void)ud;
    s_c_npu.done = done;
    s_c_npu.job = *job;
    s_c_npu.finished = false;
    return NROS_DEVICE_RET_OK;
}

static nros_device_ret_t c_npu_take(void* ud, nros_device_result_t* out) {
    (void)ud;
    if (!s_c_npu.finished) {
        return NROS_DEVICE_RET_PENDING;
    }
    const char* in = (const char*)s_c_npu.job.input.data;
    char* o = (char*)s_c_npu.job.output.data;
    size_t n = s_c_npu.job.input.size;
    for (size_t i = 0; i < n; i++) {
        o[i] = (in[i] >= 'a' && in[i] <= 'z') ? (char)(in[i] - 'a' + 'A') : in[i];
    }
    out->output = s_c_npu.job.output;
    out->length = n;
    out->status = NROS_DEVICE_RET_OK;
    return NROS_DEVICE_RET_OK;
}

static const nros_worker_port_ops_t c_npu_ops = {NROS_DEVICE_PORT_ABI_V1, 0, NULL, c_npu_submit,
                                                 c_npu_take, NULL};

/* ---- Leg B's C node ---------------------------------------------------------- */

static nros_device_t s_rust_dev;
static nros_stage_t s_stage;
static int s_results;
static nros_device_result_t s_last;

static void on_result(const nros_device_result_t* r, void* ctx) {
    (void)ctx;
    s_results++;
    s_last = *r;
}

static void spin_a_few(rclc_executor_t* executor) {
    for (int i = 0; i < 3; i++) {
        (void)rclc_executor_spin_some(executor, 0);
    }
}

int main(void) {
    setenv("NROS_RMW", NROS_STUB_RMW_NAME, 1);

    struct rclc_support_t support = rclc_support_get_zero_initialized();
    CHECK_RET(rclc_support_init_rmw(&support, "stub://none", 47, "device_acceptance",
                                    NROS_STUB_RMW_NAME),
              RCL_RET_OK, "support opened on the stub backend");
    struct rclc_executor_t executor = rclc_executor_get_zero_initialized_executor();
    CHECK_RET(rclc_executor_init(&executor, &support.context, 8, NULL), RCL_RET_OK,
              "executor initialised");

    /* ---- A. A C adapter driven by a Rust node -------------------------------- */
    CHECK_RET(nros_device_acceptance_rust_node_open(&executor, &c_npu_ops), RCL_RET_OK,
              "the Rust node opens the C adapter by its table");
    char a_in[] = "seam";
    char a_out[8] = {0};
    nros_device_job_t a_job = {NULL, {a_in, 4}, {a_out, sizeof a_out}};
    CHECK_RET(nros_device_acceptance_rust_node_submit(&a_job, 7, 8), RCL_RET_OK,
              "the Rust node submits to the C adapter");
    spin_a_few(&executor);
    nros_device_result_t a_res;
    memset(&a_res, 0, sizeof a_res);
    CHECK(nros_device_acceptance_rust_node_results(&a_res) == 0,
          "control: the Rust node has no result before the C device completes");
    s_c_npu.finished = true;
    nros_completion_signal(s_c_npu.done);
    spin_a_few(&executor);
    CHECK(nros_device_acceptance_rust_node_results(&a_res) == 1,
          "the C adapter's result reached the Rust node's stage once");
    CHECK(a_res.length == 4 && memcmp(a_out, "SEAM", 4) == 0,
          "the Rust node got what the C adapter wrote");
    CHECK(a_res.captured_at_ns == 7 && a_res.captured_stamp_ns == 8,
          "the Rust node's capture times came back");

    /* ---- B. A Rust adapter driven by a C node -------------------------------- */
    CHECK_RET(nros_device_register_worker(&executor, &nros_device_acceptance_rust_npu_ops,
                                          &s_rust_dev),
              RCL_RET_OK, "the C node opens the Rust adapter by its table");
    CHECK_RET(nros_stage_init(&s_stage, &s_rust_dev, on_result, NULL), RCL_RET_OK,
              "the C node's stage initialises");
    char b_in[] = "abc";
    char b_out[4] = {0};
    nros_device_job_t b_job = {NULL, {b_in, 3}, {b_out, sizeof b_out}};
    CHECK_RET(nros_stage_submit(&s_stage, &b_job, 30, 40), RCL_RET_OK,
              "the C node submits to the Rust adapter");
    CHECK(nros_device_acceptance_rust_npu_submitted() == 1, "the job reached the Rust port");
    spin_a_few(&executor);
    CHECK(s_results == 0, "control: no result before the Rust device completes");
    CHECK(nros_device_acceptance_rust_npu_finish(), "the Rust device completes");
    spin_a_few(&executor);
    CHECK(s_results == 1, "the Rust adapter's result reached the C node once");
    CHECK(s_last.length == 3 && memcmp(b_out, "abc", 3) == 0,
          "the C node got what the Rust adapter wrote");
    CHECK(s_last.captured_at_ns == 30 && s_last.captured_stamp_ns == 40,
          "the C node's capture times came back");

    (void)rclc_executor_fini(&executor);
    (void)rclc_support_fini(&support);

    if (s_failures != 0) {
        fprintf(stderr, "device_acceptance: %d failure(s)\n", s_failures);
        return 1;
    }
    printf("device_acceptance: OK\n");
    return 0;
}
