/**
 * @file e2e_companion.h
 * @ingroup grp_pubsub
 * @brief Receive E2E companion frames from stock ROS 2 publishers.
 *
 * A stock ROS 2 publisher protected by the companion library sends each
 * message of a protected topic again as a frame on `/si/e2e` plus the topic
 * name. List those topics with rclc_e2e_companion_set_table() before creating
 * any subscription: a callback subscription on a listed topic then receives
 * the frames, checks each one and calls the unchanged callback with the
 * original message (a validated callback also gets the verdict). A frame that
 * cannot be delivered is passed to the function set with
 * rclc_e2e_companion_set_fault_callback(), in arrival order.
 *
 * Needs the `safety-e2e` capability. A polling subscription on a listed topic
 * is refused (`RCL_RET_UNSUPPORTED`): its buffer has no room for the frame.
 */

#ifndef NROS_E2E_COMPANION_H
#define NROS_E2E_COMPANION_H

/* Type and function definitions live in <rclc/detail/nros_generated.h>. */
#include "rclc/types.h"

#endif /* NROS_E2E_COMPANION_H */
