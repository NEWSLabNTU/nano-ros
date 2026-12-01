/* BUILDLESS sizes header. NOT a platform's fallback any more.
 *
 * This file used to be what every NuttX C/C++ image was sized from
 * (`nros_config_generated_nuttx.h`, dispatched under `NROS_PLATFORM_NUTTX`),
 * because the per-build header was on no NuttX include path. It was a
 * hand-kept UPPER BOUND, and it kept failing to be one: four separate fixes
 * each found a value below the build, the last as a live 36-byte
 * publisher overrun. It could not even be made right by hand — one file stood
 * for two architectures that measure differently, and `rcl_subscription_t`
 * carries a field after its opaque array, so any value but the build's own
 * moves that field in C relative to the Rust that writes it.
 *
 * NuttX now compiles against the per-build header like every other platform
 * (the FFI build script takes it from the `nros-c` / `nros-cpp` `links`
 * channels, ordered after both writers). The stub reaches this file ONLY under
 * `NROS_CONFIG_BUILDLESS`, which the header-only checks that compile with no
 * build at all define (API parity, capability layout, the minimal-libcpp and
 * compat-shim probes). No build system may define it —
 * `check-config-fallback-macros` refuses one that does — so no image can be
 * sized from these numbers, and they need no relation to any build's: they
 * must only be self-consistent (the asserts below) and define every macro
 * generated code reads (the same gate). The values are the last snapshot's,
 * kept as they were. */
/* NuttX fallback. */
#ifndef NROS_CONFIG_GENERATED_BUILDLESS_H
#define NROS_CONFIG_GENERATED_BUILDLESS_H
#include <stdint.h>

/* Safe upper bound (was 79296, stale): current codegen needs ~80704 on
 * rv-virt; too-small here overflows the executor storage buffer. Keep above the
 * largest per-build value; the per-build header supersedes this when mirrored. */
#define NROS_EXECUTOR_STORAGE_SIZE 98304
#define NROS_EXECUTOR_SIZE 98296
#define NROS_GUARD_CONDITION_SIZE 24
/* MEASURED BELOW THE BUILD and raised: the realtime-c
 * qemu-armv7a-nuttx fixture built at this commit wrote a per-build header with
 * NROS_PUBLISHER_SIZE 596, NROS_SUBSCRIBER_SIZE 620, NROS_SERVICE_SERVER_SIZE
 * 568, raw subscription / service-server 209 / 199 u64s and PUBLISHER_OPAQUE_U64S
 * 75 — every one ABOVE this file's value, so each buffer sized from here was
 * short (the ctrl component's publisher buffer was 564 bytes for a 600-byte
 * write, overrunning into the telem instance the linker placed after it). The
 * values below are that measurement rounded up with margin, still hand-kept:
 * the exact fix is (the per-build header on the NuttX path). */
#define NROS_PUBLISHER_SIZE 640
#define NROS_SUBSCRIBER_SIZE 672
#define NROS_SERVICE_CLIENT_SIZE 4632
#define NROS_SERVICE_SERVER_SIZE 608
/* Was 528 / 66 u64s. `_z_session_t` grew 8 bytes when it gained
 * `_mutex_transport` + `_reconnecting`, and this file must
 * be an UPPER BOUND over every per-build value: freshly built headers now read
 * 536, so 66 * 8 = 528 left the opaque array eight bytes short of the struct it
 * stores. Same shape as the two fixes above — a per-build size moved and this
 * hand-maintained twin did not. */
#define NROS_SESSION_SIZE 536
#define NROS_LIFECYCLE_CTX_SIZE 64
#define NROS_ACTION_SERVER_INTERNAL_SIZE 72
#define SESSION_OPAQUE_U64S 67 /* 67 * 8 = 536 */
#define PUBLISHER_OPAQUE_U64S 80
/* Was 9912, i.e. 79296 bytes: the value an earlier fix REPLACED in the two macros
 * above and missed here, even though this is the one that sizes the array
 * (`uint64_t _opaque[EXECUTOR_OPAQUE_U64S]` in nros_generated.h). The comment
 * above states rv-virt needs ~80704, so 9912 was already too small by this
 * file's own requirement, and it contradicted NROS_EXECUTOR_STORAGE_SIZE by
 * 19008 bytes. `98304 / 8` keeps the three in agreement — asserted below. */
