/*
 * nros_freertos_layout.h -- every FreeRTOS translation unit states the sizes of
 * the kernel's static object types, and a disagreement fails the LINK.
 *
 * The bug this catches is issue 1657's class, and issue 3034's. The kernel and
 * the C that allocates kernel objects in its own memory (zenoh-pico calls
 * xTaskCreateStatic and xSemaphoreCreateRecursiveMutexStatic) must agree on
 * sizeof(StaticTask_t) and friends. Those sizes follow about twenty config*
 * macros. When one TU sees a different FreeRTOSConfig.h branch than the kernel
 * (a -D that reached one compiler and not the other), the two disagree, and the
 * image overruns at run time: issue 1657's deadlocked every cmake-built zenoh
 * image.
 *
 * So each side names the sizes it sees in a symbol:
 *
 *   NROS_FREERTOS_LAYOUT_DEFINE()   in a TU compiled with the KERNEL's flags,
 *                                   defines  nros_freertos_layout_task<T>_queue<Q>_
 *                                   timer<M>_event<E>_stream<S>
 *   NROS_FREERTOS_LAYOUT_REQUIRE()  in every other FreeRTOS TU (the build helpers
 *                                   force-include this header), references the
 *                                   symbol for ITS sizes
 *
 * A TU whose sizes differ from the kernel's references a symbol nobody defines,
 * and the link stops on an undefined reference to the layout symbol whose
 * name carries THAT TU's five sizes (task, queue, timer, event group, stream
 * buffer, in that order), naming the object file that holds the other view.
 * The reference's section name, which ld prints on the same line, says where
 * the kernel's side is: `nm <kernel lib> | grep nros_freertos_layout_`. The kernel's own sizes are
 * the one `nros_freertos_layout_*` symbol `nm` lists in the kernel library.
 *
 * The reference sits in a retained section (the "R" flag, SHF_GNU_RETAIN), so
 * --gc-sections cannot drop it, and in one COMDAT group per symbol, so every TU
 * that agrees shares one pointer-sized record. A plain section was measured to be
 * discarded by --gc-sections, and a non-allocated one to link with the symbol
 * undefined; both would make this check pass on the bug it exists to catch.
 * Needs binutils 2.36 or newer (every pinned toolchain has 2.38 or newer).
 *
 * The names are minted from sizeof() by the assembler: `%c` prints an "i"
 * operand without its immediate prefix. The functions holding the asm are
 * never called; `used` keeps the compiler from dropping them.
 *
 * Not on Mach-O (a FreeRTOS POSIX build on macOS): no COMDAT groups or
 * SHF_GNU_RETAIN there, so both macros expand to nothing.
 */
#ifndef NROS_FREERTOS_LAYOUT_H
#define NROS_FREERTOS_LAYOUT_H

#if !defined(__ASSEMBLER__)

#include "FreeRTOS.h"

#if defined(__ELF__)

#define NROS_FREERTOS_LAYOUT_NAME_                                                   \
    "nros_freertos_layout_task%c0_queue%c1_timer%c2_event%c3_stream%c4"

#define NROS_FREERTOS_LAYOUT_SIZES_                                                  \
    "i"(sizeof(StaticTask_t)), "i"(sizeof(StaticQueue_t)), "i"(sizeof(StaticTimer_t)),\
        "i"(sizeof(StaticEventGroup_t)), "i"(sizeof(StaticStreamBuffer_t))

/* The kernel's view: a global, zero-sized label. It lives in its own section so
 * an image that references it keeps only that, and an image with no
 * referencing TU (no zenoh-pico) never pulls the object in. */
#define NROS_FREERTOS_LAYOUT_DEFINE()                                                \
    __attribute__((used)) void nros_freertos_layout_define_(void);                   \
    __attribute__((used)) void nros_freertos_layout_define_(void) {                  \
        __asm__ volatile(".pushsection .rodata.nros_freertos_layout_def,\"a\",%%progbits\n" \
                         ".globl " NROS_FREERTOS_LAYOUT_NAME_ "\n"                   \
                         NROS_FREERTOS_LAYOUT_NAME_ ":\n"                            \
                         ".popsection" ::NROS_FREERTOS_LAYOUT_SIZES_);               \
    }

/* The reference's section name is what ld prints before "undefined reference
 * to", so it carries the remedy: where to read the kernel's side. It still
 * matches every linker script's `.data.*`. */
#define NROS_FREERTOS_LAYOUT_REF_SECTION_                                           \
    ".data.nros_freertos_layout_ref (this TU sizes FreeRTOS kernel objects "          \
    "differently from the kernel - the kernel's sizes: "                              \
    "nm <kernel lib> | grep nros_freertos_layout_)"

/* This TU's view: one retained pointer to the symbol for its sizes. An
 * address-sized word in a WRITABLE section, so a position-independent host
 * executable (the FreeRTOS POSIX port) takes an ordinary relative relocation:
 * a 32-bit word, or a read-only section, refuses to link as PIE there. */
#define NROS_FREERTOS_LAYOUT_REQUIRE()                                               \
    __attribute__((used)) static void nros_freertos_layout_require_(void) {          \
        __asm__ volatile(".pushsection \"" NROS_FREERTOS_LAYOUT_REF_SECTION_ "\",\"awRG\",%%progbits," \
                         NROS_FREERTOS_LAYOUT_NAME_ ",comdat\n"                      \
                         ".balign 8\n"                                               \
                         ".dc.a " NROS_FREERTOS_LAYOUT_NAME_ "\n"                    \
                         ".popsection" ::NROS_FREERTOS_LAYOUT_SIZES_);               \
    }

#else /* !__ELF__ */
#define NROS_FREERTOS_LAYOUT_DEFINE()
#define NROS_FREERTOS_LAYOUT_REQUIRE()
#endif

/* A TU that force-includes this header (`-include nros_freertos_layout.h`)
 * states its view without a line of its own. The kernel's TU defines
 * NROS_FREERTOS_LAYOUT_KERNEL_TU first and states the kernel's view instead. */
#if !defined(NROS_FREERTOS_LAYOUT_KERNEL_TU)
NROS_FREERTOS_LAYOUT_REQUIRE()
#endif

#endif /* !__ASSEMBLER__ */
#endif /* NROS_FREERTOS_LAYOUT_H */
