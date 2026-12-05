# shellcheck shell=bash
# Sourced, not executed — hence no shebang.
#
# The version `nros-sdk-index.toml` PINS for a `[tool.<name>]` — issue 1546.
#
# A provisioned tool lives at `<store>/<tool>/<version>` because `nros setup`
# put it there, having read `<version>` from the index. A consumer builds the
# same path from the same two inputs; it never lists the store and picks one.
# The store is SHARED between checkouts and ACCUMULATES (issue 0500), while the
# pin is per-checkout, so "the newest version present" is a sibling checkout's
# answer as often as it is ours (phase-365; `check-sdk-store-not-enumerated`).
#
# This is the shell reader of that pin. Its twins read the same key the same
# way, because the build systems cannot call each other:
#
#   cmake  — `nros_sdk_pin()` in cmake/NanoRosSdkPin.cmake
#   rust   — `nros_build_paths::sdk_pinned_version()`
#   CLI    — `sdk_store::tool_dir()` (what `nros dev sdk path <tool>` prints)
#
# Where the `nros` CLI is available and the caller's store root is the CLI's,
# `nros dev sdk path <tool>` is the better answer. This exists for the callers
# that run before the CLI is built (the cross-toolchain family; the store root
# itself is `scripts/lib/store-root.sh`).
#
# Plain awk, not python: a `tomllib`-less python3 (stock 22.04) fails with
# empty output, which a caller cannot tell from "no pin" (issue 1264).

_NROS_SDK_PIN_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")" && pwd)"

# nros_sdk_pinned_version <tool> [<index>]
#
# Prints the pinned `version` of `[tool.<tool>]`, or nothing (status 1) when the
# index or the section is absent. The section runs from its header to the next
# line that STARTS a table — the same bound `nros_sdk_pin()` uses, so an
# inline array such as `smoke = [` inside the section does not end it.
nros_sdk_pinned_version() {
    local tool="${1:?nros_sdk_pinned_version: tool name}"
    local index="${2:-$_NROS_SDK_PIN_LIB_DIR/../../nros-sdk-index.toml}"
    [ -r "$index" ] || return 1
    local ver
    ver="$(awk -v hdr="[tool.$tool]" '
        $0 == hdr { inside = 1; next }
        /^\[/     { inside = 0 }
        inside && /^version[ \t]*=/ {
            v = $0
            sub(/^version[ \t]*=[ \t]*"/, "", v)
            sub(/".*$/, "", v)
            print v
            exit
        }
    ' "$index")"
    [ -n "$ver" ] || return 1
    printf '%s' "$ver"
}

# nros_sdk_tool_source_configure <tool> [index]
#
# Issue 2659 — `[tool.<tool>.source] configure`, the line the store's copy is
# built with (a QEMU's `--target-list`). Fails when there is no such line.
# Twin: `nros_build_paths::sdk_tool_source_configure`.
nros_sdk_tool_source_configure() {
    local tool="${1:?nros_sdk_tool_source_configure: tool name}"
    local index="${2:-$_NROS_SDK_PIN_LIB_DIR/../../nros-sdk-index.toml}"
    [ -r "$index" ] || return 1
    local line
    line="$(awk -v hdr="[tool.$tool.source]" '
        $0 == hdr { inside = 1; next }
        /^\[/     { inside = 0 }
        inside && /^configure[ \t]*=/ {
            v = $0
            sub(/^configure[ \t]*=[ \t]*"/, "", v)
            sub(/"[^"]*$/, "", v)
            print v
            exit
        }
    ' "$index")"
    [ -n "$line" ] || return 1
    printf '%s' "$line"
}

# nros_sdk_tool_need <tool> [<index>]
#
# Issue 3123 — the `need` of `[tool.<tool>]` (`required` or `opt-in`), or
# nothing (status 1) when the index, the section or the key is absent. Same
# section bound as `nros_sdk_pinned_version`.
nros_sdk_tool_need() {
    local tool="${1:?nros_sdk_tool_need: tool name}"
    local index="${2:-$_NROS_SDK_PIN_LIB_DIR/../../nros-sdk-index.toml}"
    [ -r "$index" ] || return 1
    local need
    need="$(awk -v hdr="[tool.$tool]" '
        $0 == hdr { inside = 1; next }
        /^\[/     { inside = 0 }
        inside && /^need[ \t]*=/ {
            v = $0
            sub(/^need[ \t]*=[ \t]*"/, "", v)
            sub(/".*$/, "", v)
            print v
            exit
        }
    ' "$index")"
    [ -n "$need" ] || return 1
    printf '%s' "$need"
}

# nros_sdk_pin_stranded <tool> <sdk-store> [<index>]
#
# Issue 3123 — the ONE answer to "the store holds versions of <tool>, but not
# the one this checkout pins". Prints the version directories that ARE there
# (space-separated, in readdir order: they are named, never chosen from) and
# returns 0 when stranded; returns 1 when the pin is present, when there is no
# pin, or when the tool was never provisioned at all. `activate.sh` asks it to
# decide what it leaves off PATH, and the gate preflight asks it to decide what
# it reports (`scripts/check/check-store-pins.sh`), so the two cannot disagree.
#
# "Absent" is about the PIN DIRECTORY, never its `bin/` (a CMake package such as
# corrosion ships none) — the distinction activate.sh's notice once conflated.
nros_sdk_pin_stranded() {
    local tool="${1:?nros_sdk_pin_stranded: tool name}"
    local store="${2:?nros_sdk_pin_stranded: sdk store dir}"
    local index="${3:-$_NROS_SDK_PIN_LIB_DIR/../../nros-sdk-index.toml}"
    local pin present
    pin="$(nros_sdk_pinned_version "$tool" "$index")" || return 1
    [ -d "$store/$tool" ] || return 1
    [ -d "$store/$tool/$pin" ] && return 1
    present="$(find "$store/$tool" -mindepth 1 -maxdepth 1 -type d -name '[0-9]*' -exec basename {} \; 2>/dev/null | tr '\n' ' ')"
    [ -n "$present" ] || return 1
    printf '%s' "$present"
}
