#!/usr/bin/env bash
# Build-stage fixture for `tests/safety_tail_pairs.rs` (GitHub #6037): one
# small zenoh program (`harness/src/main.rs`), built three ways, so the test
# runs cross-version pairs over a live router without compiling anything.
#
#   build.sh <out-dir>
#
# Into <out-dir>:
#   tailpair_old      against the previous release (`OLD_TAG`), with
#                     `safety-e2e`: the version 1 safety tail
#   tailpair_new      against this tree, with `safety-e2e`: version 2
#   tailpair_nosafe   against this tree, without `safety-e2e`
#   *.d               cargo's dep-info for each, so the row's signature covers
#                     what the builds read
#   old-src/          `OLD_TAG`'s sources (its zenoh-pico from the submodule
#                     store), extracted once; a tag never moves
#
# The old side is the RELEASED code, not an emulation of its wire format, so a
# receiver built from it behaves exactly as a deployed one does. It is seeded
# from that release's own registry pin set.
set -euo pipefail

OLD_TAG="nros-0.6.0-nros12"
out_dir="${1:?usage: build.sh <out-dir>}"
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/../../../../.." && pwd)"
# shellcheck source=../../../../../scripts/build/cargo.sh
. "$repo_root/scripts/build/cargo.sh"

echo "== safety-tail-pairs fixture (old = $OLD_TAG) =="
mkdir -p "$out_dir"
rm -f "$out_dir"/tailpair_* "$out_dir"/*.d

old_src="$out_dir/old-src"
if [ "$(cat "$old_src/.tag" 2>/dev/null)" != "$OLD_TAG" ]; then
    rm -rf "$old_src"
    mkdir -p "$old_src"
    git -C "$repo_root" archive "$OLD_TAG" | tar -x -C "$old_src"
    # The release's OWN submodule layout, read from its .gitmodules (this
    # checkout's may differ): the zenoh-pico it pinned, from git's module
    # store, which is keyed by submodule name.
    name="$(git config -f "$old_src/.gitmodules" --get-regexp '^submodule\..*\.url$' \
        | awk '/zenoh-pico/ { sub(/^submodule\./, "", $1); sub(/\.url$/, "", $1); print $1; exit }')"
    sub_path="$(git config -f "$old_src/.gitmodules" "submodule.$name.path")"
    pin="$(git -C "$repo_root" rev-parse "$OLD_TAG:$sub_path")"
    store="$(git -C "$repo_root" rev-parse --path-format=absolute --git-common-dir)/modules/$name"
    mkdir -p "$old_src/$sub_path"
    git --git-dir="$store" archive "$pin" | tar -x -C "$old_src/$sub_path" || {
        echo "FAIL: zenoh-pico $pin (pinned by $OLD_TAG) is not in $store; fetch it there" >&2
        exit 1
    }
    printf '%s\n' "$OLD_TAG" > "$old_src/.tag"
fi

# build <name> <tree> <features...>: a cargo root of its own in <out-dir>.
build() {
    local name="$1" tree="$2" safety="$3" root="$out_dir/harness-$1"
    mkdir -p "$root/src"
    cp -f "$script_dir/harness/src/main.rs" "$root/src/main.rs"
    local feats='"platform-posix"' rmw=''
    if [ "$safety" = 1 ]; then
        feats='"platform-posix", "safety-e2e"'
        rmw='"safety-e2e"'
    fi
    cat > "$root/Cargo.toml" <<TOML
[package]
name = "tailpair"
version = "0.0.0"
edition = "2024"
publish = false
[features]
safety = []
[dependencies]
nros-rmw = { path = "$tree/packages/core/nros-rmw", features = [$rmw] }
nros-rmw-zenoh = { path = "$tree/packages/rmw/zenoh/nros-rmw-zenoh", features = [$feats] }
[workspace]
TOML
    if [ "$tree" = "$repo_root" ]; then
        NROS_REPO_ROOT="$repo_root" nros_seed_leaf_lock "$root"
    else
        # The previous release's own pins, and not this checkout's ledger:
        # its lock is held to that release, not to the current pin set.
        NROS_LEAF_LOCK_LEDGER='' NROS_REPO_ROOT="$tree" nros_seed_leaf_lock "$root"
    fi
    local flag=()
    [ "$safety" = 1 ] && flag=(--features safety)
    CARGO_TARGET_DIR="$root/target" cargo build --manifest-path "$root/Cargo.toml" "${flag[@]}"
    cp -f "$root/target/debug/tailpair" "$out_dir/tailpair_$name"
    cp -f "$root/target/debug/tailpair.d" "$out_dir/tailpair_$name.d"
}
build old "$old_src" 1
build new "$repo_root" 1
build nosafe "$repo_root" 0
echo "   built tailpair_old ($OLD_TAG), tailpair_new, tailpair_nosafe in $out_dir"
