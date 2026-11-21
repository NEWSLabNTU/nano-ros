/*
 * nros_env_test_double.c -- the part of <nros/env.h>'s C ABI the C/C++ RMW
 * backends call, for the backends' own C/C++ test executables only.
 *
 * In an image the ABI is this crate's Rust code (RFC-0140 D11), which every
 * nano-ros image links. The Cyclone and XRCE test executables
 * (`packages/rmw/{cyclonedds/nros-rmw-cyclonedds,xrce/nros-rmw-xrce}/tests`)
 * link a backend with no Rust runtime in the link, so they take this stand-in:
 * the same answers for an unset or a set variable, its lines on stderr instead
 * of logger `nros.env`. A test double, never linked into an image.
 */
#include <nros/env.h>

#include <stdio.h>
#include <stdlib.h>

const char* nros_env_get(const char* name) {
    return name != NULL ? getenv(name) : NULL;
}

int nros_env_refuse_retired(const char* retired, const char* replacement) {
    if (retired == NULL || getenv(retired) == NULL) {
        return 0;
    }
    fprintf(stderr, "%s is retired and no longer read; set %s instead (unset %s)\n", retired,
            replacement, retired);
    return 1;
}

int nros_env_warn_once(const char* key, const char* message) {
    (void)key;
    fprintf(stderr, "%s\n", message);
    return 1;
}
