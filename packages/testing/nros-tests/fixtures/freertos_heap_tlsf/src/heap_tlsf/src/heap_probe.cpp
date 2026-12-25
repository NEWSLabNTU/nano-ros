// GitHub 7706 -- the FreeRTOS heap is nano-ros's TLSF arena, and the platform
// allocation funnel answers every refusal with NULL and a verdict.
//
// heap_4 was first-fit over a free list: O(free blocks) per allocation, with
// the scheduler suspended throughout. The arena that replaced it
// (`nros-platform-freertos/src/heap_tlsf.c`) is O(1). This probe checks what a
// caller can observe of the swap:
//
//   arena       the heap total is `ucHeap` plus the arena's 512-byte small
//               block slab, which heap_4's total (`configTOTAL_HEAP_SIZE`)
//               never includes. This is what tells the two heaps apart.
//   align       every block is aligned for the port.
//   realloc     a grow keeps the old bytes, and so does a shrink.
//   too_small   a request larger than the heap returns NULL, and the image
//               keeps running. heap_4's hook would have halted it.
//   fragmented  with the free bytes spread over holes too small for the
//               request, the request returns NULL with the FRAGMENTED verdict.
//
// Each line is `HEAP_PROBE <name>=<value>`; `tests/freertos_heap_tlsf.rs` holds
// the expectations.

#if !__has_include(<FreeRTOS.h>)
// The host census also compiles this program. There is nothing to probe there.
int main() {
    return 0;
}
#else

#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>

#include <FreeRTOS.h>
#include <task.h>

extern "C" {
void* nros_platform_alloc(size_t size);
void* nros_platform_realloc(void* ptr, size_t size);
void nros_platform_dealloc(void* ptr);
size_t nros_platform_heap_total_bytes(void);
size_t nros_platform_heap_used_bytes(void);
}

namespace {

constexpr size_t kSlabBytes = 512;
constexpr size_t kBlock = 8 * 1024;
constexpr size_t kMaxBlocks = 1024;
void* g_blocks[kMaxBlocks];

bool aligned(const void* p) {
    return (reinterpret_cast<uintptr_t>(p) & (uintptr_t)portBYTE_ALIGNMENT_MASK) == 0;
}

// Before a phase that ends in a refusal: the funnel's report line follows it.
void phase(const char* name) {
    std::printf("HEAP_PROBE phase=%s\n", name);
    std::fflush(stdout);
}

int check_alignment() {
    static const size_t kSizes[] = {1, 7, 24, 63, 64, 65, 100, 255, 1000, 4096, 5000};
    void* held[sizeof(kSizes) / sizeof(kSizes[0])];
    int ok = 1;
    for (size_t i = 0; i < sizeof(kSizes) / sizeof(kSizes[0]); ++i) {
        held[i] = nros_platform_alloc(kSizes[i]);
        if (held[i] == nullptr || !aligned(held[i])) {
            ok = 0;
        }
    }
    for (void* p : held) {
        nros_platform_dealloc(p);
    }
    return ok;
}

int check_realloc() {
    auto* p = static_cast<uint8_t*>(nros_platform_alloc(100));
    if (p == nullptr) {
        return 0;
    }
    for (int i = 0; i < 100; ++i) {
        p[i] = static_cast<uint8_t>(i);
    }
    auto* grown = static_cast<uint8_t*>(nros_platform_realloc(p, 5000));
    if (grown == nullptr) {
        nros_platform_dealloc(p);
        return 0;
    }
    int ok = 1;
    for (int i = 0; i < 100; ++i) {
        ok &= grown[i] == static_cast<uint8_t>(i);
    }
    auto* shrunk = static_cast<uint8_t*>(nros_platform_realloc(grown, 40));
    if (shrunk == nullptr) {
        nros_platform_dealloc(grown);
        return 0;
    }
    for (int i = 0; i < 40; ++i) {
        ok &= shrunk[i] == static_cast<uint8_t>(i);
    }
    nros_platform_dealloc(shrunk);
    return ok;
}

} // namespace

int main(int argc, char** argv) {
    (void)argc;
    (void)argv;
    std::printf("HEAP_PROBE start\n");

    const size_t total = nros_platform_heap_total_bytes();
    std::printf("HEAP_PROBE total=%u\n", (unsigned)total);
    std::printf("HEAP_PROBE configured=%u\n", (unsigned)configTOTAL_HEAP_SIZE);
    std::printf("HEAP_PROBE slab=%u\n", (unsigned)kSlabBytes);
    std::printf("HEAP_PROBE align=%d\n", check_alignment());
    std::printf("HEAP_PROBE realloc=%d\n", check_realloc());

    phase("too_small");
    void* huge = nros_platform_alloc(total * 2);
    std::printf("HEAP_PROBE too_small_null=%d\n", huge == nullptr ? 1 : 0);
    nros_platform_dealloc(huge);

    // Fill the heap with equal blocks (the last request is refused, and its
    // verdict is not one the test reads), then free every other block. The
    // free bytes are now many 8 KiB holes, each between two live blocks, so a
    // request four times that size has free bytes enough and nowhere to go.
    phase("fill");
    size_t filled = 0;
    while (filled < kMaxBlocks) {
        void* p = nros_platform_alloc(kBlock);
        if (p == nullptr) {
            break;
        }
        g_blocks[filled++] = p;
    }
    std::printf("HEAP_PROBE filled=%u\n", (unsigned)filled);
    for (size_t i = 0; i < filled; i += 2) {
        nros_platform_dealloc(g_blocks[i]);
        g_blocks[i] = nullptr;
    }
    std::printf("HEAP_PROBE holes_free=%u\n", (unsigned)(total - nros_platform_heap_used_bytes()));

    phase("fragmented");
    void* wide = nros_platform_alloc(4 * kBlock);
    std::printf("HEAP_PROBE fragmented_null=%d\n", wide == nullptr ? 1 : 0);
    nros_platform_dealloc(wide);

    for (size_t i = 0; i < filled; ++i) {
        nros_platform_dealloc(g_blocks[i]);
    }
    // Everything is back: a request the holes could not take now fits.
    void* again = nros_platform_alloc(4 * kBlock);
    std::printf("HEAP_PROBE recovered=%d\n", again != nullptr ? 1 : 0);
    nros_platform_dealloc(again);

    std::printf("HEAP_PROBE done\n");
    return 0;
}

#endif // FreeRTOS.h
