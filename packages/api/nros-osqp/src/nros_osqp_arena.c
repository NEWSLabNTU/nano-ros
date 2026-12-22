/* nros_osqp_arena.c -- the fixed block OSQP allocates from on a board image.
 *
 * One `.bss` array, NROS_OSQP_ARENA_BYTES long, cut into blocks. Each block
 * starts with a header holding its own size and its predecessor's (a boundary
 * tag), so a freed block merges with free neighbours on both sides in constant
 * time. Allocation is first fit over the blocks in address order: OSQP makes
 * about a hundred allocations at setup and a few dozen per polished solve, so a
 * scan is cheap and keeps the code small enough to read.
 *
 * Every size is rounded up to NROS_OSQP_ARENA_ALIGN, which is at least 8 (OSQP
 * stores doubles) and at least two header words, so every payload is aligned.
 *
 * OSQP 0.6.2 does not survive a failed allocation: about a third of its
 * allocation points dereference the NULL it gets back. So inside osqp_setup and
 * osqp_solve (nros_osqp_txn.c) the arena never returns NULL. Each block taken
 * during the call is logged, and a failure jumps back to the call's wrapper,
 * which gives every logged block back (nros_osqp_txn.h).
 *
 * Under AddressSanitizer the arena poisons its headers and free space, so an
 * overrun inside the arena is reported as one past a heap block would be.
 */
#include "nros_osqp_arena.h"

#include <setjmp.h>
#include <stdint.h>
#include <string.h>

#include "nros_osqp_txn.h"

#include "rclc/log.h"

#ifndef NROS_OSQP_ARENA_BYTES
#error "NROS_OSQP_ARENA_BYTES is not defined: the build sizes the arena (Findosqp)"
#endif
#ifndef NROS_OSQP_ARENA_BOUND
#define NROS_OSQP_ARENA_BOUND 0
#endif

#define NROS_OSQP_HDR (2u * sizeof(size_t))
#define NROS_OSQP_ARENA_ALIGN (NROS_OSQP_HDR > 8u ? NROS_OSQP_HDR : 8u)
#define NROS_OSQP_USED ((size_t)1)

#if NROS_OSQP_ARENA_BYTES < 64
#error "NROS_OSQP_ARENA_BYTES is below 64 bytes"
#endif

#if defined(__has_feature)
#if __has_feature(address_sanitizer)
#define NROS_OSQP_ASAN 1
#endif
#endif
#if defined(__SANITIZE_ADDRESS__)
#define NROS_OSQP_ASAN 1
#endif
#ifdef NROS_OSQP_ASAN
#include <sanitizer/asan_interface.h>
/* The allocator reads and writes its own headers, which stay poisoned. */
#define NROS_OSQP_NO_ASAN __attribute__((no_sanitize_address))
#define NROS_OSQP_POISON(p, n) ASAN_POISON_MEMORY_REGION((p), (n))
#define NROS_OSQP_UNPOISON(p, n) ASAN_UNPOISON_MEMORY_REGION((p), (n))
#else
#define NROS_OSQP_NO_ASAN
#define NROS_OSQP_POISON(p, n) ((void)(p), (void)(n))
#define NROS_OSQP_UNPOISON(p, n) ((void)(p), (void)(n))
#endif

/* The most blocks one osqp_setup or osqp_solve holds at once; OSQP 0.6.2 takes
 * at most 96 in a setup. */
#define NROS_OSQP_TXN_MAX 256

/* The capacity is rounded down to the alignment, so the last block ends on it. */
#define NROS_OSQP_CAP ((size_t)(NROS_OSQP_ARENA_BYTES) & ~(size_t)(NROS_OSQP_ARENA_ALIGN - 1u))

typedef struct {
    size_t size; /* this block, header included; low bit set while in use */
    size_t prev; /* the previous block's size, or 0 for the first */
} nros_osqp_hdr_t;

static union {
    unsigned char bytes[NROS_OSQP_CAP];
    double align_d;
    size_t align_s;
    void* align_p;
} g_arena;

