#!/usr/bin/env bash
# Link `zephyr/nros_cxx_heap.cpp` the way a Zephyr C++ image does, on the host,
# under both C++ libraries, and check every allocation reaches the nros heap.
#
# Why a host probe: the operators collided with Zephyr's minimal C++ library
# (the 3.7 default), which compiles its own `operator new`/`delete` into
# `libzephyr.a` and links it whole. Every Zephyr C++ image failed to link, and
# the only lane that saw it was an advisory cross-build in the merge queue.
# This reproduces that link with no SDK: a stand-in for Zephyr's
# `lib/cpp/minimal/cpp_new.cpp` (same twelve definitions), archived and linked
# `--whole-archive`, plus the `--wrap` list `zephyr/CMakeLists.txt` reads from
# `zephyr/nros_cxx_heap.wrap`.
#
# Fails when: the link reports a multiple definition, an allocation or
# deallocation bypasses the nros heap, or a line of the wrap list has no
# `__wrap_` definition in the object.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
src="$root/zephyr/nros_cxx_heap.cpp"
wrapfile="$root/zephyr/nros_cxx_heap.wrap"
cxx="${CXX:-c++}"
cc="${CC:-cc}"
if ! command -v "$cxx" >/dev/null || ! command -v "$cc" >/dev/null; then
    echo "cxx-heap-link-probe: FAIL -- no host C/C++ compiler ($cc, $cxx)" >&2
    exit 1
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
flags=(-std=c++17 -fno-exceptions -O1 -fsized-deallocation)

cat > plat.c <<'C'
#include <stdlib.h>
int nros_allocs, nros_frees;
void *nros_platform_alloc(size_t n) { nros_allocs++; return malloc(n); }
void nros_platform_dealloc(void *p) { nros_frees++; free(p); }
C
# The definitions of Zephyr 3.7 and 4.4 lib/cpp/minimal/cpp_new.cpp.
cat > zminimal.cpp <<'C'
#include <stdlib.h>
#include <new>
void *operator new(size_t s) { return malloc(s); }
void *operator new[](size_t s) { return malloc(s); }
void *operator new(std::size_t s, const std::nothrow_t &) noexcept { return malloc(s); }
void *operator new[](std::size_t s, const std::nothrow_t &) noexcept { return malloc(s); }
void *operator new(size_t s, std::align_val_t a) { return aligned_alloc(static_cast<size_t>(a), s); }
void *operator new[](std::size_t s, std::align_val_t a) { return aligned_alloc(static_cast<size_t>(a), s); }
void *operator new(std::size_t s, std::align_val_t a, const std::nothrow_t &) noexcept { return aligned_alloc(static_cast<size_t>(a), s); }
void *operator new[](std::size_t s, std::align_val_t a, const std::nothrow_t &) noexcept { return aligned_alloc(static_cast<size_t>(a), s); }
void operator delete(void *p) noexcept { free(p); }
void operator delete[](void *p) noexcept { free(p); }
void operator delete(void *p, size_t) noexcept { free(p); }
void operator delete[](void *p, size_t) noexcept { free(p); }
C
cat > app.cpp <<'C'
#include <cstdio>
#include <new>
extern "C" int nros_allocs, nros_frees;
struct S { int a[4]; };
void *volatile sink[4];
int main() {
    S *s = new S; int *a = new int[8];
    S *n = new (std::nothrow) S; int *na = new (std::nothrow) int[8];
    sink[0] = s; sink[1] = a; sink[2] = n; sink[3] = na;
    delete s; delete[] a; delete n; delete[] na;
    std::printf("%d %d\n", nros_allocs, nros_frees);
    return (nros_allocs == 4 && nros_frees == 4) ? 0 : 1;
}
C

"$cc" -c plat.c
"$cxx" "${flags[@]}" -c zminimal.cpp
ar rcs libzephyr.a zminimal.o
"$cxx" "${flags[@]}" -c app.cpp

wraps=()
if [ -f "$wrapfile" ]; then
    while read -r line; do
        case "$line" in _Z*) ;; *) continue ;; esac
        for sz in j m; do wraps+=("-Wl,--wrap=${line//SZ/$sz}"); done
    done < "$wrapfile"
fi

# link_min <heap object> <output> [wrap flags...]: the minimal-libcpp link,
# Zephyr's definitions archived and linked whole.
link_min() {
    local obj="$1" out="$2"
    shift 2
    "$cxx" app.o "$obj" plat.o -Wl,--whole-archive libzephyr.a -Wl,--no-whole-archive \
        "$@" -o "$out" 2> "$out.err"
}

# heap_counts <binary>: 0 when 4 allocations and 4 frees reached the nros heap.
heap_counts() {
    local out
    out="$("./$1")" && [ "$out" = "4 4" ]
}

"$cxx" "${flags[@]}" -DCONFIG_MINIMAL_LIBCPP -c "$src" -o heap_min.o
"$cxx" "${flags[@]}" -c "$src" -o heap_full.o

# Negative controls, run every time: the probe must see both failures it
# exists for, or a pass below means nothing.
selftest() {
    # Operators defined directly next to Zephyr's, linked whole: must collide.
    if link_min heap_full.o ctl_collide; then
        echo "cxx-heap-link-probe: FAIL -- selftest: a second definition linked; the stand-in no longer collides" >&2
        return 1
    fi
    # The wrapped object without --wrap: links, and every allocation bypasses
    # the nros heap. The counter must notice.
    if ! link_min heap_min.o ctl_bypass; then
        echo "cxx-heap-link-probe: FAIL -- selftest: the unwrapped minimal link failed to link" >&2
        return 1
    fi
    if heap_counts ctl_bypass; then
        echo "cxx-heap-link-probe: FAIL -- selftest: allocations that bypass the nros heap were counted on it" >&2
        return 1
    fi
}
selftest

fail=0
# Minimal library: Zephyr's definitions linked whole, ours behind --wrap.
if ! link_min heap_min.o min "${wraps[@]}"; then
    echo "cxx-heap-link-probe: FAIL -- minimal libcpp link:" >&2
    head -5 min.err >&2
    fail=1
elif ! heap_counts min; then
    echo "cxx-heap-link-probe: FAIL -- minimal libcpp: not every allocation and free reached the nros heap (want 4 4)" >&2
    fail=1
fi
# Every wrapped name this host's size_t uses has its __wrap_ definition.
if [ -f "$wrapfile" ]; then
    case "$(getconf LONG_BIT)" in 64) sz=m ;; *) sz=j ;; esac
    defined=" $(nm heap_min.o | awk '$2=="T"{print $3}' | tr '\n' ' ') "
    while read -r line; do
        case "$line" in _Z*) ;; *) continue ;; esac
        want="__wrap_${line//SZ/$sz}"
        case "$defined" in *" $want "*) ;; *) echo "cxx-heap-link-probe: FAIL -- $want not defined" >&2; fail=1 ;; esac
    done < "$wrapfile"
fi
# Full libstdc++: ours replace the library's.
"$cxx" app.o heap_full.o plat.o -o full
if ! heap_counts full; then
    echo "cxx-heap-link-probe: FAIL -- libstdc++: not every allocation and free reached the nros heap (want 4 4)" >&2
    fail=1
fi

[ "$fail" = 0 ] && echo "cxx-heap-link-probe: OK -- links under the minimal libcpp (Zephyr's operators linked whole, ours wrapped) and under libstdc++; 4/4 allocations and frees on the nros heap in both; both negative controls fail as they must"
exit "$fail"
