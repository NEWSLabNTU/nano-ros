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
# The staticlib builds through the image's own cargo settings
# (the `nros-cargo.toml` `nros configure` writes under `build/`), the same road a
# generated entry takes: they name the board descriptor `nros::main!` reads the
# image's `entry_shape` against.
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
rm -rf "$ws" "$out_dir"/host "$out_dir"/host.d "$out_dir"/host-idle "$out_dir"/host-idle.d
mkdir -p "$ws"
cp -r "$script_dir/src" "$script_dir/.colcon_workspace" "$ws/"
find "$ws" -type f -exec grep -lZ '@NROS_REPO_DIR@' {} + 2>/dev/null \
    | xargs -0 -r sed -i "s#@NROS_REPO_DIR@#$repo_root#g" || true

(cd "$ws" && "$cli" configure)

# build_host <entry> <host>: build <entry>'s staticlib through its image's
# settings (the one `nros-cargo.toml` under `build/` beside that entry's name)
# and link `host/host.c` against it as <out-dir>/<host>, with <host>.d.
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
    cc -O2 -Wall -Wextra -I "$repo_root/packages/boards/nros-board-linux/include" \
        -o "$out_dir/$host" "$script_dir/host/host.c" "$lib" \
        -lpthread -ldl -lm -lrt
    {
        cat "$entry/target/debug/lib$name.d"
        printf '%s: %s %s\n' "$out_dir/$host" "$script_dir/host/host.c" \
            "$repo_root/packages/boards/nros-board-linux/include/nros/app_start_stop.h"
    } > "$out_dir/$host.d"
}

# The talker + listener image on two sched tasks, and the idle listener image
# that declares none.
build_host ss_entry host
build_host idle_entry host-idle
