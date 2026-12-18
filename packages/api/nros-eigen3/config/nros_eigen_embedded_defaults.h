/*
 * nano-ros's embedded defaults for Eigen (RFC-0156 D9), force-included ahead of
 * every C++ translation unit of a target that links Eigen3::Eigen on an RTOS or
 * bare-metal platform. Not part of Eigen; Eigen is unchanged.
 *
 * Each default is defined only if the package has not defined it, so the
 * package's own definition wins, untouched, and nothing is redefined (a
 * `-DM=<other>` against a `-DM` is a hard error under -Werror). As in stock
 * Eigen, which tests these with `#ifdef`, a package's `M=0` still means ON.
 *
 * Turning them off: for one target, `nros_eigen_defaults(<target> OFF)`; for
 * the build, `-DNROS_EIGEN_EMBEDDED_DEFAULTS=OFF` at configure.
 */
#ifndef NROS_EIGEN_EMBEDDED_DEFAULTS_H
#define NROS_EIGEN_EMBEDDED_DEFAULTS_H

/* No heap: Eigen's fixed-size types never allocate, and a dynamic one becomes
 * a failed assertion instead of a hidden malloc. */
#ifndef EIGEN_NO_MALLOC
#define EIGEN_NO_MALLOC
#endif

/* No explicit SIMD paths. */
#ifndef EIGEN_DONT_VECTORIZE
#define EIGEN_DONT_VECTORIZE
#endif

/* No <iostream> printing of matrices. */
#ifndef EIGEN_NO_IO
#define EIGEN_NO_IO
#endif

/* No internal assertions: on newlib, `eigen_assert` reaches `__assert_func`,
 * whose stdio links `malloc` into an image whose Eigen code never allocates.
 * Not NDEBUG, which would also silence the package's own `assert`s. */
#ifndef EIGEN_NO_DEBUG
#define EIGEN_NO_DEBUG
#endif

#endif /* NROS_EIGEN_EMBEDDED_DEFAULTS_H */
