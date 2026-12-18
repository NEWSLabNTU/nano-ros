// Stand-in for `<fmt/format.h>` (GitHub #7080's compile test).
//
// The MPC controller's `log_writer.hpp` includes fmt for its logging MACRO,
// which `ros_log_writer.cpp` never expands, so the header only has to exist.
// fmt itself is not part of this test; a port that expands the macro brings
// its own fmt.
#ifndef NROS_RCUTILS_TEST_FMT_FORMAT_H
#define NROS_RCUTILS_TEST_FMT_FORMAT_H
#endif
