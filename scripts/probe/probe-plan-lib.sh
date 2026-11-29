# shellcheck shell=bash
# PROBE-OWNED helper, appended to every probe script ahead of its verifier
# (run-bootstrap-probe.sh). A verifier asks `nros` where an image's build
# dir and artifact are; it never spells the layout.
#
# The layout has one owner each (`cmake_coordinate` for a CMake configure,
# the cargo road's target dir for a cargo image) and has moved under the
# probe three times: `build/linux/target/debug/tpl_<role>` after the
# generated entry, the CMake dir when issue 2702 added the image to it, and
# a cargo artifact's profile. Each time a verifier's hand-written path
# matched nothing and the probe failed as "the build left nothing" over a
# build that had succeeded (the 2026-11-29 weekly run). `check-cmake-build-dir-literals`
# refuses such a literal in this directory.

# nros_probe_plan [<image>] <field>
#   Print one field of the plan `nros run [<image>] --dry-run --json`
#   resolves, in the project in the current directory: `build_dir`, or a
#   dotted path such as `artifacts.elf`. A dry run builds nothing, so the
#   answer is where the last `nros build` put it, and a verifier still
#   checks the file is there. With no image, the project's one image.
#   Fails (non-zero, nothing printed) when the plan does not resolve or has
#   no such field.
nros_probe_plan() {
    local field plan
    field="${*: -1}"
    if [ "$#" -ge 2 ]; then
        plan="$(nros run "$1" --dry-run --json 2>/dev/null)" || return 1
    else
        plan="$(nros run --dry-run --json 2>/dev/null)" || return 1
    fi
    printf '%s' "$plan" | python3 -I -c '
import json, sys
value = json.load(sys.stdin)
for key in sys.argv[1].split("."):
    if not isinstance(value, dict) or key not in value:
        sys.exit(1)
    value = value[key]
print(value)
' "$field"
}
