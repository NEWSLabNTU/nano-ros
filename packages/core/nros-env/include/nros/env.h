/*
 * <nros/env.h> -- the run-time reader of nano-ros environment variables, for C
 * and C++.
 *
 * The functions are implemented once, in the Rust crate `nros-env`, which every
 * nano-ros image links: the one `getenv`, the "environment over the image's
 * statement" rule with its warning, and a once-per-variable bitset so a line is
 * logged at most once per process.
 *
 * A FREESTANDING translation unit (`__STDC_HOSTED__ == 0`, e.g. an
 * `arm-none-eabi` build with `-ffreestanding`) has no environment and no
 * `getenv`: there every function below is an inline that answers "unset", and
 * nothing is referenced at link time.
 */
#ifndef NROS_ENV_H
#define NROS_ENV_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#if defined(__STDC_HOSTED__) && __STDC_HOSTED__ == 0

static inline const char* nros_env_get(const char* name) {
    (void)name;
    return NULL;
}

static inline const char* nros_env_resolve_str(const char* name, const char* stated) {
    (void)name;
    return stated;
}

static inline int nros_env_resolve_u32(const char* name, uint32_t stated, int has_stated,
                                       uint32_t* out) {
    (void)name;
    if (!has_stated) {
        return 0;
    }
    if (out != NULL) {
        *out = stated;
    }
    return 1;
}

static inline int nros_env_notice_if_set(const char* name, const char* help) {
    (void)name;
    (void)help;
    return 0;
}

static inline int nros_env_refuse_retired(const char* retired, const char* replacement) {
    (void)retired;
    (void)replacement;
    return 0;
}

#else

/* `getenv(name)`, or NULL where the image has no environment. */
const char* nros_env_get(const char* name);

/* The variable over `stated` (NULL: nothing stated). When both are set and
 * differ, one warning per process names both. Returns the environment's value,
 * else `stated`. */
const char* nros_env_resolve_str(const char* name, const char* stated);

/* The variable as a decimal integer over `stated` (`has_stated` = 0: nothing
 * stated), with the same warning. Returns 1 and writes `*out` when a value
 * results, 0 when none does, -1 when the set text is not an integer. */
int nros_env_resolve_u32(const char* name, uint32_t stated, int has_stated, uint32_t* out);

/* A variable nano-ros does not read: when set, say so once (`help` says why).
 * Returns 1 when set. */
int nros_env_notice_if_set(const char* name, const char* help);

/* A retired spelling: when `retired` is set, log once that it is refused,
 * naming `replacement`, and return 1; the caller then refuses to start. */
int nros_env_refuse_retired(const char* retired, const char* replacement);

#endif

#ifdef __cplusplus
}
#endif

#endif /* NROS_ENV_H */
