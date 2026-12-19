/*
 * Owned slots from the core slot pool.
 *
 * A slot is a fixed-size buffer from one of the pool's two size classes. Code
 * claims one, hands it on (to a device job, to the continuation that reads the
 * job's result), and releases it wherever its use ends. The handle owns the
 * slot: moving it hands ownership on, and a moved-from or released handle is
 * empty. Using an empty handle is a bug: a debug build asserts, and a release
 * through one is counted in every build (`nros_slot_misuses`).
 *
 * This is an extension surface for board code and the device companion
 * package, not part of the ROS user API, so it lives under nros/ and never
 * under rclc/.
 *
 * Size each class with the image's `[image.<id>.knobs.slot]` knobs:
 * `small_count` / `small_slot_bytes` and `large_count` / `large_slot_bytes`.
 * A class whose count is 0 (the default) has no slot to claim.
 */
#ifndef NROS_SLOT_H
#define NROS_SLOT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include <rclc/rclc.h>

#ifdef __cplusplus
extern "C" {
#endif

/** The size class a slot is claimed from. */
typedef enum nros_slot_class_t {
    NROS_SLOT_CLASS_SMALL = 0,
    NROS_SLOT_CLASS_LARGE = 1,
} nros_slot_class_t;

/**
 * An owned slot: its class and index. Copied by value, but owned by one holder
 * at a time; hand it on with `nros_slot_move`. Its fields are private.
 */
typedef struct nros_slot_t {
    uint32_t _class;
    uint32_t _index;
} nros_slot_t;

/** The empty handle, as an initializer: `nros_slot_t s = NROS_SLOT_NONE;`. */
#define NROS_SLOT_NONE                                                                             \
    { UINT32_MAX, UINT32_MAX }

#ifndef __cplusplus
/** The empty handle, as a value (C99): `s = NROS_SLOT_NONE_VALUE;`. */
#define NROS_SLOT_NONE_VALUE ((nros_slot_t)NROS_SLOT_NONE)
#endif

/**
 * Claim a slot of `cls` into `*out`. From thread context only.
 *
 * Returns RCL_RET_OK; RCLC_RET_SLOT_EXHAUSTED when the class has no free slot,
 * or RCLC_RET_SLOT_CONTENDED when one was free and every attempt to take it
 * lost a race, which the caller may retry (each counted; a claim never blocks,
 * waits or allocates); RCL_RET_INVALID_ARGUMENT for a null `out` or an unknown
 * class. On any error `*out` is the empty handle.
 */
rcl_ret_t nros_slot_claim(nros_slot_class_t cls, nros_slot_t* out);

/**
 * Release the slot `*slot` owns and empty the handle. Safe from an interrupt
 * handler. A release through an empty handle changes nothing: a debug build
 * asserts, and every build counts it.
 */
void nros_slot_release(nros_slot_t* slot);

/**
 * Hand on the slot `*from` owns: returns the handle and empties `*from`. A
 * debug build asserts when `*from` is already empty.
 */
nros_slot_t nros_slot_move(nros_slot_t* from);

/** Whether `*slot` is empty (moved from, released, or never claimed). */
bool nros_slot_is_none(const nros_slot_t* slot);

/**
 * The slot's bytes; NULL for an empty handle (a debug build asserts). Valid
 * until the slot is released.
 */
void* nros_slot_data(const nros_slot_t* slot);

/** The slot's size in bytes (its class's slot size); 0 for an empty handle. */
size_t nros_slot_size(const nros_slot_t* slot);

/** How many claims of `cls` were refused because the class had no free slot. */
uint32_t nros_slot_refusals(nros_slot_class_t cls);

/** How many claims of `cls` were refused because every attempt lost a race. */
uint32_t nros_slot_contended(nros_slot_class_t cls);

/** How many releases named something not held, over both classes. */
uint32_t nros_slot_misuses(void);

#ifdef __cplusplus
}
#endif

#endif /* NROS_SLOT_H */
