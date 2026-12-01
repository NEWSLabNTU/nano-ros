#!/usr/bin/env bash
# check-compact-log-build-id: a compact-log image linked without a GNU build-id
# is refused at link time (RFC-0145 D5/D7, phase-578 W10).
#
# Every compact record carries the first bytes of the image's build-id, and the
# host checks them against the ELF it decodes with, so a board running another
# build is reported as that instead of misprinted. An image with no build-id
# could not be checked, so the FreeRTOS Cortex-M linker script ASSERTs on it
# when the image defines `__nros_log_compact` (nros-log does, in compact).
#
# This links a two-symbol object through the board's real scripts
# (`mps2_an385.ld`, which INCLUDEs `nros-freertos-cortex-m.ld`) three ways:
#   - compact, `--build-id=none`: the link must FAIL and ld must print the
#     script's message;
#   - compact, `--build-id`: the link must succeed;
#   - text (no `__nros_log_compact`), `--build-id=none`: the link must succeed
#     (the negative control: without it, a script that refused every link
#     without a build-id would pass).
# Needs arm-none-eabi binutils (`as`, `ld`) only; no board build.
set -euo pipefail
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
board_ld="$repo/packages/boards/nros-board-mps2-an385-freertos/config/mps2_an385.ld"
shared_dir="$repo/packages/boards/nros-board-freertos/config"
message="nros: a compact-log image needs a build-id"
say() { echo "check-compact-log-build-id: $*"; }

for tool in arm-none-eabi-as arm-none-eabi-ld; do
    if ! command -v "$tool" >/dev/null; then
        say "FAIL: $tool not found (source ./activate.sh, or provision the arm toolchain)"
        exit 1
    fi
done

mkdir -p "$repo/tmp"
work="$(mktemp -d "$repo/tmp/compact-log-build-id.XXXXXX")"
trap 'rm -rf "$work"' EXIT

# One object per case: a reset handler, and (compact only) the marker symbol.
object() {
    local name="$1" marker="$2"
    {
        printf '  .syntax unified\n  .thumb\n  .global Reset_Handler\n'
        printf '  .section .text.Reset_Handler\n  .thumb_func\nReset_Handler:\n  b Reset_Handler\n'
        if [ "$marker" = yes ]; then
            printf '  .global __nros_log_compact\n  .section .rodata.nros_log_compact\n'
            printf '__nros_log_compact:\n  .byte 0\n'
        fi
    } > "$work/$name.s"
    arm-none-eabi-as -mcpu=cortex-m3 -mthumb "$work/$name.s" -o "$work/$name.o"
}

# link <object> <build-id flag> -> exit status; ld's output in <object>.log
link() {
    local rc=0
    arm-none-eabi-ld -L "$shared_dir" -T "$board_ld" "$2" "$work/$1.o" \
        -o "$work/$1$2.elf" > "$work/$1$2.log" 2>&1 || rc=$?
    return "$rc"
}

object compact yes
object text no
fail=0

if link compact --build-id=none; then
    say "FAIL: a compact image linked without a build-id"
    fail=1
elif ! grep -qF "$message" "$work/compact--build-id=none.log"; then
    say "FAIL: the link failed, but not with the script's message:"
    sed 's/^/    /' "$work/compact--build-id=none.log"
    fail=1
fi
if ! link compact --build-id; then
    say "FAIL: a compact image with a build-id did not link:"
    sed 's/^/    /' "$work/compact--build-id.log"
    fail=1
fi
# The negative control, on every run: a text object without a build-id must
# link. Without it, a script that refused every link without a build-id would
# pass the compact case above.
selftest() {
    if ! link text --build-id=none; then
        say "FAIL (selftest): a text image without a build-id did not link (the refusal is not keyed on compact):"
        sed 's/^/    /' "$work/text--build-id=none.log"
        return 1
    fi
}
selftest || fail=1

if [ "$fail" -eq 0 ]; then
    say "OK (compact without a build-id refused; with one, and text without one, link)"
fi
exit "$fail"
