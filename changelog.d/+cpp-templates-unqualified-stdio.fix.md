A C++ node from `nros new --lang cpp` now uses `<stdio.h>` and unqualified `printf`, which builds on every target, instead of `std::printf`, which a freestanding C++ library does not have to provide.
