#!/usr/bin/env bash
# Build-stage fixture for `tests/linux_start_stop_entry.rs` (GitHub #7640): a
# start/stop entry-shape image and the foreign host process that links it.
#
#   build.sh <out-dir>
#
# This is the `fixture-script` builder's script for the
# `start_stop_entry_linux` `[[compile_check_fixture]]` row. Into <out-dir>:
#   ws/             this tree, staged (`@NROS_REPO_DIR@` rewritten) and
#                   configured with `nros configure`
#   host            the host binary: `host/host.c` linked against the image's
#                   `libss_entry.a`
#   host.d          the host's dep-info: cargo's for the staticlib plus
#                   `host/host.c`, so the row's signature and the test's
#                   staleness probe (`<binary>.d`) cover what the build read
#   host-idle       the same host linked against `libidle_entry.a`: an idle
#                   listener image that declares no sched tasks (+ host-idle.d)
#
# The two images take the two entry roads. `ss`'s entry is hand-written
# (`src/ss_entry`) and its staticlib builds through the image's own cargo
# settings (the `nros-cargo.toml` `nros configure` writes under `build/`), which
# name the board descriptor `nros::main!` reads the image's `entry_shape`
# against. `idle` has no entry in the tree (GitHub #7649): `nros build idle`
# generates one, a staticlib because the image is start/stop, and the archive
# linked is the artifact that build reports.
set -euo pipefail

out_dir="${1:?usage: build.sh <out-dir>}"
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/../../../../.." && pwd)"
# shellcheck source=../../../../../scripts/build/cargo.sh
source "$repo_root/scripts/build/cargo.sh"

echo "== start-stop-entry-linux fixture =="
cli="$(nros_cli_bin)" || {
    echo "start-stop-entry-linux: nros CLI not found (just setup-cli)" >&2
    exit 2
}
ws="$out_dir/ws"
mkdir -p "$out_dir"
rm -rf "$ws" "$out_dir"/host "$out_dir"/host.d "$out_dir"/host-idle "$out_dir"/host-idle.d \
    "$out_dir"/host-idle.nros-build.log
mkdir -p "$ws"
cp -r "$script_dir/src" "$script_dir/.colcon_workspace" "$ws/"
find "$ws" -type f -exec grep -lZ '@NROS_REPO_DIR@' {} + 2>/dev/null \
    | xargs -0 -r sed -i "s#@NROS_REPO_DIR@#$repo_root#g" || true

(cd "$ws" && "$cli" configure)

# link_host <lib> <host>: link `host/host.c` against the staticlib <lib> as
# <out-dir>/<host>, with <host>.d (cargo's dep-info for <lib>, beside it, plus
# the host's own inputs).
link_host() {
    local lib="$1" host="$2"
    cc -O2 -Wall -Wextra -I "$repo_root/packages/platform/nros-platform/include" \
        -o "$out_dir/$host" "$script_dir/host/host.c" "$lib" \
        -lpthread -ldl -lm -lrt
    {
        cat "${lib%.a}.d"
        printf '%s: %s %s\n' "$out_dir/$host" "$script_dir/host/host.c" \
            "$repo_root/packages/platform/nros-platform/include/nros/app_start_stop.h"
    } > "$out_dir/$host.d"
}

# build_host <entry> <host>: build the hand-written <entry>'s staticlib through
# its image's settings (the one `nros-cargo.toml` under `build/` beside that
# entry's name) and link the host against it.
build_host() {
    local name="$1" host="$2" entry="$ws/src/$1" cfgs cfg lib
    mapfile -t cfgs < <(find "$ws/build" -path '*/target' -prune -o \
        -path "*/$name/nros-cargo.toml" -print)
    wait $! || {
        echo "FAIL: listing the image settings under $ws/build failed" >&2
        exit 1
    }
    [ "${#cfgs[@]}" -eq 1 ] || {
        echo "FAIL: \`nros configure\` wrote ${#cfgs[@]} nros-cargo.toml files for $name, not one" >&2
        exit 1
    }
    cfg="${cfgs[0]}"
    NROS_REPO_ROOT="$repo_root" nros_seed_leaf_lock "$entry"
    cargo build --manifest-path "$entry/Cargo.toml" --config "$cfg" --target-dir "$entry/target"
    lib="$entry/target/debug/lib$name.a"
    [ -f "$lib" ] || {
        echo "FAIL: cargo reported success but $lib is absent" >&2
        exit 1
    }
    link_host "$lib" "$host"
}

# build_generated <image> <host>: `nros build <image>`, whose entry is
# generated, and link the host against the artifact that build reports. The
# report is the contract a user reads, so the archive is taken from it rather
# than from a path this script derives.
build_generated() {
    local image="$1" host="$2" log lib
    log="$out_dir/$host.nros-build.log"
    (cd "$ws" && "$cli" build "$image") > "$log" 2>&1 || {
        cat "$log" >&2
        echo "FAIL: \`nros build $image\` failed" >&2
        exit 1
    }
    lib="$(sed -n 's/^  artifact: //p' "$log")"
    case "$lib" in
        *.a) ;;
        *)
            cat "$log" >&2
            echo "FAIL: \`nros build $image\` reported no staticlib artifact (got \`$lib\`)" >&2
            exit 1
            ;;
    esac
    [ -f "$lib" ] || {
        echo "FAIL: \`nros build $image\` reported $lib, which is absent" >&2
        exit 1
    }
    link_host "$lib" "$host"
}

# The talker + listener image on two sched tasks (hand-written entry), and the
# idle listener image that declares none (generated entry).
build_host ss_entry host
build_generated idle host-idle
