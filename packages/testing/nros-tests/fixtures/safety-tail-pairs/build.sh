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
# shellcheck source=../../../../../scripts/lib/git-fetch-object.sh
. "$repo_root/scripts/lib/git-fetch-object.sh"

echo "== safety-tail-pairs fixture (old = $OLD_TAG) =="
mkdir -p "$out_dir"
rm -f "$out_dir"/tailpair_* "$out_dir"/*.d

old_src="$out_dir/old-src"
if [ "$(cat "$old_src/.tag" 2>/dev/null)" != "$OLD_TAG" ]; then
    rm -rf "$old_src"
    mkdir -p "$old_src"
    # The tag is fetched, not assumed: a CI fixture tree is a `--depth=1
    # --no-tags` clone, so it has no tags at all (GitHub #6223, #5363).
    git_dir="$(git -C "$repo_root" rev-parse --absolute-git-dir)"
    nros_git_fetch_object "$git_dir" "$OLD_TAG" origin || {
        echo "FAIL: tag $OLD_TAG is not in this checkout and could not be fetched from" \
            "its origin ($(git -C "$repo_root" remote get-url origin 2>/dev/null || echo none))" >&2
        exit 1
    }
    git -C "$repo_root" archive "refs/tags/$OLD_TAG" | tar -x -C "$old_src"
    # The release's OWN submodule layout, read from its .gitmodules (this
    # checkout's may differ): the zenoh-pico it pinned, from git's module
    # store, which is keyed by submodule name.
    name="$(git config -f "$old_src/.gitmodules" --get-regexp '^submodule\..*\.url$' \
        | awk '/zenoh-pico/ { sub(/^submodule\./, "", $1); sub(/\.url$/, "", $1); print $1; exit }')"
    sub_path="$(git config -f "$old_src/.gitmodules" "submodule.$name.path")"
    pin="$(git -C "$repo_root" rev-parse "refs/tags/$OLD_TAG:$sub_path")"
    url="$(git config -f "$old_src/.gitmodules" "submodule.$name.url")"
    store="$(git -C "$repo_root" rev-parse --path-format=absolute --git-common-dir)/modules/$name"
    # The pin is often older than what a shallow submodule clone holds, so it
    # is fetched too: into the submodule's own store when this checkout has
    # one (as `git submodule update` would), else into a cache of the row's.
    if [ -f "$store/HEAD" ]; then
        pin_gd="$store"
    else
        pin_gd="$out_dir/zenoh-pico.git"
        nros_git_bare_cache "$pin_gd"
    fi
    nros_git_fetch_object "$pin_gd" "$pin" origin "$url" || {
        echo "FAIL: zenoh-pico $pin (pinned by $OLD_TAG) is not in $pin_gd and could not be" \
            "fetched from $url" >&2
        exit 1
    }
    mkdir -p "$old_src/$sub_path"
    git --git-dir="$pin_gd" archive "$pin" | tar -x -C "$old_src/$sub_path"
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
