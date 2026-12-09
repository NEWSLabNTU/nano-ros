/*
 * The global C++ allocation operators, on the nros heap (#5701).
 *
 * With CONFIG_NROS_MEMORY_HEAP_REST_OF_RAM the nros heap takes the RAM the
 * link left free, and libc keeps a fixed arena of 4 KiB
 * (COMMON_LIBC_MALLOC_ARENA_SIZE, zephyr/Kconfig). That arena was sized from
 * the default templates, where every nano-ros allocation goes through the
 * platform funnel and libc held 88 B. Application C++ does not: `new`, and
 * every standard container, reach libc's `malloc` through libstdc++'s own
 * `operator new`. On mps2/an385 the ament-workspace, rclcpp-compat and
 * topic-state-monitor port templates ran the 4 KiB dry at boot, and with no
 * exceptions a failed `new` is an `abort()` that prints nothing else.
 *
 * Replacing the global operators (which the standard permits) sends every C++
 * allocation to the same funnel as the rest of the image, so the arena is the
 * rest of RAM for C++ too, the boot report counts it, and an exhausted heap
 * fails the way every other exhaustion does (`nros_platform_alloc`).
 *
 * Built only where libc's arena is the fixed 4 KiB: a C++ image on the
 * rest-of-RAM heap, and not on Cyclone DDS, which keeps its own measured
 * 256 KiB libc arena and its nothrow operators (cyclonedds-zephyr). The gate
 * `check-zephyr-cxx-heap` keeps this condition and the Kconfig default
 * together.
 */
#include <cstddef>
#include <cstdlib>
#include <new>

extern "C" {
void* nros_platform_alloc(size_t size);
void nros_platform_dealloc(void* ptr);
}

/* Present in the linked image exactly when these operators are, because the
 * allocation path reads it, so section garbage collection keeps it with them.
 * `scripts/nros-heap-end-check.py` looks for it after every rest-of-RAM link
 * and refuses a C++ image whose `operator new` would still allocate from
 * libc's 4 KiB arena. */
extern "C" const volatile int nros_cxx_operators_on_nros_heap = 1;

namespace {

void* nros_cxx_alloc(std::size_t size) noexcept {
    (void)nros_cxx_operators_on_nros_heap;
    /* `nros_platform_alloc(0)` is NULL; `new` of zero bytes must not be. */
    return nros_platform_alloc(size != 0 ? size : 1);
}

void* nros_cxx_alloc_or_abort(std::size_t size) {
    void* p = nros_cxx_alloc(size);
    if (p == nullptr) {
        /* No exceptions on this target, so `std::bad_alloc` cannot be thrown.
         * `nros_platform_alloc` has already printed the HEAP EXHAUSTED line
         * and recorded the size in the boot report. */
        std::abort();
    }
    return p;
}

void nros_cxx_free(void* p) noexcept {
    /* `delete nullptr` is a no-op by definition; never hand NULL down. */
    if (p != nullptr) {
        nros_platform_dealloc(p);
    }
}

} // namespace

void* operator new(std::size_t size) { return nros_cxx_alloc_or_abort(size); }
void* operator new[](std::size_t size) { return nros_cxx_alloc_or_abort(size); }
void* operator new(std::size_t size, const std::nothrow_t&) noexcept { return nros_cxx_alloc(size); }
void* operator new[](std::size_t size, const std::nothrow_t&) noexcept { return nros_cxx_alloc(size); }

void operator delete(void* p) noexcept { nros_cxx_free(p); }
void operator delete[](void* p) noexcept { nros_cxx_free(p); }
void operator delete(void* p, std::size_t) noexcept { nros_cxx_free(p); }
void operator delete[](void* p, std::size_t) noexcept { nros_cxx_free(p); }
void operator delete(void* p, const std::nothrow_t&) noexcept { nros_cxx_free(p); }
void operator delete[](void* p, const std::nothrow_t&) noexcept { nros_cxx_free(p); }
