# PROBE-OWNED verification (issue #204; rewritten phase-368 W4). Appended
# after the book-extracted steps by run-bootstrap-probe.sh; runs in the same
# shell (env + cwd carry over). The book's Run sections are interactive, so
# they can't execute verbatim — this harness runs the QUICK START's runtime
# non-interactively and asserts its documented output.
#
# What it verifies is multi-node-linux.md's whole promise: `nros new --workspace`
# scaffolds a C++ workspace that builds with two cmake commands and publishes
# with NOTHING else running — no router, no daemon. It does need a ROS 2
# install, sourced: the build generates its messages from it (issue 2275), so
# it is sourced before the scaffold, the way the book orders it (issue 2346). The
# previous version of this file asserted `zenohd` on PATH after `nros setup`,
# which has been false since the router became ROS 2's `rmw_zenohd` (we ship
# none) — the probe was green only while nothing re-ran it, and the first
# re-run under this phase caught it.

echo '=== probe verify: quick-start workspace runtime ==='
repo_root="$(git rev-parse --show-toplevel)"
cd "$repo_root"

# The book's flow happens in a fresh terminal that sources the workspace env;
# the probe is one shell where `nros setup` ran AFTER activate. Re-source =
# "open a new terminal".
source ./activate.sh
# shellcheck source=scripts/lib/deadline.sh
. "$repo_root/scripts/lib/deadline.sh"

# host-tool-path-ok: the probe asks whether bootstrap+activate put nros on PATH.
command -v nros >/dev/null || { echo "PROBE FAIL: nros not on PATH after bootstrap+activate"; exit 1; }
nros version
command -v cmake >/dev/null || { echo "PROBE FAIL: cmake not present — the host-prereqs block must install it"; exit 1; }

# Issue 2346 — source ROS 2 before the scaffold (which picks its edition from
# it) and before configure (which refuses without it). The image is the
# reader's ROS 2 host; a probe image without one fails here, by name.
if [ -z "${AMENT_PREFIX_PATH:-}" ]; then
    ros_setup="/opt/ros/${ROS_DISTRO:-jazzy}/setup.bash"
    [ -f "$ros_setup" ] || { echo "PROBE FAIL: no ROS 2 install at $ros_setup — the quick start's reader has one (issue 2275)"; exit 1; }
    # ROS's setup scripts are not `set -u`-clean; restore what the caller had.
    case $- in *u*) had_nounset=1 ;; *) had_nounset="" ;; esac
    set +u
    # shellcheck disable=SC1090
    . "$ros_setup"
    if [ -n "$had_nounset" ]; then set -u; fi
fi
[ -n "${AMENT_PREFIX_PATH:-}" ] || { echo "PROBE FAIL: sourcing ROS 2 left AMENT_PREFIX_PATH unset"; exit 1; }

# multi-node-linux.md, verbatim in spirit: scaffold outside the checkout, the
# way a user would.
ws=/tmp/probe_quickstart
rm -rf "$ws"
( cd /tmp && nros new probe_quickstart --workspace )
cd "$ws"
# No root build file and no hand-written entry (RFC-0098 D9, phase-445 W5):
# the entry is generated from the bringup's `[image.linux]` by `nros build`.
# No root is named: the in-tree `nros` knows the checkout it was built in
# (RFC-0103 D6, amended 2026-10-12), exactly as the book's flow says.
nros configure
nros build

bin="$(nros_probe_plan artifacts.elf)" \
    || { echo "PROBE FAIL: \`nros run --dry-run --json\` resolves no artifact for the C++ workspace"; exit 1; }
[ -x "$bin" ] || { echo "PROBE FAIL: entry binary missing at $bin"; exit 1; }

# CycloneDDS: no router to start. The scaffold's talker prints `Published: N`
# every 500 ms; require the first two so we know the timer ticks, not just
# that main() was reached.
"${NROS_DEADLINE[@]}" 60 "$bin" >/tmp/quickstart.log 2>&1 &
entry_pid=$!
deadline=$((SECONDS + 45))
until grep -q "Published: 1" /tmp/quickstart.log; do
    if ! kill -0 "$entry_pid" 2>/dev/null; then
        echo "PROBE FAIL: entry exited before publishing"
        tail -50 /tmp/quickstart.log
        exit 1
    fi
    if ((SECONDS >= deadline)); then
        echo "PROBE FAIL: no 'Published: 1' within 45 s (the book shows it at ~1 s)"
        tail -50 /tmp/quickstart.log
        exit 1
    fi
    sleep 2
done
kill "$entry_pid" 2>/dev/null || true

echo "PROBE PASS: scaffolded C++ workspace published on a pristine host, no router running"

