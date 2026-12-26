#!/usr/bin/env bash
#
# GitHub #7851 -- the FreeRTOS platform clock on ARMv8-R reads the generic
# timer (`CNTPCT` at `CNTFRQ`) instead of the 1 ms tick. This checks the
# counter-to-nanoseconds conversion it uses (`src/counter_ns.h`) on the host
# against a 128-bit reference: exact, never stepping back, at most one
# resolution per count, at frequencies that divide 1e9 and ones that do not,
# from 0, across a second boundary and ~290 years in (where `count * 1e9`
# would have overflowed long before).
#
# Negative control first: the same program against the naive `count * 1e9 /
# freq` must FAIL, so the late-range cases can see an overflow.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
src="$root/packages/platform/nros-platform-freertos/src"
cc="${CC:-cc}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "freertos-counter-ns tests:"
mkdir "$tmp/naive"
sed 's|^    return (count / f) \* NROS_COUNTER_NS_PER_S + (count % f) \* NROS_COUNTER_NS_PER_S / f;|    return count * NROS_COUNTER_NS_PER_S / f;|; s|^        return count \* (uint64_t)(1000000000U / freq_hz);|        return count * NROS_COUNTER_NS_PER_S / freq_hz;|' \
    "$src/counter_ns.h" >"$tmp/naive/counter_ns.h"
if cmp -s "$src/counter_ns.h" "$tmp/naive/counter_ns.h"; then
    echo "  FAIL negative control: could not derive the naive conversion from counter_ns.h"
    exit 1
fi
"$cc" -O2 -I"$tmp/naive" "$root/tests/freertos-counter-ns/main.c" -o "$tmp/naive.bin"
if "$tmp/naive.bin" >"$tmp/naive.log"; then
    echo "  FAIL negative control: the naive count * 1e9 / freq passed, so the late-range cases see no overflow"
    exit 1
fi
echo "  ok   negative control: the naive conversion fails ($(grep -c FAIL "$tmp/naive.log") case(s))"

"$cc" -O2 -Wall -Wextra -Werror -I"$src" "$root/tests/freertos-counter-ns/main.c" -o "$tmp/real.bin"
"$tmp/real.bin"
echo "freertos-counter-ns tests: OK"
