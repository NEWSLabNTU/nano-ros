# shellcheck shell=bash
# The PX4 compile-check units and the build-stage sources only they read.
#
# GitHub #6914. One list, read by `scripts/build/compile-check-fixtures.sh`
# (which builds the units) and by the `_require-build-sources` preflight
# (which decides whether a narrowed fixture build needs the PX4 sources).
#
# The PX4 compile checks are not manifest rows: their leaves generate
# `px4_msgs` from the PX4-Autopilot tree. Each is selectable by id, one pool
# unit each.
NROS_PX4_COMPILE_CHECK_IDS="px4_probe px4_stub px4_offboard_companion px4_bridge_ffi"

# Members of the index's `build_sources` union that no fixture build reads
# unless it selects a PX4 compile-check unit:
#   px4-autopilot  the units generate `px4_msgs` from its `msg/` tree;
#   px4-rs         read by no fixture build at all: only the out-of-workspace
#                  SITL crate (`packages/testing/nros-px4-sitl-test`,
#                  `just px4 test-sitl`) path-deps it. The root workspace
#                  loads without it (measured 2026-12-16, both px4 trees
#                  empty: `cargo metadata` succeeds).
NROS_PX4_ONLY_BUILD_SOURCES="px4-autopilot px4-rs"

# nros_px4_compile_check_id <id>: is <id> one of the PX4 compile-check units?
nros_px4_compile_check_id() {
    case " $NROS_PX4_COMPILE_CHECK_IDS " in *" $1 "*) return 0 ;; esac
    return 1
}

# nros_px4_units_selected: could this run build a PX4 compile-check unit?
# Reads the same narrowing compile-check-fixtures.sh does: a builder
# narrowing leaves them out (they are not a manifest builder), and an id
# narrowing selects them only by a PX4 unit's id. With no narrowing, yes.
nros_px4_units_selected() {
    [ -z "${NROS_FIXTURE_BUILDER:-}" ] || return 1
    [ -z "${NROS_FIXTURE_ID:-}" ] || nros_px4_compile_check_id "$NROS_FIXTURE_ID"
}

# nros_build_sources_for_run <checkout>: the members of the index's
# `build_sources` union this fixture run reads, one per line, or nothing when
# the run needs the whole union (it is not narrowed, it selects a PX4 unit, or
# the union cannot be read). The `_require-build-sources` preflight checks
# exactly what this prints (GitHub #6914).
nros_build_sources_for_run() {
    local co="$1" members m
    if [ -z "${NROS_FIXTURE_ID:-}" ] && [ -z "${NROS_FIXTURE_BUILDER:-}" ]; then
        return 0
    fi
    nros_px4_units_selected && return 0
    if ! members="$(python3 "$co/scripts/build/build-sources.py")"; then
        echo "note: cannot read the index's build_sources here; checking all of them" >&2
        return 0
    fi
    for m in $members; do
        case " $NROS_PX4_ONLY_BUILD_SOURCES " in *" $m "*) continue ;; esac
        printf '%s\n' "$m"
    done
}
