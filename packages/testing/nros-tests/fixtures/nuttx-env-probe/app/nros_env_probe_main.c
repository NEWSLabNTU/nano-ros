/* phase-581 W10 -- the `nuttx_env_probe` fixture's NSH builtin.
 *
 * NSH starts it as a new task, which inherits NSH's environment, so a
 * variable set with NSH's `set` before the command is in this task's
 * environment. It resolves `ROS_DOMAIN_ID` through nano-ros' one run-time
 * reader, `nros-env`, by its C ABI (`<nros/env.h>`, linked from the image's
 * nano-ros archive), never with its own `getenv`, and prints one line:
 *
 *   nros_env_probe: domain_id=42 (env)
 *   nros_env_probe: domain_id=0 (default)
 *   nros_env_probe: refused ROS_DOMAIN_ID=abc: ROS_DOMAIN_ID is set but is not a decimal integer
 *
 * The probe states no domain of its own, so an unset variable leaves the ROS
 * default, 0. The refusal reason is the boot-config ladder's wording for the
 * same input (`BootConfigError::DomainIdParse`); `nros_env_resolve_u32` returns
 * -1 for it and logs nothing, so the probe prints it. The test
 * (`tests/nuttx_nsh_env.rs`) greps these lines through `nros_tests::output`,
 * which holds each spelling once. */
#include <stdint.h>
#include <stdio.h>

#include <nros/env.h>

/* The ROS default domain, for a variable that is unset. */
#define NROS_ENV_PROBE_DEFAULT_DOMAIN 0u

int main(int argc, char* argv[]) {
    (void)argc;
    (void)argv;
    uint32_t domain = NROS_ENV_PROBE_DEFAULT_DOMAIN;
    int rc = nros_env_resolve_u32("ROS_DOMAIN_ID", 0, 0, &domain);
    if (rc < 0) {
        const char* text = nros_env_get("ROS_DOMAIN_ID");
        printf("nros_env_probe: refused ROS_DOMAIN_ID=%s: "
               "ROS_DOMAIN_ID is set but is not a decimal integer\n",
               text != NULL ? text : "");
        return 1;
    }
    if (rc == 0) {
        printf("nros_env_probe: domain_id=%lu (default)\n",
               (unsigned long)NROS_ENV_PROBE_DEFAULT_DOMAIN);
        return 0;
    }
    printf("nros_env_probe: domain_id=%lu (env)\n", (unsigned long)domain);
    return 0;
}
