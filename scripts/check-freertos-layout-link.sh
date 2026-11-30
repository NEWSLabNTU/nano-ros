#!/usr/bin/env bash
# Issue 3034 -- a FreeRTOS TU that sees different kernel object sizes than the
# kernel must FAIL THE LINK.
#
# `nros_freertos_layout.h` makes the kernel's TU define
# `nros_freertos_layout_task<T>_queue<Q>_timer<M>_event<E>_stream<S>` and every
# other FreeRTOS TU (force-included by the build helpers) reference the symbol
# for its own sizes. This gate proves both halves against the PINNED kernel's
# real headers and a real board config, on two toolchains:
#
#   host   the GCC_POSIX port and nros-board-freertos-posix's config, host cc
#          (a position-independent executable: the reference must survive PIE)
#   cross  the ARM_CM3 port and the mps2-an385 config, arm-none-eabi-gcc
#
# Each arm links three ways, all with --gc-sections:
#
#   agree    kernel archive + two consumer TUs    -> links, ONE shared record
#   flipped  the same, with one consumer TU seeing
#            a layout macro flipped               -> link FAILS, naming a
#                                                    nros_freertos_layout_* symbol
#   no ref   a consumer built WITHOUT the header  -> links (the check costs an
#                                                    image with no FreeRTOS C
#                                                    consumer nothing)
#
# The flipped macro is taken from the set `scripts/lib/freertos_layout.py`
# DERIVES from the pinned FreeRTOS.h, so the case keeps testing a macro that
# really changes a Static*_t size after a kernel bump.
#
# The flipped case IS the check: a reference that --gc-sections dropped, or a
# non-allocated one, links with the symbol undefined (both were measured), so
# this fails if the header ever regresses to either.
set -u
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/build/check-skip.sh
. "$repo_root/scripts/build/check-skip.sh"
# shellcheck source=scripts/lib/grep-q.sh
. "$repo_root/scripts/lib/grep-q.sh"
# shellcheck source=scripts/build/cargo.sh
. "$repo_root/scripts/build/cargo.sh"
nros_locate_sdk_trees

GATE=freertos-layout-link
family="$repo_root/packages/boards/nros-board-freertos/config"
header="$family/nros_freertos_layout.h"
kernel_tu="$family/nros_freertos_layout_kernel.c"
fail=0
bad() { printf 'FAIL: %s\n' "$*" >&2; fail=1; }

if [ -z "${FREERTOS_DIR:-}" ] || [ ! -f "${FREERTOS_DIR}/include/FreeRTOS.h" ]; then
    nros_check_skip "$GATE" "FreeRTOS kernel not provisioned, or no include/FreeRTOS.h (nros setup --source freertos-kernel)"
    exit 0
fi

if ! layout="$(python3 "$repo_root/scripts/lib/freertos_layout.py" "$FREERTOS_DIR/include/FreeRTOS.h")"; then
    bad "scripts/lib/freertos_layout.py could not derive the layout macros from $FREERTOS_DIR/include/FreeRTOS.h"
    exit 1
fi
flip=configUSE_TRACE_FACILITY
nros_grep_q -x "$flip" <<<"$layout"
case $? in
    0) ;;
    *)
        bad "$flip is no longer a layout-changing macro of the pinned FreeRTOS.h; pick another from: $(tr '\n' ' ' <<<"$layout")"
        exit 1
        ;;
esac

TMP="$(mktemp -d)" || { bad "mktemp -d failed"; exit 1; }
trap 'rm -rf "$TMP"' EXIT