static int g_ready;
static size_t g_in_use;
static size_t g_peak;
static size_t g_failures;
static size_t g_calls;
static size_t g_inject_at;

static jmp_buf* g_txn;
static void* g_txn_log[NROS_OSQP_TXN_MAX];
static size_t g_txn_n;
static int g_txn_lost;

NROS_OSQP_NO_ASAN static size_t blk_size(const nros_osqp_hdr_t* h) {
    return h->size & ~NROS_OSQP_USED;
}

NROS_OSQP_NO_ASAN static int blk_used(const nros_osqp_hdr_t* h) {
    return (int)(h->size & NROS_OSQP_USED);
}

NROS_OSQP_NO_ASAN static nros_osqp_hdr_t* blk_at(size_t off) {
    return (nros_osqp_hdr_t*)(void*)(g_arena.bytes + off);
}

NROS_OSQP_NO_ASAN static size_t blk_off(const nros_osqp_hdr_t* h) {
    return (size_t)((const unsigned char*)h - g_arena.bytes);
}

NROS_OSQP_NO_ASAN static nros_osqp_hdr_t* blk_next(nros_osqp_hdr_t* h) {
    size_t off = blk_off(h) + blk_size(h);
    return off < NROS_OSQP_CAP ? blk_at(off) : NULL;
}

NROS_OSQP_NO_ASAN static nros_osqp_hdr_t* blk_prev(nros_osqp_hdr_t* h) {
    return h->prev ? blk_at(blk_off(h) - h->prev) : NULL;
}

NROS_OSQP_NO_ASAN static void set_size(nros_osqp_hdr_t* h, size_t size, int used) {
    nros_osqp_hdr_t* n;
    h->size = size | (used ? NROS_OSQP_USED : 0);
    n = blk_next(h);
    if (n) {
        n->prev = size;
    }
}

NROS_OSQP_NO_ASAN static void ensure_ready(void) {
    if (!g_ready) {
        nros_osqp_hdr_t* h = blk_at(0);
        h->prev = 0;
        h->size = NROS_OSQP_CAP;
        g_ready = 1;
        NROS_OSQP_POISON(g_arena.bytes, NROS_OSQP_CAP);
    }
}

/* The block size a payload of `size` bytes takes, or 0 if it cannot fit at all. */
NROS_OSQP_NO_ASAN static size_t need_for(size_t size) {
    size_t need;
    if (size == 0) {
        size = 1;
    }
    if (size > NROS_OSQP_CAP) {
        return 0;
    }
    need = size + NROS_OSQP_HDR;
    return (need + NROS_OSQP_ARENA_ALIGN - 1u) & ~(size_t)(NROS_OSQP_ARENA_ALIGN - 1u);
}

/* Cut `h` (free or in use) down to `need`, returning the rest as a free block. */
NROS_OSQP_NO_ASAN static void split(nros_osqp_hdr_t* h, size_t need) {
    size_t have = blk_size(h);
    if (have - need >= NROS_OSQP_HDR + NROS_OSQP_ARENA_ALIGN) {
        int used = blk_used(h);
        nros_osqp_hdr_t* rest;
        set_size(h, need, used);
        rest = blk_at(blk_off(h) + need);
        rest->prev = need;
        set_size(rest, have - need, 0);
        /* The rest may sit before a free block: merge them. */
        {
            nros_osqp_hdr_t* n = blk_next(rest);
            if (n && !blk_used(n)) {
                set_size(rest, blk_size(rest) + blk_size(n), 0);
            }
        }
    }
}

/* `h` was just taken, growing the bytes in use by `bytes`. The peak is the end
 * of the highest block ever taken: first fit makes the same choices in any
 * arena that holds that much, so it is exactly the least size that would do. */
NROS_OSQP_NO_ASAN static void take(nros_osqp_hdr_t* h, size_t bytes) {
    size_t end = blk_off(h) + blk_size(h);
    g_in_use += bytes;
    if (end > g_peak) {
        g_peak = end;
    }
}

