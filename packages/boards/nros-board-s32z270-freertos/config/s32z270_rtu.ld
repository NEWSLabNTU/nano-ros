/*
 * Linker script for NXP S32Z270 RTU0 (Cortex-R52 lock-step) with FreeRTOS.
 *
 * phase-372 W2 — the board's contribution is the memory map and the initial
 * stack pointer; the section layout is shared
 * (`nros-board-freertos/config/nros-freertos-cortex-m.ld` — despite the
 * name it is profile-agnostic: sections + .init_array KEEP, issue 0733).
 *
 * Memory map: RTU0's own RAM, as NXP's RTD R52 linker files lay it out and
 * as measured over JTAG on an S32Z280-400EVB (GitHub #7125):
 *
 *   0x3180_0000 - 0x3183_FFFF : SRAM_NC (256 KiB) -- DRAM2, the window
 *       NXP's MPU tables make NON-CACHEABLE: the NETC buffer-descriptor
 *       rings and DMA data buffers MUST live here or the D-cache reads stale
 *       descriptors and RX stalls after one ring (phase-372's hardware
 *       lesson). DRAM2 aliases every 512 KiB above it, so nothing else may be
 *       placed between 0x3188_0000 and 0x31EF_FFFF: an earlier map put
 *       "FLASH" at 0x3180_0000 and "RAM" at 0x31C0_0000, the same block.
 *   0x3210_0000 - 0x327F_FFFF : the 7 MiB code RAM (AXI-M port), split
 *       here into FLASH (3 MiB: vectors, text, rodata, .data's load image)
 *       and RAM (4 MiB: data, bss, heap, stacks). An image is loaded into it
 *       over JTAG (`scripts/runners/s32z-jtag-load`, the board's flash
 *       method); nothing here is the QSPI flash.
 *
 * DRAM0/1 (0x3178_0000, 512 KiB) are left to the consumer.
 */

MEMORY
{
    SRAM_NC (rw)  : ORIGIN = 0x31800000, LENGTH = 256K
    FLASH   (rwx) : ORIGIN = 0x32100000, LENGTH = 3M
    RAM     (rwx) : ORIGIN = 0x32400000, LENGTH = 4M
}

/* Initial stack pointer — top of RAM */
_estack = ORIGIN(RAM) + LENGTH(RAM);

/* Non-cacheable placements: NETC buffer descriptors + DMA buffers. The
 * consumer's RTD glue tags them with these input sections (ASI already
 * does via its AUTOSAR MemMap shim). NOLOAD: cleared by driver init. */
SECTIONS
{
    .nc_buffers (NOLOAD) :
    {
        . = ALIGN(64);
        *(.netc_bd)
        *(.netc_buffers)
        *(.non_cacheable)
        . = ALIGN(64);
    } > SRAM_NC
}

INCLUDE nros-freertos-cortex-m.ld
