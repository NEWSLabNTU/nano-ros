# shellcheck shell=bash
# Sourced, not executed — hence no shebang.
# nros_cmake_says — does CMake's output contain a phrase, however CMake wrapped it?
#
# Issue 3043. CMake re-flows a `message()` paragraph to about 80 columns at word
# boundaries, so a phrase that follows a PATH in the same paragraph lands on one
# line or splits across two depending on how long the path is. A test whose
# path comes from `mktemp -d` therefore matched or missed by the length of
# `$TMPDIR`: `check-px4-thread-stacks` reported "a header with no
# NROS_EXECUTOR_MAIN_STACK_MIN was not refused" for every TMPDIR of 39 to 41
# characters, while the refusal had fired, because `defines no` was split as
#
#     /…/tmp.KWzwxqGz1j/no-floor.h defines
#     no NROS_EXECUTOR_MAIN_STACK_MIN, so the executor's stack floor is unknown.
#
# The same wrap turns a NEGATIVE check (`! grep -q 'phrase'`) into one that
# passes on a message that does say the phrase.
#
# Usage:  nros_cmake_says "$out" "phrase"   # 0 = said, 1 = not said
#
# Both sides have every whitespace run collapsed to one space, so a phrase
# written with a line break or double space in the source still matches. It is
# a fixed-string match, never a pattern.
nros_cmake_says() {
    local hay needle
    hay="$(tr -s '[:space:]' ' ' <<<"$1")"
    needle="$(tr -s '[:space:]' ' ' <<<"$2")"
    needle="${needle% }"
    [[ "$hay" == *"$needle"* ]]
}
