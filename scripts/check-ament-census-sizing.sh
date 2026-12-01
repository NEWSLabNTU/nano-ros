#!/usr/bin/env bash
# Issue 2043 (phase-518 W3) — a ported ament workspace is sized from its own
# program, and no pool the census answers is left at its embedded default.
#
# Builds `packages/testing/nros-tests/bins/ament-census-port`: a one-package
# workspace holding a stock ament_cmake node (six subscriptions, six
# publishers, two timers) whose CMakeLists names no nano-ros. Its bringup makes
# that program the linux image's owned entry and states `[system] entities =
# "census"` and no size (RFC-0120 D4, amended 2026-12-02), so `nros build`'s
# configure takes the census (a host build of the same sources, run once) and
# writes the sizing descriptor the runtime crates read. The check then
# asserts, from the build's own outputs:
#
#   1. the descriptor STATES the image-wide counts the census answers
#      (`subscriber_count`, `publisher_count`, `callback_slots`), each at
#      least what the node creates;
#   2. nros-node's generated `MAX_CBS` is the descriptor's `callback_slots`
#      and not the default its own build script prints beside it.
#
# Every sizing knob a user could set is UNSET for the build, so a green run
# cannot have been sized by the caller's environment.
#
# The build dir persists (in CI, inside the runner's fixture tree, which a
# checkout's `git clean` never reaches), so step 2 reads the nros-node output
# the CURRENT link compiled, from the build's own edges, never by searching the
# dir: a check that runs in a persistent tree locates its input that way.
#
# `--self-test` runs the verdict (step 1 and 2) over synthetic outputs, both
# directions; the normal path runs it first.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ws="$repo/packages/testing/nros-tests/bins/ament-census-port"
image="ament_census_port_bringup:linux"
entry="census_port_fanout"
logs="$ws/build"

# verify <descriptor> <nros_node_config.rs>
# Prints the reason and returns 1 when a pool the census answers is unsized.
verify() {
    local desc="$1" cfg="$2" f subs pubs cbs max_cbs default_cbs
    [ -f "$desc" ] || { echo "the configure wrote no sizing descriptor at $desc"; return 1; }
    field() { sed -n "s/^$1 = \([0-9][0-9]*\)$/\1/p" "$desc" | head -1; }
    for f in subscriber_count publisher_count callback_slots; do
        [ -n "$(field "$f")" ] || { echo "the descriptor does not state \`$f\` (refused or absent): $desc"; return 1; }
    done
    subs="$(field subscriber_count)"
    pubs="$(field publisher_count)"
    cbs="$(field callback_slots)"
    [ "$subs" -ge 6 ] || { echo "subscriber_count = $subs, the node creates 6"; return 1; }
    [ "$pubs" -ge 6 ] || { echo "publisher_count = $pubs, the node creates 6"; return 1; }
    [ "$cbs" -ge 8 ] || { echo "callback_slots = $cbs, the node creates 8 callbacks"; return 1; }
    [ -f "$cfg" ] || { echo "no nros-node build output ($cfg)"; return 1; }
    max_cbs="$(sed -n 's/^pub const MAX_CBS: usize = \([0-9][0-9]*\);$/\1/p' "$cfg")"
    default_cbs="$(sed -n 's/.*NROS_EXECUTOR_MAX_CBS, default \([0-9][0-9]*\)).*/\1/p' "$cfg" | head -1)"
    if [ -z "$max_cbs" ] || [ -z "$default_cbs" ]; then
        echo "cannot read MAX_CBS and its default from $cfg"
        return 1
    fi
    [ "$max_cbs" = "$cbs" ] || { echo "nros-node built MAX_CBS = $max_cbs, the descriptor states $cbs ($cfg)"; return 1; }
    [ "$max_cbs" != "$default_cbs" ] || { echo "nros-node built MAX_CBS at its default ($default_cbs)"; return 1; }
    echo "subscribers $subs, publishers $pubs, callback slots $cbs; MAX_CBS $max_cbs, default $default_cbs"
}

# linked_cargo_archives <build-dir> <entry>
# Prints the cargo archive(s) the entry's link consumes, read from the build's
# own rules. With Ninja, build.ninja names them. With Makefiles (the generator
# a workspace configure uses), the entry's `link.txt` names the archives, and
# a cargo-built one there is the copy that `copy_if_different` placed beside
# its CMake target. The rule that placed it names the cargo original.
linked_cargo_archives() {
    local b="$1" e="$2" link a base src found="" build_dir="$1"
    if [ -f "$b/build.ninja" ]; then
        grep -o '[^ ]*/cargo/[^ ]*\.a' "$b/build.ninja" | sort -u
        return
    fi
    link="$b/pkg/$e/CMakeFiles/$e.dir/link.txt"
    [ -f "$link" ] || return 1
    for a in $(tr ' ' '\n' <"$link" | grep '\.a$'); do
        base="$(basename "$a")"
        # A scan of the BUILD dir for an untracked artifact, not of the tree.
        src="$(grep -rhoE "copy_if_different [^ ]*/cargo/[^ ]*/$base " "$build_dir" --include=build.make |
            sed 's/^copy_if_different //; s/ $//' | sort -u)" || continue
        [ -n "$src" ] && found="$found$src"$'\n'
    done
    [ -n "$found" ] || return 1
    printf '%s' "$found" | sort -u
}

