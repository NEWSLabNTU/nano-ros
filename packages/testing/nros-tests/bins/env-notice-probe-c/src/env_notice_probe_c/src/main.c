/*
 * phase-581 W14 -- two sessions in one process, then one log line.
 *
 * Each `rclc_support_init` resolves the boot config (and with it the startup
 * sweep over the environment's rows) and opens a zenoh session (the zenoh
 * package's own sweep). A notice must still appear once per process.
 *
 * Prints, on stdout:
 *   env-notice-probe: sessions=2        both sessions opened
 *   env-notice-probe: session <n> refused (<ret>)   and exits 2
 * and logs one WARN line through the C logger, `env_notice_probe`, whose
 * shape follows RCUTILS_CONSOLE_OUTPUT_FORMAT / RCUTILS_COLORIZED_OUTPUT.
 */

#include <rclc/init.h>
#include <rclc/log.h>

#include <stdio.h>

int main(int argc, char** argv) {
    (void)argc;
    (void)argv;
#ifdef _IOLBF
    setvbuf(stdout, NULL, _IOLBF, 0);
#endif
    rcl_allocator_t allocator = rcl_get_default_allocator();
    rclc_support_t first = rclc_support_get_zero_initialized();
    rclc_support_t second = rclc_support_get_zero_initialized();

    rcl_ret_t ret = rclc_support_init(&first, 0, NULL, &allocator);
    if (ret != RCL_RET_OK) {
        printf("env-notice-probe: session 1 refused (%d)\n", (int)ret);
        return 2;
    }
    ret = rclc_support_init(&second, 0, NULL, &allocator);
    if (ret != RCL_RET_OK) {
        printf("env-notice-probe: session 2 refused (%d)\n", (int)ret);
        rclc_support_fini(&first);
        return 2;
    }

    rclc_logger_t logger = rclc_log_get_logger("env_notice_probe");
    RCLC_LOG_WARN(logger, "env-notice-probe: two sessions open");
    printf("env-notice-probe: sessions=2\n");

    rclc_support_fini(&second);
    rclc_support_fini(&first);
    return 0;
}