# arm <name> <cc> <ar> <board config dir> <port dir> <cflags...>
arm() {
    local name="$1" cc="$2" ar="$3" config="$4" port="$5"
    shift 5
    local d="$TMP/$name" inc rc out
    mkdir -p "$d/flip"
    inc=(-I "$config" -I "$family" -I "$FREERTOS_DIR/include" -I "$port")
    # The board's config, then the macro inverted: read before it is undefined.
    printf '%s\n' \
        '#ifndef NROS_LAYOUT_FLIP_H' '#define NROS_LAYOUT_FLIP_H' \
        "#include \"$config/FreeRTOSConfig.h\"" \
        "#if $flip" "#undef $flip" "#define $flip 0" \
        '#else' "#undef $flip" "#define $flip 1" '#endif' '#endif' \
        >"$d/flip/FreeRTOSConfig.h"
    printf 'int consumer_a(void) { return 1; }\n' >"$d/a.c"
    printf 'int consumer_b(void) { return 2; }\n' >"$d/b.c"
    printf 'int consumer_a(void);\nint consumer_b(void);\nint main(void) { return consumer_a() + consumer_b(); }\n' >"$d/main.c"

    if ! "$cc" "$@" "${inc[@]}" -c "$kernel_tu" -o "$d/k.o" 2>"$d/err"; then
        bad "$name: the kernel's layout TU does not compile:"; sed 's/^/    /' "$d/err" >&2; return
    fi
    rm -f "$d/libk.a"; "$ar" rcs "$d/libk.a" "$d/k.o"
    if ! { "$cc" "$@" "${inc[@]}" -include "$header" -c "$d/a.c" -o "$d/a.o" &&
        "$cc" "$@" "${inc[@]}" -include "$header" -c "$d/b.c" -o "$d/b.o" &&
        "$cc" "$@" -I "$d/flip" "${inc[@]}" -include "$header" -c "$d/b.c" -o "$d/b_flip.o" &&
        "$cc" "$@" "${inc[@]}" -c "$d/b.c" -o "$d/b_plain.o" &&
        "$cc" "$@" -c "$d/main.c" -o "$d/main.o"; } 2>"$d/err"; then
        bad "$name: a consumer TU does not compile:"; sed 's/^/    /' "$d/err" >&2
        return
    fi

    rc=0; out="$("$cc" "$@" -Wl,--gc-sections -Wl,-Map,"$d/agree.map" "$d/main.o" "$d/a.o" "$d/b.o" "$d/libk.a" -o "$d/agree" 2>&1)" || rc=$?
    if [ $rc -ne 0 ]; then
        bad "$name agree: two TUs that see the kernel's sizes did not link:"; sed 's/^/    /' <<<"$out" >&2
    else
        # Both TUs emit the record in one COMDAT group: the image keeps ONE,
        # and lists the other under "Discarded input sections".
        local kept
        kept="$(awk '/^Discarded input sections/{d=1} /^Memory Configuration/{d=0}
                     !d && $1 == ".data.nros_freertos_layout_ref" {n++} END {print n+0}' "$d/agree.map")"
        if [ "$kept" != 1 ]; then
            bad "$name agree: the image kept $kept layout records, expected 1 (one COMDAT group for both TUs)"
        else
            printf '  ok  %s agree: links, one shared record\n' "$name"
        fi
    fi

    rc=0; out="$("$cc" "$@" -Wl,--gc-sections "$d/main.o" "$d/a.o" "$d/b_flip.o" "$d/libk.a" -o "$d/flipped" 2>&1)" || rc=$?
    if [ $rc -eq 0 ]; then
        bad "$name flipped: a TU that sees $flip flipped LINKED; the layout check did not fire"
    elif [[ "$out" != *"undefined reference to \`nros_freertos_layout_task"* ]]; then
        bad "$name flipped: the link failed, but not on a layout symbol:"; sed 's/^/    /' <<<"$out" >&2
    elif [[ "$out" != *"nm <kernel lib> | grep nros_freertos_layout_"* ]]; then
        bad "$name flipped: the refusal does not say where the kernel's sizes are:"; sed 's/^/    /' <<<"$out" >&2
    else
        printf '  ok  %s flipped: link refused (%s)\n' "$name" \
            "$(grep -o 'nros_freertos_layout_task[0-9a-z_]*' <<<"$out" | head -1)"
    fi

    rc=0; out="$("$cc" "$@" -Wl,--gc-sections "$d/main.o" "$d/b_plain.o" "$d/a.o" "$d/libk.a" -o "$d/plain" 2>&1)" || rc=$?
    [ $rc -eq 0 ] || { bad "$name no ref: did not link:"; sed 's/^/    /' <<<"$out" >&2; }
}

echo "check-freertos-layout-link: a TU on another kernel layout must fail the link (issue 3034)"

# The cases ARE negative controls (the flipped link must fail), so the gate is
# its own selftest, run on every invocation.
self_test() {

host_cc="${CC:-cc}"
if command -v "$host_cc" >/dev/null 2>&1 && command -v ar >/dev/null 2>&1; then
    arm host "$host_cc" ar \
        "$repo_root/packages/boards/nros-board-freertos-posix/config" \
        "$FREERTOS_DIR/portable/ThirdParty/GCC/Posix" -O2 -ffunction-sections -fdata-sections
else
    nros_check_skip "$GATE(host)" "no host C compiler ($host_cc) or ar"
fi

if command -v arm-none-eabi-gcc >/dev/null 2>&1; then
    arm cross arm-none-eabi-gcc arm-none-eabi-ar \
        "$repo_root/packages/boards/nros-board-mps2-an385-freertos/config" \
        "$FREERTOS_DIR/portable/GCC/ARM_CM3" \
        -mcpu=cortex-m3 -mthumb -O2 -ffunction-sections -fdata-sections -nostdlib -nostartfiles -Wl,-e,main
else
    nros_check_skip "$GATE(cross)" "arm-none-eabi-gcc not on PATH (nros setup arm-none-eabi-gcc)"
fi

}
self_test

if [ "$fail" -ne 0 ]; then
    echo "check-freertos-layout-link: FAILED" >&2
    exit 1
fi
echo "check-freertos-layout-link: OK"
