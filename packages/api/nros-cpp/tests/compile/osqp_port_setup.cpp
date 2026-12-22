// GitHub #7472 -- problem set-up for the OSQP port test. Built twice: into the
// runtime test, and into a SHARED library, as autoware_osqp_interface is
// built, which needs the static OSQP library to be position-independent.

#include "osqp/osqp.h"

OSQPWorkspace *nros_osqp_port_setup(int polish) {
    static c_float p_x[3] = {4.0, 1.0, 2.0};
    static c_int p_i[3] = {0, 0, 1};
    static c_int p_p[3] = {0, 1, 3};
    static c_float a_x[4] = {1.0, 1.0, 1.0, 1.0};
    static c_int a_i[4] = {0, 1, 0, 2};
    static c_int a_p[3] = {0, 2, 4};
    static c_float q[2] = {1.0, 1.0};
    static c_float l[3] = {1.0, 0.0, 0.0};
    static c_float u[3] = {1.0, 0.7, 0.7};

    // The matrices are copied by osqp_setup; the csc headers are freed here.
    csc *P = csc_matrix(2, 2, 3, p_x, p_i, p_p);
    csc *A = csc_matrix(3, 2, 4, a_x, a_i, a_p);
    OSQPData data{};
    data.n = 2;
    data.m = 3;
    data.P = P;
    data.A = A;
    data.q = q;
    data.l = l;
    data.u = u;

    OSQPSettings settings{};
    osqp_set_default_settings(&settings);
    settings.verbose = 0;
    settings.polish = polish;
    settings.warm_start = 1;
    settings.eps_abs = 1e-6;
    settings.eps_rel = 1e-6;

    OSQPWorkspace *work = OSQP_NULL;
    const c_int rc = osqp_setup(&work, &data, &settings);
    c_free(P);
    c_free(A);
    return rc == 0 ? work : OSQP_NULL;
}