/* One line under the C log's 256-byte format buffer, so nothing is cut. */
NROS_OSQP_NO_ASAN static void report_failure(size_t request) {
    size_t need = need_for(request);
    size_t least = g_in_use + (need ? need : request);
    g_failures++;
    if (NROS_OSQP_ARENA_BOUND != 0) {
        rclc_log_emit_fmt_at(rclc_log_default_logger(), RCLC_LOG_SEVERITY_ERROR, __FILE__,
                             (uint32_t)__LINE__,
                             "OSQP's arena of %lu bytes is too small: needs at least %lu, and %lu "
                             "for any problem of the stated dimensions. Raise "
                             "NROS_OSQP_ARENA_BYTES or unset it",
                             (unsigned long)NROS_OSQP_CAP, (unsigned long)least,
                             (unsigned long)NROS_OSQP_ARENA_BOUND);
    } else {
        rclc_log_emit_fmt_at(rclc_log_default_logger(), RCLC_LOG_SEVERITY_ERROR, __FILE__,
                             (uint32_t)__LINE__,
                             "OSQP's arena of %lu bytes is too small: needs at least %lu. Raise "
                             "NROS_OSQP_ARENA_BYTES",
                             (unsigned long)NROS_OSQP_CAP, (unsigned long)least);
    }
}

NROS_OSQP_NO_ASAN static void txn_log(void* p) {
    if (g_txn) {
        if (g_txn_n < NROS_OSQP_TXN_MAX) {
            g_txn_log[g_txn_n++] = p;
        } else {
            g_txn_lost = 1;
        }
    }
}

NROS_OSQP_NO_ASAN static void txn_unlog(void* p) {
    size_t i;
    for (i = 0; i < g_txn_n; i++) {
        if (g_txn_log[i] == p) {
            g_txn_log[i] = g_txn_log[--g_txn_n];
            return;
        }
    }
}

/* An allocation that cannot be served. Inside a transaction whose blocks are
 * all logged it never returns: OSQP is not handed a NULL it would dereference. */
NROS_OSQP_NO_ASAN static void fail(size_t request) {
    report_failure(request);
    if (g_txn && !g_txn_lost) {
        longjmp(*g_txn, 1);
    }
}

/* Counts the call; true when this one is the injected failure. */
NROS_OSQP_NO_ASAN static int injected(void) {
    g_calls++;
    if (g_inject_at != 0 && --g_inject_at == 0) {
        return 1;
    }
    return 0;
}

NROS_OSQP_NO_ASAN static void* take_block(size_t size) {
    size_t need = need_for(size);
    nros_osqp_hdr_t* h;
    ensure_ready();
    if (need != 0) {
        for (h = blk_at(0); h; h = blk_next(h)) {
            if (!blk_used(h) && blk_size(h) >= need) {
                void* p;
                split(h, need);
                set_size(h, blk_size(h), 1);
                take(h, blk_size(h));
                p = (unsigned char*)h + NROS_OSQP_HDR;
                NROS_OSQP_UNPOISON(p, size ? size : 1);
                return p;
            }
        }
    }
    return NULL;
}

NROS_OSQP_NO_ASAN static void give_block(void* ptr) {
    nros_osqp_hdr_t* h = (nros_osqp_hdr_t*)(void*)((unsigned char*)ptr - NROS_OSQP_HDR);
    nros_osqp_hdr_t* n;
    nros_osqp_hdr_t* p;
    NROS_OSQP_POISON(ptr, blk_size(h) - NROS_OSQP_HDR);
    g_in_use -= blk_size(h);
    set_size(h, blk_size(h), 0);
    n = blk_next(h);
    if (n && !blk_used(n)) {
        set_size(h, blk_size(h) + blk_size(n), 0);
    }
    p = blk_prev(h);
    if (p && !blk_used(p)) {
        set_size(p, blk_size(p) + blk_size(h), 0);
    }
}

