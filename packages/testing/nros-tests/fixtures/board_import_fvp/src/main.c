/* Phase 215.E.1 fixture: a board-import smoke, now a real nano-ros image
 * (#6486). It links the C API and the nros platform layer, as any C app on
 * this board does, and reaches the runtime through one call that needs no
 * network: a zero-initialized publisher handle. */
#include <zephyr/kernel.h>
#include <zephyr/sys/printk.h>

#include <rclc/rclc.h>

int main(void) {
    rcl_publisher_t pub = rcl_get_zero_initialized_publisher();
    (void)pub;
    printk("nros: smoke ok\n");
    return 0;
}
