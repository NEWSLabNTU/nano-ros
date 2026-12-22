/**
 * @file cpp_runtime.h
 * @brief The native runners nros-cpp defines and a C entry calls: ONE
 *        declaration of each.
 *
 * Defined in nros-cpp and called from a typed C entry. Both
 * `<rclc/detail/main.h>` and nros-cpp's generated `nros_cpp_ffi.h` include
 * this header instead of declaring them, because two declarations of one C
 * function drift apart silently: the component seam's two copies said
 * `int32_t` and `int`, which agree on a 64-bit Linux host and conflict on a
 * 32-bit board, where `int32_t` is `long` (`<rclc/detail/cpp_node_bind.h>`). `just check
 * abi-mirrors` (rule ffi-struct-mirrors) refuses a function declared in two of the public headers
 * with different signatures.
 */

#ifndef RCLC_DETAIL_CPP_RUNTIME_H
#define RCLC_DETAIL_CPP_RUNTIME_H

#include <stddef.h>
#include <stdint.h>

#include "rclc/visibility_control.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Typed C Entry lifecycle. The C-ABI sibling of
 * the C++ `LinuxBoard::run_components`; the generated typed C TU (emitted by
 * `nros dev codegen entry --lang c --typed`) calls this from `main`. `setup` is
 * invoked once after `init`, with the executor handle, to create each node and
 * `configure` its component on the real executor; then this pumps the executor
 * (init → setup → spin → shutdown). Returns 0 on graceful exit, else the first
 * non-zero `setup` / spin code. Defined in nros-cpp (the typed runtime). */
typedef int32_t (*nros_c_entry_setup_fn)(void* executor);
NROS_PUBLIC int32_t nros_board_native_run_components(nros_c_entry_setup_fn setup);

/* Named variant: `session_name` sets the primary session /
 * node name visible via `ros2 node list` (the #98 fix for C entries). NULL or
 * empty → falls back to `"node"`. The generated typed C entry (emitted by
 * `nros dev codegen entry --lang c --typed`) calls this from `main`, passing
 * `nros_boot_config_node_name(&NROS_BOOT_CONFIG)`. Defined in nros-cpp. */
NROS_PUBLIC int32_t nros_board_native_run_components_named(const char* session_name,
                                                           nros_c_entry_setup_fn setup);

/* The same runner, plus the primary session's NAMESPACE.
 *
 * `node_namespace` is the launch-declared namespace the generated entry reads
 * out of `.nros_boot_config` with `nros_boot_config_namespace()`. NULL or empty
 * means the image declares none, which resolves to the ROOT — never to the
 * empty namespace, which would read as "configured to nothing" to every rung
 * above it. Both identity fields are the BAKED rung of the boot-config precedence
 * ladder; this runner is HOSTED, so `$NROS_NODE_NAME` and
 * `$NROS_NODE_NAMESPACE` still outrank them.
 *
 * Additive rather than a third parameter above, for the reason
 * `nros_cpp_init_rmw` is additive over `nros_cpp_init`: an entry
 * TU generated before this existed still calls the two-parameter spelling.
 * Defined in nros-cpp. */
NROS_PUBLIC int32_t nros_board_native_run_components_named_ns(const char* session_name,
                                                              const char* node_namespace,
                                                              nros_c_entry_setup_fn setup);

/* The same runner over CALLER-SUPPLIED executor storage: the host
 * twin of `nros_board_rtos_run_components_in` below, and the one a
 * generated native C entry calls. `executor_storage` is `storage_bytes` bytes,
 * 8-byte aligned — the entry's `__nros_executor_storage` static, sized from the
 * per-build NROS_CPP_EXECUTOR_STORAGE_SIZE. A block the linked library says is
 * too small is refused (`nros_cpp_executor_storage_check`). The `_ns` spelling
 * above stays for an older entry TU and takes one heap block at the library's
 * own size.
 * `locator` / `domain_id` are the image's stated connect facts
 * (`NROS_ENTRY_LOCATOR`, `NROS_ENTRY_DOMAIN_ID`; `""` / 0 = not stated), the
 * BAKED rung below `$NROS_LOCATOR` / `$ROS_DOMAIN_ID`, the same
 * leading pair every RTOS runner takes. Defined in nros-cpp. */
NROS_PUBLIC int32_t nros_board_native_run_components_named_in(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    nros_c_entry_setup_fn setup, void* executor_storage, size_t storage_bytes);

/* The same runner with the image's STATED backend (`rmw`, NULL or "" = not
 * stated) beside its other statements, so `$NROS_RMW` overriding it warns
 * once, as `$ROS_DOMAIN_ID` overriding the stated domain does. The backend the
 * session opens with is unchanged: `rmw` is compared, never selected. Defined
 * in nros-cpp. */
NROS_PUBLIC int32_t nros_board_native_run_components_stated_in(
    const char* locator, uint8_t domain_id, const char* rmw, const char* session_name,
    const char* node_namespace, nros_c_entry_setup_fn setup, void* executor_storage,
    size_t storage_bytes);

#ifdef __cplusplus
}
#endif

#endif /* RCLC_DETAIL_CPP_RUNTIME_H */
