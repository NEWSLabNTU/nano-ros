/*
 * <nros/slot.h> against a SIZED pool, from C, and the device slot view over it.
 *
 * Built by `just check c` against its own libnros_c.a, compiled with
 * NROS_SLOT_SMALL_COUNT=2 and NROS_SLOT_LARGE_COUNT=1 (the lane's main archive
 * has the default of 0 slots, where every claim refuses; device_stage_source.c
 * pins that path). Until this probe the slot calls ran only in Rust unit tests
 * with a pool sized inside the test, so no C program had linked real claims.
 *
 * Covers: claim of each class, exhaustion (-21) and its counter, data/size,
 * move, release returning the slot to the pool, the misuse counter staying 0
 * across correct use, nros_device_slot_view agreeing with the slot API, and
 * contention (-22) in principle (see section 5).
 */
#include "stub_rmw_backend.h"

#include <nros/device.h>
#include <nros/slot.h>
#include <rclc/rclc.h>

#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

/* The archive's support init calls this; the probe opens no session, but the
 * symbol must resolve (every probe in this lane defines it). */
void nros_app_register_backends(void);
void nros_app_register_backends(void) {
    (void)nros_stub_rmw_register();
}

static int s_failures = 0;

#define CHECK(cond, msg)                                                                           \
    do {                                                                                           \
        if (!(cond)) {                                                                             \
            fprintf(stderr, "FAIL: %s (%s:%d)\n", msg, __FILE__, __LINE__);                        \
            s_failures++;                                                                          \
        }                                                                                          \
    } while (0)

#define CHECK_RET(expr, want, msg)                                                                 \
    do {                                                                                           \
        rcl_ret_t got_ = (expr);                                                                   \
        if (got_ != (want)) {                                                                      \
            fprintf(stderr, "FAIL: %s -- got %d, expected %d (%s:%d)\n", msg, (int)got_,           \
                    (int)(want), __FILE__, __LINE__);                                              \
            s_failures++;                                                                          \
        }                                                                                          \
    } while (0)

/* ---- 5. Contention ---------------------------------------------------------- */
/* Three threads claim and release the small class as fast as they can. A claim
 * that finds a free slot and loses every race for it returns
 * RCLC_RET_SLOT_CONTENDED (-22); whether that happens in a given run depends
 * on the scheduler, so no run can be made to produce one. What this asserts
 * is the part that is deterministic: every claim returns OK, -21 or -22, and
 * each refusal counter advances by exactly the refusals the callers saw. A
 * single-thread probe cannot reach -22 at all. */
#define CONTENTION_ROUNDS 20000

typedef struct {
    uint32_t ok, exhausted, contended, other;
} claim_tally_t;

static void* contend(void* arg) {
    claim_tally_t* t = (claim_tally_t*)arg;
    for (int i = 0; i < CONTENTION_ROUNDS; i++) {
        nros_slot_t s = NROS_SLOT_NONE;
        rcl_ret_t rc = nros_slot_claim(NROS_SLOT_CLASS_SMALL, &s);
        if (rc == RCL_RET_OK) {
            t->ok++;
            nros_slot_release(&s);
        } else if (rc == RCLC_RET_SLOT_EXHAUSTED) {
            t->exhausted++;
        } else if (rc == RCLC_RET_SLOT_CONTENDED) {
            t->contended++;
        } else {
            t->other++;
        }
    }
    return NULL;
}