#define EXECUTOR_OPAQUE_U64S 12288
#define GUARD_HANDLE_OPAQUE_U64S 3
#define NROS_LIFECYCLE_CTX_OPAQUE_U64S 8
/* Width of `rclc_executor_t._handle_entities`, the entity
 * pointer per handle slot that `rclc_executor_trigger_one` compares its `obj`
 * against. The per-build header states NROS_EXECUTOR_MAX_CBS; this snapshot
 * states the CEILING instead, 64, which is the most handles the executor can
 * ever have (its readiness set is a `u64` bitmask).
 *
 * Over-stating it is safe here for the same reason the *_OPAQUE_U64S bounds
 * above are: no C code reads that array — it is written and read only by the
 * Rust side, at the Rust layout's own offsets — and every field a C caller DOES
 * read sits before it. A bound that is too LARGE only makes the C object bigger
 * than the Rust view needs, which is exactly the slack `_opaque` already
 * carries. A bound that is too SMALL would be the unsafe direction, and 64
 * cannot be. */
#define NROS_EXECUTOR_MAX_HANDLES 64

/* The format the image's log records leave the board in (the `log.format`
 * knob, as nros-log resolved it): 1 = compact, so <rclc/log.h>'s macros send
 * an index and their arguments instead of formatting. */
#define NROS_LOG_COMPACT 0
#undef SUBSCRIPTION_OPAQUE_U64S
#define SUBSCRIPTION_OPAQUE_U64S 224
#undef SERVICE_SERVER_OPAQUE_U64S
#define SERVICE_SERVER_OPAQUE_U64S 216
#undef SERVICE_CLIENT_OPAQUE_U64S
#define SERVICE_CLIENT_OPAQUE_U64S 707
#undef ACTION_SERVER_OPAQUE_U64S
/* Postscript — was 786, below a real per-build value (a host probe of the
 * same type measures 799). This file must be an upper bound over ALL per-build
 * values; raised with margin, matching the C++ twin. NOT verified against a
 * 32-bit NuttX build, where the true size is likely smaller — raised because
 * 786 demonstrably failed the contract for one configuration, not because 816
 * was measured anywhere. */
#define ACTION_SERVER_OPAQUE_U64S 832
#undef ACTION_CLIENT_OPAQUE_U64S
#define ACTION_CLIENT_OPAQUE_U64S 2193

/* The codegen-version anchors, and the ONE pair in this
 * file that is not a bound.
 *
 * Every generated C and C++ header emits `NROS_EMITTED_CODEGEN_VERSION` and
 * compares it against `NROS_CODEGEN_VERSION_MIN..NROS_CODEGEN_VERSION` with the
 * preprocessor (`rosidl-codegen/packs/_codegen_version.jinja`). That pack's own
 * rationale says "neither side is authored and neither can drift", on the
 * premise that both numbers reach a TU through a header `nros-build-helpers`
 * writes from `nros_core::codegen_version`. On NuttX that premise is false:
 * `<rclc/detail/nros_config_generated.h>` dispatches to THIS file under
 * `NROS_PLATFORM_NUTTX`, the per-build header is on no include path (measured:
 * `nros-c-generated` appears nowhere in a NuttX leaf's `build.ninja`), and
 * a change added the macros to the template and to the artifacts without
 * adding them here. Result: every NuttX C and C++ image failed to compile on
 * the FIRST `#error` arm — "the generated config header did not define
 * NROS_CODEGEN_VERSION" — from a clean clone, for two days.
 *
 * These are EXACT values, not upper bounds: a bound is meaningless for a
 * version range, and a snapshot that is merely "high enough" would accept a
 * tree the runtime rejects. Gated by `check-config-fallback-macros`, which
 * requires every macro a generated artifact reads to be defined here AND
 * requires these two to equal the Rust constants, and by
 * `check-config-header-producers`.
 *
 * DEFINED ONCE. Two same-day fixes for the same break
 * each added this pair, in different hunks, so both landed; the file then
 * carried it twice. Identical redefinitions are legal C and GCC keeps the LAST,
 * while both gates read the FIRST — a bump that edited one copy would pass them
 * and compile against the other. Both gates now refuse a second definition. */