# The Rust leg of the same promise: scaffold, sync, run. Exercises the path
# the C++ leg cannot — `nros configure` + the cargo build of a cyclone workspace
# on a host where the zenoh-pico source was never provisioned (the cargo
# path does not self-provision submodules; a cyclone graph must not need
# them).
echo '=== probe verify: quick-start Rust workspace runtime ==='
ws_rs=/tmp/probe_quickstart_rs
rm -rf "$ws_rs"
( cd /tmp && nros new probe_quickstart_rs --workspace --lang rust )
cd "$ws_rs"
# No root is named: the in-tree `nros` knows the checkout it was built in
# (RFC-0103 D6, amended 2026-10-12), exactly as the book's flow says.
nros configure
nros build
# Issue 1439 (resolved): the generated entry must say `spin = "forever"`.
# Without it the macro's hosted default is register-and-exit, and this
# section failed as `nros: application complete` + "exited before
# publishing" from 2026-09-21 to 2026-09-29. If it reads that way again, look
# at the entry `nros build` wrote under build/<coord>/linux_entry/src/ first.
# The assertion stays — a probe that is green over a real bug is the thing
# issue 0204 exists to prevent.
rs_bin="$(nros_probe_plan artifacts.elf)" \
    || { echo "PROBE FAIL: \`nros run --dry-run --json\` resolves no artifact for the Rust workspace"; exit 1; }
[ -x "$rs_bin" ] || { echo "PROBE FAIL: entry binary missing at $rs_bin"; exit 1; }
"${NROS_DEADLINE[@]}" 60 "$rs_bin" >/tmp/quickstart_rs.log 2>&1 &
rs_pid=$!
deadline=$((SECONDS + 45))
until grep -q "Publishing: 1" /tmp/quickstart_rs.log; do
    if ! kill -0 "$rs_pid" 2>/dev/null; then
        echo "PROBE FAIL: rust entry exited before publishing"
        tail -50 /tmp/quickstart_rs.log
        exit 1
    fi
    if ((SECONDS >= deadline)); then
        echo "PROBE FAIL: no 'Publishing: 1' within 45 s"
        tail -50 /tmp/quickstart_rs.log
        exit 1
    fi
    sleep 2
done
kill "$rs_pid" 2>/dev/null || true

echo "PROBE PASS: scaffolded Rust workspace published on a pristine host, no router running"

# phase-517 W12: `--template` writes the role, so a scaffolded talker and a
# scaffolded listener exchange messages. Two single-package Rust scaffolds on
# cyclonedds (no router), each built the way the book builds one. The listener
# must print the talker's own payload, which only a real subscription can.
echo '=== probe verify: scaffolded talker -> scaffolded listener ==='
pair=/tmp/probe_template_pair
rm -rf "$pair"
mkdir -p "$pair"
# Each binary is the one `nros build` names (its `artifact:` line), never a
# path typed here: this block read `build/linux/target/debug/tpl_<role>` long
# after the build moved to a generated entry under `build/<coord>/`, so it
# failed as "a scaffolded node exited" while both nodes built fine (found with
# issue 2346, whose ROS 2 refusal had stopped the probe ahead of it).
for role in talker listener; do
    ( cd "$pair" && nros new "tpl_$role" --platform linux --rmw cyclonedds --template "$role" )
    build_log="/tmp/template_${role}_build.log"
    if ! ( cd "$pair/tpl_$role" && nros configure && nros build ) >"$build_log" 2>&1; then
        tail -n 40 "$build_log"
        echo "PROBE FAIL: the scaffolded $role did not build"
        exit 1
    fi
    bin="$(sed -n 's/^ *artifact: //p' "$build_log" | tail -n 1)"
    [ -x "$bin" ] || { tail -n 20 "$build_log"; echo "PROBE FAIL: nros build named no runnable artifact for the $role (got '$bin')"; exit 1; }
    eval "${role}_bin=\$bin"
done
"${NROS_DEADLINE[@]}" 60 "$listener_bin" >/tmp/template_listener.log 2>&1 &
listener_pid=$!
"${NROS_DEADLINE[@]}" 60 "$talker_bin" >/tmp/template_talker.log 2>&1 &
talker_pid=$!
deadline=$((SECONDS + 45))
until grep -q "I heard: \[Hello World: " /tmp/template_listener.log; do
    if ! kill -0 "$listener_pid" 2>/dev/null || ! kill -0 "$talker_pid" 2>/dev/null; then
        echo "PROBE FAIL: a scaffolded node exited before the listener heard the talker"
        tail -n 20 /tmp/template_talker.log /tmp/template_listener.log
        exit 1
    fi
    if ((SECONDS >= deadline)); then
        echo "PROBE FAIL: the scaffolded listener heard nothing from the scaffolded talker in 45 s"
        tail -n 20 /tmp/template_talker.log /tmp/template_listener.log
        exit 1
    fi
    sleep 2
done
kill "$talker_pid" "$listener_pid" 2>/dev/null || true

echo "PROBE PASS: --template talker and --template listener exchange messages"
