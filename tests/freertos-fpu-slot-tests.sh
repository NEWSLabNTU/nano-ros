#!/usr/bin/env bash
#
# GitHub #7867 -- on NXP's ARM_CR52_GIC FreeRTOS port, nano-ros's task
# creators (`NROS_FREERTOS_TASK_CREATE` / `_STATIC`,
# packages/boards/nros-board-freertos/c/nros_freertos_task_create.h) must set
# TLS slot 0, the lazy-FPU save area, before the new task can run. The port's
# own `xTaskCreate[Static]Fpu` set it from the task's CURRENT top of stack
# after `xTaskCreate` returns, which a task created above its creator's
# priority has already moved.
#
# The NXP port is licence-gated and no in-tree board can boot it, so this runs
# the header against a MODEL of that ordering on the host
# (tests/freertos-fpu-slot/). Negative control first: the same program with
# the creators mapped straight to the port's functions must FAIL.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
hdr_dir="$root/packages/boards/nros-board-freertos/c"
t="$root/tests/freertos-fpu-slot"
cc="${CC:-cc}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "freertos-fpu-slot tests:"
mkdir "$tmp/raw"
sed -e 's|^#define NROS_FREERTOS_TASK_CREATE nros_freertos_task_create_fpu$|#define NROS_FREERTOS_TASK_CREATE xTaskCreateFpu|' \
    -e 's|^#define NROS_FREERTOS_TASK_CREATE_STATIC nros_freertos_task_create_static_fpu$|#define NROS_FREERTOS_TASK_CREATE_STATIC xTaskCreateStaticFpu|' \
    "$hdr_dir/nros_freertos_task_create.h" >"$tmp/raw/nros_freertos_task_create.h"
if [ "$(grep -c 'xTaskCreate\(Static\)\?Fpu$' "$tmp/raw/nros_freertos_task_create.h")" -ne 2 ]; then
    echo "  FAIL negative control: could not map the creators back to the port's functions"
    exit 1
fi
"$cc" -std=c11 -I"$t/stub" -I"$tmp/raw" "$t/main.c" -o "$tmp/raw.bin"
if "$tmp/raw.bin" >"$tmp/raw.log"; then
    echo "  FAIL negative control: the port's unwrapped creators passed, so the model cannot see the bug"
    exit 1
fi
echo "  ok   negative control: the unwrapped creators fail ($(grep -c FAIL "$tmp/raw.log") case(s))"

"$cc" -std=c11 -Wall -Wextra -Werror -I"$t/stub" -I"$hdr_dir" "$t/main.c" -o "$tmp/real.bin"
"$tmp/real.bin"
echo "freertos-fpu-slot tests: OK"
