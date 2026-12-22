/**
 * @file cpp_node_bind.h
 * @brief The C component seam nros-cpp defines: ONE declaration of it.
 *
 * `<rclc/component.h>` and nros-cpp's generated `nros_cpp_ffi.h` both include
 * this header instead of declaring `nros_cpp_node_bind_c`. They used to declare
 * it twice, returning `int32_t` and `int`: the same type on a 64-bit Linux
 * host, a conflicting declaration on a 32-bit board, where `int32_t` is
 * `long`. `just check abi-mirrors` (rule ffi-struct-mirrors) refuses a C
 * function declared in two of the public headers with different signatures.
 */

#ifndef RCLC_DETAIL_CPP_NODE_BIND_H
#define RCLC_DETAIL_CPP_NODE_BIND_H

#include "rclc/visibility_control.h"

#ifdef __cplusplus
extern "C" {
#endif

/**
 * Opaque handle of the node the generated entry created. Only the component
 * seam below sees it; a component never does.
 */
typedef struct nros_cpp_node_t nros_cpp_node_t;

/**
 * Fill `node_out` (an `rcl_node_t *`) with the C handle of
 * `node` and set `*executor_out` to the host's executor as an
 * `rclc_executor_t *`. Defined by the runtime (`nros-cpp`); called only by
 * `RCLC_C_COMPONENT`'s generated `configure`. Returns 0 (`NROS_CPP_RET_OK`) on
 * success. `int`, as the definition's `nros_cpp_ret_t` is.
 */
NROS_PUBLIC int nros_cpp_node_bind_c(const nros_cpp_node_t* node, void* node_out,
                                     void** executor_out);

#ifdef __cplusplus
}
#endif

#endif /* RCLC_DETAIL_CPP_NODE_BIND_H */
