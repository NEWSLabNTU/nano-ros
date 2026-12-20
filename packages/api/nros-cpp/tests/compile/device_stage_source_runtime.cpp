// The C++ device API (<nros/device.hpp>), run: a worker port and a source
// port with C operation tables, driven from C++ through the C API executor a
// C++ executor carries, on the stub backend.
//
// What it asserts, each against a control:
//   1. a worker opens once on a C++ executor; a second open of the same table
//      is refused, and a handle that is not a live executor is refused;
//   2. a stage's result reaches a handler object with the output the port
//      wrote and both capture times, and not before the device completes;
//   3. a submit while the worker is busy is refused (TryAgain);
//   4. a source's items reach a handler object in order, and stop reaches the
//      port.
//
// Real `libnros_cpp.a` + the stub backend: no router, no network.

#include "rclcpp/rclcpp.hpp"

#include <nros/device.hpp>

extern "C" {
#include "stub_rmw_backend.h"
}

#include <cstdio>
#include <cstring>

extern "C" void nros_app_register_backends(void);
extern "C" void nros_app_register_backends(void) {
    (void)nros_stub_rmw_register();
}

static int g_failures = 0;

#define CHECK(cond, msg)                                                                           \
    do {                                                                                           \
        if (!(cond)) {                                                                             \
            std::fprintf(stderr, "FAIL: %s (%s:%d)\n", (msg), __FILE__, __LINE__);                 \
            g_failures++;                                                                          \
        }                                                                                          \
    } while (0)

// ---- A worker port with a C table: reverses its input into its output ----

static struct {
    nros_completion_t done;
    nros_device_job_t job;
    bool finished;
    int submits;
} g_npu;

static nros_device_ret_t npu_submit(void*, const nros_device_job_t* job, nros_completion_t done) {
    g_npu.submits++;
    g_npu.done = done;
    g_npu.job = *job;
    g_npu.finished = false;
    return NROS_DEVICE_RET_OK;
}

static nros_device_ret_t npu_take(void*, nros_device_result_t* out) {
    if (!g_npu.finished) return NROS_DEVICE_RET_PENDING;
    const char* in = static_cast<const char*>(g_npu.job.input.data);
    char* o = static_cast<char*>(g_npu.job.output.data);
    size_t n = g_npu.job.input.size;
    for (size_t i = 0; i < n; i++)
        o[i] = in[n - 1 - i];
    out->output = g_npu.job.output;
    out->length = n;
    out->status = NROS_DEVICE_RET_OK;
    return NROS_DEVICE_RET_OK;
}

static void npu_finish() {
    g_npu.finished = true;
    nros_completion_signal(g_npu.done);
}

static const nros_worker_port_ops_t npu_ops = {
    NROS_DEVICE_PORT_ABI_V1, 0, nullptr, npu_submit, npu_take, nullptr};

// ---- A source port with a C table ---------------------------------------

static struct {
    nros_completion_t ready;
    int queued[4];
    int head, tail;
    bool stopped;
} g_cam;

static nros_device_ret_t cam_start(void*, nros_completion_t ready) {
    g_cam.ready = ready;
    return NROS_DEVICE_RET_OK;
}

static nros_device_ret_t cam_take(void*, nros_device_result_t* out) {
    if (g_cam.head == g_cam.tail) return NROS_DEVICE_RET_PENDING;
    out->length = static_cast<size_t>(g_cam.queued[g_cam.head++]);
    out->status = NROS_DEVICE_RET_OK;
    return NROS_DEVICE_RET_OK;
}

static void cam_stop(void*) {
    g_cam.stopped = true;
}

static const nros_source_port_ops_t cam_ops = {
    NROS_DEVICE_PORT_ABI_V1, 0, nullptr, cam_start, cam_take, cam_stop};

// ---- The node's side ------------------------------------------------------

struct OnResult {
    int count = 0;
    nros_device_result_t last{};
    void operator()(const nros_device_result_t& r) {
        count++;
        last = r;
    }
};

