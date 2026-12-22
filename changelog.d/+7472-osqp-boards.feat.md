OSQP now builds for RTOS and bare-metal images. It takes no memory from the
heap: every byte, polishing included, comes from one fixed arena sized at build
time from the problem's dimensions (`NROS_OSQP_N`, `NROS_OSQP_M`,
`NROS_OSQP_P_NNZ`, `NROS_OSQP_A_NNZ`), or from a measured
`NROS_OSQP_ARENA_BYTES`. Indices are 32-bit there, and `time_limit` works
through the platform clock. An arena that is too small fails cleanly and says
so: `osqp_setup` returns `OSQP_MEM_ALLOC_ERROR`, and a polished solve returns
its unpolished result within any time limit set, with the sizes in the log.
