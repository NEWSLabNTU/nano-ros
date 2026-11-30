#!/usr/bin/env bash
# nros_prune_cargo_intermediates <cmake-dir> [<keep-reason>]
#
# Issue 2702 -- every C/C++ workspace image has a cmake configure, and so two
# cargo trees (the C/C++ API's and the workspace runtime's) of its own: ~1.3 GB
# a configure, measured, nearly all of it cargo's intermediates. Once the row's
# image has linked, the fixture lane keeps what the link reads (each tree's
# archive `<tree>/[<triple>/]<profile>/*.a`) and drops the rest: `deps/`,
# `build/`, `incremental/` and `examples/`, host and target. A later build of
# the row recompiles them, from sccache, so this is the fixture lane's trade
# (disk over a warm incremental tree) and never `nros build`'s.
#
# A row whose manifest entry sets `keep_cargo_intermediates = "<why>"` is NEVER
# pruned: some gate reads those intermediates. Re-cut 6 -- the identity-budget
# gate counts the rlibs this deletes, and from 2026-11-22 it measured nothing
# and reported green. `NROS_FIXTURE_KEEP_CARGO=1` keeps everything (to debug a
# row's cargo build).
#
#     prune-cargo-intermediates.sh --self-test
nros_prune_cargo_intermediates() {
    local cmake_dir="$1" keep="${2:-}" tree d
    [ "${NROS_FIXTURE_KEEP_CARGO:-0}" = 1 ] && return 0
    if [ -n "$keep" ]; then
        echo "     kept cargo intermediates: $keep"
        return 0
    fi
    [ -n "$cmake_dir" ] && [ -d "$cmake_dir/cargo" ] || return 0
    # A shared cargo group (`nros_share_corrosion_cargo_dir` makes `cargo` a
    # symlink into it) holds sibling leaves' trees, some mid-compile in a
    # parallel unit: never prune one.
    [ -L "$cmake_dir/cargo" ] && return 0
    for tree in "$cmake_dir"/cargo/*/; do
        [ -d "$tree" ] || continue
        for d in "$tree"nros-*/deps "$tree"nros-*/build "$tree"nros-*/incremental \
                 "$tree"nros-*/examples "$tree"release/deps "$tree"release/build \
                 "$tree"*/nros-*/deps "$tree"*/nros-*/build "$tree"*/nros-*/incremental \
                 "$tree"*/nros-*/examples "$tree"*/release/deps "$tree"*/release/build; do
            [ -d "$d" ] && [ ! -L "$d" ] && rm -rf -- "$d"
        done
    done
    return 0
}

_nros_prune_self_test() {
    local t rc=0
    t="$(mktemp -d "${TMPDIR:-/tmp}/nros-prune-selftest.XXXXXX")"
    _mk() { # one image tree: a runtime cargo tree with deps and its archive
        mkdir -p "$1/cargo/rt/x86_64-unknown-linux-gnu/nros-relwithdebinfo/deps"
        : > "$1/cargo/rt/x86_64-unknown-linux-gnu/nros-relwithdebinfo/deps/libnros_core-1.rlib"
        : > "$1/cargo/rt/x86_64-unknown-linux-gnu/nros-relwithdebinfo/librt.a"
    }
    _mk "$t/pruned"
    _mk "$t/kept"
    nros_prune_cargo_intermediates "$t/pruned" "" >/dev/null
    nros_prune_cargo_intermediates "$t/kept" "a gate counts these" >/dev/null
    if [ -e "$t/pruned/cargo/rt/x86_64-unknown-linux-gnu/nros-relwithdebinfo/deps" ]; then
        echo "prune-cargo-intermediates self-test: an unkept row's deps/ survived" >&2; rc=1
    fi
    if [ ! -e "$t/pruned/cargo/rt/x86_64-unknown-linux-gnu/nros-relwithdebinfo/librt.a" ]; then
        echo "prune-cargo-intermediates self-test: the archive the link reads was deleted" >&2; rc=1
    fi
    if [ ! -e "$t/kept/cargo/rt/x86_64-unknown-linux-gnu/nros-relwithdebinfo/deps/libnros_core-1.rlib" ]; then
        echo "prune-cargo-intermediates self-test: a keep_cargo_intermediates row was pruned" >&2; rc=1
    fi
    rm -rf -- "$t"
    [ "$rc" = 0 ] && echo "prune-cargo-intermediates: self-test OK"
    return "$rc"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    set -euo pipefail
    case "${1:-}" in
        --self-test) _nros_prune_self_test ;;
        *) echo "usage: prune-cargo-intermediates.sh --self-test (source it for the function)" >&2; exit 2 ;;
    esac
fi