int main(void) {
    const uint32_t misuses_before = nros_slot_misuses();

    /* ---- 1. Claim each class, to exhaustion --------------------------------- */
    nros_slot_t a = NROS_SLOT_NONE, b = NROS_SLOT_NONE, c = NROS_SLOT_NONE;
    CHECK(nros_slot_is_none(&a), "a handle starts empty");
    CHECK_RET(nros_slot_claim(NROS_SLOT_CLASS_SMALL, &a), RCL_RET_OK, "small slot 1 claimed");
    CHECK_RET(nros_slot_claim(NROS_SLOT_CLASS_SMALL, &b), RCL_RET_OK, "small slot 2 claimed");
    CHECK(!nros_slot_is_none(&a) && !nros_slot_is_none(&b), "claimed handles are not empty");
    CHECK(nros_slot_data(&a) != nros_slot_data(&b), "two claims are two slots");

    const uint32_t refused_before = nros_slot_refusals(NROS_SLOT_CLASS_SMALL);
    CHECK_RET(nros_slot_claim(NROS_SLOT_CLASS_SMALL, &c), RCLC_RET_SLOT_EXHAUSTED,
              "a third small claim from a pool of two is refused");
    CHECK(nros_slot_is_none(&c), "a refused claim leaves the handle empty");
    CHECK(nros_slot_refusals(NROS_SLOT_CLASS_SMALL) == refused_before + 1,
          "the refusal is counted");

    nros_slot_t big = NROS_SLOT_NONE, big2 = NROS_SLOT_NONE;
    CHECK_RET(nros_slot_claim(NROS_SLOT_CLASS_LARGE, &big), RCL_RET_OK, "the large slot claimed");
    CHECK_RET(nros_slot_claim(NROS_SLOT_CLASS_LARGE, &big2), RCLC_RET_SLOT_EXHAUSTED,
              "a second large claim from a pool of one is refused");
    CHECK(nros_slot_size(&big) > nros_slot_size(&a), "the large class is the larger");

    /* ---- 2. The bytes, through the slot and through the device view ------- */
    size_t n = nros_slot_size(&a);
    CHECK(n != 0 && nros_slot_data(&a) != NULL, "a claimed slot has bytes");
    nros_device_buffer_t view = nros_device_slot_view(&a);
    CHECK(view.data == nros_slot_data(&a) && view.size == n,
          "the device view is the slot's bytes and size");
    memset(view.data, 0x5a, view.size);
    CHECK(((const unsigned char*)nros_slot_data(&a))[n - 1] == 0x5a,
          "a write through the view lands in the slot");
    nros_device_buffer_t none = nros_device_slot_view(NULL);
    CHECK(none.data == NULL && none.size == 0, "a null handle pointer gives an empty view");

    /* ---- 3. Move ----------------------------------------------------------- */
    void* a_bytes = nros_slot_data(&a);
    nros_slot_t moved = nros_slot_move(&a);
    CHECK(nros_slot_is_none(&a), "a moved-from handle is empty");
    CHECK(nros_slot_data(&moved) == a_bytes, "the moved handle owns the same slot");

    /* ---- 4. Release returns the slot -------------------------------------- */
    nros_slot_release(&moved);
    CHECK(nros_slot_is_none(&moved), "release empties the handle");
    CHECK_RET(nros_slot_claim(NROS_SLOT_CLASS_SMALL, &c), RCL_RET_OK,
              "a released slot can be claimed again");
    nros_slot_release(&b);
    nros_slot_release(&c);
    nros_slot_release(&big);
    CHECK(nros_slot_misuses() == misuses_before, "correct use counts no misuse");

    /* ---- 5. Contention (see the note above `contend`) ----------------------- */
    const uint32_t exhausted_before = nros_slot_refusals(NROS_SLOT_CLASS_SMALL);
    const uint32_t contended_before = nros_slot_contended(NROS_SLOT_CLASS_SMALL);
    claim_tally_t t1 = {0}, t2 = {0}, t3 = {0};
    pthread_t th1, th2, th3;
    pthread_create(&th1, NULL, contend, &t1);
    pthread_create(&th2, NULL, contend, &t2);
    pthread_create(&th3, NULL, contend, &t3);
    pthread_join(th1, NULL);
    pthread_join(th2, NULL);
    pthread_join(th3, NULL);
    CHECK(t1.other + t2.other + t3.other == 0, "every claim returned OK, -21 or -22");
    CHECK(t1.ok > 0 && t2.ok > 0 && t3.ok > 0, "each thread got slots");
    CHECK(nros_slot_refusals(NROS_SLOT_CLASS_SMALL) - exhausted_before ==
              t1.exhausted + t2.exhausted + t3.exhausted,
          "the exhaustion counter matches the -21s the callers saw");
    CHECK(nros_slot_contended(NROS_SLOT_CLASS_SMALL) - contended_before ==
              t1.contended + t2.contended + t3.contended,
          "the contention counter matches the -22s the callers saw");
    CHECK(nros_slot_misuses() == misuses_before, "the threads' releases counted no misuse");

    if (s_failures != 0) {
        fprintf(stderr, "slot_pool_sized: %d failure(s)\n", s_failures);
        return 1;
    }
    printf("slot_pool_sized: OK (contention: %u x -22, %u x -21 over 3 x %d claims)\n",
           t1.contended + t2.contended + t3.contended, t1.exhausted + t2.exhausted + t3.exhausted,
           CONTENTION_ROUNDS);
    return 0;
}