NROS_OSQP_NO_ASAN void* nros_osqp_malloc(size_t size) {
    void* p = injected() ? NULL : take_block(size);
    if (!p) {
        fail(size);
        return NULL;
    }
    txn_log(p);
    return p;
}

NROS_OSQP_NO_ASAN void* nros_osqp_calloc(size_t count, size_t size) {
    void* p;
    if (size != 0 && count > (size_t)-1 / size) {
        g_calls++;
        fail((size_t)-1);
        return NULL;
    }
    p = nros_osqp_malloc(count * size);
    if (p) {
        memset(p, 0, count * size);
    }
    return p;
}

NROS_OSQP_NO_ASAN void nros_osqp_free(void* ptr) {
    if (!ptr) {
        return;
    }
    if (g_txn) {
        txn_unlog(ptr);
    }
    give_block(ptr);
}

NROS_OSQP_NO_ASAN void* nros_osqp_realloc(void* ptr, size_t size) {
    nros_osqp_hdr_t* h;
    nros_osqp_hdr_t* n;
    size_t need;
    size_t have;
    void* q;
    if (!ptr) {
        return nros_osqp_malloc(size);
    }
    need = need_for(size);
    if (injected() || need == 0) {
        fail(size);
        return NULL;
    }
    h = (nros_osqp_hdr_t*)(void*)((unsigned char*)ptr - NROS_OSQP_HDR);
    have = blk_size(h);
    if (need <= have) {
        split(h, need);
        g_in_use -= have - blk_size(h);
        NROS_OSQP_POISON(ptr, have - NROS_OSQP_HDR);
        NROS_OSQP_UNPOISON(ptr, size ? size : 1);
        return ptr;
    }
    n = blk_next(h);
    if (n && !blk_used(n) && have + blk_size(n) >= need) {
        set_size(h, have + blk_size(n), 1);
        split(h, need);
        take(h, blk_size(h) - have);
        NROS_OSQP_UNPOISON(ptr, size);
        return ptr;
    }
    q = take_block(size);
    if (!q) {
        fail(size);
        return NULL;
    }
    /* The old block's tail past what was asked for is poisoned; it is about to
     * be given back, so read all of it. */
    NROS_OSQP_UNPOISON(ptr, have - NROS_OSQP_HDR);
    memcpy(q, ptr, have - NROS_OSQP_HDR < size ? have - NROS_OSQP_HDR : size);
    if (g_txn) {
        txn_unlog(ptr);
    }
    give_block(ptr);
    txn_log(q);
    return q;
}

NROS_OSQP_NO_ASAN void nros_osqp_txn_begin(jmp_buf* env) {
    g_txn = env;
    g_txn_n = 0;
    g_txn_lost = 0;
}

NROS_OSQP_NO_ASAN void nros_osqp_txn_end(void) {
    g_txn = NULL;
    g_txn_n = 0;
}

NROS_OSQP_NO_ASAN void nros_osqp_txn_rollback(void) {
    size_t i;
    g_txn = NULL;
    for (i = 0; i < g_txn_n; i++) {
        give_block(g_txn_log[i]);
    }
    g_txn_n = 0;
}

NROS_OSQP_NO_ASAN size_t nros_osqp_arena_allocations(void) {
    return g_calls;
}

NROS_OSQP_NO_ASAN void nros_osqp_arena_inject_failure(size_t k) {
    g_inject_at = k;
}

NROS_OSQP_NO_ASAN size_t nros_osqp_arena_capacity(void) {
    return NROS_OSQP_CAP;
}

NROS_OSQP_NO_ASAN size_t nros_osqp_arena_in_use(void) {
    return g_in_use;
}

NROS_OSQP_NO_ASAN size_t nros_osqp_arena_peak(void) {
    return g_peak;
}

NROS_OSQP_NO_ASAN size_t nros_osqp_arena_failures(void) {
    return g_failures;
}
