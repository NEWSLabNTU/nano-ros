/*
 * GitHub #7073 -- the trace ring's capture on a FreeRTOS image.
 *
 * One drain task streams the trace ring (`nros_trace_ring_stream_drain`, the
 * `NRTR` capture file of RFC-0142 D7) through the board's writer every
 * NROS_TRACE_FLUSH_MS. The board says where the bytes go:
 *
 *   int  nros_trace_capture_open(void);   0 = a capture is wanted and open
 *   void nros_trace_capture_write(void *ctx, const uint8_t *data, uint32_t len);
 *   void nros_trace_capture_sync(void);   after each flush: push buffered
 *                                         bytes out, so a killed run keeps them
 *
 * Both are weak here, with "no capture" defaults, so a board that has no
 * capture path links as before. FreeRTOS on POSIX writes a host file named by
 * NROS_TRACE_OUT; a QEMU board writes over semihosting.
 *
 * `nros_trace_ring_stream_drain` is itself referenced WEAK: it exists only in
 * an image built with the `trace-ring` feature, and without it the task is
 * never created.
 *
 * Priority 1, one above idle and below the app and the transport band, as the
 * heap-peak reporter (issue 1197; not 0, which starved under QEMU icount,
 * issue 2111). Every flush appends a drain entry with its own cost, so a
 * reader sees what capturing took.
 */

#include <stdint.h>

#include "FreeRTOS.h"
#include "task.h"

#ifndef NROS_TRACE_FLUSH_MS
#define NROS_TRACE_FLUSH_MS 100u
#endif

#define NROS_TRACE_CAPTURE_STACK_WORDS 512u
#define NROS_TRACE_CAPTURE_PRIORITY 1u

extern uint32_t nros_trace_ring_stream_drain(
    void (*write)(void *ctx, const uint8_t *data, uint32_t len), void *ctx)
    __attribute__((weak));

__attribute__((weak)) int nros_trace_capture_open(void) { return -1; }

__attribute__((weak)) void nros_trace_capture_write(void *ctx, const uint8_t *data,
                                                    uint32_t len) {
    (void)ctx;
    (void)data;
    (void)len;
}

__attribute__((weak)) void nros_trace_capture_sync(void) {}

/* Drain what the ring holds now; safe from the exit path. */
void nros_trace_capture_flush(void) {
    if (nros_trace_ring_stream_drain != 0) {
        (void)nros_trace_ring_stream_drain(nros_trace_capture_write, 0);
        nros_trace_capture_sync();
    }
}

static void trace_capture_task(void *arg) {
    (void)arg;
    for (;;) {
        vTaskDelay(pdMS_TO_TICKS(NROS_TRACE_FLUSH_MS));
        nros_trace_capture_flush();
    }
}

/* Start the drain task when the image links the ring and the board opened a
 * capture. Returns 0 when started, 1 when no capture is wanted, -1 when the
 * task could not be created. */
int nros_trace_capture_start(void) {
    if (nros_trace_ring_stream_drain == 0 || nros_trace_capture_open() != 0) {
        return 1;
    }
    BaseType_t ok = xTaskCreate(trace_capture_task, "nros-trace", NROS_TRACE_CAPTURE_STACK_WORDS,
                                0, NROS_TRACE_CAPTURE_PRIORITY, 0);
    return ok == pdPASS ? 0 : -1;
}
