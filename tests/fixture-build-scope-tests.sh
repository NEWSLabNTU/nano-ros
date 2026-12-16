#!/usr/bin/env bash
#
# GitHub #6914 + #6915 -- what a narrowed fixture build checks and builds.
#
#   #6914  The build-source preflight checks only the sources the run's
#          selection reads: a narrowing that selects no PX4 compile-check unit
#          leaves the PX4-only members out; a PX4 unit's id, or no narrowing,
#          keeps the whole union. The union's two readers agree.
#   #6915  workspace-fixtures-build.sh builds no Zephyr row, and refuses
#          before configuring whatever the language or id narrowing. Premise:
#          every Zephyr workspace row is a west row.
#
# No build, no network, no Zephyr checkout.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
failed=0
ok() { echo "  ok   $*"; }
bad() { echo "  FAIL $*"; failed=1; }

echo "fixture-build-scope tests:"

# shellcheck source=scripts/lib/grep-q.sh
source "$root/scripts/lib/grep-q.sh"
# shellcheck source=scripts/build/px4-compile-checks.sh
source "$root/scripts/build/px4-compile-checks.sh"
sources_for() { # env assignments... -> the members, space-separated
    env -u NROS_FIXTURE_ID -u NROS_FIXTURE_BUILDER "$@" bash -c \
        'source "$1/scripts/build/px4-compile-checks.sh"; nros_build_sources_for_run "$1"' _ "$root" \
        | tr '\n' ' ' | sed 's/ $//'
}

all="$(python3 "$root/scripts/build/build-sources.py" | tr '\n' ' ' | sed 's/ $//')"
for px4 in $NROS_PX4_ONLY_BUILD_SOURCES; do
    case " $all " in *" $px4 "*) ;; *) bad "$px4 is in NROS_PX4_ONLY_BUILD_SOURCES but not in the index's build_sources" ;; esac
done

got="$(sources_for)"
[ -z "$got" ] && ok "an unnarrowed build checks the whole union" \
    || bad "an unnarrowed build named a subset: $got"

got="$(sources_for NROS_FIXTURE_ID=native-rust-talker)"
case " $got " in
    *" px4-rs "* | *" px4-autopilot "*) bad "a Linux row still checks PX4 sources: $got" ;;
    *" zenoh-pico "*) ok "a Linux row checks its sources and no PX4 one ($got)" ;;
    *) bad "a Linux row checks neither PX4 nor zenoh-pico: '$got'" ;;
esac

got="$(sources_for NROS_FIXTURE_ID=px4_bridge_ffi)"
[ -z "$got" ] && ok "a PX4 compile-check unit keeps the whole union" \
    || bad "px4_bridge_ffi named a subset without PX4: $got"

got="$(sources_for NROS_FIXTURE_BUILDER=cargo)"
case " $got " in
    *" px4-autopilot "*) bad "a builder narrowing still checks PX4: $got" ;;
    "") bad "a builder narrowing checked the whole union" ;;
    *) ok "a builder narrowing leaves PX4 out" ;;
esac

if python3 "$root/scripts/build/build-sources.py" --self-test >/dev/null; then
    ok "the two build_sources readers agree"
else
    bad "build-sources.py --self-test"
fi

if nros_grep_q 'nros_px4_compile_check_id' "$root/scripts/build/compile-check-fixtures.sh" \
    && ! nros_grep_q -E '^_cc_px4_ids="px4_' "$root/scripts/build/compile-check-fixtures.sh"; then
    ok "compile-check-fixtures.sh reads the one PX4 unit list"
else
    bad "compile-check-fixtures.sh keeps its own PX4 id list"
fi

# #6915 premise: every Zephyr workspace row is a west row.
non_west="$(python3 - "$root" <<'PY'
import sys
try:
    import tomllib
except ModuleNotFoundError:
    import tomli as tomllib
rows = tomllib.load(open(sys.argv[1] + "/examples/fixtures.toml", "rb")).get("workspace_fixture", [])
print(" ".join(r["id"] for r in rows if r.get("platform") == "zephyr"
               and not any(k.startswith("west_") for k in r)))
PY
)"
[ -z "$non_west" ] && ok "every Zephyr workspace row is a west row" \
    || bad "Zephyr rows with no west_* fields (the script's refusal would hide them): $non_west"

for narrowing in "" "rust" "c" "NROS_FIXTURE_ID=workspace-zephyr-out-of-tree-rmw"; do
    rc=0
    case "$narrowing" in
        NROS_FIXTURE_ID=*) out="$(env "$narrowing" bash "$root/scripts/build/workspace-fixtures-build.sh" zephyr 2>&1)" || rc=$? ;;
        "") out="$(bash "$root/scripts/build/workspace-fixtures-build.sh" zephyr 2>&1)" || rc=$? ;;
        *) out="$(bash "$root/scripts/build/workspace-fixtures-build.sh" zephyr "$narrowing" 2>&1)" || rc=$? ;;
    esac
    if [ "$rc" -eq 2 ] && [[ "$out" == *"just zephyr build-fixtures"* ]] && [[ "$out" != *"CMake"* ]]; then
        ok "zephyr ${narrowing:-(no narrowing)} is refused up front, naming the recipe"
    else
        bad "zephyr ${narrowing:-(no narrowing)}: rc $rc: $(tail -n 2 <<<"$out")"
    fi
done

if [ "$failed" -eq 0 ]; then
    echo "fixture-build-scope tests: OK"
else
    echo "fixture-build-scope tests: FAILED" >&2
    exit 1
fi