#define NROS_CODEGEN_VERSION 21
#define NROS_CODEGEN_VERSION_MIN 18

/* This file is a hand-maintained SNAPSHOT, so the pairs below can
 * drift against each other, and one of them did: a fix bumped
 * NROS_EXECUTOR_{STORAGE_,}SIZE and left EXECUTOR_OPAQUE_U64S at the stale
 * 9912, leaving the array 19008 bytes shorter than the size the same file
 * declared for what goes in it. Nothing noticed, because a snapshot cannot
 * observe the type it describes.
 *
 * These assertions cost nothing and make the file self-checking: every
 * `_opaque` width must cover the size this header itself states. They do not
 * make the snapshot CURRENT — only the per-build header can, and it supersedes
 * this one whenever the build system supplies it — but they do make an
 * internally contradictory snapshot a compile error at the including TU.
 *
 * C11 / C++11 for `_Static_assert`; older toolchains simply skip the check. */
#if (defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L)
#define NROS__BUILDLESS_ASSERT(cond, msg) _Static_assert(cond, msg)
#elif defined(__cplusplus) && __cplusplus >= 201103L
#define NROS__BUILDLESS_ASSERT(cond, msg) static_assert(cond, msg)
#else
#define NROS__BUILDLESS_ASSERT(cond, msg)
#endif

NROS__BUILDLESS_ASSERT(EXECUTOR_OPAQUE_U64S * 8 >= NROS_EXECUTOR_SIZE,
                       "EXECUTOR_OPAQUE_U64S is smaller than NROS_EXECUTOR_SIZE");
NROS__BUILDLESS_ASSERT(EXECUTOR_OPAQUE_U64S * 8 >= NROS_EXECUTOR_STORAGE_SIZE,
                       "EXECUTOR_OPAQUE_U64S is smaller than NROS_EXECUTOR_STORAGE_SIZE");
NROS__BUILDLESS_ASSERT(SESSION_OPAQUE_U64S * 8 >= NROS_SESSION_SIZE,
                       "SESSION_OPAQUE_U64S is smaller than NROS_SESSION_SIZE");
NROS__BUILDLESS_ASSERT(PUBLISHER_OPAQUE_U64S * 8 >= NROS_PUBLISHER_SIZE,
                       "PUBLISHER_OPAQUE_U64S is smaller than NROS_PUBLISHER_SIZE");
NROS__BUILDLESS_ASSERT(GUARD_HANDLE_OPAQUE_U64S * 8 >= NROS_GUARD_CONDITION_SIZE,
                       "GUARD_HANDLE_OPAQUE_U64S is smaller than NROS_GUARD_CONDITION_SIZE");
NROS__BUILDLESS_ASSERT(NROS_LIFECYCLE_CTX_OPAQUE_U64S * 8 >= NROS_LIFECYCLE_CTX_SIZE,
                       "NROS_LIFECYCLE_CTX_OPAQUE_U64S is smaller than NROS_LIFECYCLE_CTX_SIZE");

#ifdef __cplusplus
extern "C" {
#endif
typedef struct ActionServerRawHandle {
    uint64_t _opaque[6];
} ActionServerRawHandle;
#ifdef __cplusplus
}
#endif
#endif
