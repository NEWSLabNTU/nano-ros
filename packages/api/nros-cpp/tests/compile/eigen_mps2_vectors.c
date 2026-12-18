/* GitHub #7074 -- the two vector-table words that let a newlib `rdimon`
 * (semihosting) program boot on QEMU's mps2-an385 Cortex-M3: the initial stack
 * pointer and the reset vector. rdimon's `_start` sets up the C runtime, calls
 * `main`, and reports its exit status to QEMU, which exits with it.
 * `just check eigen-embedded-qemu` links this at address 0. */
extern void _start(void);

__attribute__((section(".vectors"), used)) const void* const nros_eigen_vectors[2] = {
    (const void*)0x20400000u, /* top of the AN385's 4 MiB SRAM at 0x20000000 */
    (const void*)_start,
};