struct OnItem {
    int count = 0;
    int seen[4] = {0, 0, 0, 0};
    void operator()(const nros_device_result_t& item) {
        if (count < 4) seen[count] = static_cast<int>(item.length);
        count++;
    }
};

static rclcpp::Executor g_exec;
static nros_device::Worker g_npu0;
static nros_device::Worker g_npu0_twice;
static nros_device::Stage g_stage;
static nros_device::Source g_cam0;
static OnResult g_on_result;
static OnItem g_on_item;

static void spin_a_few() {
    for (int i = 0; i < 3; i++)
        (void)g_exec.spin_some(0);
}

int main() {
    CHECK(rclcpp::Executor::create_with_rmw(g_exec, NROS_STUB_RMW_NAME, nullptr, 46, "device_cpp")
              .ok(),
          "the executor opens on the stub backend");
    CHECK(nros_cpp_device_executor(nullptr) == nullptr,
          "a handle that is not a live executor yields no C executor");

    // 1. Opening.
    CHECK(g_npu0.open(g_exec, npu_ops).ok(), "the worker opens");
    CHECK(g_npu0_twice.open(g_exec, npu_ops).code() == rclcpp::ErrorCode::AlreadyExists,
          "a device has one owner: the second open is refused");
    CHECK(g_stage.open(g_npu0, g_on_result).ok(), "the stage opens with a handler object");

    // 2 and 3. A job through to its result.
    char in[] = "abc";
    char out[4] = {0};
    nros_device_job_t job = {nullptr, {in, 3}, {out, sizeof out}};
    CHECK(g_stage.submit(job, 10, 20).ok(), "the job is submitted");
    spin_a_few();
    CHECK(g_on_result.count == 0, "control: nothing runs before the device completes");
    CHECK(g_stage.submit(job, 0, 0).code() == rclcpp::ErrorCode::TryAgain,
          "a submit while the worker runs a job is refused");
    CHECK(g_npu.submits == 1, "the refused submit never reached the port");
    npu_finish();
    spin_a_few();
    CHECK(g_on_result.count == 1, "the result reached the handler once");
    CHECK(g_on_result.last.length == 3 && std::memcmp(out, "cba", 3) == 0,
          "the output is what the port wrote");
    CHECK(g_on_result.last.captured_at_ns == 10 && g_on_result.last.captured_stamp_ns == 20,
          "both capture times came through");

    // 4. A source.
    CHECK(g_cam0.open(g_exec, cam_ops, g_on_item).ok(), "the source opens with a handler object");
    spin_a_few();
    CHECK(g_on_item.count == 0, "control: no item before the device has one ready");
    g_cam.queued[g_cam.tail++] = 4;
    g_cam.queued[g_cam.tail++] = 5;
    nros_completion_signal(g_cam.ready);
    spin_a_few();
    CHECK(g_on_item.count == 2 && g_on_item.seen[0] == 4 && g_on_item.seen[1] == 5,
          "both items reached the handler, in order");
    CHECK(g_cam0.stop().ok() && g_cam.stopped, "stop reached the port");

    // The slot view. This lane's archive has the default pool of 0 slots, so a
    // claim refuses and the slot stays empty; the view of an empty slot is
    // empty. The view over a claimed slot runs in C against a sized pool
    // (nros-c's slot_pool_sized.c), through the same accessors.
    nros_slot::Slot slot;
    CHECK(nros_slot::Slot::claim(nros_slot::SlotClass::Small, slot) != 0 && !slot,
          "with no slots configured, a claim is refused and the slot stays empty");
    const nros_device_buffer_t view = nros_device::slot_view(slot);
    CHECK(view.data == nullptr && view.size == 0, "the view of an empty slot is empty");

    if (g_failures != 0) {
        std::fprintf(stderr, "device_stage_source_runtime: %d failure(s)\n", g_failures);
        return 1;
    }
    std::printf("device_stage_source_runtime: OK\n");
    return 0;
}