# linked_node_config <build-dir> <entry>
# Prints the nros_node_config.rs the CURRENT link compiled: the one cargo
# archive the entry links, and the nros-node build output that archive's own
# dep-info names. A persistent build dir keeps the out dir of every image an
# earlier configure built (cargo never deletes one), so a `find` over it picks
# by directory order: CI's persistent fixture tree read an old `nros-c-image`
# output's MAX_CBS 14 beside the live `nros-cpp-image`'s 15.
linked_node_config() {
    local b="$1" e="$2" archives="" n dep cfg=""
    if ! archives="$(linked_cargo_archives "$b" "$e")"; then
        echo "the link of \`$e\` in $b consumes no cargo archive"
        return 1
    fi
    n="$(printf '%s\n' "$archives" | wc -l)"
    [ "$n" -eq 1 ] || { echo "the link of \`$e\` in $b consumes $n cargo archives, want one: ${archives//$'\n'/ }"; return 1; }
    dep="${archives%.a}.d"
    [ -f "$dep" ] || { echo "the linked archive has no cargo dep-info ($dep)"; return 1; }
    if ! cfg="$(grep -o '[^ ]*/build/nros-node-[^ /]*/out/nros_node_config\.rs' "$dep" | sort -u)"; then
        echo "the linked archive's dep-info names no nros-node build output ($dep)"
        return 1
    fi
    n="$(printf '%s\n' "$cfg" | wc -l)"
    [ "$n" -eq 1 ] || { echo "the linked archive's dep-info names $n nros-node build outputs ($dep)"; return 1; }
    printf '%s\n' "$cfg"
}

