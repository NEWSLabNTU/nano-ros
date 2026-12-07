#!/usr/bin/env bash
# Phase 191.3 — the prebuilt QEMU (`ci/nano-ros-sdk/scripts/build-qemu.sh`, the
# seed of nano-ros-sdk) must be configured exactly as the index's source build
# (`[tool.qemu.source].configure`, what `nros setup` runs), or prebuilt !=
# source-built.
#
# The build script has had two shapes, and this accepts either:
#
#   - it READS the index: it fetches nros-sdk-index.toml and evals
#     `[tool.qemu.source].configure`, so there is one copy of the flags and
#     nothing to diff. Then, if the index also has `[tool.qemu.source.extra]`
#     (the user-mode build), the script must read that table too (issue 3153:
#     the index said nano-ros-sdk built user mode, and its script did not);
#   - it CARRIES the flags in its own `./configure` line: the flag sets are
#     compared, ignoring `--prefix=…` (`{prefix}` vs `"$prefix"`).
#
# A script in neither shape is an error that says so. (Issue 3153: when the
# script moved to the first shape, the flag extraction matched nothing, `grep`
# exited 1 under `pipefail`, and this check failed with no message at all.)
# Run from the repo root; CI runs it via `just check sdk-index`.
set -euo pipefail
. "$(dirname "$0")/../lib/grep-q.sh"

index="${1:-nros-sdk-index.toml}"
script="${2:-ci/nano-ros-sdk/scripts/build-qemu.sh}"

flags() {
    # Every `--word…` token on stdin, --prefix* dropped, sort-unique. `|| true`:
    # no token at all is an answer the caller judges, not an abort.
    { grep -oE -- '--[a-z0-9-]+(=[^ "\\]*)?' || true; } \
        | { grep -v -- '--prefix' || true; } \
        | sort -u
}

# Scope to the [tool.qemu.source] section (phase 208): the index has many
# `configure = …` keys, and the first one in the file is another tool's.
index_section="$(sed -n '/^\[tool\.qemu\.source\]/,/^\[/p' "$index")"
index_flags="$(printf '%s\n' "$index_section" | { grep -E '^configure\s*=' || true; } | head -1 | flags)"
[ -n "$index_flags" ] || {
    echo "check-qemu-configure: no [tool.qemu.source].configure flags in $index" >&2
    exit 1
}

# Each `nros_grep_q` answers 0 (found) or 1 (absent); a grep that did not run
# exits the script with 2 instead of becoming either answer.
names_index=0; nros_grep_q -F 'nros-sdk-index.toml' "$script" || names_index=$?
reads_table=0; nros_grep_q -F 'tool\.qemu\.source\]' "$script" || reads_table=$?
if [ "$names_index" = 0 ] && [ "$reads_table" = 0 ]; then
    index_has_extra=0; nros_grep_q -E '^\[tool\.qemu\.source\.extra\]' "$index" || index_has_extra=$?
    reads_extra=0; nros_grep_q -F 'tool\.qemu\.source\.extra' "$script" || reads_extra=$?
    if [ "$index_has_extra" = 0 ] && [ "$reads_extra" = 1 ]; then
        echo "check-qemu-configure: $index has [tool.qemu.source.extra] (the user-mode" >&2
        echo "  build) and $script never reads it, so the prebuilt QEMU ships without" >&2
        echo "  the user-mode emulator a source build has." >&2
        exit 1
    fi
    echo "qemu configure: $script reads [tool.qemu.source] from the index (one copy of the flags)"
    exit 0
fi

# The build script's ./configure invocation may span lines (trailing `\`); join.
script_flags="$(sed -n '/\.\/configure/,/make /p' "$script" | tr '\n' ' ' | flags)"
if [ -z "$script_flags" ]; then
    echo "check-qemu-configure: $script neither reads the index's [tool.qemu.source]" >&2
    echo "  nor carries a ./configure line, so nothing says how it configures QEMU." >&2
    exit 1
fi
if [ "$index_flags" != "$script_flags" ]; then
    echo "qemu configure flags DRIFTED between the index and build-qemu.sh:" >&2
    diff <(echo "$index_flags") <(echo "$script_flags") >&2 || true
    echo "→ keep [tool.qemu.source].configure and build-qemu.sh in sync." >&2
    exit 1
fi
echo "qemu configure flags match ($(echo "$index_flags" | tr '\n' ' '))"