self_test() {
    local t rc=0 out
    t="$(mktemp -d)"
    # shellcheck disable=SC2064
    trap "rm -rf '$t'" RETURN
    printf 'subscriber_count = 6\npublisher_count = 7\ncallback_slots = 14\n' >"$t/ok.toml"
    printf '/// Maximum number of executor callback slots (set via NROS_EXECUTOR_MAX_CBS, default 4).\npub const MAX_CBS: usize = 14;\n' >"$t/ok.rs"
    printf '/// (set via NROS_EXECUTOR_MAX_CBS, default 4).\npub const MAX_CBS: usize = 4;\n' >"$t/default.rs"
    printf 'subscriber_count = 6\npublisher_count = 7\n[image.refused]\ncallback_slots = "refused"\n' >"$t/refused.toml"
    out="$(verify "$t/ok.toml" "$t/ok.rs")" || { echo "self-test: a sized build was refused: $out" >&2; rc=1; }
    if out="$(verify "$t/ok.toml" "$t/default.rs")"; then
        echo "self-test: MAX_CBS at its default was accepted" >&2
        rc=1
    fi
    if out="$(verify "$t/refused.toml" "$t/ok.rs")"; then
        echo "self-test: a refused callback_slots was accepted" >&2
        rc=1
    fi
    if out="$(verify "$t/missing.toml" "$t/ok.rs")"; then
        echo "self-test: a missing descriptor was accepted" >&2
        rc=1
    fi
    # A persistent build dir holding an earlier image's nros-node output beside
    # the live one: the selector must name the one the linked archive compiled.
    local b="$t/b" live stale got
    live="$b/cargo/nros-cpp-image_1/x/p/build/nros-node-aa/out/nros_node_config.rs"
    stale="$b/cargo/nros-c-image_2/x/p/build/nros-node-bb/out/nros_node_config.rs"
    mkdir -p "$(dirname "$live")" "$(dirname "$stale")"
    : >"$live"
    : >"$stale"
    printf 'build app: CXX_EXECUTABLE_LINKER main.o %s\n' "$b/cargo/nros-cpp-image_1/x/p/libnros_cpp.a" >"$b/build.ninja"
    printf '%s: %s %s\n' "$b/cargo/nros-cpp-image_1/x/p/libnros_cpp.a" "$b/src/lib.rs" "$live" \
        >"$b/cargo/nros-cpp-image_1/x/p/libnros_cpp.d"
    if ! got="$(linked_node_config "$b" app)" || [ "$got" != "$live" ]; then
        echo "self-test: the linked nros-node output was not selected beside a stale one: $got" >&2
        rc=1
    fi
    rm "$b/cargo/nros-cpp-image_1/x/p/libnros_cpp.d"
    if got="$(linked_node_config "$b" app)"; then
        echo "self-test: an archive with no dep-info was accepted: $got" >&2
        rc=1
    fi
    # The Makefile generator: the entry's link.txt names the PLACED copy, and
    # the rule that placed it names the cargo archive.
    local m="$t/m" mlive
    mlive="$m/cargo/nros-cpp-image_1/x/p/build/nros-node-aa/out/nros_node_config.rs"
    mkdir -p "$(dirname "$mlive")" "$m/cargo/nros-c-image_2/x/p/build/nros-node-bb/out" \
        "$m/pkg/app/CMakeFiles/app.dir" "$m/nano_ros/cpp/CMakeFiles/_cargo-build_nros_cpp.dir"
    : >"$mlive"
    : >"$m/cargo/nros-c-image_2/x/p/build/nros-node-bb/out/nros_node_config.rs"
    printf '/usr/bin/c++ main.o -o app ../../nano_ros/cpp/libnros_cpp.a\n' >"$m/pkg/app/CMakeFiles/app.dir/link.txt"
    printf '\tcd %s && cmake -E copy_if_different %s %s\n' "$m/nano_ros/cpp" \
        "$m/cargo/nros-cpp-image_1/x/p/libnros_cpp.a" "$m/nano_ros/cpp" \
        >"$m/nano_ros/cpp/CMakeFiles/_cargo-build_nros_cpp.dir/build.make"
    printf '%s: %s\n' "$m/cargo/nros-cpp-image_1/x/p/libnros_cpp.a" "$mlive" \
        >"$m/cargo/nros-cpp-image_1/x/p/libnros_cpp.d"
    if ! got="$(linked_node_config "$m" app)" || [ "$got" != "$mlive" ]; then
        echo "self-test: the Makefile link's nros-node output was not selected: $got" >&2
        rc=1
    fi
    rm "$m/nano_ros/cpp/CMakeFiles/_cargo-build_nros_cpp.dir/build.make"
    if got="$(linked_node_config "$m" app)"; then
        echo "self-test: a link with no placing rule was accepted: $got" >&2
        rc=1
    fi
    [ "$rc" -eq 0 ] && echo "check-ament-census-sizing: self-test OK (sized accepted; default, refused and missing rejected; the linked output chosen over a stale one, on both generators)"
    return "$rc"
}

fail() {
    echo "check-ament-census-sizing: FAILED — $*" >&2
    exit 1
}

case "${1:-}" in
    --self-test) self_test; exit $? ;;
    "") ;;
    *) echo "usage: $0 [--self-test]" >&2; exit 2 ;;
esac
self_test || exit 1

# shellcheck source=scripts/build/cargo.sh
source "$repo/scripts/build/cargo.sh"
nros=""
if ! nros="$(nros_cli_bin --checkout-only)"; then
    fail "this checkout has no built nros CLI (run \`just setup-cli\`)"
fi
cli_path="$(dirname "$nros"):$PATH"

knobs=()
for v in $(env | sed -n 's/^\(NROS_\(EXECUTOR\|ZENOH\|RMW\|MAX\)_[A-Z_]*\)=.*/\1/p'); do
    knobs+=("$v")
done

mkdir -p "$logs"
echo "check-ament-census-sizing: nros build $image in $ws (census taken by the configure)"
if ! (
    [ "${#knobs[@]}" -eq 0 ] || unset "${knobs[@]}"
    export PATH="$cli_path"
    cd "$ws"
    "$nros" build "$image"
) >"$logs/census-sizing.build.log" 2>&1; then
    grep -m20 -E 'error|Error' "$logs/census-sizing.build.log" >&2 || true
    fail "build failed (log: $logs/census-sizing.build.log)"
fi

# Where the image's configure built: the CLI's own answer, never a path
# composed here.
facts=""
if ! facts="$("$nros" dev image facts "$image" --workspace "$ws" 2>&1)"; then
    fail "cannot resolve $image: $facts"
fi
build_rel="$(printf '%s\n' "$facts" | sed -n 's/^cmake_build_dir=//p')"
[ -n "$build_rel" ] || fail "\`nros dev image facts $image\` names no cmake_build_dir"
build="$ws/$build_rel"

cfg=""
if ! cfg="$(linked_node_config "$build" "$entry")"; then
    fail "$cfg"
fi
verdict=""
if ! verdict="$(verify "$build/nros/sizing/$entry.toml" "$cfg")"; then
    fail "$verdict"
fi
echo "check-ament-census-sizing: OK ($verdict)"
